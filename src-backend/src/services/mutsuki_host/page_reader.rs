//! 取页插件的调用：漫画这类一页一张图的书，交给声明了 `contributes.pageReader` 的进程插件打开。
//!
//! 哪个扩展名归哪个插件在加载一代插件时算好（[`PageReaderTable`]），重载时整张换掉。插件只做两件事：说出书里
//! 有哪几页，把指名的几页原样写到宿主定的临时文件里。画面由宿主自己解，宿主解不开的（AVIF 之类）再交给图片
//! 解码插件。
//!
//! 打开的书取出来的页留在临时目录里，往回翻、换大小重解都不用再开一次压缩包；整包一起压的 7z 和 RAR 每开一次
//! 都要从头解。最多留 [`KEPT_BOOKS`] 本，多了先扔最早打开的。

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use serde::Deserialize;

use super::active_host;
use super::file_call::{call_for_file, file_mark, FailedFor, FileFailure, FileFailures, FileMark};
use super::image_decoder::{
    decode_image_with_plugin, plugin_decodes, retry_image_decode, PluginImage,
};
use crate::services::image_codec;
use crate::services::repository::{page_reader_of, plugin_data_dir, NativePluginSpec};

/// 连着往下读时，读完这一本前下一本已经打开，所以留两本。
const KEPT_BOOKS: usize = 2;
/// 一页最多这么大。
const MAX_PAGE_BYTES: u64 = 256 * 1024 * 1024;
/// 一本书最多认这么多页。
const MAX_PAGES: usize = 20_000;
/// 失败分开记：列不出页、取不出页和生成不了封面互不相干。
const LISTING: u32 = 0;
const EXTRACTING: u32 = 1;
const COVER: u32 = 2;

static NEXT_BOOK: AtomicU64 = AtomicU64::new(1);

/// 书里的一页。宽高是插件顺手读到的，没读时没有。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BookPage {
    pub width: Option<u32>,
    pub height: Option<u32>,
}

