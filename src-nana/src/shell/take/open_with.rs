//! 平时用什么打开：按扩展名记住上次选的软件，点名字换一个。

use std::collections::BTreeMap;

use super::super::admin;
use super::super::files::FileContext;
use super::super::{ShellViewModel, archive_page};
use super::{Exit, TakeEffect, chosen_paths, extension_of, fail, hand};
use crate::open_with::{AppEntry, SYSTEM_DEFAULT};
use crate::settings::UsualApp;
use crate::shell::input::TakeDialog;

/// 还没读到名字时怎么叫系统默认的那个。
const DEFAULT_NAME: &str = "默认软件";

#[derive(Clone, Debug)]
pub enum OpenMessage {
    /// 打开或收起软件的单子。
    Toggle(bool),
    Listed {
        extension: String,
        result: Result<Vec<AppEntry>, String>,
    },
    /// 这一次选的不记住。
    ToggleOnce,
    /// 用这个打开，除非「只用这一次」都记住。
    Use(AppEntry),
    /// 自己找一个软件。
    Find,
    Found(Option<String>),
}

#[derive(Clone, Debug, Default)]
pub struct OpenState {
    /// 单子开在哪个素材上。选了别的就算收起了。
    pub(in crate::shell) at: Option<String>,
    once: bool,
    /// 各种扩展名读到过的软件。
    known: BTreeMap<String, Vec<AppEntry>>,
}

/// 单子里的一行。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(in crate::shell) struct AppRow {
    pub app: AppEntry,
    /// 平时用的就是它。
    pub usual: bool,
    /// 「PNG 都用它」「系统默认」。
    pub note: String,
}

/// 「平时用 X 打开」和它的单子。
#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::shell) struct OpenView {
    pub shown: bool,
    pub name: String,
    pub open: bool,
    pub once: bool,
    pub rows: Vec<AppRow>,
}

/// 现在单独选中的那个文件，才写用什么打开。
fn target(model: &ShellViewModel) -> Option<(String, String)> {
    let ctx = FileContext::from_model(model);
    if ctx.trash || super::super::files_view::previewing(model) {
        return None;
    }
    let path = match model.files.selected_paths() {
        [path] => path.clone(),
        [] => model.files.primary.clone()?,
        _ => return None,
    };
    let row = model
        .files
        .listed_rows(&ctx)
        .into_iter()
        .find(|row| row.path == path)?;
    if row.kind == "directory" || row.work_folder.is_some() || archive_page::inside(model).is_some()
    {
        return None;
    }
    let extension = extension_of(&path);
    (!extension.is_empty()).then_some((path, extension))
}

/// 这种扩展名平时用的软件叫什么。
pub(in crate::shell) fn usual_name(model: &ShellViewModel, extension: &str) -> String {
    if let Some(app) = model.settings.open_with.get(extension) {
        return app.name.clone();
    }
    model
        .take
        .open
        .known
        .get(extension)
        .and_then(|apps| apps.iter().find(|app| app.system))
        .map_or_else(|| DEFAULT_NAME.to_string(), |app| app.name.clone())
}

/// 选中的这几个用什么打开：同一种文件写软件的名字，几种混在一起只说平时用的。
pub(in crate::shell) fn open_label(model: &ShellViewModel) -> String {
    let extension = model
        .take
        .kind
        .get(super::chosen_key(model), String::new(), || {
            let paths = chosen_paths(model);
            let mut kinds = paths.iter().map(|path| extension_of(path));
            let first = kinds.next().unwrap_or_default();
            match kinds.all(|kind| kind == first) {
                true => first,
                false => String::new(),
            }
        });
    if extension.is_empty() {
        return "用平时的软件打开".into();
    }
    let name = usual_name(model, &extension);
    // 英文名字两边空一格，中文的不用。
    if name.starts_with(|first: char| first.is_ascii()) {
        format!("用 {name} 打开")
    } else {
        format!("用{name}打开")
    }
}

