//! 登记的位置上现在是哪个资源库。
//!
//! 一条登记认的是哪一个资源库（见 `library_mark.rs`），不是哪条路径。换盘以后同一个位置上可能是别的资源库：原来那条
//! 整行挪进 `displaced_repositories` 收着，监视规则和来源都不给换上来的用，也不丢；换上来的用它自己的登记。每次读登记
//! 都核对，所以列表里同一个位置只有现在真在那里的那个。
//!
//! 搬了家的也在这里认：要确定原来那块盘还在、只是文件夹没了，拿不准就当另一个资源库。

use super::opening::metadata_dir;
use super::*;
use rusqlite::TransactionBehavior;

/// 登记表一行的全部列，挪来挪去时照抄。
const COLUMNS: &str = "repo_id, name, path, backend_plugin_id, backend_config_json, status, \
    created_at, updated_at, library_id, library_created_at, library_db_created_at, \
    library_volume, library_volume_path";

/// 登记着的和挪开了的。
pub(super) struct Registered {
    pub(super) here: Vec<RepositoryRecord>,
    /// 原来的位置上现在是别的资源库。
    pub(super) displaced: Vec<RepositoryRecord>,
}

impl Registered {
    pub(super) fn load(service_root: &Path, registry: &Connection) -> Result<Self, String> {
        let plugins = plugin_catalog(service_root);
        Ok(Self {
            here: read_records(&plugins, registry, "repositories")?,
            displaced: read_records(&plugins, registry, "displaced_repositories")?,
        })
    }

    /// 文件夹里写着的是登记过的哪一个：挪开以后又回到原处的，或者从别处搬来的。合得上的不止一个就是认不准。
    pub(super) fn find(&self, written: &WrittenLibrary, root: &Path) -> Option<&RepositoryRecord> {
        let back = self.displaced.iter().filter(|record| {
            !written.is_another(&record.library.id, &record.known)
                && same_place(record.path(), root)
        });
        only(back).or_else(|| {
            let here = self.here.iter().map(|record| (record, false));
            let displaced = self.displaced.iter().map(|record| (record, true));
            only(
                here.chain(displaced)
                    .filter(|(record, displaced)| {
                        moved_library(record, written) && moved_away(record, *displaced, root)
                    })
                    .map(|(record, _)| record),
            )
        })
    }
}

/// 只有一个时交回它。
fn only<T>(mut found: impl Iterator<Item = T>) -> Option<T> {
    let one = found.next();
    one.filter(|_| found.next().is_none())
}

/// 搬来的是不是登记着的这个。以前登记的没有记过创建时间，看元数据写着的位置是不是登记的那里；两样都没有的不是。
fn moved_library(record: &RepositoryRecord, written: &WrittenLibrary) -> bool {
    let metadata = written.metadata.as_ref();
    let place = metadata.and_then(|metadata| metadata.root_path.as_deref());
    written.is(&record.library.id, &record.known)
        || written.id == record.library.id
            && !record.known.is_dated()
            && place.is_some_and(|place| same_place(Path::new(place), record.path()))
}

/// 登记着的位置上确定没有这个资源库了，`root` 是它现在可能在的地方。
///
/// 没有只说明「看不到」：盘拔了、网断了也看不到。要认出原来那块盘：
/// - 原位置往上还在的那一级就在这块盘上，盘在，文件夹没了；
/// - 或者 `root` 在这块盘上，盘换了地方挂，盘里原来的那个文件夹就是它，或者没了。
///
/// `displaced` 是原位置上换成了别的资源库，那里有文件夹不等于它还在。
fn moved_away(record: &RepositoryRecord, displaced: bool, root: &Path) -> bool {
    let place = record.path();
    let Some(volume) = record.known.volume.as_ref().filter(|id| !id.is_empty()) else {
        return false;
    };
    if !place.is_absolute() || !displaced && !surely_gone(place) {
        return false;
    }
    let on_it = |found: &Volume| found.id == *volume;
    if standing_above(place)
        .and_then(volume_of)
        .as_ref()
        .is_some_and(on_it)
    {
        return true;
    }
    let (Some(now), Some(inside)) = (volume_of(root), &record.known.volume_path) else {
        return false;
    };
    let before = now.root.join(inside);
    on_it(&now) && (same_place(&before, root) || surely_gone(&before))
}

impl RepositoryRecord {
    fn path(&self) -> &Path {
        Path::new(&self.summary.path)
    }

