//! 取页插件的调用：漫画这类一页一张图的书，交给声明了 `contributes.pageReader` 的进程插件打开。
//!
//! 哪个扩展名归哪个插件在加载一代插件时算好（[`PageReaderTable`]），重载时整张换掉。插件只做两件事：说出书里
//! 有哪几页，把指名的几页写到宿主定的临时文件里。画面由宿主自己解，宿主解不开的（AVIF 之类）再交给图片
//! 解码插件。声明了 `scalable` 的（PDF 之类）页是现画的，照宿主要的大小画，要得更大时再画一次。
//!
//! 打开的书取出来的页留在临时目录里，往回翻、换大小重解都不用再开一次压缩包；整包一起压的 7z 和 RAR 每开一次
//! 都要从头解。最多留 [`KEPT_BOOKS`] 本，多了先扔最早打开的。

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::Deserialize;

use super::active_host;
use super::file_call::{call_for_file, file_mark, FailedFor, FileFailure, FileFailures, FileMark};
use super::image_decoder::{
    decode_image_with_plugin, plugin_decodes, retry_image_decode, PluginImage,
};
use super::text_reader::{plugin_reads_text, retry_text_book, text_book_cover};
use super::work_folder::{check_file, path_text, remove_folder, WorkFolder};
use crate::services::image_codec;
use crate::services::repository::{page_reader_of, plugin_data_dir, NativePluginSpec};

/// 连着往下读时，读完这一本前下一本已经打开，所以留两本。
const KEPT_BOOKS: usize = 2;
/// 一本书最多认这么多页。
const MAX_PAGES: usize = 20_000;
/// 目录最多留这么多条。
const MAX_OUTLINE: usize = 5_000;
/// 失败分开记：列不出页、取不出页和生成不了封面互不相干。
const LISTING: u32 = 0;
const EXTRACTING: u32 = 1;
const COVER: u32 = 2;

/// 书里的一页。宽高是插件顺手读到的，没读时没有。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BookPage {
    pub width: Option<u32>,
    pub height: Option<u32>,
}

/// 书里有什么：每一页，目录，和文件自己写着的翻页方向（`ltr` 或 `rtl`）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BookPages {
    pub pages: Vec<BookPage>,
    pub outline: Vec<PageHeading>,
    pub direction: Option<String>,
}

/// 目录里的一条。`level` 从 1 起，`page` 从 0 起。
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct PageHeading {
    pub title: String,
    pub level: u8,
    pub page: usize,
}

#[derive(Deserialize)]
struct ListReply {
    pages: Vec<ListedPage>,
    #[serde(default)]
    outline: Vec<PageHeading>,
    direction: Option<String>,
}

#[derive(Clone, Deserialize)]
struct ListedPage {
    name: String,
    width: Option<u32>,
    height: Option<u32>,
}

/// 取页的结果。写成了的有名字，没写成的有原因。
#[derive(Deserialize)]
struct ExtractReply {
    pages: Vec<ExtractedPage>,
}

#[derive(Deserialize)]
struct ExtractedPage {
    index: usize,
    #[serde(default)]
    name: String,
    error: Option<String>,
}

#[derive(Clone)]
struct Reader {
    plugin_id: String,
    list_action: String,
    extract_action: String,
    /// 页是照要的大小现画的。
    scalable: bool,
    /// 临时文件放在哪。
    folder: PathBuf,
}

/// 一代插件里的取页插件。
#[derive(Default)]
pub(super) struct PageReaderTable {
    books: BTreeMap<String, Reader>,
    /// 普通压缩包，有页数时才当书读。
    archives: BTreeMap<String, Reader>,
    failed: FileFailures,
    /// 打开的书，最近打开的在最后。
    open: Mutex<Vec<Arc<OpenBook>>>,
}

/// 一本打开的书：有哪几页，已经取出来的在哪。
struct OpenBook {
    mark: FileMark,
    reader: Reader,
    folder: WorkFolder,
    listed: ListReply,
    /// 取过的页成没成，和当时要的最长边。取页时一直锁着，同一页不会取两遍。
    taken: Mutex<HashMap<usize, (u32, Result<(), String>)>>,
}

impl OpenBook {
    /// 这一页要画的最长边。原样存着的页没有大小可挑，一律是 0；现画的不超过插件最大能画的。
    fn edge(&self, index: usize, wanted: u32) -> u32 {
        let page = &self.listed.pages[index];
        match (self.reader.scalable, page.width.max(page.height)) {
            (false, _) => 0,
            (true, Some(largest)) => wanted.min(largest),
            (true, None) => wanted,
        }
    }
}

