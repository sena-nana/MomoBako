//! 认是哪一个资源库：库内编号加创建时间，不看路径。
//!
//! 以前的版本会给不同的资源库起一样的编号，所以只比编号不够。创建时间在 `repository.json` 和 `metadata.db` 里各有一份，
//! 登记表两份都记着，有一份合得上就是同一个：别的电脑补写了 `repository.json`，靠 `metadata.db` 还认得出，再把登记里
//! 另一份换成现在的，下次换成 `metadata.db` 重建也认得出。规则见 `docs/api-design.md` 的 `POST /repositories`。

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

    /// 最初的创建时间。后来补写的都是补写那一刻的，所以两份不一样时早的那个是原来的。
    fn original(&self) -> Option<&String> {
        match (&self.created_at, &self.db_created_at) {
            (Some(file), Some(database)) if is_later(file, database) => Some(database),
            (file, database) => file.as_ref().or(database.as_ref()),
        }
    }

    /// 两份文件里现在写着的时间，有一个合得上。
    ///
    /// 同步盘可能先送到另一个同编号资源库的 `repository.json`，靠还没换的 `metadata.db` 合上，登记跟着记下它的时间。
    /// 等它的 `metadata.db` 也到了，两份都是这个后来记下的时间、原来的时间一份也不剩，那就不是原来那个了。
    fn matches(&self, file: Option<&String>, database: Option<&String>) -> bool {
        let taken_over = file.is_some() && file == database && file != self.original();
        (self.has(file) || self.has(database)) && !taken_over
    }

    /// 是登记过的那块盘。没有记下、认不出标识的都不算。
    pub(super) fn is_on_known_volume(&self, root: &Path) -> bool {
        let known = self.volume.as_ref().filter(|id| !id.is_empty());
        known.is_some() && volume_of(root).map(|volume| volume.id).as_ref() == known
    }

    /// 交给界面、删除时带回来核对的。
    pub(super) fn stamp(&self, id: &LibraryId) -> Option<LibraryStamp> {
        let created_at = self.created_at.as_ref().or(self.db_created_at.as_ref())?;
        Some(LibraryStamp {
            library_id: id.as_str().to_string(),
            created_at: created_at.clone(),
        })
    }

    /// 照现在的记，确认是它才记：没记过的补上；有一份时间合得上、另一份是后来补写的，换成现在的；在哪块盘上照现在的。
    ///
    /// 只认比原来晚的，补写不会写出更早的时间。
    pub(super) fn learned(&self, id: &LibraryId, metadata_dir: &Path, root: &Path) -> Self {
        let file = written_created_at(metadata_dir, id);
        let database = recorded_created_at(metadata_dir, id);
        if self.is_dated() && !self.matches(file.as_ref(), database.as_ref()) {
            return self.clone();
        }
        let original = self.original();
        let newer = |kept: &Option<String>, now: Option<String>| match (kept, original) {
            (Some(_), Some(original)) => now
                .filter(|now| is_later(now, original))
                .or_else(|| kept.clone()),
            _ => now,
        };
        let (volume, inside) = place_on_volume(root);
        Self {
            created_at: newer(&self.created_at, file),
            db_created_at: newer(&self.db_created_at, database),
            volume: Some(volume),
            volume_path: inside,
        }
    }
}

/// 登记时记的：盘的标识（空字是认不出）和盘里的路径。
pub(super) fn place_on_volume(root: &Path) -> (String, Option<String>) {
    let Some(volume) = volume_of(root) else {
        return (String::new(), None);
    };
    let inside = canonicalize_local_path(root)
        .ok()
        .and_then(|real| Some(real.strip_prefix(&volume.root).ok()?.to_path_buf()));
    let inside = inside.map(|inside| inside.to_string_lossy().into_owned());
    (volume.id, inside)
}

/// `one` 比 `other` 晚。有一个读不懂时不算。
fn is_later(one: &str, other: &str) -> bool {
    let parse = |text| OffsetDateTime::parse(text, &Rfc3339).ok();
    matches!((parse(one), parse(other)), (Some(one), Some(other)) if one > other)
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
    /// 有 `metadata.db`，但是读不了：坏了、读取报错、只送到一半。
    database_unreadable: bool,
    /// `repository.json`；丢了、照 `metadata.db` 认的为空。
    pub(super) metadata: Option<RepositoryMetadataFileImport>,
}