impl OpenView {
    pub(in crate::shell) fn project(model: &ShellViewModel) -> Self {
        let Some((path, extension)) = target(model) else {
            return Self::default();
        };
        let state = &model.take.open;
        let open = state.at.as_deref() == Some(path.as_str());
        Self {
            shown: true,
            name: usual_name(model, &extension),
            open,
            once: open && state.once,
            rows: if open {
                rows(model, &extension)
            } else {
                Vec::new()
            },
        }
    }
}

/// 平时用的排在最前面。自己找来的软件系统不登记，也列上。
fn rows(model: &ShellViewModel, extension: &str) -> Vec<AppRow> {
    let usual = model.settings.open_with.get(extension);
    let mut apps = model
        .take
        .open
        .known
        .get(extension)
        .cloned()
        .unwrap_or_else(|| {
            vec![AppEntry {
                id: SYSTEM_DEFAULT.into(),
                name: DEFAULT_NAME.into(),
                system: true,
            }]
        });
    if let Some(app) = usual {
        let known = apps.iter().position(|known| known.id == app.id);
        let entry = known.map_or_else(
            || AppEntry {
                id: app.id.clone(),
                name: app.name.clone(),
                system: false,
            },
            |at| apps.remove(at),
        );
        apps.insert(0, entry);
    }
    apps.into_iter()
        .map(|app| {
            let is_usual = usual.map_or(app.system, |usual| usual.id == app.id);
            AppRow {
                note: match (is_usual && usual.is_some(), app.system) {
                    (true, _) => format!("{} 都用它", extension.to_uppercase()),
                    (false, true) => "系统默认".into(),
                    (false, false) => String::new(),
                },
                usual: is_usual,
                app,
            }
        })
        .collect()
}

pub(super) fn reduce(model: &mut ShellViewModel, message: OpenMessage) {
    match message {
        OpenMessage::Toggle(false) => model.take.open.at = None,
        OpenMessage::Toggle(true) => {
            let Some((path, extension)) = target(model) else {
                eprintln!("Nana 没有可以选软件的文件");
                return;
            };
            model.take.open.at = Some(path);
            model.take.open.once = false;
            if !model.take.open.known.contains_key(&extension) {
                model.take.effects.push(TakeEffect::ListApps { extension });
            }
        }
        OpenMessage::Listed { extension, result } => match result {
            Ok(apps) => {
                model.take.open.known.insert(extension, apps);
            }
            // 单子里至少还有系统默认的，读不到登记的只记日志；下次打开再读。
            Err(error) => eprintln!("Nana 读不到能打开 {extension} 的软件：{error}"),
        },
        OpenMessage::ToggleOnce => model.take.open.once = !model.take.open.once,
        OpenMessage::Use(app) => use_app(model, app),
        OpenMessage::Find => model.input.queue_take_dialog(TakeDialog::Program),
        OpenMessage::Found(None) => eprintln!("Nana 没有选用什么打开"),
        OpenMessage::Found(Some(path)) => use_app(model, AppEntry::program(&path)),
    }
}

fn use_app(model: &mut ShellViewModel, app: AppEntry) {
    let Some((path, extension)) = target(model) else {
        return fail(model, "没打开", "没有选中要打开的文件");
    };
    if !model.take.open.once {
        let open_with = &mut model.settings.open_with;
        let before = open_with.get(&extension).cloned();
        if app.id == SYSTEM_DEFAULT {
            open_with.remove(&extension);
        } else {
            let usual = UsualApp {
                id: app.id.clone(),
                name: app.name.clone(),
            };
            open_with.insert(extension.clone(), usual);
        }
        if open_with.get(&extension) != before.as_ref() {
            admin::settings_changed(model);
        }
    }
    model.take.open.at = None;
    hand(model, &[path], Exit::Open(Some(app.id)));
}
