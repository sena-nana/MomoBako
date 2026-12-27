//! 认是哪一个资源库：库内编号加创建时间，不看路径。
//!
//! 以前的版本会给不同的资源库起一样的编号，所以只比编号不够。创建时间在 `repository.json` 和 `metadata.db` 里各有一份，
//! 登记表两份都记着，有一份合得上就是同一个：别的电脑补写了 `repository.json`，靠 `metadata.db` 还认得出。规则见
//! `docs/api-design.md` 的 `POST /repositories`。

use super::*;

/// 登记表记着的，用来认文件夹里是不是它。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct KnownLibrary {
    /// `repository.json` 里的创建时间。
    pub(super) created_at: Option<String>,
    /// `metadata.db` 里的创建时间。
    pub(super) db_created_at: Option<String>,
    /// 在哪块盘上，见 `volume.rs`。空字是看过了、认不出。
    pub(super) volume: Option<String>,
    /// 在盘里的路径。
    pub(super) volume_path: Option<String>,
}

impl KnownLibrary {
    /// 是记着的创建时间之一。
    pub(super) fn has(&self, created_at: Option<&String>) -> bool {
        created_at.is_some()
            && [&self.created_at, &self.db_created_at]
                .iter()
                .any(|known| known.as_ref() == created_at)
    }

    pub(super) fn is_dated(&self) -> bool {
        self.created_at.is_some() || self.db_created_at.is_some()
    }

    /// 交给界面、删除时带回来核对的。
    pub(super) fn stamp(&self, id: &LibraryId) -> Option<LibraryStamp> {
        let created_at = self.created_at.as_ref().or(self.db_created_at.as_ref())?;
        Some(LibraryStamp {
            library_id: id.as_str().to_string(),
            created_at: created_at.clone(),
        })
    }

    /// 记过的时间不改，只补没有的；在哪块盘上照现在的记。
    pub(super) fn learned(&self, id: &LibraryId, metadata_dir: &Path, root: &Path) -> Self {
        let volume = volume_of(root);
        let inside = volume.as_ref().and_then(|volume| {
            let real = canonicalize_local_path(root).ok()?;
            let inside = real.strip_prefix(&volume.root).ok()?;
            Some(inside.to_string_lossy().into_owned())
        });
        Self {
            created_at: self
                .created_at
                .clone()
                .or_else(|| written_created_at(metadata_dir, id)),
            db_created_at: self
                .db_created_at
                .clone()
                .or_else(|| recorded_created_at(metadata_dir, id)),
            volume: Some(volume.map(|volume| volume.id).unwrap_or_default()),
            volume_path: inside,
        }
    }
}

/// `metadata.db` 的 `repositories` 表里的一行。
#[derive(Debug, Clone)]
pub(super) struct RecordedLibrary {
    pub(super) id: LibraryId,
    pub(super) name: String,
    pub(super) created_at: String,
}

/// `metadata.db` 里写着的资源库。没有这个文件时是空的；只读，不升级也不建表。
pub(super) fn recorded_libraries(database: &Path) -> Result<Vec<RecordedLibrary>, rusqlite::Error> {
    if !database.is_file() {
        return Ok(Vec::new());
    }
    let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY;
    let connection = Connection::open_with_flags(database, flags)?;
    // 列出资源库时会来问，不能等太久。
    connection.busy_timeout(Duration::from_millis(500))?;
    let mut query =
        connection.prepare("SELECT repo_id, name, created_at FROM repositories LIMIT 100")?;
    let rows = query.query_map([], |row| {
        Ok(RecordedLibrary {
            id: row.get(0)?,
            name: row.get(1)?,
            created_at: row.get(2)?,
        })
    })?;
    rows.collect()
}

/// 文件夹里写着的资源库。
#[derive(Debug)]
pub(super) struct WrittenLibrary {
    pub(super) id: LibraryId,
    pub(super) name: Option<String>,
    pub(super) created_at: Option<String>,
    pub(super) db_created_at: Option<String>,
    /// `repository.json`；丢了、照 `metadata.db` 认的为空。
    pub(super) metadata: Option<RepositoryMetadataFileImport>,
}

