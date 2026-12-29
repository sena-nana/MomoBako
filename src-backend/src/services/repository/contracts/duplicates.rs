//! 查重的请求和结果，合同见 `docs/api-design.md` 的「Duplicates API」。

use super::*;

/// 组里的一件素材，给出画面上要写的那几样。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DuplicatePicture {
    pub asset_id: String,
    pub path: String,
    pub filename: String,
    pub size_bytes: i64,
    pub extension: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height: Option<f64>,
    pub tags: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thumbnail_path: Option<String>,
}

/// 内容一样的几份里的一份。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SameCopy {
    #[serde(flatten)]
    pub picture: DuplicatePicture,
    /// 和要留的那份在磁盘上是同一个文件（硬链接），去掉它不省空间。
    pub same_file: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub added_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rating: Option<f64>,
}

/// 内容一样的一组。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SameGroup {
    pub key: String,
    /// 每份的大小。
    pub size_bytes: i64,
    /// 要留的那份：最早收的，一样早的取路径最短的。
    pub kept: String,
    /// 要留的排第一。
    pub copies: Vec<SameCopy>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SameFiles {
    pub groups: Vec<SameGroup>,
    /// 全部并好、清空回收站以后省下的字节数。
    pub freeable: i64,
}
