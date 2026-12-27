//! Internal repository records passed between repository service modules.

use super::*;

#[derive(Debug)]
pub(super) struct RepositorySeed<'a> {
    /// 本机编号。
    pub(super) repo_id: &'a str,
    pub(super) library_id: &'a LibraryId,
    pub(super) name: &'a str,
    pub(super) root_path: &'a str,
    pub(super) status: &'a str,
}

#[derive(Debug, Clone)]
pub(super) struct RepositoryBackendRecord {
    pub(super) plugin_id: String,
    pub(super) config: serde_json::Value,
}

#[derive(Debug, Clone)]
pub(super) struct RepositoryRecord {
    /// 读写它的 `metadata.db` 时带着，里面有库内编号；`summary.repo_id` 是本机编号。
    pub(super) library: LibraryKey,
    /// 登记表记着的创建时间和所在的盘，认它还是不是它用。
    pub(super) known: KnownLibrary,
    /// 位置上有文件夹，但认不出是它，见 [`RepositoryRecord::settle`]。
    pub(super) away: bool,
    pub(super) summary: RepositorySummary,
    pub(super) backend_record: RepositoryBackendRecord,
}

#[derive(Debug, Clone)]
pub(super) struct RepositoryStoragePaths {
    pub(super) metadata_dir: PathBuf,
    pub(super) database_path: PathBuf,
}