impl WrittenLibrary {
    /// 从两份文件里读。`repository.json` 写着的编号在 `metadata.db` 里没有的，是只送到了一半，算读不出来。
    pub(super) fn read(metadata_dir: &Path) -> Option<Self> {
        let metadata = read_repository_metadata(metadata_dir).ok()?;
        Self::with_database(metadata, &metadata_dir.join(REPO_DB_FILE_NAME))
    }

    fn with_database(
        metadata: Option<RepositoryMetadataFileImport>,
        database: &Path,
    ) -> Option<Self> {
        let (mut rows, database_unreadable) = match recorded_libraries(database) {
            Ok(rows) => (rows, false),
            Err(error) if is_database_busy(&error) => return None,
            Err(_) => (Vec::new(), true),
        };
        let Some(metadata) = metadata else {
            let only = rows.pop().filter(|_| rows.is_empty())?;
            return Some(Self {
                id: only.id,
                name: Some(only.name),
                created_at: None,
                db_created_at: Some(only.created_at),
                database_unreadable,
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
            database_unreadable,
            metadata: Some(metadata),
        })
    }

    /// 是不是这一个，拿不准时为空。编号一样时看创建时间；登记里没有记过的只能看编号。
    pub(super) fn compare(&self, id: &LibraryId, known: &KnownLibrary) -> Option<bool> {
        let (file, database) = (self.created_at.as_ref(), self.db_created_at.as_ref());
        if self.id != *id {
            return Some(false);
        }
        if !known.is_dated() {
            return Some(true);
        }
        // 数据库读不了时，只有原来的时间算数。
        if self.database_unreadable {
            return (file.is_some() && file == known.original()).then_some(true);
        }
        if known.matches(file, database) {
            return Some(true);
        }
        // 同一份文件里的时间两边都有、却不一样，才确定不是。
        let differs = |known: &Option<String>, written: Option<&String>| {
            known.is_some() && written.is_some() && known.as_ref() != written
        };
        let another = differs(&known.created_at, file) || differs(&known.db_created_at, database);
        another.then_some(false)
    }

    /// 是这一个，而且写着的时间没有一个对不上。删除以前用。
    pub(super) fn is_exactly(&self, id: &LibraryId, known: &KnownLibrary) -> bool {
        let dates = [&self.created_at, &self.db_created_at];
        let mut dates = dates.into_iter().flatten();
        self.compare(id, known) == Some(true) && dates.all(|date| known.has(Some(date)))
    }
}

/// 文件夹里的是不是登记着的那个。
#[derive(Debug)]
pub(super) enum Found {
    Same,
    Another(Box<WrittenLibrary>),
    /// 没有资源库的数据：数据丢了，或者换成了一块没有资源库的盘。
    Lost,
    /// 有数据，但读不懂、只送到一半、对不出来。
    Unknown,
}

/// 确定没有资源库的数据，两份文件都不在。
pub(super) fn has_no_data(metadata_dir: &Path) -> bool {
    [REPO_METADATA_FILE_NAME, REPO_DB_FILE_NAME]
        .iter()
        .all(|file| surely_gone(&metadata_dir.join(file)))
}

/// 元数据文件夹里现在是不是 `id` 这个资源库。
pub(super) fn find_library(metadata_dir: &Path, id: &LibraryId, known: &KnownLibrary) -> Found {
    let metadata = read_repository_metadata(metadata_dir);
    // 多数时候一份文件就够，不必打开数据库。
    if let Ok(Some(metadata)) = &metadata {
        let created_at = metadata.created_at.as_ref();
        if metadata.repo_id == *id && created_at.is_some() && created_at == known.original() {
            return Found::Same;
        }
    }
    let database = metadata_dir.join(REPO_DB_FILE_NAME);
    if has_no_data(metadata_dir) {
        return Found::Lost;
    }
    let half_written = metadata.is_err();
    let Some(written) = WrittenLibrary::with_database(metadata.ok().flatten(), &database) else {
        return Found::Unknown;
    };
    match written.compare(id, known) {
        Some(true) => Found::Same,
        Some(false) if !half_written => Found::Another(Box::new(written)),
        _ => Found::Unknown,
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
        .or_else(|| known.original().cloned())
        .or_else(|| recorded_created_at(metadata_dir, id))
}

/// 写 `metadata.db` 里那一行时用的创建时间：先用登记表记着的，重建以后别的电脑和下次都还认得出。
pub(super) fn kept_db_created_at(
    metadata_dir: &Path,
    id: &LibraryId,
    known: &KnownLibrary,
) -> Option<String> {
    known
        .original()
        .cloned()
        .or_else(|| kept_created_at(metadata_dir, id, known))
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
