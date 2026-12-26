//! 设计稿、软件、游戏和项目的查看，以及启动。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::query::extension_of;
use super::RepositoryQueryService;
use crate::services::mutsuki_host::{self, DesignFile, DesignPart, PluginImage, WorkInfo};
use crate::services::repository::FileReadRequest;

/// 打开的一件软件、游戏或项目。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WorkFile {
    /// 它代表的整个文件夹在资源库里的路径；单个文件没有。
    pub folder: Option<String>,
    pub info: WorkInfo,
}

/// 把插件说的绝对路径换成资源库里的路径，文件夹外面的都不认。
pub(super) struct InsideFolder<'a> {
    /// 文件夹在磁盘上的真实位置，读不出来时一条都不认。
    root: Option<PathBuf>,
    /// 同一个文件夹在资源库里的路径，最外层是空的。
    folder: &'a str,
}

impl<'a> InsideFolder<'a> {
    pub(super) fn new(root: &Path, folder: &'a str) -> Self {
        let root = root.canonicalize().ok();
        Self { root, folder }
    }

    pub(super) fn library_path(&self, found: &str) -> Option<String> {
        let found = Path::new(found).canonicalize().ok()?;
        let inside = found.strip_prefix(self.root.as_ref()?).ok()?;
        let inside = inside.to_str()?.replace('\\', "/");
        Some(match (self.folder, inside.as_str()) {
            (folder, "") => folder.to_string(),
            ("", _) => inside,
            (folder, _) => format!("{folder}/{inside}"),
        })
    }
}

/// 上一层文件夹的路径，最外层是空的。
pub(super) fn parent_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(parent, _)| parent)
}

impl RepositoryQueryService {
    /// 这些路径上各是哪个素材。
    pub(super) fn known_assets(
        &self,
        repo_id: String,
        paths: Vec<String>,
    ) -> Result<BTreeMap<String, String>, String> {
        if paths.is_empty() {
            return Ok(BTreeMap::new());
        }
        self.runtime
            .read(move |state| state.asset_ids_at(&repo_id, &paths))
    }

    /// 打开一份设计稿：画板、图层、字体和链接的文件。`retry` 忘掉以前的失败。
    pub fn open_design(&self, request: FileReadRequest, retry: bool) -> Result<DesignFile, String> {
        let extension = extension_of(&request.path);
        let folder = parent_of(&request.path).to_string();
        let repo_id = request.repo_id.clone();
        let path = self.resolve_file_path(request)?;
        if retry {
            mutsuki_host::retry_design(&path);
        }
        let mut design = mutsuki_host::open_design(&path, &extension)?;
        let inside = InsideFolder::new(path.parent().unwrap_or(&path), &folder);
        for link in &mut design.links {
            let found = link.path.take();
            link.path = found.and_then(|found| inside.library_path(&found));
        }
        let paths = design.links.iter().filter_map(|link| link.path.clone());
        let known = self.known_assets(repo_id.clone(), paths.collect())?;
        for link in &mut design.links {
            let path = link.path.as_ref();
            link.asset_id = path.and_then(|path| known.get(path).cloned());
        }
        // 找不到字体不影响看图：记下来，照没找到写。
        let names = design.fonts.clone();
        let found = self
            .runtime
            .read(move |state| state.fonts_named(&repo_id, &names));
        match found {
            Ok(found) => {
                for (font, found) in design.fonts.iter_mut().zip(found) {
                    font.found = found;
                }
            }
            Err(error) => crate::app_log!(
                "warn",
                "repository",
                "designFontsNotLooked",
                "没能在资源库里找设计稿用的字体。",
                serde_json::json!({ "error": error })
            ),
        }
        Ok(design)
    }

    /// 设计稿里有几块画板。不是设计稿、打不开时是 0。
    pub fn design_boards(&self, request: FileReadRequest) -> usize {
        let extension = extension_of(&request.path);
        if !mutsuki_host::plugin_opens_design(&extension) {
            return 0;
        }
        let path = self.resolve_file_path(request);
        let design = path.and_then(|path| mutsuki_host::open_design(&path, &extension));
        match design {
            Ok(design) if design.picture == mutsuki_host::DesignPicture::Full => {
                design.boards.len()
            }
            // 画面照样能看，图层那边会写原因。
            Ok(_) | Err(_) => 0,
        }
    }

    /// 画设计稿的一部分：一块画板，或者单独一层。整张走 `decode_image`。
    pub fn draw_design(
        &self,
        request: FileReadRequest,
        part: &DesignPart,
        max_edge: u32,
    ) -> Result<PluginImage, String> {
        let extension = extension_of(&request.path);
        let path = self.resolve_file_path(request)?;
        mutsuki_host::draw_design(&path, &extension, part, max_edge)
    }

    /// 打开一件软件、游戏或项目。路径都换成资源库里的，素材文件夹外面的去掉。
    pub fn open_work(&self, request: FileReadRequest, retry: bool) -> Result<WorkFile, String> {
        let above = parent_of(&request.path).to_string();
        let work = self
            .runtime
            .read(move |state| state.locate_work(&request))?;
        if retry {
            mutsuki_host::retry_work(&work.path);
        }
        let (folder, root) = match &work.folder {
            Some((folder, root)) => (folder.as_str(), root.as_path()),
            None => (above.as_str(), work.path.parent().unwrap_or(&work.path)),
        };
        let stated = work.folder.as_ref().map(|(_, root)| root.as_path());
        let mut info = mutsuki_host::open_work(&work.kind, &work.path, stated)?;
        let inside = InsideFolder::new(root, folder);
        let place = |path: &mut String| match inside.library_path(path) {
            Some(found) => {
                *path = found;
                true
            }
            None => false,
        };
        info.pictures.retain_mut(place);
        info.cover = info
            .cover
            .take()
            .and_then(|cover| inside.library_path(&cover));
        info.readme = info
            .readme
            .take()
            .and_then(|mut readme| place(&mut readme.path).then_some(readme));
        info.documents
            .retain_mut(|document| place(&mut document.path));
        info.launch.retain_mut(|launch| place(&mut launch.path));
        // 存档可以在外面，但要真是一个文件夹。
        info.save = info
            .save
            .take()
            .filter(|save| Path::new(&save.path).is_dir());
        let folder = work.folder.map(|(folder, _)| folder);
        Ok(WorkFile { folder, info })
    }

    /// 文件内容的 SHA-256，小写十六进制。要把整个文件读一遍。
    pub fn file_checksum(&self, request: FileReadRequest) -> Result<String, String> {
        let path = self.resolve_file_path(request)?;
        crate::services::repository::file_sha256(&path)
    }

    /// 用户点了启动、程序也开起来以后，记一次。
    pub fn record_launch(&self, request: FileReadRequest) -> Result<(), String> {
        self.runtime
            .write(move |state| state.record_launch(&request))
    }
}
