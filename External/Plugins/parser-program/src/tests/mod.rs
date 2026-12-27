//! 用现造的小文件和文件夹走一遍。程序、安装包和游戏机文件都在 `build.rs` 和 `apk.rs` 里一个字节一个字节拼出来，
//! 不放任何现成的程序。

use std::path::{Path, PathBuf};
use std::process::Command;

use momobako_mutsuki_plugin_sdk::PluginCallEnvelope;
use serde_json::{json, Value};

use crate::handle_call;

mod apk;
mod broken;
mod build;
mod folders;
mod games;
mod names;
mod opening;
mod packages;
mod projects;
mod roms;
mod thumbnails;

/// 一个测试一个库，结束时删掉。
struct Library(PathBuf);

impl Library {
    fn new(name: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("momobako-program-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("temp dir");
        Self(root)
    }

    fn put(&self, name: &str, bytes: impl AsRef<[u8]>) -> PathBuf {
        let path = self.0.join(name);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("sample folder");
        std::fs::write(&path, bytes).expect("sample");
        path
    }

    /// 几个内容不重要的文件。
    fn touch(&self, names: &[&str]) {
        for name in names {
            self.put(name, "x");
        }
    }

    /// 库里的全部文件，宿主也是这么交过来的；隐藏文件夹里的不收。
    fn files(&self) -> Vec<String> {
        fn walk(root: &Path, folder: &Path, files: &mut Vec<String>) {
            for entry in std::fs::read_dir(folder).expect("folder").flatten() {
                let path = entry.path();
                if entry.file_name().to_string_lossy().starts_with('.') {
                    continue;
                }
                if path.is_dir() {
                    walk(root, &path, files);
                } else {
                    let inner = path.strip_prefix(root).expect("inside");
                    let parts: Vec<_> = inner.iter().map(|part| part.to_string_lossy()).collect();
                    files.push(parts.join("/"));
                }
            }
        }
        let mut files = Vec::new();
        walk(&self.0, &self.0, &mut files);
        files.sort();
        files
    }

    /// 同步一批文件，每个带上它现有的元数据。
    fn sync_with(&self, files: &[(&str, Value)]) -> Value {
        let files: Vec<_> = files
            .iter()
            .map(|(name, metadata)| (*name, metadata.clone(), None))
            .collect();
        self.sync_changed(&files)
    }

    /// 同上，第三项是内容变了的文件上这个插件以前填的。
    fn sync_changed(&self, files: &[(&str, Value, Option<Value>)]) -> Value {
        self.answer(files)["defaultsByPath"].clone()
    }

    /// 同步一批文件的整个答复。
    fn answer(&self, files: &[(&str, Value, Option<Value>)]) -> Value {
        let entries: Vec<_> = files
            .iter()
            .map(|(name, metadata, reread)| {
                let extension = name
                    .rsplit('/')
                    .next()
                    .and_then(|name| name.rsplit_once('.'));
                let mut entry = json!({
                    "path": name,
                    "absolutePath": self.0.join(name),
                    "extension": extension.map_or("", |(_, end)| end).to_lowercase(),
                    "kind": "file",
                    "metadata": metadata,
                });
                if let Some(filled) = reread {
                    entry["reread"] = filled.clone();
                }
                entry
            })
            .collect();
        let answer = handle_call(PluginCallEnvelope {
            method: "metadata.defaults.batch".into(),
            payload: json!({ "entries": entries }),
            runtime: Default::default(),
        });
        answer.expect("batch")
    }

    /// 把全部文件一次交过去。
    fn sync(&self) -> Value {
        let files = self.files();
        let files: Vec<_> = files
            .iter()
            .map(|name| (name.as_str(), json!({})))
            .collect();
        self.sync_with(&files)
    }

    /// 单独问一个文件。
    fn fields(&self, name: &str) -> Value {
        self.sync_with(&[(name, json!({}))])[name].clone()
    }

    /// 整个库里只有一个主文件，交回它的路径和字段；顺便核对逐个问和一起问答得一样。
    fn only(&self) -> (String, Value) {
        let all = self.sync();
        let all = all.as_object().expect("fields");
        assert_eq!(all.len(), 1, "{all:?}");
        for name in self.files() {
            assert_eq!(
                self.fields(&name),
                all.get(&name).cloned().unwrap_or(Value::Null),
                "{name}"
            );
        }
        let (name, fields) = all.iter().next().expect("lead");
        assert!(fields["folderLevels"]
            .as_u64()
            .is_some_and(|levels| levels > 0));
        (name.clone(), fields.clone())
    }

    fn call(
        &self,
        method: &str,
        file: &str,
        folder: Option<&str>,
        more: Value,
    ) -> Result<Value, String> {
        let mut payload = json!({ "absolutePath": self.0.join(file) });
        if let Some(folder) = folder {
            payload["folder"] = json!(self.0.join(folder));
        }
        let fields = payload.as_object_mut().expect("payload");
        fields.extend(more.as_object().expect("fields").clone());
        handle_call(PluginCallEnvelope {
            method: method.into(),
            payload,
            runtime: Default::default(),
        })
    }

    fn open(&self, file: &str, folder: Option<&str>) -> Value {
        self.call("work.open", file, folder, json!({}))
            .expect("opened")
    }

    /// 绝对路径换成库里的，方便比。
    fn inner(&self, path: &Value) -> String {
        let path = Path::new(path.as_str().expect("path"));
        let inner = path.strip_prefix(&self.0).expect("inside");
        inner.to_string_lossy().replace('\\', "/")
    }

    fn inners(&self, list: &Value) -> Vec<String> {
        let list = list.as_array().expect("list").iter();
        list.map(|item| self.inner(item.get("path").unwrap_or(item)))
            .collect()
    }

    fn git(&self, folder: &str, arguments: &[&str]) {
        let done = Command::new("git")
            .current_dir(self.0.join(folder))
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_COMMITTER_DATE", "1700000000 +0800")
            .env("GIT_AUTHOR_DATE", "1700000000 +0800")
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.com",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(arguments)
            .output()
            .expect("git");
        assert!(
            done.status.success(),
            "{}",
            String::from_utf8_lossy(&done.stderr)
        );
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
