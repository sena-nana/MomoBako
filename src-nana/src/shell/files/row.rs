//! 列表行：从目录条目或素材摘要变来，和它在页头、列表里怎么写标题。

use super::RowContent;
use crate::backend::services::repository::{
    AssetGroup, AssetSummary, FileBrowserEntry, WorkFolder,
};

/// 列表行。合并键是 `kind:path`，避免同名文件和文件夹互相覆盖。
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct FileRow {
    pub path: String,
    pub name: String,
    pub kind: String,
    /// 素材类型（`contributes.libraryKind.id`）。文件夹和认不出的文件没有。
    pub asset_kind: Option<String>,
    /// 成组素材的归属：专辑、系列这些。同组成员的 `key` 相同。
    pub asset_group: Option<AssetGroup>,
    /// 这一条代表的整个文件夹。`path` 是里面的主文件，移动、改名和删除用文件夹的路径。
    pub work_folder: Option<WorkFolder>,
    pub asset_id: Option<String>,
    pub is_virtual: bool,
    /// 来源条目已经落在本机的文件。打开和定位优先用它，不拼仓库根。
    pub local_absolute_path: Option<String>,
    pub thumbnail_path: Option<String>,
    pub hardlink_state: Option<String>,
    pub extension: Option<String>,
    /// 元数据或解码后的原始宽高。卡片排版不直接用它：文件夹保持正方形，文件要等缩略图画出来
    /// （`texture_ready`）才用解码出的尺寸，见 `shell/files_view/cards.rs`。
    pub pixel_width: u32,
    pub pixel_height: u32,
    /// 宿主已经为这条缩略图登记了纹理（或者这一帧就登记）。宿主卸掉纹理时回到假，卡片画类型图标。
    pub texture_ready: bool,
    /// 元数据色板，最多五枚 `#RRGGBB`。
    pub palette: Vec<String>,
    /// 字节数；没有时为 0。
    pub size_bytes: i64,
    /// 列表里的大小文案。空字符串表示目录没有单独的大小。
    pub size_label: String,
    /// 修改时间原文。空字符串在详情里写成「未记录」。
    pub modified_at: String,
    pub tags: Vec<String>,
    /// 这条还出现在哪些目录（含自身路径）。元数据「多归属位置」读这一份：
    /// 继续加载会换掉上一页目录快照，智能文件夹结果也不在那一页里。
    pub alias_paths: Vec<String>,
    pub thumbnail_custom: bool,
    pub provider_id: Option<String>,
    /// 条目在来源里的标识（单曲是歌曲标识，歌单目录是歌单标识）。来源载荷和元数据里没有条目自己那一种标识时，
    /// 来源条目动作退回用它（`entry_actions::source_number`）。
    pub provider_item_id: Option<String>,
    pub source_payload: Option<serde_json::Value>,
    pub metadata: std::collections::BTreeMap<String, serde_json::Value>,
    /// 从 Eagle 迁来的带密码文件夹的提示。空字符串表示没有保护。
    pub protected_tip: String,
    /// 查询结果里的行内容是后取的，见 `files/content.rs`；别处的一直是读全的。
    pub content: RowContent,
}

/// 带密码的文件夹写什么提示。没有保护时是空的，有保护却没写提示时用默认的一句。
fn protected_tip(entry: &FileBrowserEntry) -> String {
    entry
        .folder_metadata
        .as_ref()
        .filter(|folder| folder.protected)
        .map(|folder| {
            folder
                .password_tip
                .clone()
                .filter(|tip| !tip.trim().is_empty())
                .unwrap_or_else(|| "Eagle 迁移提示".into())
        })
        .unwrap_or_default()
}

