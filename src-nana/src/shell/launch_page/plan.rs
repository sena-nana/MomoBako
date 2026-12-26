//! 这种素材怎么启动：资源库类型清单里的 `libraryKind.launch`，和现在点按钮会启动什么。

use std::collections::BTreeMap;

use nana_ui::Icon;
use nana_ui::icons_tabler::{CODE, DOWNLOAD, PLAYER_PLAY};
use serde_json::Value;

use super::EDITOR;
use crate::backend::services::mutsuki_host::WorkInfo;
use crate::editors::Editor;
use crate::shell::ShellViewModel;
use crate::shell::field_labels::field_text;

/// 清单没有写时按钮上的字。
const VERB: &str = "打开";

/// 主按钮上的图标。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Mark {
    #[default]
    Play,
    Download,
    Code,
}

impl Mark {
    pub(super) fn icon(self) -> Icon {
        match self {
            Self::Play => PLAYER_PLAY,
            Self::Download => DOWNLOAD,
            Self::Code => CODE,
        }
    }
}

/// 清单里的 `libraryKind.launch`，没有声明时都是默认的。
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Declared {
    verb: String,
    mark: Mark,
    install: Option<Install>,
    /// 用代码编辑器打开文件夹，不启动文件。
    pub editor: bool,
    /// 说明就是这一页的内容。
    pub readme: bool,
    /// 用户在这一页上改的字段，和能选的值。
    pub state: Option<(String, Vec<String>)>,
    pub last: String,
    pub documents: String,
}

/// 安装包换一个说法。
#[derive(Clone, Debug, Default, PartialEq)]
struct Install {
    field: String,
    except: Vec<String>,
    verb: String,
}

fn text(value: &Value, key: &str) -> Option<String> {
    let text = value.get(key)?.as_str()?.trim();
    (!text.is_empty()).then(|| text.to_string())
}

fn texts(value: &Value, key: &str) -> Vec<String> {
    let list = value.get(key).and_then(Value::as_array);
    let list = list.into_iter().flatten().filter_map(Value::as_str);
    list.map(str::to_string).collect()
}

impl Declared {
    /// 这种类型的声明；写错的部分当没有写。
    pub(super) fn of(model: &ShellViewModel, kind: &str) -> Self {
        let mut plugins = model.admin.plugins.iter().filter(|plugin| plugin.enabled);
        let declared = plugins.find_map(|plugin| {
            let library = plugin.contributes.get("libraryKind")?;
            (library.get("id")?.as_str()? == kind).then(|| library.get("launch"))?
        });
        declared.map(Self::parse).unwrap_or_default()
    }

    fn parse(value: &Value) -> Self {
        let on = |key: &str| value.get(key).and_then(Value::as_bool).unwrap_or(false);
        let install = value.get("install").and_then(|install| {
            Some(Install {
                field: text(install, "field")?,
                except: texts(install, "except"),
                verb: text(install, "verb")?,
            })
        });
        let state = value.get("state").and_then(|state| {
            let options = texts(state, "options");
            Some((text(state, "field")?, options)).filter(|(_, options)| !options.is_empty())
        });
        Self {
            verb: text(value, "verb").unwrap_or_default(),
            mark: match value.get("icon").and_then(Value::as_str) {
                Some("download") => Mark::Download,
                Some("code") => Mark::Code,
                _ => Mark::Play,
            },
            install,
            editor: on("editor"),
            readme: on("readme"),
            state,
            last: text(value, "last").unwrap_or_else(|| "上次打开是".into()),
            documents: text(value, "documents").unwrap_or_else(|| "一起放着的".into()),
        }
    }

    /// 主按钮上的字和图标。
    pub(super) fn button(&self, metadata: &BTreeMap<String, Value>) -> (String, Mark) {
        if let Some(install) = &self.install
            && let Some(value) = metadata.get(&install.field).and_then(Value::as_str)
            && !value.trim().is_empty()
            && !install.except.iter().any(|one| one == value)
        {
            return (filled(&install.verb, metadata), Mark::Download);
        }
        let verb = if self.verb.is_empty() {
            VERB
        } else {
            &self.verb
        };
        (filled(verb, metadata), self.mark)
    }
}

/// 把 `{字段}` 换成元数据里的值，没有值的连同前面的空格一起去掉。
fn filled(words: &str, metadata: &BTreeMap<String, Value>) -> String {
    let mut done = String::new();
    let mut rest = words;
    while let Some((before, after)) = rest.split_once('{') {
        let Some((key, after)) = after.split_once('}') else {
            break;
        };
        done.push_str(before);
        let value = metadata.get(key).map(|value| field_text(key, value));
        match value.filter(|value| !value.trim().is_empty()) {
            Some(value) => done.push_str(value.trim()),
            None => done.truncate(done.trim_end().len()),
        }
        rest = after;
    }
    done.push_str(rest);
    done
}

