//! 结果清单的契约：先给编号、次序和排版要的几项，条目内容按编号另取。

use super::*;

fn is_false(flag: &bool) -> bool {
    !flag
}

/// 一次查询的全部结果，次序已经定好。它自己就是快照，由调用方拿着，服务端不留。
#[derive(Debug, Serialize, Clone, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct EntryList {
    /// 列的时候资源库内容的版本，不算播放和阅读进度；索引还没跟上、说不准时为空。
    pub revision: Option<String>,
    /// 条件或排序用到进度时，列的时候进度的版本；用不到或者说不准时为空。
    pub progress_revision: Option<String>,
    /// 随机排用的种子，重列时原样传回，次序才不变。没有随机排时为空。
    pub seed: Option<u64>,
    /// 正在看的文件夹，空的是整个库。取内容时原样交回。
    pub folder: String,
    pub total: usize,
    /// 出现过的素材类型。
    pub kinds: Vec<String>,
    /// 结果里不止一个成员的组，按第一次出现的先后。
    pub groups: Vec<EntryListGroup>,
    pub rows: Vec<EntryRow>,
}

impl EntryList {
    /// 一行的组，拼成条目内容里的写法。
    pub fn group_of(&self, row: &EntryRow) -> Option<AssetGroup> {
        let place = row.group?;
        let group = self.groups.get(place.index)?;
        Some(AssetGroup {
            key: group.key.clone(),
            label: group.label.clone(),
            title: group.title.clone(),
            subtitle: group.subtitle.clone(),
            count: group.count,
            position: place.position,
            unit: group.unit.clone(),
            noun: group.noun.clone(),
            missing: group.missing.clone(),
        })
    }
}

/// 清单里的一行，只有认出它、选中它和排版要的。
#[derive(Default, Debug, Serialize, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct EntryRow {
    pub asset_id: String,
    pub path: String,
    /// [`EntryList::kinds`] 里的第几个。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<usize>,
    /// 宽除以高：先看原图，没有时看缩略图；都不知道时为空，取内容时再补。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub aspect: Option<f32>,
    /// 有没有缩略图。
    pub pictured: bool,
    pub size_bytes: i64,
    /// 收集进资源库的时间；没有记录或读不懂时是修改时间。
    pub collected_at: String,
    /// 看到百分之几，没打开过时为空。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub progress: Option<f64>,
    /// 在线条目，没有本地文件。
    #[serde(skip_serializing_if = "is_false")]
    pub online: bool,
    /// 它代表的整个文件夹的路径，移动、改名和删除都对它做。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub work_folder: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group: Option<EntryRowGroup>,
}

/// 一行在哪一组、组内第几个。
#[derive(Debug, Serialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct EntryRowGroup {
    /// [`EntryList::groups`] 里的第几个。
    pub index: usize,
    /// 从 1 开始。
    pub position: usize,
}

/// 结果里的一组，各项含义同 [`AssetGroup`]。标题和说明取最先列出来的成员的。
#[derive(Default, Debug, Serialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct EntryListGroup {
    pub key: String,
    pub label: String,
    pub title: String,
    pub subtitle: Option<String>,
    /// 按 `limit` 截断以前，结果里的成员数。
    pub count: usize,
    pub unit: Option<String>,
    pub noun: Option<String>,
    pub missing: Vec<i64>,
}

/// 按编号取内容。
#[derive(Debug, Serialize, Deserialize, Clone, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct EntryPageRequest {
    pub repo_id: String,
    /// 清单里的 `folder`：人在一个整件文件夹里面时，里面的文件照常一个个列。
    #[serde(default)]
    pub folder: String,
    /// 清单是一个合集的：放进合集的文件就算在整件文件夹里面，也单独列。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collection_id: Option<String>,
    pub asset_ids: Vec<String>,
}

/// 取回的内容，按请求的次序。已经不在的不给，要按编号对，不能按位置对。
#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct EntryPage {
    pub repo_id: String,
    /// 请求里的 `folder`。
    pub folder: String,
    /// 现在的版本，和清单的不一样时次序和成员可能变了，该重新列一次。
    pub revision: Option<String>,
    /// 现在进度的版本，清单里有时才用得着比。
    pub progress_revision: Option<String>,
    pub entries: Vec<FileBrowserEntry>,
}
