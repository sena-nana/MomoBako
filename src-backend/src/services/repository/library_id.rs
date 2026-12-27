//! 库内编号：写在资源库文件夹的 `.momo` 里，和别的电脑、以前的版本共用，宿主不改它。
//!
//! 接口、事件、登记表和服务目录用的是本机编号（`repoId`，字符串）；`metadata.db` 的每张表和素材编号都按库内编号存。
//! 两个文件夹可以带着一样的库内编号，各有各的本机编号。
//!
//! 换算只在 [`RepositoryRecord`] 一处：它的 [`LibraryKey`] 把两个编号放在一起。连接这一侧的函数都收它，参数照列名叫
//! `repo_id`：绑进 SQL 的、算素材编号的是库内编号，填进接口的用 [`LibraryKey::repo_id`]。拿本机编号去查库编译不过。

use super::*;
use rusqlite::types::{Assign, FromSql, FromSqlResult, ValueRef};
use rusqlite::ToSql;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub(crate) struct LibraryId(String);

impl LibraryId {
    /// 文件夹里写着的，或者给新的 `.momo` 起的。
    pub(super) fn written(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub(super) fn as_str(&self) -> &str {
        &self.0
    }
}

/// 一个登记了的资源库的两个编号，读写它的 `metadata.db` 时带着。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LibraryKey {
    pub(super) id: LibraryId,
    repo_id: String,
}

impl LibraryKey {
    pub(super) fn new(id: LibraryId, repo_id: impl Into<String>) -> Self {
        let repo_id = repo_id.into();
        Self { id, repo_id }
    }

    /// 升级数据库时用：只写这个库，不往外交东西，本机编号用不上。
    pub(super) fn unregistered(id: LibraryId) -> Self {
        Self::new(id.clone(), id.0)
    }

    /// 本机编号，交给接口、日志和事件的。
    pub(super) fn repo_id(&self) -> &str {
        &self.repo_id
    }

    /// 库内编号的字，绑进 SQL 和算素材编号用。
    pub(super) fn as_str(&self) -> &str {
        self.id.as_str()
    }

    pub(super) fn as_bytes(&self) -> &[u8] {
        self.as_str().as_bytes()
    }
}

impl ToSql for LibraryKey {
    fn to_sql(&self, target: Assign) -> rusqlite::Result<()> {
        self.id.to_sql(target)
    }
}

impl ToSql for LibraryId {
    fn to_sql(&self, target: Assign) -> rusqlite::Result<()> {
        self.0.to_sql(target)
    }
}

impl FromSql for LibraryId {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        String::column_result(value).map(Self)
    }
}

/// 核对登记的位置上现在是哪个资源库，以文件夹里写着的为准。
///
/// 只有元数据在资源库文件夹里的要看：文件夹可能被别的电脑重建过，或者整个换成了另一个资源库。换了就连名字和创建时间
/// 一起改登记表，列表里看到的才是现在打开的那个。没有元数据文件、读不懂的照登记着的来。
pub(super) fn adopt_written_library(
    service_root: &Path,
    registry: &Connection,
    repo: &mut RepositoryRecord,
) {
    let repo_root = Path::new(&repo.summary.path);
    if repo.summary.status == "missing"
        || !backend_uses_repository_root_metadata(
            service_root,
            repo_root,
            &repo.backend_record.plugin_id,
        )
    {
        return;
    }
    let Ok(Some(written)) = read_repository_metadata(&repository_meta_dir(repo_root)) else {
        return;
    };
    if written.repo_id == repo.library.id {
        return;
    }
    let before = std::mem::replace(&mut repo.library.id, written.repo_id);
    if let Some(name) = written.name.filter(|name| !name.trim().is_empty()) {
        repo.summary.name = name;
    }
    let saved = registry.execute(
        "UPDATE repositories SET library_id = ?2, name = ?3, library_created_at = ?4 WHERE repo_id = ?1",
        params![
            repo.summary.repo_id,
            repo.library.id,
            repo.summary.name,
            written.created_at
        ],
    );
    crate::app_log!(
        "warn",
        "repository.storage",
        "libraryIdChanged",
        "文件夹里写着的资源库编号和登记的不一样，照文件夹里的来。",
        serde_json::json!({
            "repoId": repo.summary.repo_id,
            "path": repo.summary.path,
            "before": before.as_str(),
            "libraryId": repo.library.id.as_str(),
            "error": saved.err().map(|error| error.to_string()),
        })
    );
}