impl WrittenLibrary {
    /// 从两份文件里读。`repository.json` 写着的编号在 `metadata.db` 里没有的，是只送到了一半，算读不出来。
    pub(super) fn read(metadata_dir: &Path) -> Option<Self> {
        let metadata = read_repository_metadata(metadata_dir).ok()?;
        let rows = match recorded_libraries(&metadata_dir.join(REPO_DB_FILE_NAME)) {
            Ok(rows) => rows,
            Err(error) if is_database_busy(&error) => return None,
            // 坏了的照 `repository.json`。
            Err(_) => Vec::new(),
        };
        Self::merge(metadata, rows)
    }

    fn merge(
        metadata: Option<RepositoryMetadataFileImport>,
        mut rows: Vec<RecordedLibrary>,
    ) -> Option<Self> {
        let Some(metadata) = metadata else {
            let only = rows.pop().filter(|_| rows.is_empty())?;
            return Some(Self {
                id: only.id,
                name: Some(only.name),
                created_at: None,
                db_created_at: Some(only.created_at),
                metadata: None,
            });
        };
        let none = rows.is_empty();
        let row = rows.into_iter().find(|row| row.id == metadata.repo_id);
        if row.is_none() && !none {
            return None;
        }
        Some(Self {
            id: metadata.repo_id.clone(),
            name: metadata.name.clone().filter(|name| !name.trim().is_empty()),
            created_at: metadata.created_at.clone(),
            db_created_at: row.map(|row| row.created_at),
            metadata: Some(metadata),
        })
    }

    /// 是不是这一个：编号一样，有一个创建时间合得上。
    pub(super) fn is(&self, id: &LibraryId, known: &KnownLibrary) -> bool {
        self.id == *id
            && (known.has(self.created_at.as_ref()) || known.has(self.db_created_at.as_ref()))
    }

    /// 确定不是这一个。编号一样时，要同一份文件里的创建时间两边都有、却不一样。
    pub(super) fn is_another(&self, id: &LibraryId, known: &KnownLibrary) -> bool {
        let differs = |known: &Option<String>, written: &Option<String>| matches!((known, written), (Some(known), Some(written)) if known != written);
        self.id != *id
            || !self.is(id, known)
                && (differs(&known.created_at, &self.created_at)
                    || differs(&known.db_created_at, &self.db_created_at))
    }
}

/// 文件夹里的是不是登记着的那个。
#[derive(Debug)]
pub(super) enum Found {
    Same,
    Another(Box<WrittenLibrary>),
    /// 没有元数据、读不懂、只送到一半：拿不准，当没换。
    Unknown,
}

/// 元数据文件夹里现在是不是 `id` 这个资源库。
pub(super) fn find_library(metadata_dir: &Path, id: &LibraryId, known: &KnownLibrary) -> Found {
    // 多数时候一份文件就够，不必打开数据库。
    if let Ok(Some(metadata)) = read_repository_metadata(metadata_dir) {
        if metadata.repo_id == *id && known.has(metadata.created_at.as_ref()) {
            return Found::Same;
        }
    }
    match WrittenLibrary::read(metadata_dir) {
        None => Found::Unknown,
        Some(written) if written.is_another(id, known) => Found::Another(Box::new(written)),
        Some(_) => Found::Same,
    }
}

/// 补写 `repository.json` 时用的创建时间：已经写着的、登记表记着的、`metadata.db` 里的。都没有就空着，拿现在的时间
/// 顶上会被别的电脑认成另一个资源库。
pub(super) fn kept_created_at(
    metadata_dir: &Path,
    id: &LibraryId,
    known: &KnownLibrary,
) -> Option<String> {
    written_created_at(metadata_dir, id)
        .or_else(|| known.created_at.clone())
        .or_else(|| known.db_created_at.clone())
        .or_else(|| recorded_created_at(metadata_dir, id))
}

/// `repository.json` 里这个资源库的创建时间。
fn written_created_at(metadata_dir: &Path, id: &LibraryId) -> Option<String> {
    let metadata = read_repository_metadata(metadata_dir).ok().flatten()?;
    metadata.created_at.filter(|_| metadata.repo_id == *id)
}

/// `metadata.db` 里这个资源库的创建时间。
fn recorded_created_at(metadata_dir: &Path, id: &LibraryId) -> Option<String> {
    let rows = recorded_libraries(&metadata_dir.join(REPO_DB_FILE_NAME)).ok()?;
    rows.into_iter()
        .find(|row| row.id == *id)
        .map(|row| row.created_at)
}

/// 数据库正被别的程序占着，等一等就好。
pub(super) fn is_database_busy(error: &rusqlite::Error) -> bool {
    matches!(
        error.sqlite_error_code(),
        Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
    )
}