impl FileRow {
    pub fn from_entry(entry: &FileBrowserEntry) -> Self {
        let stated = (
            metadata_u32(&entry.metadata, "width"),
            metadata_u32(&entry.metadata, "height"),
        );
        let (pixel_width, pixel_height) = if stated.0 > 0 && stated.1 > 0 {
            stated
        } else {
            entry.thumbnail_size.unwrap_or(stated)
        };
        Self {
            path: entry.path.clone(),
            name: entry.name.clone(),
            kind: entry.kind.clone(),
            asset_kind: entry.asset_kind.clone(),
            asset_group: entry.asset_group.clone(),
            work_folder: entry.work_folder.clone(),
            asset_id: entry.asset_id.clone(),
            is_virtual: entry.is_virtual,
            local_absolute_path: entry.local_absolute_path.clone(),
            thumbnail_path: entry.thumbnail_path.clone(),
            hardlink_state: entry.hardlink_state.clone(),
            extension: entry.extension.clone(),
            pixel_width,
            pixel_height,
            texture_ready: false,
            palette: super::super::palette::from_metadata_map(&entry.metadata),
            size_bytes: entry.size_bytes.unwrap_or(0),
            size_label: entry.size_label.clone().unwrap_or_default(),
            modified_at: entry.modified_at.clone().unwrap_or_default(),
            tags: entry.tags.clone(),
            alias_paths: entry.alias_paths.clone(),
            thumbnail_custom: entry.thumbnail_custom,
            provider_id: entry.provider_id.clone(),
            provider_item_id: entry.provider_item_id.clone(),
            source_payload: entry.source_payload.clone(),
            metadata: entry.metadata.clone(),
            protected_tip: protected_tip(entry),
            content: RowContent::Ready,
        }
    }

    /// 分类视图的一行来自仓库摘要。摘要里没有元数据，色板和尺寸等详情读回再补。
    pub(in crate::shell) fn from_asset(asset: &AssetSummary) -> Self {
        let extension = {
            let extension = asset.extension.trim();
            (!extension.is_empty()).then(|| extension.to_ascii_lowercase())
        };
        Self::from_entry(&FileBrowserEntry {
            work_folder: asset.work_folder.clone(),
            thumbnail_size: None,
            asset_kind: None,
            asset_group: None,
            path: asset.path.clone(),
            name: asset.filename.clone(),
            kind: "file".into(),
            extension,
            size_bytes: Some(asset.size_bytes),
            size_label: Some(asset.size_label.clone()),
            modified_at: Some(asset.modified_at.clone()),
            asset_id: Some(asset.asset_id.clone()),
            status: Some(asset.status.clone()),
            thumbnail_path: asset.thumbnail_path.clone(),
            thumbnail_custom: false,
            hardlink_group_id: asset.hardlink_group_id.clone(),
            hardlink_state: asset.hardlink_state.clone(),
            tags: asset.tags.clone(),
            alias_paths: vec![asset.path.clone()],
            folder_metadata: None,
            // 段落布局按它分段；摘要里没有别的元数据。
            metadata: asset
                .added_to_library_at
                .iter()
                .map(|at| ("addedToLibraryAt".to_string(), at.clone().into()))
                .collect(),
            is_virtual: asset.is_virtual,
            provider_id: asset.provider_id.clone(),
            provider_item_id: asset.provider_item_id.clone(),
            source_payload: asset.source_payload.clone(),
            local_absolute_path: asset.local_absolute_path.clone(),
        })
    }

    pub fn key(&self) -> String {
        format!("{}:{}", self.kind, self.path)
    }

    /// 显示标题：文件去掉末尾的扩展名（不分大小写），目录保留原名。
    /// 压缩包里的写全名，什么格式都有，一眼看得出来；代表整个文件夹的写文件夹的名字。
    pub fn display_title(&self) -> String {
        if self.work_folder.is_some() || super::super::archive_page::is_inside(&self.path) {
            return self.name.clone();
        }
        entry_display_title(&self.kind, &self.name, self.extension.as_deref())
    }
}

/// 页头和列表共用的标题。
///
/// 目录保留原名。文件只在名称以条目扩展名结尾时去掉这一段，扩展名空着时不从文件名里猜。
pub(crate) fn entry_display_title(kind: &str, name: &str, extension: Option<&str>) -> String {
    let name = name.trim();
    if kind == "directory" {
        return name.to_string();
    }
    let Some(extension) = extension.map(str::trim).filter(|ext| !ext.is_empty()) else {
        return name.to_string();
    };
    let suffix = format!(".{}", extension.to_lowercase());
    if name.to_lowercase().ends_with(&suffix) && name.len() >= suffix.len() {
        name[..name.len() - suffix.len()].to_string()
    } else {
        name.to_string()
    }
}

fn metadata_u32(
    metadata: &std::collections::BTreeMap<String, serde_json::Value>,
    key: &str,
) -> u32 {
    match metadata.get(key) {
        Some(serde_json::Value::Number(number)) => {
            number.as_u64().unwrap_or(0).min(u32::MAX as u64) as u32
        }
        Some(serde_json::Value::String(text)) => text.trim().parse().unwrap_or(0),
        _ => 0,
    }
}
