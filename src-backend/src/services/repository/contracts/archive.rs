//! 看压缩包里面和从包里取文件的契约。
//!
//! 包里的路径写成 `包.zip//文件夹/文件`，套着的包再接一段：`外.zip//里.7z//文件`。`包.zip//` 是包的最外层。

use super::*;

/// 看压缩包里的一个文件夹，或者在包里找。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveBrowseRequest {
    pub repo_id: String,
    /// 带 `//` 的路径，指包里的一个文件夹。
    pub path: String,
    /// 有字时在这个文件夹连同下级里按名字找，只列文件。
    pub query: Option<String>,
    pub sort: Option<SearchSort>,
    pub offset: Option<usize>,
    pub limit: Option<usize>,
}

/// 包的概况，和要看的那一页。要密码时 `locked` 有值，列表是空的。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveBrowseResponse {
    /// 要密码的或正在看的那个包，不带最后的 `//`。
    pub archive_path: String,
    pub locked: Option<ArchiveLockState>,
    pub format: String,
    /// 整个包里一共有几个文件。
    pub file_count: usize,
    /// 解开后多大，有文件没写大小时没有。
    pub total_size: Option<u64>,
    pub snapshot: FileBrowserSnapshot,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveLockState {
    pub wrong_password: bool,
    pub names_hidden: bool,
}

/// 给一个包密码。只在它打开着的时候记在内存里。
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveUnlockRequest {
    pub repo_id: String,
    /// 要密码的那个包，就是 [`ArchiveBrowseResponse::archive_path`]。
    pub archive_path: String,
    pub password: String,
}

/// 密码不能跟着调试输出进日志。
impl std::fmt::Debug for ArchiveUnlockRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ArchiveUnlockRequest")
            .field("repo_id", &self.repo_id)
            .field("archive_path", &self.archive_path)
            .finish_non_exhaustive()
    }
}
