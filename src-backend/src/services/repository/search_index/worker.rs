//! 后台补索引的线程，怎么占位、怎么叫停见 `background.rs`。

use super::build::{clean_stale, index_batch, is_current, log_failure, write};
use super::*;
use crate::services::repository::background::Working;

/// 这种活的名字，一个库同时只有一个线程在做。
pub(super) const JOB: &str = "search-index";
/// 后台一次补多少件，补完一次就让别的写入先走，也看一眼要不要停。
const BATCH: usize = 1_000;

/// 后台把剩下的补完，再清掉旧编号留下的行。已经在补、或者有操作要独占这个库时什么也不做。
pub(super) fn spawn(connection: &Connection, repo_id: &LibraryKey, kinds: &Arc<AssetKinds>) {
    let Some(path) = connection.path().filter(|path| !path.is_empty()) else {
        return;
    };
    let Some(working) = Working::claim(Path::new(path), JOB) else {
        return;
    };
    let (repo_id, kinds) = (repo_id.clone(), kinds.clone());
    working.spawn(move |working| {
        if let Err(error) = finish(working, &repo_id, &kinds) {
            log_failure("backgroundBuildFailed", &repo_id, &error);
        }
    });
}

fn finish(
    working: &Working,
    repo_id: &LibraryKey,
    kinds: &AssetKinds,
) -> Result<(), rusqlite::Error> {
    let stopped = || working.stopped();
    if stopped() {
        return Ok(());
    }
    // 库可能刚被移走，不能顺手建一个空的。
    let connection = Connection::open_with_flags(
        &working.database,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
    )?;
    configure_repository_connection(&connection)?;
    loop {
        if stopped() {
            return Ok(());
        }
        let done = write(&connection, |tx| {
            // 别的进程换过清单就让它去补，免得两边来回重建。
            if !is_current(tx, kinds)? {
                return Ok(0);
            }
            index_batch(tx, repo_id, kinds, BATCH)
        })?;
        if done == 0 {
            break;
        }
        thread::sleep(Duration::from_millis(5));
    }
    if stopped() {
        return Ok(());
    }
    clean_stale(&connection)
}