/// 能选来启动的一项。
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Entry {
    /// 存进 `entryPoint` 的值：相对文件夹的路径，或者 `editor:编号`。
    pub key: String,
    pub label: String,
}

/// 按下按钮会做的事。
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Target {
    /// 启动资源库里的这个文件。
    File(String),
    Editor(Editor),
    /// 一个编辑器都没有：用文件管理器打开文件夹。
    Folder,
}

/// 能选的，和现在用的是第几项。
///
/// `entry` 是用户选过的（元数据 `entryPoint`）。文件夹里已经没有的那个不认，回到插件排在最前面的。
pub(super) fn choices(
    declared: &Declared,
    path: &str,
    folder: Option<&str>,
    info: Option<&WorkInfo>,
    editors: &[Editor],
    entry: Option<&str>,
) -> (Vec<Entry>, usize, Target) {
    if declared.editor {
        let entries = editors
            .iter()
            .map(|editor| Entry {
                key: format!("{EDITOR}{}", editor.id),
                label: editor.name.clone(),
            })
            .collect::<Vec<_>>();
        let at = position(&entries, entry);
        let target = editors
            .get(at)
            .cloned()
            .map_or(Target::Folder, Target::Editor);
        return (entries, at, target);
    }
    let launch = info.map(|info| info.launch.as_slice()).unwrap_or_default();
    let entries = launch
        .iter()
        .map(|one| Entry {
            key: relative(folder, &one.path).to_string(),
            label: one.label.clone(),
        })
        .collect::<Vec<_>>();
    let at = position(&entries, entry);
    let file = launch.get(at).map_or(path, |one| &one.path);
    (entries, at, Target::File(file.to_string()))
}

fn position(entries: &[Entry], entry: Option<&str>) -> usize {
    let chosen = |entry: &str| entries.iter().position(|one| one.key == entry);
    entry.and_then(chosen).unwrap_or(0)
}

/// 文件夹里的相对路径。
fn relative<'a>(folder: Option<&str>, path: &'a str) -> &'a str {
    folder
        .and_then(|folder| path.strip_prefix(folder)?.strip_prefix('/'))
        .unwrap_or(path)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::backend::services::mutsuki_host::WorkLaunch;

    fn metadata(pairs: &[(&str, &str)]) -> BTreeMap<String, Value> {
        let pairs = pairs.iter();
        pairs
            .map(|(key, value)| (key.to_string(), json!(value)))
            .collect()
    }

    #[test]
    fn installers_say_what_they_install() {
        let declared = Declared::parse(&json!({
            "verb": "打开",
            "install": { "field": "installerType", "except": ["便携版"], "verb": "安装 {version}" },
        }));
        let button = |pairs: &[(&str, &str)]| declared.button(&metadata(pairs));
        let installer = ("installerType", "MSI");
        assert_eq!(
            button(&[installer, ("version", "3.2.1")]),
            ("安装 3.2.1".into(), Mark::Download)
        );
        assert_eq!(button(&[installer]).0, "安装", "没有版本时不留空格");
        assert_eq!(
            button(&[("installerType", "便携版"), ("version", "2")]),
            ("打开".into(), Mark::Play)
        );
        assert_eq!(Declared::default().button(&metadata(&[])).0, "打开");
    }

    #[test]
    fn the_chosen_entry_wins_while_it_is_there() {
        let launch = |path: &str| WorkLaunch {
            path: path.into(),
            label: path.rsplit('/').next().unwrap_or(path).into(),
        };
        let info = WorkInfo {
            launch: vec![launch("g/a.exe"), launch("g/bin/b.exe")],
            ..WorkInfo::default()
        };
        let declared = Declared::default();
        let target = |entry| {
            let (_, _, target) = choices(&declared, "g/a.exe", Some("g"), Some(&info), &[], entry);
            target
        };
        assert_eq!(target(None), Target::File("g/a.exe".into()));
        assert_eq!(
            target(Some("bin/b.exe")),
            Target::File("g/bin/b.exe".into())
        );
        assert_eq!(
            target(Some("../../别处.exe")),
            Target::File("g/a.exe".into()),
            "元数据里写了什么都只能启动插件列出来的"
        );
        let alone = choices(&declared, "setup.exe", None, None, &[], None);
        assert_eq!(alone.2, Target::File("setup.exe".into()));
    }

    #[test]
    fn projects_open_in_an_editor() {
        let declared = Declared::parse(&json!({ "editor": true }));
        let editor = |id: &str| Editor {
            id: id.into(),
            name: id.to_uppercase(),
            ..Editor::default()
        };
        let editors = [editor("a"), editor("b")];
        let chosen = |entry| choices(&declared, "p/x", Some("p"), None, &editors, entry).2;
        assert_eq!(chosen(Some("editor:b")), Target::Editor(editor("b")));
        assert_eq!(chosen(Some("editor:gone")), Target::Editor(editor("a")));
        let none = choices(&declared, "p/x", Some("p"), None, &[], None);
        assert_eq!(none, (Vec::new(), 0, Target::Folder));
    }
}
