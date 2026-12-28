//! 来源的仓库状态怎么分批（`docs/api-design.md` 的「分批交回」）：在整份和一条条之间转换，收宿主分批写来的。

use std::{
    sync::{Mutex, MutexGuard, PoisonError},
    time::Instant,
};

use serde::Deserialize;
use serde_json::{json, Map, Value};

use crate::pages::{KEEP_AT_MOST, KEEP_FOR};

/// 宿主分批写来的一份，还没收齐。
struct Pending {
    write_id: String,
    repo_root: String,
    next: usize,
    entries: Vec<Value>,
    touched: Instant,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Part {
    repo_root: String,
    write_id: String,
    index: usize,
    last: bool,
    entries: Vec<Value>,
}

static PENDING: Mutex<Vec<Pending>> = Mutex::new(Vec::new());

/// 把整份状态拆成一条条，每条写明属于哪个字段。
pub fn entries(state: Value) -> Vec<Value> {
    let Value::Object(lists) = state else {
        return Vec::new();
    };
    let mut entries = Vec::new();
    for (list, values) in lists {
        match values {
            Value::Array(values) => entries.extend(
                values
                    .into_iter()
                    .map(|value| json!({ "list": list, "value": value })),
            ),
            Value::Object(values) => entries.extend(
                values
                    .into_iter()
                    .map(|(key, value)| json!({ "list": list, "key": key, "value": value })),
            ),
            _ => {}
        }
    }
    entries
}

/// 把一条条拼回整份。一条都没有的字段不出现。
pub fn gather(entries: Vec<Value>) -> Result<Value, String> {
    let mut state = Map::new();
    for mut entry in entries {
        let list = entry.get("list").and_then(Value::as_str);
        let list = list.ok_or("仓库状态有一条没写属于哪个列表")?.to_string();
        let key = entry.get("key").and_then(Value::as_str).map(str::to_string);
        let value = entry["value"].take();
        let fits = match key {
            Some(key) => state
                .entry(&list)
                .or_insert_with(|| json!({}))
                .as_object_mut()
                .map(|values| drop(values.insert(key, value))),
            None => state
                .entry(&list)
                .or_insert_with(|| json!([]))
                .as_array_mut()
                .map(|values| values.push(value)),
        };
        fits.ok_or_else(|| format!("仓库状态的 {list} 有的带 key，有的没带"))?;
    }
    Ok(Value::Object(state))
}

/// 收 `filesystem.writeRepositoryStatePart` 的一批。收到最后一批才交回整份，这以前什么都不用写。
pub fn collect_part(payload: &Value) -> Result<Option<Value>, String> {
    let part =
        Part::deserialize(payload).map_err(|error| format!("分批写来的仓库状态看不懂：{error}"))?;
    let mut pending = pending();
    if part.index == 0 {
        pending.retain(|write| write.repo_root != part.repo_root);
        while pending.len() >= KEEP_AT_MOST {
            let oldest = (0..pending.len()).min_by_key(|at| pending[*at].touched);
            pending.remove(oldest.unwrap_or_default());
        }
        pending.push(Pending {
            write_id: part.write_id.clone(),
            repo_root: part.repo_root,
            next: 0,
            entries: Vec::new(),
            touched: Instant::now(),
        });
    }
    let at = pending
        .iter()
        .position(|write| write.write_id == part.write_id && write.next == part.index)
        .ok_or("分批写来的仓库状态前面缺了一批，什么都没有写")?;
    let write = &mut pending[at];
    write.entries.extend(part.entries);
    write.next += 1;
    write.touched = Instant::now();
    if !part.last {
        return Ok(None);
    }
    let write = pending.remove(at);
    drop(pending);
    gather(write.entries).map(Some)
}

fn pending() -> MutexGuard<'static, Vec<Pending>> {
    PENDING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// 丢掉太久没有下一批的。每次调用以前做一遍。
pub(crate) fn forget_stale() {
    pending().retain(|write| write.touched.elapsed() < KEEP_FOR);
}

#[cfg(test)]
#[path = "state_tests.rs"]
mod tests;
