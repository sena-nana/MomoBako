//! 元数据解析器共用的批处理：`metadata.candidates.batch`（用户点「读取」时交回候选）和
//! `metadata.defaults.batch`（同步时填空字段）的输入输出，以及逐个文件的错误隔离。

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    panic::{catch_unwind, AssertUnwindSafe},
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex, PoisonError},
    time::{Duration, Instant},
};

use serde::Deserialize;
use serde_json::{json, Map, Value};

use crate::{disk, owed, PluginCallEnvelope};

/// 解析器动作的方法名，和清单 `contributes.parser.action` 一致。
pub const CANDIDATES_BATCH: &str = "metadata.candidates.batch";

/// 同步时补默认元数据的方法名，和清单 `contributes.metadataDefaults.action` 一致。
pub const DEFAULTS_BATCH: &str = "metadata.defaults.batch";

#[derive(Debug, Deserialize)]
struct BatchPayload {
    entries: Vec<BatchEntry>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BatchEntry {
    path: String,
    absolute_path: String,
}

/// 逐个文件调 `read`，按路径交回候选。
///
/// 读不出来的文件只记它自己的错误；第三方解码库遇到坏文件 panic 也一样，不影响同一批的其他文件。
/// 没有字段的文件既不算候选也不算错误。`source` 是候选的来源名，同一来源再读一次会换掉上一次的候选。
pub fn candidates_batch(
    request: PluginCallEnvelope,
    source: &str,
    read: impl Fn(&Path) -> Result<Map<String, Value>, String>,
) -> Result<Value, String> {
    if request.method != CANDIDATES_BATCH {
        return Err(format!("unsupported method: {}", request.method));
    }
    let payload: BatchPayload =
        serde_json::from_value(request.payload).map_err(|error| error.to_string())?;
    let mut candidates = BTreeMap::new();
    let mut errors = BTreeMap::new();
    for entry in payload.entries {
        let file = Path::new(&entry.absolute_path);
        let fields = catch_unwind(AssertUnwindSafe(|| read(file))).unwrap_or_else(|_| {
            eprintln!("metadata parser panicked on {}", entry.path);
            Err("文件内容异常，解析中断".to_string())
        });
        match fields {
            Ok(fields) if fields.is_empty() => {}
            Ok(fields) => {
                candidates.insert(
                    entry.path,
                    json!({ "source": source, "confidence": "文件内", "fields": fields }),
                );
            }
            Err(error) => {
                errors.insert(entry.path, error);
            }
        }
    }
    Ok(json!({ "candidatesByPath": candidates, "errorsByPath": errors }))
}

/// 一批最多读这么久。宿主单次调用限 30 秒，超时的话整批都白读，下次又停在同一批；先交回读完的，
/// 剩下的下次同步再读。
const DEFAULTS_BUDGET: Duration = Duration::from_secs(20);
/// 上次没读完的只用前一半时间：多半又慢又读不完，接着别的文件之后开始会把整批拖到超时。
const OWED_SHARE: u32 = 2;

#[derive(Debug, Deserialize)]
struct DefaultsPayload {
    entries: Vec<DefaultsEntry>,
}

/// 同步时交来的一个文件。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DefaultsEntry {
    pub path: String,
    /// 在线条目没有本地文件。
    pub absolute_path: Option<String>,
    #[serde(default)]
    pub extension: String,
    /// 素材现有的元数据。要重读的文件是空的，和第一次见到时一样。
    #[serde(default)]
    pub metadata: Map<String, Value>,
    /// 内容变了、要重读的文件才有：这个插件上次给它填的值。
    #[serde(default)]
    pub reread: Option<Map<String, Value>>,
    /// 要重读的文件上，用户和别的插件填的值。要顾着用户的选择时才看它。
    #[serde(skip)]
    pub kept: Map<String, Value>,
}

/// 一个文件为什么没读出来。直接给一句话的算 [`Unread::Broken`]。
#[derive(Debug)]
pub enum Unread {
    /// 读过了，不是这种文件或者坏了：等于什么字段都没有，内容不变就不用再读。
    Broken(String),
    /// 这次没读成，整个留到下次再读。打不开、读到一半断开的不用自己分：用 [`disk`] 打开文件，SDK 会认。
    Later(String),
}

