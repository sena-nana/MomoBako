//! 大量内容分批交回宿主（`docs/api-design.md` 的「分批交回」）。
//!
//! 第一次请求时列完整份留在内存里，按编码后的字节切批；游标是「哪一份、从第几项起」。后面的批从同一份里取，
//! 途中有增删也不会错位。

use std::{
    hash::{DefaultHasher, Hash, Hasher},
    sync::{
        atomic::{AtomicU64, Ordering},
        Mutex, PoisonError,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::wire;

/// 游标认不出来时错误的开头，宿主见了从头再列。
pub const PAGE_LOST: &str = "momobako.page_lost";
/// 宿主没写时一批最多多少字节、多少项。
pub const DEFAULT_PAGE_BYTES: usize = 2 * 1024 * 1024;
pub const DEFAULT_PAGE_ITEMS: usize = 20_000;
/// 宿主要得再多也不超过这些，给答复的外壳和日志留出地方。
const MAX_PAGE_BYTES: usize = 7 * 512 * 1024;
const MAX_PAGE_ITEMS: usize = 60_000;
/// 留着的一份多久没人取就丢，最多同时留几份。
pub(crate) const KEEP_FOR: Duration = Duration::from_secs(5 * 60);
pub(crate) const KEEP_AT_MOST: usize = 4;

/// 请求里的 `page`，和这是哪一次列表。
#[derive(Debug, Clone)]
pub struct Page {
    request: PageRequest,
    /// 方法和 `page` 以外的参数合起来的哈希。参数里可能有登录信息，不留原文。
    subject: u64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PageRequest {
    #[serde(default)]
    cursor: Option<String>,
    #[serde(default)]
    max_bytes: Option<usize>,
    #[serde(default)]
    limit: Option<usize>,
}

/// 一批，和下一批从第几项起。
struct Cut {
    entries: Vec<Value>,
    next: Option<usize>,
}

trait Items: Send {
    fn cut(&self, from: usize, max_bytes: usize, limit: usize) -> Result<Cut, String>;
}

struct Listing {
    id: String,
    subject: u64,
    touched: Instant,
    items: Box<dyn Items>,
}

static LISTINGS: Mutex<Vec<Listing>> = Mutex::new(Vec::new());
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

impl Page {
    /// 请求要不要分批。没写 `page` 的是空，照以前整份交。
    pub fn of(method: &str, payload: &Value) -> Result<Option<Self>, String> {
        let Some(page) = payload.get("page").filter(|page| !page.is_null()) else {
            return Ok(None);
        };
        let request = PageRequest::deserialize(page)
            .map_err(|error| format!("{method} 的 page 看不懂：{error}"))?;
        let mut rest = payload.clone();
        if let Some(rest) = rest.as_object_mut() {
            rest.remove("page");
        }
        let mut subject = DefaultHasher::new();
        (method, rest.to_string()).hash(&mut subject);
        Ok(Some(Self {
            request,
            subject: subject.finish(),
        }))
    }

    /// 交一批。第一次请求时用 `list` 列出整份，后面的从留着的那份里取。
    pub fn answer<T: Serialize + Send + 'static>(
        &self,
        list: impl FnOnce() -> Result<Vec<T>, String>,
    ) -> Result<Value, String> {
        let (max_bytes, limit) = self.room();
        let (id, cut) = match &self.request.cursor {
            Some(cursor) => take_up(cursor, self.subject, max_bytes, limit)?,
            None => {
                let mut kept = kept();
                kept.retain(|listing| listing.subject != self.subject);
                drop(kept);
                let items = list()?;
                let cut = items.cut(0, max_bytes, limit)?;
                let id = new_id();
                if cut.next.is_some() {
                    keep(Listing {
                        id: id.clone(),
                        subject: self.subject,
                        touched: Instant::now(),
                        items: Box::new(items),
                    });
                }
                (id, cut)
            }
        };
        let mut answer = json!({ "entries": cut.entries });
        if let Some(next) = cut.next {
            answer["nextCursor"] = json!(format!("{id}:{next}"));
        }
        Ok(answer)
    }

    fn room(&self) -> (usize, usize) {
        let bytes = self.request.max_bytes.unwrap_or(DEFAULT_PAGE_BYTES);
        let items = self.request.limit.unwrap_or(DEFAULT_PAGE_ITEMS);
        (
            bytes.clamp(1, MAX_PAGE_BYTES),
            items.clamp(1, MAX_PAGE_ITEMS),
        )
    }
}

impl<T: Serialize + Send> Items for Vec<T> {
    /// 从第 `from` 项起装满一批。至少装一项，单独一项就超过一批的自己占一批；连一次收发都装不下的报错。
    fn cut(&self, from: usize, max_bytes: usize, limit: usize) -> Result<Cut, String> {
        let mut entries = Vec::new();
        let mut bytes = 0;
        for (at, item) in self.iter().enumerate().skip(from) {
            let size = wire::item_size(item);
            let size = match size {
                Ok(size) if size <= MAX_PAGE_BYTES => size,
                Ok(size) => {
                    return Err(too_big(
                        item,
                        at,
                        &format!("有 {size} 字节，一次最多交 {MAX_PAGE_BYTES} 字节"),
                    ));
                }
                Err(reason) => return Err(too_big(item, at, &reason)),
            };
            if entries.len() >= limit || (!entries.is_empty() && bytes + size > max_bytes) {
                return Ok(Cut {
                    entries,
                    next: Some(at),
                });
            }
            bytes += size;
            entries.push(serde_json::to_value(item).map_err(|error| error.to_string())?);
        }
        Ok(Cut {
            entries,
            next: None,
        })
    }
}

/// 单独一项就交不出去的错误，写明是哪一项。
fn too_big<T: Serialize>(item: &T, at: usize, reason: &str) -> String {
    let item = serde_json::to_value(item).unwrap_or(Value::Null);
    let name = ["path", "relativePath", "key", "list"]
        .iter()
        .find_map(|field| item.get(field).and_then(Value::as_str));
    match name {
        Some(name) => format!("「{name}」这一项{reason}，交不出去"),
        None => format!("第 {} 项{reason}，交不出去", at + 1),
    }
}

/// 接着取留着的一份；取完就丢。
fn take_up(
    cursor: &str,
    subject: u64,
    max_bytes: usize,
    limit: usize,
) -> Result<(String, Cut), String> {
    let lost = || format!("{PAGE_LOST}：分批的列表已经不在了，要从头再列");
    let (id, from) = cursor.rsplit_once(':').ok_or_else(lost)?;
    let from = from.parse::<usize>().map_err(|_| lost())?;
    let mut kept = kept();
    let at = kept
        .iter()
        .position(|listing| listing.id == id && listing.subject == subject)
        .ok_or_else(lost)?;
    kept[at].touched = Instant::now();
    let cut = kept[at].items.cut(from, max_bytes, limit)?;
    if cut.next.is_none() {
        kept.remove(at);
    }
    Ok((id.to_string(), cut))
}

fn kept() -> std::sync::MutexGuard<'static, Vec<Listing>> {
    LISTINGS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// 留下一份，超过份数时丢掉最久没人取的。
fn keep(listing: Listing) {
    let mut kept = kept();
    while kept.len() >= KEEP_AT_MOST {
        let oldest = (0..kept.len()).min_by_key(|at| kept[*at].touched);
        kept.remove(oldest.unwrap_or_default());
    }
    kept.push(listing);
}

/// 丢掉太久没人取的。每次调用以前做一遍。
pub(crate) fn forget_stale() {
    drop_older(&mut kept(), KEEP_FOR);
}

fn drop_older(kept: &mut Vec<Listing>, age: Duration) {
    kept.retain(|listing| listing.touched.elapsed() < age);
}

/// 一次列表的编号。插件重启以后不会和以前的撞上。
fn new_id() -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    format!(
        "{:x}-{:x}",
        now.unwrap_or_default().as_nanos(),
        NEXT_ID.fetch_add(1, Ordering::Relaxed)
    )
}

/// 请求要分批的交一批，没要的整份交。
pub fn answer<T: Serialize + Send + 'static>(
    page: Option<Page>,
    list: impl FnOnce() -> Result<Vec<T>, String>,
) -> Result<Value, String> {
    match page {
        Some(page) => page.answer(list),
        None => serde_json::to_value(list()?).map_err(|error| error.to_string()),
    }
}

/// 把套着的文件夹树变成平的列表：上级在下级以前，同级的顺序不变。`children` 取走一个节点的下级。
pub fn flatten_tree<T>(tree: Vec<T>, children: impl Fn(&mut T) -> Vec<T>) -> Vec<T> {
    let mut flat = Vec::new();
    let mut waiting = tree;
    waiting.reverse();
    while let Some(mut node) = waiting.pop() {
        waiting.extend(children(&mut node).into_iter().rev());
        flat.push(node);
    }
    flat
}

/// `filesystem.listDirectoryPage` 的答复。`entries` 是从 `offset` 起宿主要的那些，装满一批就停，带上接着取的
/// 位置；`total` 照实报。
pub fn directory_page<T: Serialize + Send>(
    entries: Vec<T>,
    offset: usize,
    total: usize,
) -> Result<Value, String> {
    let cut = entries.cut(0, DEFAULT_PAGE_BYTES, DEFAULT_PAGE_ITEMS)?;
    let mut answer = json!({ "entries": cut.entries, "totalEntries": total });
    if let Some(next) = cut.next {
        answer["nextOffset"] = json!(offset + next);
    }
    Ok(answer)
}

#[cfg(test)]
#[path = "pages_tests.rs"]
mod tests;