    /// 现在在它的位置上的是不是它。记录放在服务目录里的来源，文件夹里没有编号，不核对，为空。
    pub(super) fn found(&self, service_root: &Path) -> Option<Found> {
        let plugin_id = &self.backend_record.plugin_id;
        backend_uses_repository_root_metadata(service_root, self.path(), plugin_id).then(|| {
            if self.summary.status == "missing" {
                return Found::Unknown;
            }
            find_library(&metadata_dir(self.path()), &self.library.id, &self.known)
        })
    }

    /// 还没记全的补上：刚登记的、换了位置的、以前的版本登记的。核对过是它才调用。
    pub(super) fn learn(&mut self, service_root: &Path, registry: &Connection) {
        let known = &self.known;
        let whole = known.created_at.is_some() && known.db_created_at.is_some();
        if whole && known.volume.is_some() {
            return;
        }
        match remember_library(service_root, registry, self) {
            Ok(known) => {
                self.summary.library = known.stamp(&self.library.id);
                self.known = known;
            }
            Err(error) => log_place(
                "warn",
                "libraryNotRemembered",
                "没能记下资源库的创建时间和所在的盘，下次再记。",
                serde_json::json!({ "repoId": self.summary.repo_id, "error": error }),
            ),
        }
    }
}

/// 读登记表，每条都核对位置上现在是不是它，换了的照现在的来。
pub(super) fn records_in_place(state: &RepositoryState) -> Result<Vec<RepositoryRecord>, String> {
    let registry = open_registry_connection(&state.registry_path)?;
    let mut registered = Registered::load(&state.root, &registry)?;
    let mut changed = false;
    let mut not_settled = HashSet::new();
    for record in &mut registered.here {
        match record.found(&state.root) {
            None | Some(Found::Same) => record.learn(&state.root, &registry),
            Some(Found::Unknown) => {}
            Some(Found::Another(written)) => {
                changed = true;
                if let Err(error) = replace(state, &registry, record, &written) {
                    log_place(
                        "error",
                        "libraryReplaceFailed",
                        "登记的位置上换了资源库，没能改登记，先不列出它。",
                        serde_json::json!({ "repoId": record.summary.repo_id, "error": error }),
                    );
                    not_settled.insert(record.summary.repo_id.clone());
                }
            }
        }
    }
    for record in &registered.displaced {
        let taken = |other: &RepositoryRecord| same_place(other.path(), record.path());
        if matches!(record.found(&state.root), Some(Found::Same))
            && !registered.here.iter().any(taken)
        {
            changed = true;
            bring_back(&registry, record, record.path())?;
            log_returned(record, record.path());
        }
    }
    if changed {
        // 谁的监视规则能用变了，重新看一遍。
        state.watching.look_again();
        registered.here = Registered::load(&state.root, &registry)?.here;
        registered
            .here
            .retain(|record| !not_settled.contains(&record.summary.repo_id));
        for record in &mut registered.here {
            if matches!(record.found(&state.root), None | Some(Found::Same)) {
                record.learn(&state.root, &registry);
            }
        }
    }
    Ok(registered.here)
}

/// `gone` 的位置上现在是 `written`：`gone` 挪开收着，换上来的用它自己的登记，没有就另起一条。
fn replace(
    state: &RepositoryState,
    registry: &Connection,
    gone: &RepositoryRecord,
    written: &WrittenLibrary,
) -> Result<(), String> {
    let (root, gone_id) = (gone.path(), &gone.summary.repo_id);
    let transaction =
        Transaction::new_unchecked(registry, TransactionBehavior::Immediate).map_err(db_error)?;
    let registered = Registered::load(&state.root, &transaction)?;
    let still = |record: &RepositoryRecord| {
        record.summary.repo_id == *gone_id && record.summary.path == gone.summary.path
    };
    if !registered.here.iter().any(still) {
        // 别的线程先换好了。
        return Ok(());
    }
    transaction
        .execute(
            &format!(
                "INSERT OR REPLACE INTO displaced_repositories ({COLUMNS})
                 SELECT {COLUMNS} FROM repositories WHERE repo_id = ?1"
            ),
            [gone_id],
        )
        .and_then(|_| transaction.execute("DELETE FROM repositories WHERE repo_id = ?1", [gone_id]))
        .map_err(db_error)?;
    let returned = registered
        .find(written, root)
        .filter(|record| record.summary.repo_id != *gone_id);
    let repo_id = match returned {
        Some(record) => {
            bring_back(&transaction, record, root)?;
            log_returned(record, root);
            record.summary.repo_id.clone()
        }
        None => join(state, &transaction, written, root)?,
    };
    transaction.commit().map_err(db_error)?;
    log_place(
        "warn",
        "libraryReplaced",
        "登记的位置上换成了别的资源库，原来那条先收着，回来了再接上。",
        serde_json::json!({
            "path": gone.summary.path,
            "repoId": gone_id,
            "libraryId": gone.library.as_str(),
            "nowRepoId": repo_id,
            "nowLibraryId": written.id.as_str(),
        }),
    );
    Ok(())
}

