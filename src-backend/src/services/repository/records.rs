//! Internal repository records passed between repository service modules.

use super::*;

#[derive(Debug)]
pub(super) struct RepositorySeed<'a> {
    pub(super) repo_id: &'a str,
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
    pub(super) summary: RepositorySummary,
    pub(super) backend_record: RepositoryBackendRecord,
}

#[derive(Debug, Clone)]
pub(super) struct RepositoryStoragePaths {
    pub(super) metadata_dir: PathBuf,
    pub(super) database_path: PathBuf,
}