impl PageReaderTable {
    /// 按清单排出扩展名归谁。随附插件优先，其余按插件 ID。
    pub(super) fn new(service_root: &Path, specs: &[NativePluginSpec]) -> Self {
        let mut manifests = specs.iter().map(|spec| &spec.manifest).collect::<Vec<_>>();
        manifests.sort_by_key(|manifest| (manifest.source != "builtin", &manifest.plugin_id));
        let mut table = Self::default();
        for manifest in manifests {
            let declared = match page_reader_of(manifest) {
                None => continue,
                Some(Ok(declared)) => declared,
                Some(Err(reason)) => {
                    crate::app_log!(
                        "warn",
                        "plugin",
                        "pageReaderIgnored",
                        "取页插件的声明不合规则，没有用它。",
                        serde_json::json!({ "pluginId": manifest.plugin_id, "reason": reason })
                    );
                    continue;
                }
            };
            let reader = Reader {
                plugin_id: manifest.plugin_id.clone(),
                list_action: declared.list_action,
                extract_action: declared.extract_action,
                scalable: declared.scalable,
                folder: plugin_data_dir(service_root, &manifest.plugin_id).join("pages"),
            };
            for (extensions, target) in [
                (declared.extensions, &mut table.books),
                (declared.archives, &mut table.archives),
            ] {
                for extension in extensions {
                    target.entry(extension).or_insert_with(|| reader.clone());
                }
            }
        }
        table
    }

    fn reader(&self, extension: &str, counted: bool) -> Option<&Reader> {
        let extension = extension.to_ascii_lowercase();
        self.books
            .get(&extension)
            .or_else(|| self.archives.get(&extension).filter(|_| counted))
    }

    /// 打开一本书，已经打开而且文件没变的接着用。
    fn open(&self, path: &Path, extension: &str) -> Result<Arc<OpenBook>, String> {
        let reader = self
            .reader(extension, true)
            .ok_or_else(|| format!("没有能打开 .{extension} 的取页插件"))?;
        let mark = file_mark(path)?;
        let known = |open: &[Arc<OpenBook>]| open.iter().find(|book| book.mark == mark).cloned();
        if let Some(book) = self.open.lock().ok().and_then(|open| known(&open)) {
            return Ok(book);
        }
        let listed = self
            .failed
            .remembering(path, LISTING, || reader.list(path))?;
        let folder = WorkFolder::create(&reader.folder)?;
        let book = Arc::new(OpenBook {
            mark: mark.clone(),
            reader: reader.clone(),
            folder,
            listed,
            taken: Mutex::default(),
        });
        let mut open = self
            .open
            .lock()
            .map_err(|_| "打开的书的锁已损坏".to_string())?;
        // 列页期间别处可能已经打开了同一本。
        if let Some(book) = known(&open) {
            return Ok(book);
        }
        open.retain(|other| other.mark.0 != mark.0);
        if open.len() >= KEPT_BOOKS {
            open.remove(0);
        }
        open.push(book.clone());
        Ok(book)
    }

    fn pages(&self, path: &Path, extension: &str) -> Result<BookPages, String> {
        let book = self.open(path, extension)?;
        let pages = book.listed.pages.iter();
        Ok(BookPages {
            pages: pages
                .map(|page| BookPage {
                    width: page.width,
                    height: page.height,
                })
                .collect(),
            outline: book.listed.outline.clone(),
            direction: book.listed.direction.clone(),
        })
    }

    /// 取出几页并解成画面。`edge` 是要多大的画面，现画的页和交给图片解码插件的照它来。
    fn images(
        &self,
        path: &Path,
        extension: &str,
        indexes: &[usize],
        edge: u32,
    ) -> Vec<(usize, Result<PluginImage, String>)> {
        let taken = self.open(path, extension).and_then(|book| {
            let taken = self.take(&book, path, indexes, edge)?;
            Ok((book, taken))
        });
        let (book, taken) = match taken {
            Ok(taken) => taken,
            Err(error) => {
                return indexes
                    .iter()
                    .map(|index| (*index, Err(error.clone())))
                    .collect()
            }
        };
        taken
            .into_iter()
            .map(|(index, state)| {
                let page = &book.listed.pages[index];
                let image = state
                    .and_then(|()| decode_page(&book.folder.file(index), &page.name, edge))
                    .map(|mut image| {
                        // 现画的页最大能画多大写在列表里，画出来的只是这一次要的大小。
                        if let (true, Some(size)) =
                            (book.reader.scalable, page.width.zip(page.height))
                        {
                            (image.width, image.height) = size;
                        }
                        image
                    });
                (index, image)
            })
            .collect()
    }