impl From<String> for Unread {
    fn from(reason: String) -> Self {
        Self::Broken(reason)
    }
}

/// 逐个文件调 `read`，按路径交回默认值；宿主只填素材上还空着的字段。
///
/// 每次同步都会把全部文件再交来一遍，`wanted` 说这个文件还要不要读：不认得的扩展名和已经读过的
/// 不打开，否则每次同步都要把整个库读一遍。内容变了的文件（`reread`）当成新的来问，`metadata` 是空的。
///
/// 答复分三种：读出字段的在 `defaultsByPath`；这次没读成的在 `unreadPaths`，宿主留着旧值，下次再问；
/// 两边都不在的是读过了但没有字段，或者不归这个插件读。坏文件算第三种，原因记日志，文件没变时不再打开。
/// 旁边的文件读到一半断开时两边都有：读出的先填上，下次再读一遍补全。
///
/// 上次没读完的排在这一批最后读，不挡新文件；总断在同一处的隔一阵才再读，期间直接列进 `unreadPaths`。
pub fn defaults_batch(
    request: PluginCallEnvelope,
    wanted: impl Fn(&DefaultsEntry) -> bool,
    read: impl Fn(&Path) -> Result<Map<String, Value>, String>,
) -> Result<Value, String> {
    defaults_batch_with_entry(request, wanted, |_, path| read_once(path, || read(path)))
}

/// 和 [`defaults_batch`] 一样，`read` 还要看资源库里的路径或扩展名时用它。坏文件要不要记住由插件自己定：
/// 结果只看这一个文件的内容时套上 [`read_once`]。
pub fn defaults_batch_with_entry<E: Into<Unread>>(
    request: PluginCallEnvelope,
    wanted: impl Fn(&DefaultsEntry) -> bool,
    read: impl Fn(&DefaultsEntry, &Path) -> Result<Map<String, Value>, E>,
) -> Result<Value, String> {
    defaults_within(DEFAULTS_BUDGET, request, wanted, read)
}

fn defaults_within<E: Into<Unread>>(
    budget: Duration,
    request: PluginCallEnvelope,
    wanted: impl Fn(&DefaultsEntry) -> bool,
    read: impl Fn(&DefaultsEntry, &Path) -> Result<Map<String, Value>, E>,
) -> Result<Value, String> {
    let started = Instant::now();
    if request.method != DEFAULTS_BATCH {
        return Err(format!("unsupported method: {}", request.method));
    }
    let mut payload: DefaultsPayload =
        serde_json::from_value(request.payload).map_err(|error| error.to_string())?;
    // 先读新来的，再读要重读的，上次没读完的最后。
    payload.entries.sort_by_cached_key(|entry| {
        let file = entry.absolute_path.as_deref().map(Path::new);
        (file.is_some_and(owed::is_owed), entry.reread.is_some())
    });
    let mut defaults = BTreeMap::new();
    let mut unread = Vec::new();
    let mut out_of_time = false;
    for mut entry in payload.entries {
        if entry.reread.is_some() {
            entry.kept = std::mem::take(&mut entry.metadata);
        }
        let Some(file) = entry.absolute_path.clone().map(PathBuf::from) else {
            continue;
        };
        if !wanted(&entry) {
            continue;
        }
        if owed::is_resting(&file) {
            unread.push(entry.path);
            continue;
        }
        let share = if owed::is_owed(&file) { OWED_SHARE } else { 1 };
        if started.elapsed() >= budget / share {
            if !out_of_time {
                eprintln!("metadata defaults ran out of time, the rest waits for the next sync");
                out_of_time = true;
            }
            unread.push(entry.path);
            continue;
        }
        disk::forget();
        let answer = attempt(&file, || read(&entry, &file));
        let breaks = disk::breaks();
        match &answer {
            Ok(_) if !breaks.is_empty() => owed::put(&file, &breaks),
            Err(Unread::Later(_)) => owed::put(&file, &breaks),
            _ => owed::settle(&file),
        }
        match answer {
            Ok(fields) => {
                if !breaks.is_empty() {
                    eprintln!("metadata defaults will complete {} later", entry.path);
                    unread.push(entry.path.clone());
                }
                if !fields.is_empty() {
                    defaults.insert(entry.path, fields);
                }
            }
            Err(Unread::Broken(reason)) => {
                eprintln!("metadata defaults skipped {}: {reason}", entry.path);
            }
            Err(Unread::Later(reason)) => {
                eprintln!("metadata defaults will retry {}: {reason}", entry.path);
                unread.push(entry.path);
            }
        }
    }
    Ok(json!({ "defaultsByPath": defaults, "unreadPaths": unread }))
}