/// 换上来的没有登记过，另起一条，名字和来源照它自己的元数据。
fn join(
    state: &RepositoryState,
    registry: &Connection,
    written: &WrittenLibrary,
    root: &Path,
) -> Result<String, String> {
    let name = written
        .name
        .clone()
        .unwrap_or_else(|| infer_repository_name(root));
    let path = root.to_string_lossy();
    let written_id = Some(written.id.as_str());
    let repo_id = new_repository_id(&state.root, registry, &name, &path, root, written_id)?;
    let seed = RepositorySeed {
        repo_id: &repo_id,
        library_id: &written.id,
        name: &name,
        root_path: "",
        status: "ready",
    };
    let backend = source_of(&state.root, written, root);
    register_repository(registry, root, &seed, &backend, Entry::New)?;
    Ok(repo_id)
}

/// 元数据写着的来源。插件没装的照样记下它的名字，列表里显示来源不可用，不拿别的来源打开。
fn source_of(
    service_root: &Path,
    written: &WrittenLibrary,
    root: &Path,
) -> RepositoryBackendRecord {
    let metadata = written.metadata.as_ref();
    let recorded = || {
        let metadata = metadata?;
        let plugin_id = metadata.backend_plugin_id.as_deref()?.trim();
        (!plugin_id.is_empty()).then(|| RepositoryBackendRecord {
            plugin_id: plugin_id.to_string(),
            config: metadata.backend_config.clone().unwrap_or_default(),
        })
    };
    metadata
        .and_then(|metadata| import_backend_record(service_root, metadata, root))
        .or_else(recorded)
        .unwrap_or_else(|| RepositoryBackendRecord {
            plugin_id: LOCAL_FILESYSTEM_PLUGIN_ID.to_string(),
            config: serde_json::json!({}),
        })
}

/// 登记过的资源库现在在 `root`：挪开了的接回来，登记着的换位置。
pub(super) fn bring_back(
    registry: &Connection,
    record: &RepositoryRecord,
    root: &Path,
) -> Result<(), String> {
    let values = params![
        record.summary.repo_id,
        root.to_string_lossy(),
        now_rfc3339()
    ];
    // 在哪块盘上要重新看。
    let moved = "SET path = ?2, status = 'ready', updated_at = ?3, library_volume = NULL,
        library_volume_path = NULL WHERE repo_id = ?1";
    let here = registry
        .execute(&format!("UPDATE repositories {moved}"), values)
        .map_err(db_error)?;
    if here > 0 {
        return Ok(());
    }
    // 先改位置，原来的位置上可能登记着别的。最后才删收着的那份：中途断了也只是多一份，不会丢。
    registry
        .execute(&format!("UPDATE displaced_repositories {moved}"), values)
        .and_then(|_| {
            registry.execute(
                &format!(
                    "INSERT INTO repositories ({COLUMNS})
                     SELECT {COLUMNS} FROM displaced_repositories WHERE repo_id = ?1"
                ),
                [&record.summary.repo_id],
            )
        })
        .and_then(|_| {
            registry.execute(
                "DELETE FROM displaced_repositories WHERE repo_id = ?1",
                [&record.summary.repo_id],
            )
        })
        .map(|_| ())
        .map_err(db_error)
}

/// 用一个挪开了的资源库的编号来请求时说清楚。
pub(super) fn not_in_place(registry: &Connection, repo_id: &str) -> String {
    let displaced = registry
        .query_row(
            "SELECT name, path FROM displaced_repositories WHERE repo_id = ?1",
            [repo_id],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )
        .optional();
    match displaced {
        Ok(Some((name, path))) => {
            format!("资源库「{name}」不在 {path} 了，那里现在是另一个资源库")
        }
        _ => format!("repository not found: {repo_id}"),
    }
}

fn log_returned(record: &RepositoryRecord, root: &Path) {
    log_place(
        "info",
        "libraryReturned",
        "登记过的资源库回来了，接着用它原来的登记。",
        serde_json::json!({
            "repoId": record.summary.repo_id,
            "before": record.summary.path,
            "path": root.to_string_lossy(),
        }),
    );
}

fn log_place(level: &str, action: &str, message: &str, context: serde_json::Value) {
    crate::app_log!(level, "repository.storage", action, message, context);
}
