//! 向来源分批取列表、分批写仓库状态（`docs/api-design.md` 的「分批交回」）。

use std::{
    sync::{Condvar, PoisonError},
    thread::ThreadId,
};

use super::*;
use mutsuki_runtime_wire::{encode_binary_response, Opcode, DEFAULT_WIRE_LIMITS};

/// 分批的列表已经不在插件手里了，要从头再列。插件写的错误以它开头。
const PAGE_LOST: &str = "momobako.page_lost";
/// 一批最多多少字节、多少项。离线协议的上限（4 MiB、65536 项）留了余地。
const PAGE_BYTES: usize = 2 * 1024 * 1024;
const PAGE_ITEMS: usize = 20_000;
/// 游标一直在变却总也交不完时，到这么多批就不再要了。
const MAX_PAGES: usize = 10_000;
/// 等别处取完同一份列表时，隔多久看一次有没有取消。
const TURN_CHECK: Duration = Duration::from_millis(100);

/// 来源的答复：不认识 `page` 的整份交回，认识的收齐了各批。
pub(super) enum Listed<T> {
    Whole(serde_json::Value),
    Pages(Vec<T>),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Page<T> {
    entries: Vec<T>,
    #[serde(default)]
    next_cursor: Option<String>,
}

pub(in super::super) fn is_page_lost(error: &str) -> bool {
    error.starts_with(PAGE_LOST)
}

/// 分批的列表途中丢了就从头再列，遍数和同步一样有上限。同步自己有重扫，不经这里。
pub(super) fn from_the_start<T>(mut list: impl FnMut() -> Result<T, String>) -> Result<T, String> {
    let mut rounds = 1;
    loop {
        match list() {
            Err(error) if is_page_lost(&error) && rounds < sync_run::MAX_ROUNDS => rounds += 1,
            result => return result,
        }
    }
}

/// 收齐一份列表。`request` 是除了 `page` 以外的参数；`key` 给出认重复用的路径，没有的不去重。
///
/// 后一批从前一批的游标接着取。游标没动、有下一批却没有带来新内容、批数太多，都是插件出了错，
/// 再要也要不完；哪一批失败了整份都不算。
pub(super) fn list<T: serde::de::DeserializeOwned>(
    plugin_id: &str,
    method: &str,
    request: &serde_json::Value,
    cancellation: &dyn CancellationCheck,
    key: fn(&T) -> Option<&str>,
    call: impl Fn(serde_json::Value) -> Result<serde_json::Value, String>,
) -> Result<Listed<T>, String> {
    let _turn = Turn::take(format!("{plugin_id} {method} {request}"), cancellation)?;
    let stuck = |reason: &str| {
        let error = format!("{plugin_id} 的 {method} 分批交回出错：{reason}");
        crate::app_log!(
            "error",
            "repository.source",
            "pagesStuck",
            "来源分批交回的列表接不下去，这份列表不用了。",
            serde_json::json!({ "pluginId": plugin_id, "method": method, "error": &error })
        );
        error
    };
    let mut entries = Vec::new();
    let mut seen = HashSet::new();
    let mut cursor: Option<String> = None;
    for _ in 0..MAX_PAGES {
        cancellation.checkpoint()?;
        let mut request = request.clone();
        request["page"] = serde_json::json!({ "maxBytes": PAGE_BYTES, "limit": PAGE_ITEMS });
        if let Some(cursor) = &cursor {
            request["page"]["cursor"] = serde_json::json!(cursor);
        }
        let answer = call(request)?;
        if !answer.get("entries").is_some_and(|value| value.is_array()) {
            return match cursor {
                None => Ok(Listed::Whole(answer)),
                Some(_) => Err(stuck("后面的一批不是分批的答复")),
            };
        }
        let page = serde_json::from_value::<Page<T>>(answer).map_err(json_error)?;
        let before = entries.len();
        entries.extend(page.entries.into_iter().filter(|entry| match key(entry) {
            Some(key) => seen.insert(key.to_string()),
            None => true,
        }));
        if page.next_cursor.is_none() {
            return Ok(Listed::Pages(entries));
        }
        if page.next_cursor == cursor {
            return Err(stuck("游标没有前进"));
        }
        if entries.len() == before {
            return Err(stuck("还有下一批，这一批却没有新内容"));
        }
        cursor = page.next_cursor;
    }
    Err(stuck("批数太多"))
}

/// 把平的文件夹列表拼成树。上级在下级以前，同级照列出的顺序。
///
/// 从后往前走：轮到一个文件夹时，它的下级都已经挂好了，直接挂到自己的上级下面。不用递归，多深都行。
pub(super) fn tree_from_flat(flat: Vec<FileTreeNode>) -> Result<Vec<FileTreeNode>, String> {
    let mut places = HashMap::new();
    let mut parents = Vec::with_capacity(flat.len());
    for (at, node) in flat.iter().enumerate() {
        let parent = parent_relative_path(&node.path);
        parents.push(if parent.is_empty() {
            None
        } else {
            let place = places.get(&parent).copied();
            Some(place.ok_or_else(|| format!("来源列出了「{}」，却没先列它的上级", node.path))?)
        });
        places.insert(node.path.clone(), at);
    }
    let mut waiting = flat.into_iter().map(Some).collect::<Vec<_>>();
    let mut roots = Vec::new();
    for at in (0..waiting.len()).rev() {
        let Some(mut node) = waiting[at].take() else {
            continue;
        };
        node.children.reverse();
        match parents[at].and_then(|parent: usize| waiting[parent].as_mut()) {
            Some(parent) => parent.children.push(node),
            None => roots.push(node),
        }
    }
    roots.reverse();
    Ok(roots)
}

/// 把一条条仓库状态拼回整份。同一个列表里有的带键、有的不带，是插件出了错，整份不用。
pub(super) fn gather_state(entries: Vec<StateEntry>) -> Result<serde_json::Value, String> {
    let mut state = serde_json::Map::new();
    for StateEntry { list, key, value } in entries {
        let fits = match key {
            Some(key) => state
                .entry(&list)
                .or_insert_with(|| serde_json::json!({}))
                .as_object_mut()
                .map(|values| drop(values.insert(key, value))),
            None => state
                .entry(&list)
                .or_insert_with(|| serde_json::json!([]))
                .as_array_mut()
                .map(|values| values.push(value)),
        };
        fits.ok_or_else(|| format!("来源交回的仓库状态里，{list} 有的带 key，有的没带"))?;
    }
    Ok(serde_json::Value::Object(state))
}

/// 仓库状态里的一条：属于哪个字段，字段是表的还有键。
#[derive(Serialize, Deserialize)]
pub(super) struct StateEntry {
    list: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    key: Option<String>,
    value: serde_json::Value,
}

/// 把仓库状态拆成几批，每批都装得进一次请求。装得进一批的交回一批；有一条自己就装不下的是空。
pub(super) fn state_parts(state: &serde_json::Value) -> Option<Vec<Vec<StateEntry>>> {
    let mut parts = vec![Vec::new()];
    let mut bytes = 0;
    let mut add = |list: &str, key: Option<&String>, value: &serde_json::Value| {
        let entry = StateEntry {
            list: list.to_string(),
            key: key.cloned(),
            value: value.clone(),
        };
        // 请求本身还要套几层，算层数时一起算上。
        let wrapped = (((((((((&entry,),),),),),),),),);
        let answer = Ok(&wrapped);
        let size = encode_binary_response(1, Opcode::RunnerRunBatch, answer, DEFAULT_WIRE_LIMITS);
        let size = size.ok()?.len();
        let full = parts.last().is_some_and(|part: &Vec<_>| {
            !part.is_empty() && (part.len() >= PAGE_ITEMS || bytes + size > PAGE_BYTES)
        });
        if full {
            parts.push(Vec::new());
            bytes = 0;
        }
        bytes += size;
        parts.last_mut()?.push(entry);
        Some(())
    };
    for (list, values) in state.as_object()? {
        match values {
            serde_json::Value::Array(values) => {
                for value in values {
                    add(list, None, value)?;
                }
            }
            serde_json::Value::Object(values) => {
                for (key, value) in values {
                    add(list, Some(key), value)?;
                }
            }
            _ => {}
        }
    }
    Some(parts)
}

/// 正在取的列表，和取它的线程。
static BUSY: Mutex<BTreeMap<String, ThreadId>> = Mutex::new(BTreeMap::new());
static FREED: Condvar = Condvar::new();

/// 正在取一份列表。插件只留最后一次从头开始的那份，两处同时取会互相丢掉对方的，所以轮流来。
///
/// 取的途中同一个线程又要同一份时不等自己，里面那次不占位置（是空）。
struct Turn(Option<String>);

impl Turn {
    fn take(name: String, cancellation: &dyn CancellationCheck) -> Result<Self, String> {
        let me = std::thread::current().id();
        let mut busy = BUSY.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            match busy.get(&name) {
                None => {
                    busy.insert(name.clone(), me);
                    return Ok(Self(Some(name)));
                }
                Some(owner) if *owner == me => return Ok(Self(None)),
                Some(_) => {}
            }
            busy = FREED
                .wait_timeout(busy, TURN_CHECK)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
            cancellation.checkpoint()?;
        }
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        let Some(name) = &self.0 else {
            return;
        };
        let mut busy = BUSY.lock().unwrap_or_else(PoisonError::into_inner);
        busy.remove(name);
        FREED.notify_all();
    }
}

#[cfg(test)]
#[path = "paging_tests.rs"]
mod tests;
