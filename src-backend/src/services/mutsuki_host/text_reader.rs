//! 文字书插件的调用：EPUB 这类由文字排出来的书，交给声明了 `contributes.textReader` 的进程插件打开。
//!
//! 插件交出目录、一节一节的段落和指名的图片，怎么排版是宿主的事。规矩和取页插件（`page_reader.rs`）一样：
//! 扩展名归谁在加载时算好，打不开的文件记住原因。宿主这边不留打开的书，读过的内容由阅读页自己拿着。

use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};

use serde::Deserialize;

use super::active_host;
use super::file_call::{call_for_file, FailedFor, FileFailure, FileFailures};
use super::image_decoder::PluginImage;
use super::page_reader::decode_page;
use super::work_folder::{check_file, path_text, remove_folder, WorkFolder};
use crate::services::repository::{plugin_data_dir, text_reader_of, NativePluginSpec};

/// 一本书最多认这么多节。
const MAX_SECTIONS: usize = 50_000;
/// 目录最多留这么多条。
const MAX_OUTLINE: usize = 5_000;
/// 字体最大这么多字节，界面库登记字体的上限也是它。
const MAX_FONT_BYTES: u64 = 8 * 1024 * 1024;
/// 失败分开记：打不开、没有封面、哪一节读不出来和哪个文件取不出来互不相干。
const OPENING: u32 = 0;
const COVER: u32 = 1;
const SECTIONS: u32 = 16;
const FILES: u32 = 1 << 31;