    /// 把还没取过的页一次取出来，交回每一页成没成。现画的页要得比上次大时再画一次。
    fn take(
        &self,
        book: &OpenBook,
        path: &Path,
        indexes: &[usize],
        edge: u32,
    ) -> Result<Vec<(usize, Result<(), String>)>, String> {
        let mut taken = book
            .taken
            .lock()
            .map_err(|_| "取页的锁已损坏".to_string())?;
        let mut wanted = indexes
            .iter()
            .copied()
            .filter(|index| *index < book.listed.pages.len())
            .filter(|index| match taken.get(index) {
                None => true,
                Some((_, Err(_))) => false,
                Some((drawn, Ok(()))) => *drawn < book.edge(*index, edge),
            })
            .collect::<Vec<_>>();
        wanted.sort_unstable();
        wanted.dedup();
        if !wanted.is_empty() {
            let reply = self.failed.remembering(path, EXTRACTING, || {
                book.reader
                    .extract(path, &wanted, &book.folder, edge, EXTRACTING)
            })?;
            let mut replies = reply
                .into_iter()
                .map(|page| (page.index, page.error))
                .collect::<HashMap<_, _>>();
            for index in wanted {
                let state = match replies.remove(&index) {
                    Some(Some(error)) => Err(error),
                    Some(None) => check_file(&book.folder.file(index), "这一页"),
                    None => Err("取页插件没有交回这一页".to_string()),
                };
                taken.insert(index, (book.edge(index, edge), state));
            }
        }
        Ok(indexes
            .iter()
            .filter(|index| **index < book.listed.pages.len())
            .filter_map(|index| Some((*index, taken.get(index)?.1.clone())))
            .collect())
    }

    /// 封面是第一页。单独取一次，不动正在读的那本。
    fn cover(&self, path: &Path, extension: &str, edge: u32) -> Result<PluginImage, String> {
        let reader = self
            .reader(extension, true)
            .ok_or_else(|| format!("没有能打开 .{extension} 的取页插件"))?;
        self.failed.remembering(path, COVER, || {
            let folder = WorkFolder::create(&reader.folder).map_err(FileFailure::Host)?;
            let bad = |reason| FileFailure::File(reason, FailedFor::Size(COVER));
            let page = reader
                .extract(path, &[0], &folder, edge, COVER)?
                .into_iter()
                .find(|page| page.index == 0)
                .ok_or_else(|| bad("取页插件没有交回第一页".to_string()))?;
            if let Some(error) = page.error {
                return Err(bad(error));
            }
            let file = folder.file(0);
            check_file(&file, "第一页").map_err(bad)?;
            decode_page(&file, &page.name, edge).map_err(bad)
        })
    }

    /// 用户要求再取没成的页：忘掉失败，取好的留着。
    fn forget_pages(&self, path: &Path) {
        self.failed.forget(path);
        let Ok(open) = self.open.lock() else {
            return;
        };
        let book = open.iter().find(|book| book.mark.0 == path).cloned();
        drop(open);
        let Some(book) = book else {
            return;
        };
        let taken = book.taken.lock();
        if let Ok(mut taken) = taken {
            taken.retain(|_, (_, state)| state.is_ok());
            // 页取出来了，图片解码插件没解开的，它那边也忘掉。
            for index in taken.keys() {
                retry_image_decode(&book.folder.file(*index));
            }
        }
    }

    /// 用户要求重试：忘掉失败，书也重新打开。
    fn forget(&self, path: &Path) {
        self.failed.forget(path);
        if let Ok(mut open) = self.open.lock() {
            open.retain(|book| book.mark.0 != path);
        }
    }

    /// 清掉上次运行留下的临时文件：宿主没有正常退出时来不及删。只在启动、还没有调用时做。
    pub(super) fn clear_leftovers(&self) {
        for reader in self.books.values().chain(self.archives.values()) {
            remove_folder(&reader.folder);
        }
    }
}

