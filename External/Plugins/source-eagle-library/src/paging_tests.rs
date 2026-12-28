//! 分批交：文件、文件夹树和仓库状态合起来与整份一样，仓库状态分批写时收齐才动文件。用现做的 Eagle 库。

use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use momobako_mutsuki_plugin_sdk::PluginCallEnvelope;
use serde_json::{json, Value};

use super::handle_call;

/// 一个 Eagle 库：几层文件夹，`assets` 件素材，每三件有一件在回收站里，每件都有说明。
struct Eagle(PathBuf);

impl Eagle {
    fn new(name: &str, assets: usize) -> Self {
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        let now = now.expect("时钟").as_nanos();
        let root = std::env::temp_dir().join(format!("momobako-eagle-{name}-{now}.library"));
        fs::create_dir_all(root.join("images")).expect("库");
        let folders = json!([
            { "id": "F1", "name": "乙", "children": [
                { "id": "F2", "name": "里面", "children": [] },
            ] },
            { "id": "F3", "name": "甲", "children": [] },
        ]);
        let metadata = json!({
            "folders": folders, "smartFolders": [], "quickAccess": [], "tagsGroups": [],
        });
        write(&root.join("metadata.json"), &metadata);
        for at in 0..assets {
            let id = format!("A{at:06}");
            let folder = ["F1", "F2", "F3"][at % 3];
            let info = root.join(format!("images/{id}.info"));
            fs::create_dir_all(&info).expect("素材");
            fs::write(info.join(format!("图{at}.png")), "x").expect("文件");
            write(
                &info.join("metadata.json"),
                &json!({
                    "id": id, "name": format!("图{at}"), "ext": "png", "size": 1, "tags": ["标签"],
                    "folders": [folder], "isDeleted": at % 3 == 1,
                    "btime": 1_700_000_000_000_i64, "modifiedAt": 1_700_000_000_000_i64,
                    "url": "", "annotation": format!("第 {at} 件的说明"),
                }),
            );
        }
        Self(root)
    }

    fn call(&self, method: &str, more: Value) -> Result<Value, String> {
        let mut payload = json!({ "repoRoot": self.0, "config": {} });
        for (key, value) in more.as_object().into_iter().flatten() {
            payload[key] = value.clone();
        }
        handle_call(PluginCallEnvelope {
            method: format!("filesystem.{method}"),
            payload,
            runtime: Default::default(),
        })
    }

    /// 一批批取到完，交回各条和批数。
    fn paged(&self, method: &str) -> (Vec<Value>, usize) {
        let mut page = json!({ "maxBytes": 8_000, "limit": 20 });
        let (mut entries, mut batches) = (Vec::new(), 0);
        loop {
            let answer = self.call(method, json!({ "page": page, "directoryPath": "乙" }));
            let answer = answer.expect("取一批");
            entries.extend(answer["entries"].as_array().expect("有 entries").clone());
            batches += 1;
            match answer.get("nextCursor") {
                Some(cursor) => page["cursor"] = cursor.clone(),
                None => return (entries, batches),
            }
        }
    }

    fn read(&self) -> Value {
        let text = fs::read(self.0.join("metadata.json")).expect("metadata.json");
        serde_json::from_slice(&text).expect("JSON")
    }
}

impl Drop for Eagle {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn write(path: &Path, value: &Value) {
    fs::write(path, value.to_string()).expect("写文件");
}

#[test]
fn paged_answers_add_up_to_the_whole_ones() {
    let eagle = Eagle::new("whole", 90);
    for method in ["listFiles", "listDirectory"] {
        let whole = eagle
            .call(method, json!({ "directoryPath": "乙" }))
            .expect("整份");
        let (entries, batches) = eagle.paged(method);
        assert!(batches > 1, "{method}");
        assert_eq!(Value::Array(entries), whole, "{method}");
    }
    let (flat, _) = eagle.paged("listTree");
    let paths = flat
        .iter()
        .map(|node| node["path"].as_str().unwrap_or_default());
    assert_eq!(paths.collect::<Vec<_>>(), ["乙", "乙/里面", "甲"]);

    let whole = eagle
        .call("describeRepositoryState", json!({}))
        .expect("整份");
    let trash = whole["trashEntries"].as_array().expect("回收站");
    assert_eq!(trash.len(), 30);
    let (entries, batches) = eagle.paged("describeRepositoryState");
    assert!(batches > 1);
    let paged = entries
        .iter()
        .filter(|entry| entry["list"] == "trashEntries");
    let paged = paged
        .map(|entry| entry["value"].clone())
        .collect::<Vec<_>>();
    assert_eq!(&paged, trash);
    let folders = entries
        .iter()
        .filter(|entry| entry["list"] == "directoryMetadataByPath");
    let folders = folders.map(|entry| entry["key"].as_str().unwrap_or_default().to_string());
    let whole = whole["directoryMetadataByPath"]
        .as_object()
        .expect("文件夹");
    assert_eq!(
        folders.collect::<BTreeSet<_>>(),
        whole.keys().cloned().collect()
    );
}

#[test]
fn a_state_written_in_parts_takes_effect_with_the_last_one() {
    let eagle = Eagle::new("parts", 1);
    let before = eagle.read();
    let group = |name: &str| {
        let value = json!({ "tagGroupId": name, "name": name, "tags": [name], "sortOrder": 0 });
        json!({ "list": "tagGroups", "value": value })
    };
    let part = |write: &str, index: usize, last: bool, entries: Vec<Value>| {
        let part = json!({ "writeId": write, "index": index, "last": last, "entries": entries });
        eagle.call("writeRepositoryStatePart", part)
    };
    let names = || {
        let metadata = eagle.read();
        let groups = metadata["tagsGroups"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let name = |group: &Value| group["name"].as_str().unwrap_or_default().to_string();
        groups.iter().map(name).collect::<Vec<_>>()
    };
    part("一", 0, false, vec![group("甲"), group("乙")]).expect("第一批");
    assert_eq!(eagle.read(), before, "没收齐，什么都没写");
    // 前一次断在这里，后一次从头写。
    part("二", 0, false, vec![group("丙")]).expect("另一次的第一批");
    assert!(part("一", 1, true, vec![]).is_err());
    assert_eq!(eagle.read(), before);
    part("二", 1, true, vec![group("丁")]).expect("最后一批");
    assert_eq!(names(), ["丙", "丁"]);

    // 装得进一次的仍然整份写，结果一样。
    let whole = json!({ "tagGroups": [group("戊")["value"]] });
    eagle.call("writeRepositoryState", whole).expect("整份");
    assert_eq!(names(), ["戊"]);
}
