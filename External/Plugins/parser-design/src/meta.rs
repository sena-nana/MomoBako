//! 同步时填的资料：尺寸、格式、软件、色彩、画板数和字体从文件里读，第几稿看文件名和旁边的文件。

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::SystemTime;

use momobako_mutsuki_plugin_sdk::candidates::{put_list, put_number, put_text, DefaultsEntry};
use serde_json::{json, Map, Value};

use crate::document::Document;
use crate::drafts::Folder;
use crate::Format;

/// 一个文件夹最多看这么多个文件来认稿。
const MAX_AROUND: usize = 20_000;

/// 看过的文件夹，一批里同一个文件夹只列一次。
#[derive(Default)]
pub struct Around(RefCell<HashMap<PathBuf, Rc<Folder>>>);

impl Around {
    fn folder(&self, path: &Path) -> Rc<Folder> {
        let mut known = self.0.borrow_mut();
        if let Some(folder) = known.get(path) {
            return folder.clone();
        }
        let folder = Rc::new(list(path));
        known.insert(path.to_path_buf(), folder.clone());
        folder
    }
}

fn list(path: &Path) -> Folder {
    let entries = match std::fs::read_dir(path) {
        Ok(entries) => entries,
        Err(error) => {
            eprintln!("design drafts: cannot list the folder: {error}");
            return Folder::default();
        }
    };
    let names = entries.flatten().take(MAX_AROUND).filter_map(|entry| {
        let path = PathBuf::from(entry.file_name());
        Format::of_path(&path)?;
        Some(path.file_stem()?.to_str()?.to_string())
    });
    let names = names.collect::<Vec<_>>();
    Folder::new(names.iter().map(String::as_str))
}

/// 文件现在打不开时，原因以这几个字开头。
const UNREADABLE: &str = "读不出文件";

/// 有尺寸或格式就是读过了。没有稿号的还要再看一眼旁边：原稿可能是读过以后才有了第二稿。
pub fn wanted(entry: &DefaultsEntry) -> bool {
    Format::of(&entry.extension).is_some()
        && (unread(entry) || !entry.metadata.contains_key("draftTitle"))
}

fn unread(entry: &DefaultsEntry) -> bool {
    let known = |key: &str| entry.metadata.contains_key(key);
    !known("width") && !known("format")
}

/// 一个文件的资料。打不开的文件照样认稿号，原因只记日志。
pub fn read(
    entry: &DefaultsEntry,
    path: &Path,
    around: &Around,
) -> Result<Map<String, Value>, String> {
    let format = Format::of(&entry.extension).ok_or("不认得这种文件")?;
    let mut fields = Map::new();
    if unread(entry) {
        match document(format, path) {
            Ok(document) => describe(&document, &mut fields),
            // 现在打不开的整个留到下次，不能只交稿号让宿主以为别的都没有了。
            Err(error) if error.starts_with(UNREADABLE) => return Err(error),
            Err(error) => eprintln!("design file not read {}: {error}", entry.path),
        }
    }
    let stem = path.file_stem().and_then(|stem| stem.to_str());
    if let (Some(stem), Some(folder)) = (stem, path.parent()) {
        if let Some((title, number)) = around.folder(folder).place(stem) {
            put_text(&mut fields, "draftTitle", &title);
            // 整数写成整数，界面上不带小数点。
            let number = if number.fract() == 0.0 {
                json!(number as u64)
            } else {
                json!(number)
            };
            fields.insert("draftNumber".into(), number);
        }
    }
    Ok(fields)
}

/// 读不了的记住原因，文件没变时不再读：每次同步都会再问一遍。插件重启后会再试一次。
fn document(format: Format, path: &Path) -> Result<Document, String> {
    type Refused = HashMap<(PathBuf, u64, Option<SystemTime>), String>;
    static REFUSED: LazyLock<Mutex<Refused>> = LazyLock::new(Mutex::default);
    let info = std::fs::metadata(path).map_err(|error| format!("{UNREADABLE}（{error}）"))?;
    let key = (path.to_path_buf(), info.len(), info.modified().ok());
    let refused = || REFUSED.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(reason) = refused().get(&key) {
        return Err(reason.clone());
    }
    let read = crate::guarded(path, || format.open(path));
    // 被别的程序占着、没有权限这些过一会儿就好，不记。
    if let Some(reason) = read.as_ref().err() {
        if !reason.starts_with(UNREADABLE) {
            refused().insert(key, reason.clone());
        }
    }
    read
}

fn describe(document: &Document, fields: &mut Map<String, Value>) {
    put_text(fields, "format", document.format);
    put_number(fields, "width", Some(document.width.into()));
    put_number(fields, "height", Some(document.height.into()));
    put_text(fields, "tool", document.tool.unwrap_or_default());
    put_text(fields, "colorMode", document.color_mode.unwrap_or_default());
    if document.board_count > 1 {
        fields.insert("artboards".into(), json!(document.board_count));
    }
    let fonts = document.fonts.iter().map(|font| font.family.clone());
    put_list(fields, "requiredFonts", fonts);
}