impl Reader {
    fn list(&self, path: &Path) -> Result<ListReply, FileFailure> {
        let payload = serde_json::json!({ "absolutePath": path_text(path)? });
        let reply = call_for_file(&self.plugin_id, &self.list_action, payload, LISTING)?;
        let bad = |reason| FileFailure::File(reason, FailedFor::Size(LISTING));
        let mut reply = serde_json::from_value::<ListReply>(reply)
            .map_err(|error| bad(format!("取页插件的结果看不懂：{error}")))?;
        let count = reply.pages.len();
        if count == 0 {
            return Err(bad("里面没有能看的页".to_string()));
        }
        if count > MAX_PAGES {
            return Err(bad(format!("页数太多：{count}")));
        }
        let sized = |page: &ListedPage| page.width > Some(0) && page.height > Some(0);
        if self.scalable && !reply.pages.iter().all(sized) {
            return Err(bad("取页插件没有说出每一页最大能画多大".to_string()));
        }
        reply.outline.retain(|heading| heading.page < count);
        reply.outline.truncate(MAX_OUTLINE);
        reply
            .direction
            .take_if(|way| !matches!(way.as_str(), "ltr" | "rtl"));
        Ok(reply)
    }

    fn extract(
        &self,
        path: &Path,
        indexes: &[usize],
        folder: &WorkFolder,
        edge: u32,
        purpose: u32,
    ) -> Result<Vec<ExtractedPage>, FileFailure> {
        let outputs = indexes
            .iter()
            .map(|index| {
                let output = folder.file(index);
                Ok(serde_json::json!({ "index": index, "outputPath": path_text(&output)? }))
            })
            .collect::<Result<Vec<_>, FileFailure>>()?;
        let mut payload = serde_json::json!({
            "absolutePath": path_text(path)?,
            "outputs": outputs,
        });
        if self.scalable {
            payload["maxEdge"] = serde_json::json!(edge.max(1));
        }
        let reply = call_for_file(&self.plugin_id, &self.extract_action, payload, purpose)?;
        serde_json::from_value::<ExtractReply>(reply)
            .map(|reply| reply.pages)
            .map_err(|error| {
                FileFailure::File(
                    format!("取页插件的结果看不懂：{error}"),
                    FailedFor::Size(purpose),
                )
            })
    }
}

/// 解一页，也给压缩包里的图用。宿主按内容认格式；扩展名归图片解码插件管的交给它。
pub(crate) fn decode_page(file: &Path, name: &str, edge: u32) -> Result<PluginImage, String> {
    let extension = name
        .rsplit_once('.')
        .map(|(_, extension)| extension)
        .unwrap_or_default();
    if plugin_decodes(extension) {
        return decode_image_with_plugin(file, extension, edge);
    }
    let image = image_codec::decode_file(file, edge)?;
    Ok(PluginImage {
        width: image.width(),
        height: image.height(),
        image,
    })
}

/// 这个扩展名能不能一页一页读（大小写都行）。`counted` 是元数据里有没有页数，普通压缩包有页数才算书。
pub fn plugin_reads_pages(extension: &str, counted: bool) -> bool {
    active_host().is_ok_and(|host| host.readers().pages().reader(extension, counted).is_some())
}

/// 书里有哪几页，按阅读次序，连同目录。
pub fn list_book_pages(path: &Path, extension: &str) -> Result<BookPages, String> {
    active_host()?.readers().pages().pages(path, extension)
}

/// 取出几页的画面，每一页各有成败。超出页数的不在结果里。没成的页不会自己再取，`retry` 忘掉以前的失败。
pub fn read_book_pages(
    path: &Path,
    extension: &str,
    indexes: &[usize],
    edge: u32,
    retry: bool,
) -> Vec<(usize, Result<PluginImage, String>)> {
    match active_host() {
        Ok(host) => {
            let readers = host.readers().pages();
            if retry {
                readers.forget_pages(path);
            }
            readers.images(path, extension, indexes, edge)
        }
        Err(error) => indexes
            .iter()
            .map(|index| (*index, Err(error.clone())))
            .collect(),
    }
}

/// 封面：文字书用它自己写着的那张，别的是第一页。
pub(crate) fn book_cover(path: &Path, extension: &str, edge: u32) -> Result<PluginImage, String> {
    if plugin_reads_text(extension) {
        return text_book_cover(path, extension, edge);
    }
    active_host()?
        .readers()
        .pages()
        .cover(path, extension, edge)
}

/// 用户要求重试这本书：忘掉以前的失败。
pub fn retry_book(path: &Path) {
    retry_text_book(path);
    if let Ok(host) = active_host() {
        host.readers().pages().forget(path);
    }
}
