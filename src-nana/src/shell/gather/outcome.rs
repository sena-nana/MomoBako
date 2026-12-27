//! 刚收进来的一批：说明句里怎么说、哪几张是新的、哪几件库里本来就有。

use std::collections::{BTreeSet, HashSet};

use crate::backend::services::repository::{
    GatherDuplicate, GatherItem, GatherMethod, GatherRequest, GatherResponse, GatherSource,
    preview_media_type_for_extension,
};

/// 库里本来就有、这次没再收的一件。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Known {
    /// 已有的那件在资源库里的路径。
    pub(crate) path: String,
    /// 文件夹没有。
    pub(crate) asset_id: Option<String>,
    pub(crate) thumbnail_path: Option<String>,
    /// 标签或来历并过去了一些。
    pub(crate) merged: bool,
    /// 有标签或来历，可是已有的是文件夹，没有地方放。
    pub(crate) unmerged: bool,
    /// 这次带着网址来的。
    pub(crate) from_web: bool,
    /// 改主意时怎么再收。
    pub(crate) item: GatherItem,
}

/// 刚收进来的一批。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Outcome {
    /// 收进了哪个文件夹。
    pub(crate) folder: String,
    pub(crate) method: GatherMethod,
    pub(crate) collected: usize,
    /// 收进来的在资源库里的路径。
    pub(crate) fresh: HashSet<String>,
    pub(crate) known: Vec<Known>,
    /// 一共碰到几件库里有的，改过主意以后也不变。
    pub(crate) known_total: usize,
    pub(crate) operation_id: Option<String>,
    /// 改主意时照着它再来一次，里面不再带东西。
    pub(super) request: GatherRequest,
}

impl Outcome {
    pub(super) fn new(request: &GatherRequest, response: GatherResponse) -> Self {
        let replaced = response.duplicates.iter().filter(|one| one.replaced);
        let fresh = response
            .collected
            .iter()
            .map(|entry| entry.path.clone())
            .chain(replaced.map(|one| one.path.clone()))
            .collect::<HashSet<_>>();
        let known = response
            .duplicates
            .into_iter()
            .filter(|one| !one.replaced)
            .map(|one| known(request, one))
            .collect::<Vec<_>>();
        Self {
            folder: response.parent_path,
            method: request.method,
            collected: fresh.len(),
            fresh,
            known_total: known.len(),
            known,
            operation_id: response.operation_id,
            request: GatherRequest {
                items: Vec::new(),
                ..request.clone()
            },
        }
    }

    /// 「库里有了」那张卡片的标题。
    pub(crate) fn known_title(&self) -> String {
        let picture = |known: &Known| {
            let extension = known.path.rsplit_once('.').map(|(_, extension)| extension);
            extension.is_some_and(|extension| {
                preview_media_type_for_extension(&extension.to_lowercase()).starts_with("image/")
            })
        };
        let unit = if self.known.iter().all(picture) {
            "张"
        } else {
            "项"
        };
        match self.known.len() {
            1 => format!("这{unit}库里有了"),
            many => format!("这 {many} {unit}库里有了"),
        }
    }

    /// 已有的在哪，这次带来的标签和来历去了哪。
    pub(crate) fn known_note(&self) -> String {
        let folders = self.known.iter().map(|known| {
            let folder = known.path.rsplit_once('/').map(|(folder, _)| folder);
            folder.map_or("最外层", |folder| {
                folder.rsplit('/').next().unwrap_or(folder)
            })
        });
        let folders = folders.collect::<BTreeSet<_>>();
        let first = folders.first().copied().unwrap_or_default();
        let place = match folders.len() {
            1 => format!("在「{first}」"),
            many => format!("在「{first}」等 {many} 个文件夹里"),
        };
        let merged = self.known.iter().filter(|known| known.merged);
        let kept = match merged.clone().next() {
            None => "",
            Some(_) if merged.clone().all(|known| known.from_web) => "，新网址记在它上面了",
            Some(_) => "，标签和来历并过去了",
        };
        let left = if self.known.iter().any(|known| known.unmerged) {
            "。文件夹记不了标签和来历，它的没有并过去"
        } else {
            ""
        };
        place + kept + left
    }

    /// 接在说明句后面的话。
    pub(crate) fn sentence(&self) -> String {
        let source = match self.method {
            GatherMethod::Picker | GatherMethod::Download => "刚收",
            GatherMethod::Drop => "刚拖",
            GatherMethod::WebDrop => "刚从网页拖",
            GatherMethod::Paste => "刚从剪贴板收",
            GatherMethod::Screenshot => "刚截屏收",
            GatherMethod::Archive => "刚从压缩包取",
        };
        match (self.collected, self.known_total) {
            (0, 0) => String::new(),
            (0, 1) => "刚才那一项库里有了，没有再收。".into(),
            (0, known) => format!("刚才那 {known} 项库里都有了，没有再收。"),
            (collected, 0) => format!("{source}进来 {collected} 项。"),
            (collected, known) => {
                format!("{source}进来 {collected} 项，还有 {known} 项库里有了。")
            }
        }
    }
}

/// 改主意时用库里那份再收，名字、标签和来历还按这次的。
fn known(request: &GatherRequest, one: GatherDuplicate) -> Known {
    let asked = request.items.get(one.index).cloned();
    if asked.is_none() {
        eprintln!("Nana 重复的那件不在请求里：{}", one.name);
    }
    let mut item = asked.unwrap_or_else(|| {
        super::item(GatherSource::Path {
            path: one.path.clone(),
        })
    });
    let url = match &item.source {
        GatherSource::Url { url, .. } => Some(url.clone()),
        _ => None,
    };
    if let Some(url) = url.clone() {
        let source = item.metadata.entry("sourceUrl".to_string());
        source.or_insert_with(|| url.into());
    }
    item.name = Some(one.name);
    item.source = GatherSource::Library {
        path: one.path.clone(),
    };
    Known {
        path: one.path,
        asset_id: one.asset_id,
        thumbnail_path: one.thumbnail_path,
        merged: one.merged,
        unmerged: one.unmerged,
        from_web: url.is_some() || item.metadata.contains_key("sourceUrl"),
        item,
    }
}

/// 没收成的怎么说：只有一件时说是哪件，几件时说第一件的原因。
pub(super) fn trouble(response: &GatherResponse) -> Option<String> {
    let first = response.failed.first()?;
    Some(match response.failed.len() {
        1 => format!("「{}」没收进来：{}", first.name, first.reason),
        many => format!("有 {many} 项没收进来，「{}」：{}", first.name, first.reason),
    })
}