const PANICKED: &str = "文件内容异常，解析中断";

const LOST: &str = "读到一半断开了";

/// 读一次，分清是文件坏了还是这次没读成。
///
/// 这个文件自己没读成的，读出了一部分也算没读成。旁边的文件没读成时，读出的照样交回；什么都没读出、又有断开的，
/// 说不准是不是坏文件，等下次。没经过 [`disk`] 读的（自己打开文件的库）只看文件现在读不读得动。
///
/// 记着的断开由调用的人清（[`disk::forget`]），这里不清：一次批处理里会套着调。
fn attempt<E: Into<Unread>>(
    file: &Path,
    read: impl FnOnce() -> Result<Map<String, Value>, E>,
) -> Result<Map<String, Value>, Unread> {
    let fields = catch_unwind(AssertUnwindSafe(|| read().map_err(E::into)))
        .unwrap_or_else(|_| Err(Unread::Broken(PANICKED.into())));
    match fields {
        Ok(_) if disk::failed(file) => Err(Unread::Later(LOST.into())),
        Err(Unread::Broken(reason)) if disk::is_lost(file) || !disk::breaks().is_empty() => {
            Err(Unread::Later(reason))
        }
        fields => fields,
    }
}

/// 读一个文件，坏的记住原因，大小和修改时间没变时不再打开：没有字段的文件每次同步都会再交来。
/// 这次没读成的、说下次再读的不记。插件重启后会再试一次。
pub fn read_once<E: Into<Unread>>(
    file: &Path,
    read: impl FnOnce() -> Result<Map<String, Value>, E>,
) -> Result<Map<String, Value>, Unread> {
    static BROKEN: LazyLock<Mutex<HashMap<PathBuf, (owed::Mark, String)>>> =
        LazyLock::new(Mutex::default);
    /// 记这么多就清空重来。
    const MOST: usize = 50_000;
    let broken = || BROKEN.lock().unwrap_or_else(PoisonError::into_inner);
    let info = disk::metadata(file);
    let info = info.map_err(|error| Unread::Later(format!("读不出文件（{error}）")))?;
    let mark = Some((info.len(), info.modified().ok()));
    if let Some((_, reason)) = broken().get(file).filter(|(then, _)| *then == mark) {
        return Err(Unread::Broken(reason.clone()));
    }
    let fields = attempt(file, read);
    if let Err(Unread::Broken(reason)) = &fields {
        let mut broken = broken();
        if broken.len() >= MOST {
            broken.clear();
        }
        broken.insert(file.to_path_buf(), (mark, reason.clone()));
    }
    fields
}

/// 写一个文字字段：去掉首尾的空白和 NUL，中间的照原样，空的不写。
pub fn put_text(fields: &mut Map<String, Value>, key: &str, value: &str) {
    let value = value.trim_matches(|c: char| c == '\0' || c.is_whitespace());
    if !value.is_empty() {
        fields.insert(key.to_string(), json!(value));
    }
}

/// 写一个数字字段，0 当作没有。
pub fn put_number(fields: &mut Map<String, Value>, key: &str, value: Option<u64>) {
    if let Some(value) = value.filter(|value| *value > 0) {
        fields.insert(key.to_string(), json!(value));
    }
}

/// 一个列表字段最多留这么多项。正常文件远到不了，防的是有意造出来的文件。
const MAX_LIST: usize = 64;

/// 写一个文字列表字段，去掉重复的，只留前 [`MAX_LIST`] 项，空列表不写。
pub fn put_list(
    fields: &mut Map<String, Value>,
    key: &str,
    values: impl IntoIterator<Item = String>,
) {
    let mut seen = HashSet::new();
    let list = values
        .into_iter()
        .filter(|value| !value.is_empty() && seen.insert(value.clone()))
        .take(MAX_LIST)
        .collect::<Vec<_>>();
    if !list.is_empty() {
        fields.insert(key.to_string(), json!(list));
    }
}