#[derive(Deserialize)]
struct ListReply {
    pages: Vec<ListedPage>,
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
    folder: PageFolder,
    pages: Vec<ListedPage>,
    /// 取过的页成没成。取页时一直锁着，同一页不会取两遍。
    taken: Mutex<HashMap<usize, Result<(), String>>>,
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
        let pages = self
            .failed
            .remembering(path, LISTING, || reader.list(path))?;
        let folder = PageFolder::create(&reader.folder)?;
        let book = Arc::new(OpenBook {
            mark: mark.clone(),
            reader: reader.clone(),
            folder,
            pages,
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

    fn pages(&self, path: &Path, extension: &str) -> Result<Vec<BookPage>, String> {
        let book = self.open(path, extension)?;
        let pages = book.pages.iter();
        Ok(pages
            .map(|page| BookPage {
                width: page.width,
                height: page.height,
            })
            .collect())
    }

    /// 取出几页并解成画面。`edge` 是交给图片解码插件的最长边。
    fn images(
        &self,
        path: &Path,
        extension: &str,
        indexes: &[usize],
        edge: u32,
    ) -> Vec<(usize, Result<PluginImage, String>)> {
        let taken = self.open(path, extension).and_then(|book| {
            let taken = self.take(&book, path, indexes)?;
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
                let image = state.and_then(|()| {
                    decode_page(&book.folder.page(index), &book.pages[index].name, edge)
                });
                (index, image)
            })
            .collect()
    }

    /// 把还没取过的页一次取出来，交回每一页成没成。
    fn take(
        &self,
        book: &OpenBook,
        path: &Path,
        indexes: &[usize],
    ) -> Result<Vec<(usize, Result<(), String>)>, String> {
        let mut taken = book
            .taken
            .lock()
            .map_err(|_| "取页的锁已损坏".to_string())?;
        let mut wanted = indexes
            .iter()
            .copied()
            .filter(|index| *index < book.pages.len() && !taken.contains_key(index))
            .collect::<Vec<_>>();
        wanted.sort_unstable();
        wanted.dedup();
        if !wanted.is_empty() {
            let reply = self.failed.remembering(path, EXTRACTING, || {
                book.reader.extract(path, &wanted, &book.folder, EXTRACTING)
            })?;
            let mut replies = reply
                .into_iter()
                .map(|page| (page.index, page.error))
                .collect::<HashMap<_, _>>();
            for index in wanted {
                let state = match replies.remove(&index) {
                    Some(Some(error)) => Err(error),
                    Some(None) => check_page(&book.folder.page(index)),
                    None => Err("取页插件没有交回这一页".to_string()),
                };
                taken.insert(index, state);
            }
        }
        Ok(indexes
            .iter()
            .filter(|index| **index < book.pages.len())
            .filter_map(|index| Some((*index, taken.get(index)?.clone())))
            .collect())
    }

    /// 封面是第一页。单独取一次，不动正在读的那本。
    fn cover(&self, path: &Path, extension: &str, edge: u32) -> Result<PluginImage, String> {
        let reader = self
            .reader(extension, true)
            .ok_or_else(|| format!("没有能打开 .{extension} 的取页插件"))?;
        self.failed.remembering(path, COVER, || {
            let folder = PageFolder::create(&reader.folder).map_err(FileFailure::Host)?;
            let bad = |reason| FileFailure::File(reason, FailedFor::Size(COVER));
            let page = reader
                .extract(path, &[0], &folder, COVER)?
                .into_iter()
                .find(|page| page.index == 0)
                .ok_or_else(|| bad("取页插件没有交回第一页".to_string()))?;
            if let Some(error) = page.error {
                return Err(bad(error));
            }
            let file = folder.page(0);
            check_page(&file).map_err(bad)?;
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
            taken.retain(|_, state| state.is_ok());
            // 页取出来了，图片解码插件没解开的，它那边也忘掉。
            for index in taken.keys() {
                retry_image_decode(&book.folder.page(*index));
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
    fn list(&self, path: &Path) -> Result<Vec<ListedPage>, FileFailure> {
        let payload = serde_json::json!({ "absolutePath": path_text(path)? });
        let reply = call_for_file(&self.plugin_id, &self.list_action, payload, LISTING)?;
        let bad = |reason| FileFailure::File(reason, FailedFor::Size(LISTING));
        let reply = serde_json::from_value::<ListReply>(reply)
            .map_err(|error| bad(format!("取页插件的结果看不懂：{error}")))?;
        match reply.pages.len() {
            0 => Err(bad("里面没有能看的页".to_string())),
            count if count > MAX_PAGES => Err(bad(format!("页数太多：{count}"))),
            _ => Ok(reply.pages),
        }
    }

    fn extract(
        &self,
        path: &Path,
        indexes: &[usize],
        folder: &PageFolder,
        purpose: u32,
    ) -> Result<Vec<ExtractedPage>, FileFailure> {
        let outputs = indexes
            .iter()
            .map(|index| {
                let output = folder.page(*index);
                Ok(serde_json::json!({ "index": index, "outputPath": path_text(&output)? }))
            })
            .collect::<Result<Vec<_>, FileFailure>>()?;
        let payload = serde_json::json!({
            "absolutePath": path_text(path)?,
            "outputs": outputs,
        });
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

fn path_text(path: &Path) -> Result<&str, FileFailure> {
    path.to_str()
        .ok_or_else(|| FileFailure::Host("文件路径里有不能交给插件的字符".into()))
}

fn check_page(file: &Path) -> Result<(), String> {
    let size = fs::metadata(file)
        .map_err(|_| "取页插件没有写出这一页".to_string())?
        .len();
    if size > MAX_PAGE_BYTES {
        return Err(format!("这一页太大：{size} 字节"));
    }
    Ok(())
}

/// 解一页。宿主按内容认格式；扩展名归图片解码插件管的交给它。
fn decode_page(file: &Path, name: &str, edge: u32) -> Result<PluginImage, String> {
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

/// 一本书的临时目录，不用了整个删掉。
struct PageFolder(PathBuf);

impl PageFolder {
    fn create(parent: &Path) -> Result<Self, String> {
        let folder = parent.join(format!(
            "{}-{}",
            std::process::id(),
            NEXT_BOOK.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&folder).map_err(|error| format!("临时目录建不了：{error}"))?;
        Ok(Self(folder))
    }

    fn page(&self, index: usize) -> PathBuf {
        self.0.join(index.to_string())
    }
}

impl Drop for PageFolder {
    fn drop(&mut self) {
        remove_folder(&self.0);
    }
}

fn remove_folder(folder: &Path) {
    match fs::remove_dir_all(folder) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => crate::app_log!(
            "warn",
            "plugin",
            "bookPagesLeft",
            "取页用的临时文件清不掉。",
            serde_json::json!({
                "path": folder.display().to_string(),
                "error": error.to_string(),
            })
        ),
        _ => {}
    }
}

/// 这个扩展名能不能一页一页读（大小写都行）。`counted` 是元数据里有没有页数，普通压缩包有页数才算书。
pub fn plugin_reads_pages(extension: &str, counted: bool) -> bool {
    active_host().is_ok_and(|host| host.page_readers().reader(extension, counted).is_some())
}

/// 书里有哪几页，按阅读次序。
pub fn list_book_pages(path: &Path, extension: &str) -> Result<Vec<BookPage>, String> {
    active_host()?.page_readers().pages(path, extension)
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
            let readers = host.page_readers();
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

/// 封面：第一页。
pub(crate) fn book_cover(path: &Path, extension: &str, edge: u32) -> Result<PluginImage, String> {
    active_host()?.page_readers().cover(path, extension, edge)
}

/// 用户要求重试这本书：忘掉以前的失败。
pub fn retry_book(path: &Path) {
    if let Ok(host) = active_host() {
        host.page_readers().forget(path);
    }
}