/// 打开一本文字书得到的：有哪几节，每节多少字，目录，封面和正文字体叫什么。
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct TextBook {
    pub sections: Vec<TextSection>,
    #[serde(default)]
    pub outline: Vec<TextHeading>,
    pub language: Option<String>,
    pub cover: Option<String>,
    pub font: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct TextSection {
    pub chars: usize,
    /// 从很长的一节里切出来的后半截，不用另起一页。
    #[serde(default)]
    pub continues: bool,
}

/// 目录里的一条。`level` 从 1 起；指着第几节的第几段，从 0 起。
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct TextHeading {
    pub title: String,
    pub level: u8,
    pub section: usize,
    pub block: usize,
}

/// 一节里的一段。
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct TextBlock {
    pub kind: BlockKind,
    /// 标题是几级，列表是第几层；别的没有意义。
    pub level: u8,
    pub align: BlockAlign,
    pub spans: Vec<TextSpan>,
    pub picture: Option<TextPicture>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum BlockKind {
    Heading,
    Quote,
    Item,
    Pre,
    Image,
    Rule,
    /// 不认得的也当正文段落。
    #[default]
    #[serde(other)]
    Paragraph,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum BlockAlign {
    Center,
    End,
    #[default]
    #[serde(other)]
    Start,
}

/// 一段里样子相同的一截字。
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct TextSpan {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub small: bool,
    /// 注在字上面的读音。
    pub ruby: Option<String>,
}

/// 一张图：向插件要它时用的名字，和像素宽高。
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct TextPicture {
    pub name: String,
    pub width: u32,
    pub height: u32,
}

#[derive(Deserialize)]
struct ReadReply {
    blocks: Vec<TextBlock>,
}

#[derive(Clone)]
struct Reader {
    plugin_id: String,
    open_action: String,
    read_action: String,
    file_action: String,
    /// 临时文件放在哪。
    folder: PathBuf,
}

/// 一代插件里能打开文字书的插件。
#[derive(Default)]
pub(super) struct TextReaderTable {
    readers: BTreeMap<String, Reader>,
    failed: FileFailures,
}

impl TextReaderTable {
    /// 按清单排出扩展名归谁。随附插件优先，其余按插件 ID。
    pub(super) fn new(service_root: &Path, specs: &[NativePluginSpec]) -> Self {
        let mut manifests = specs.iter().map(|spec| &spec.manifest).collect::<Vec<_>>();
        manifests.sort_by_key(|manifest| (manifest.source != "builtin", &manifest.plugin_id));
        let mut table = Self::default();
        for manifest in manifests {
            let declared = match text_reader_of(manifest) {
                None => continue,
                Some(Ok(declared)) => declared,
                Some(Err(reason)) => {
                    crate::app_log!(
                        "warn",
                        "plugin",
                        "textReaderIgnored",
                        "文字书插件的声明不合规则，没有用它。",
                        serde_json::json!({ "pluginId": manifest.plugin_id, "reason": reason })
                    );
                    continue;
                }
            };
            let reader = Reader {
                plugin_id: manifest.plugin_id.clone(),
                open_action: declared.open_action,
                read_action: declared.read_action,
                file_action: declared.file_action,
                folder: plugin_data_dir(service_root, &manifest.plugin_id).join("texts"),
            };
            for extension in declared.extensions {
                table
                    .readers
                    .entry(extension)
                    .or_insert_with(|| reader.clone());
            }
        }
        table
    }

    fn reader(&self, extension: &str) -> Result<&Reader, String> {
        self.readers
            .get(&extension.to_ascii_lowercase())
            .ok_or_else(|| format!("没有能打开 .{extension} 的文字书插件"))
    }

    fn open(&self, path: &Path, extension: &str) -> Result<TextBook, String> {
        let reader = self.reader(extension)?;
        self.failed
            .remembering(path, OPENING, || reader.open(path, OPENING))
    }

    fn section(
        &self,
        path: &Path,
        extension: &str,
        section: usize,
    ) -> Result<Vec<TextBlock>, String> {
        let reader = self.reader(extension)?;
        let purpose = SECTIONS + section.min(MAX_SECTIONS) as u32;
        self.failed.remembering(path, purpose, || {
            let payload = serde_json::json!({
                "absolutePath": path_text(path)?,
                "section": section,
            });
            let reply = call_for_file(&reader.plugin_id, &reader.read_action, payload, purpose)?;
            parse::<ReadReply>(reply, purpose).map(|reply| reply.blocks)
        })
    }

    /// 取出书里的一个文件，照 `read` 读出来，读完就删。
    fn file<T>(
        &self,
        path: &Path,
        extension: &str,
        name: &str,
        read: impl FnOnce(&Path) -> Result<T, String>,
    ) -> Result<T, String> {
        let reader = self.reader(extension)?;
        let mut hasher = DefaultHasher::new();
        name.hash(&mut hasher);
        let purpose = FILES | hasher.finish() as u32;
        self.failed
            .remembering(path, purpose, || reader.file(path, name, purpose, read))
    }

    /// 封面。书里没写封面是哪张时说没有。
    fn cover(&self, path: &Path, extension: &str, edge: u32) -> Result<PluginImage, String> {
        let reader = self.reader(extension)?;
        self.failed.remembering(path, COVER, || {
            let cover = reader.open(path, COVER)?.cover.ok_or_else(|| {
                FileFailure::File("这本书里没有封面".into(), FailedFor::Size(COVER))
            })?;
            reader.file(path, &cover, COVER, |file| decode_page(file, &cover, edge))
        })
    }

    /// 清掉上次运行留下的临时文件。只在启动、还没有调用时做。
    pub(super) fn clear_leftovers(&self) {
        for reader in self.readers.values() {
            remove_folder(&reader.folder);
        }
    }
}

impl Reader {
    fn open(&self, path: &Path, purpose: u32) -> Result<TextBook, FileFailure> {
        let payload = serde_json::json!({ "absolutePath": path_text(path)? });
        let reply = call_for_file(&self.plugin_id, &self.open_action, payload, purpose)?;
        let mut book = parse::<TextBook>(reply, purpose)?;
        let count = book.sections.len();
        let bad = |reason| Err(FileFailure::File(reason, FailedFor::Size(purpose)));
        if count == 0 {
            return bad("里面没有能看的内容".to_string());
        }
        if count > MAX_SECTIONS {
            return bad(format!("分的节太多：{count}"));
        }
        book.outline.retain(|heading| heading.section < count);
        book.outline.truncate(MAX_OUTLINE);
        Ok(book)
    }

    fn file<T>(
        &self,
        path: &Path,
        name: &str,
        purpose: u32,
        read: impl FnOnce(&Path) -> Result<T, String>,
    ) -> Result<T, FileFailure> {
        let folder = WorkFolder::create(&self.folder).map_err(FileFailure::Host)?;
        let file = folder.file("file");
        let payload = serde_json::json!({
            "absolutePath": path_text(path)?,
            "name": name,
            "outputPath": path_text(&file)?,
        });
        call_for_file(&self.plugin_id, &self.file_action, payload, purpose)?;
        check_file(&file, "这个文件")
            .and_then(|()| read(&file))
            .map_err(|reason| FileFailure::File(reason, FailedFor::Size(purpose)))
    }
}

fn parse<T: serde::de::DeserializeOwned>(
    reply: serde_json::Value,
    purpose: u32,
) -> Result<T, FileFailure> {
    serde_json::from_value(reply).map_err(|error| {
        FileFailure::File(
            format!("文字书插件的结果看不懂：{error}"),
            FailedFor::Size(purpose),
        )
    })
}

/// 这个扩展名能不能当文字书读，大小写都行。
pub fn plugin_reads_text(extension: &str) -> bool {
    active_host().is_ok_and(|host| host.readers().texts().reader(extension).is_ok())
}

pub fn open_text_book(path: &Path, extension: &str) -> Result<TextBook, String> {
    active_host()?.readers().texts().open(path, extension)
}

/// 第几节的全部段落。
pub fn read_text_section(
    path: &Path,
    extension: &str,
    section: usize,
) -> Result<Vec<TextBlock>, String> {
    active_host()?
        .readers()
        .texts()
        .section(path, extension, section)
}

/// 书里的一张图。`edge` 是要多大的画面，只有交给图片解码插件的格式用得上。
pub fn read_text_picture(
    path: &Path,
    extension: &str,
    name: &str,
    edge: u32,
) -> Result<PluginImage, String> {
    let readers = active_host()?.readers().texts();
    readers.file(path, extension, name, |file| decode_page(file, name, edge))
}

/// 书里带的字体，原样的字节。
pub fn read_text_font(path: &Path, extension: &str, name: &str) -> Result<Vec<u8>, String> {
    let readers = active_host()?.readers().texts();
    readers.file(path, extension, name, |file| {
        let size = std::fs::metadata(file).map(|info| info.len());
        if size.is_ok_and(|size| size > MAX_FONT_BYTES) {
            return Err("书里的字体太大".into());
        }
        std::fs::read(file).map_err(|error| format!("书里的字体读不出来：{error}"))
    })
}

pub(crate) fn text_book_cover(
    path: &Path,
    extension: &str,
    edge: u32,
) -> Result<PluginImage, String> {
    active_host()?
        .readers()
        .texts()
        .cover(path, extension, edge)
}

/// 用户要求重试这本书：忘掉以前的失败。
pub(super) fn retry_text_book(path: &Path) {
    if let Ok(host) = active_host() {
        host.readers().texts().failed.forget(path);
    }
}