/// 测试用：对 `(路径, 文件)` 跑一次批处理请求。
pub fn batch_request<'a>(
    entries: impl IntoIterator<Item = (&'a str, &'a Path)>,
) -> PluginCallEnvelope {
    let entries = entries
        .into_iter()
        .map(|(path, file)| json!({ "path": path, "absolutePath": file }))
        .collect::<Vec<_>>();
    PluginCallEnvelope {
        method: CANDIDATES_BATCH.into(),
        payload: json!({ "entries": entries }),
        runtime: Default::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 读失败和 panic 都只算自己那个文件的错误；没有字段的文件两边都不出现。
    #[test]
    fn a_bad_file_does_not_stop_the_batch() {
        let names = ["good", "bad", "panic", "empty"];
        let request = batch_request(names.iter().map(|name| (*name, Path::new(*name))));
        let answer = candidates_batch(request, "测试", |path| match path.to_str() {
            Some("good") => {
                let mut fields = Map::new();
                put_text(&mut fields, "title", " 第一　行\0 ");
                put_text(&mut fields, "blank", "  ");
                put_number(&mut fields, "zero", Some(0));
                put_list(&mut fields, "list", ["a", "", "a"].map(String::from));
                Ok(fields)
            }
            Some("bad") => Err("坏文件".into()),
            Some("panic") => panic!("解码库崩了"),
            _ => Ok(Map::new()),
        })
        .expect("整批有结果");
        assert_eq!(
            answer["candidatesByPath"],
            json!({ "good": {
                "source": "测试", "confidence": "文件内",
                "fields": { "title": "第一　行", "list": ["a"] }
            } })
        );
        assert_eq!(answer["errorsByPath"]["bad"], "坏文件");
        assert!(answer["errorsByPath"]["panic"].is_string());
        assert_eq!(answer["errorsByPath"].as_object().map(Map::len), Some(2));
    }

    fn defaults_request(entries: Value) -> PluginCallEnvelope {
        let mut request = batch_request(std::iter::empty());
        request.method = DEFAULTS_BATCH.into();
        request.payload = json!({ "entries": entries });
        request
    }

    /// 装着几个文件的临时目录，交回目录和每个文件的绝对路径。
    fn files<const N: usize>(label: &str, names: [&str; N]) -> (PathBuf, [PathBuf; N]) {
        let root =
            std::env::temp_dir().join(format!("momobako-sdk-{label}-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("目录");
        let files = names.map(|name| {
            let file = root.join(name);
            std::fs::write(&file, name).expect("文件");
            file
        });
        (root, files)
    }

    fn width(value: u64) -> Map<String, Value> {
        Map::from_iter([("width".to_string(), json!(value))])
    }

    /// 不要的文件不打开，在线条目跳过，坏文件不影响别的。坏的和没有字段的都算读过了，打不开的下次再读。
    #[test]
    fn defaults_read_only_the_wanted_files() {
        let (root, [new, read, panics, bad, empty]) =
            files("wanted", ["new", "read", "panic", "bad", "empty"]);
        let ask = || {
            defaults_batch(
                defaults_request(json!([
                    { "path": "new", "absolutePath": new, "extension": "jpg" },
                    { "path": "read", "absolutePath": read, "metadata": { "width": 1 } },
                    { "path": "online", "absolutePath": null },
                    { "path": "panic", "absolutePath": panics },
                    { "path": "bad", "absolutePath": bad },
                    { "path": "empty", "absolutePath": empty },
                    { "path": "gone", "absolutePath": root.join("gone") },
                ])),
                |entry| !entry.metadata.contains_key("width"),
                |path| match path.file_name().and_then(|name| name.to_str()) {
                    Some("new") => Ok(width(2)),
                    Some("panic") => panic!("解码库崩了"),
                    Some("bad") => {
                        // 记住以后不再打开。
                        assert!(!root.join("asked").exists(), "坏文件又读了一遍");
                        std::fs::write(root.join("asked"), "").expect("记号");
                        Err("坏文件".into())
                    }
                    Some("empty") => Ok(Map::new()),
                    other => panic!("不该打开 {other:?}"),
                },
            )
            .expect("整批有结果")
        };
        for _ in 0..2 {
            assert_eq!(
                ask(),
                json!({ "defaultsByPath": { "new": { "width": 2 } }, "unreadPaths": ["gone"] })
            );
        }
        std::fs::remove_dir_all(root).expect("清理");
    }

    /// 要重读的文件当成新的来问，用户填的另外放着；插件自己说下次再读的也列出来。
    #[test]
    fn a_changed_file_is_asked_about_as_if_new() {
        let (root, [file]) = files("reread", ["a"]);
        let request = |reread: Value| {
            let mut entry = json!({
                "path": "a", "absolutePath": file, "metadata": { "width": 1, "title": "我的" },
            });
            if !reread.is_null() {
                entry["reread"] = reread;
            }
            defaults_request(json!([entry]))
        };
        let wanted = |entry: &DefaultsEntry| !entry.metadata.contains_key("width");
        let read = |entry: &DefaultsEntry, _: &Path| -> Result<_, String> {
            assert_eq!(entry.kept["title"], "我的");
            assert_eq!(entry.reread.as_ref().expect("重读")["height"], 5);
            Ok(width(2))
        };
        let nothing = json!({ "defaultsByPath": {}, "unreadPaths": [] });
        let answer = defaults_batch_with_entry(request(Value::Null), wanted, read);
        assert_eq!(answer.expect("读过了"), nothing);
        let answer = defaults_batch_with_entry(request(json!({ "height": 5 })), wanted, read);
        assert_eq!(answer.expect("重读")["defaultsByPath"]["a"]["width"], 2);
        let later = |_: &DefaultsEntry, _: &Path| Err(Unread::Later("没轮到".into()));
        let answer = defaults_batch_with_entry(request(json!({})), wanted, later);
        assert_eq!(answer.expect("下次再读")["unreadPaths"], json!(["a"]));
        std::fs::remove_dir_all(root).expect("清理");
    }

    /// 读到一半断开的不算坏：要读的文件自己断开，读出了一部分也留到下次；旁边的断开，读出的先填上，下次补全。
    /// 读到头了还不够的才是坏文件，记住不再开。
    #[cfg(unix)]
    #[test]
    fn a_read_that_breaks_off_is_not_a_broken_file() {
        use std::{cell::Cell, io::Read};
        let root = std::env::temp_dir().join(format!("momobako-lost-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("目录");
        let file = root.join("a.bin");
        std::fs::write(&file, "ab").expect("文件");
        // 打开文件夹成功，读它时系统报错，和断开的盘一样。
        let touch = || drop(disk::read(&root));
        let request = || {
            let mut request = batch_request([("a", file.as_path())]);
            request.method = DEFAULTS_BATCH.into();
            request
        };
        let nothing_yet = json!({ "defaultsByPath": {}, "unreadPaths": ["a"] });
        let part = json!({ "defaultsByPath": { "a": { "width": 1 } }, "unreadPaths": ["a"] });
        let answers = [
            (Err("不认得".to_string()), &nothing_yet),
            (Ok(width(1)), &part),
        ];
        for (fields, expected) in answers {
            owed::settle(&file);
            // 断开的可能在读这个文件以前，也可能在里面；后来又读通了一次也不能当没断过。
            for before in [true, false] {
                let read = |_: &DefaultsEntry, path: &Path| {
                    before.then(touch);
                    read_once(path, || {
                        (!before).then(touch);
                        let _ = disk::open(&root);
                        fields.clone()
                    })
                };
                let answer = defaults_batch_with_entry(request(), |_| true, read);
                assert_eq!(&answer.expect("有结果"), expected);
                assert!(!disk::is_lost(&file));
            }
        }
        let mut itself = request();
        itself.payload["entries"][0]["absolutePath"] = json!(root);
        let read = |path: &Path| {
            let _ = disk::read(path);
            Ok(width(1))
        };
        let answer = defaults_batch(itself, |_| true, read);
        assert_eq!(answer.expect("有结果"), nothing_yet);
        let opened = Cell::new(0);
        let short = |path: &Path| {
            opened.set(opened.get() + 1);
            let mut file = disk::open(path).map_err(|error| error.to_string())?;
            file.read_exact(&mut [0; 4])
                .map_err(|error| error.to_string())?;
            Ok(width(1))
        };
        for _ in 0..2 {
            let answer = defaults_batch(request(), |_| true, short);
            let nothing = json!({ "defaultsByPath": {}, "unreadPaths": [] });
            assert_eq!(answer.expect("读过了"), nothing);
        }
        assert_eq!(opened.get(), 1);
        std::fs::remove_dir_all(root).expect("清理");
    }

    /// 总断在同一处的读过三次就先歇着，照样列在没读成里；文件一变马上再读。读通了就不欠了。
    #[cfg(unix)]
    #[test]
    fn a_file_that_always_breaks_off_is_not_tried_at_every_sync() {
        use std::cell::Cell;
        let (root, [file, side]) = files("resting", ["a", "side"]);
        let loops = root.join("loop");
        std::os::unix::fs::symlink(&loops, &loops).expect("链接");
        let (opened, broken) = (Cell::new(0), Cell::new(true));
        let ask = || {
            let entry = json!([{ "path": "a", "absolutePath": file }]);
            let read = |_: &Path| {
                opened.set(opened.get() + 1);
                let beside = if broken.get() { &loops } else { &side };
                disk::is_file(beside);
                Ok(width(1))
            };
            defaults_batch(defaults_request(entry), |_| true, read).expect("有结果")
        };
        for _ in 0..3 {
            assert_eq!(ask()["defaultsByPath"]["a"]["width"], 1);
        }
        assert_eq!(ask(), json!({ "defaultsByPath": {}, "unreadPaths": ["a"] }));
        assert_eq!(opened.get(), 3);
        std::fs::write(&file, "变长了").expect("改");
        broken.set(false);
        assert_eq!(ask()["unreadPaths"], json!([]));
        assert_eq!(opened.get(), 4);
        assert!(!owed::is_owed(&file));
        std::fs::remove_dir_all(root).expect("清理");
    }

    /// 上次没读完的大文件排到最后，慢也不挡新文件；时间过半就不再开始读它。
    #[test]
    fn an_owed_file_does_not_hold_up_new_ones() {
        use std::cell::RefCell;
        let (root, [big, new]) = files("owed", ["big", "new"]);
        let order = RefCell::new(Vec::new());
        let ask = |names: &[(&str, &PathBuf)], budget| {
            let entries = names.iter();
            let entries = entries.map(|(name, file)| json!({ "path": name, "absolutePath": file }));
            let request = defaults_request(entries.collect());
            order.borrow_mut().clear();
            let read = |entry: &DefaultsEntry, _: &Path| {
                order.borrow_mut().push(entry.path.clone());
                if entry.path == "big" {
                    return Err(Unread::Later("没读完".into()));
                }
                std::thread::sleep(Duration::from_millis(60));
                Ok(width(1))
            };
            defaults_within(budget, request, |_| true, read).expect("有结果")
        };
        let long = Duration::from_secs(60);
        ask(&[("big", &big)], long);
        let both = [("big", &big), ("new", &new)];
        let expected =
            json!({ "defaultsByPath": { "new": { "width": 1 } }, "unreadPaths": ["big"] });
        assert_eq!(ask(&both, long), expected);
        assert_eq!(*order.borrow(), ["new", "big"]);
        assert_eq!(ask(&both, Duration::from_millis(100)), expected);
        assert_eq!(*order.borrow(), ["new"]);
        std::fs::remove_dir_all(root).expect("清理");
    }

    /// 时间用完时交回已经读完的，不再打开后面的，说清哪些没读。
    #[test]
    fn defaults_hand_back_what_was_read_in_time() {
        let mut request = batch_request(["a", "b"].map(|name| (name, Path::new(name))));
        request.method = DEFAULTS_BATCH.into();
        let answer = defaults_within(
            Duration::from_millis(20),
            request,
            |_| true,
            |_, _| -> Result<_, String> {
                std::thread::sleep(Duration::from_millis(30));
                Ok(width(1))
            },
        );
        assert_eq!(
            answer.expect("有结果"),
            json!({ "defaultsByPath": { "a": { "width": 1 } }, "unreadPaths": ["b"] })
        );
    }
}
