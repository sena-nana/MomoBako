//! 在后台给每张图算指纹，存进 `analysis`。
//!
//! 只算缩略图就是自己画面的（[`draws_itself`]）、没有换过封面的。已经有缩略图的读缩略图；没有的把原图同样缩小了算，不存成
//! 缩略图，那是浏览时的事。认不认得出、是不是一片纯色都记下来，内容没变就不再看第二遍；文件一时打不开的不记，下次再看。
//!
//! 一个库同时只有一个线程，一批一个事务：断在哪里都只丢手上这一批，下次从没算过的接着来。没人等着看时算多久歇多久，
//! 有人正要缩略图时一直等着。

use std::sync::{LazyLock, PoisonError};
use std::time::Instant;

use super::fingerprint::{Fingerprint, VERSION};
use super::picture::draws_itself;
use super::*;
use crate::services::repository::background::Working;
use crate::services::{image_codec, mutsuki_host};

const ANALYZER: &str = "momobako.picture-hash";
const KIND: &str = "fingerprint";
/// 这种活的名字，一个库同时只有一个线程在做。
const JOB: &str = "picture-hash";
/// 一批这么多张。
const BATCH: usize = 32;
/// 最近这么久里有人问过看着像的，就当他还在等，不歇。
const WAITED_FOR: Duration = Duration::from_secs(10);
/// 最近这么久里有人要过缩略图，就先让着它。
const GIVE_WAY: Duration = Duration::from_secs(1);
/// 歇着、让着的时候隔这么久看一眼要不要停。
const GLANCE: Duration = Duration::from_millis(50);

/// 一件素材现在的内容：哈希和大小，没有真的内容哈希时用大小和修改时间。
pub(super) const CONTENT_KEY: &str = "(CASE WHEN assets.hash LIKE 'sha256:%'
     THEN assets.hash || ':' || assets.size_bytes
     ELSE assets.size_bytes || ':' || assets.modified_at END)";

/// 挂载的来源把一件素材列在几个文件夹里的，磁盘上只有一个文件，只看主要的那处。`?2` 是 [`SHARED_BY_SOURCE`]。
pub(super) const MAIN_PLACE: &str = "NOT EXISTS (
    SELECT 1 FROM asset_alias_members member
    JOIN asset_alias_groups shared ON shared.alias_group_id = member.alias_group_id
    WHERE member.repo_id = assets.repo_id AND member.asset_id = assets.asset_id
      AND member.role = 'alias' AND shared.source = ?2
  )";

/// 哪些素材要看。`?1` 是资源库，`?2` 见 [`MAIN_PLACE`]，`?3` 是能看的扩展名，`?4` 是文件读不读得到：读不到的只看有缩略图的。
fn pictures() -> String {
    format!(
        "FROM assets LEFT JOIN analysis ON analysis.repo_id = assets.repo_id
           AND analysis.asset_id = assets.asset_id AND analysis.analyzer_id = '{ANALYZER}'
           AND analysis.kind = '{KIND}' AND analysis.model_version = '{VERSION}'
           AND analysis.content_key = {CONTENT_KEY}
         WHERE assets.repo_id = ?1 AND assets.status != 'deleted' AND assets.is_virtual = 0
           AND assets.size_bytes > 0 AND {MAIN_PLACE}
           AND lower(assets.extension) IN (SELECT value FROM json_each(?3))
           AND (?4 OR assets.thumbnail_path IS NOT NULL)
           AND NOT EXISTS (
             SELECT 1 FROM entry_thumbnails cover WHERE cover.repo_id = assets.repo_id
               AND cover.path = assets.path AND cover.kind = 'file' AND cover.custom != 0
           )"
    )
}

/// 查 [`pictures`] 时要填的几个数。
fn values(
    connection: &Connection,
    repo: &RepositoryRecord,
) -> Result<[rusqlite::types::Value; 4], rusqlite::Error> {
    let extensions = connection
        .prepare_cached("SELECT DISTINCT lower(extension) FROM assets WHERE repo_id = ?1")?
        .query_map([&repo.library], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    let own: Vec<_> = extensions
        .iter()
        .filter(|extension| draws_itself(extension))
        .collect();
    Ok([
        repo.library.as_str().to_string().into(),
        SHARED_BY_SOURCE.to_string().into(),
        serde_json::json!(own).to_string().into(),
        repository_supports_local_read_access(repo).into(),
    ])
}

/// 看过的一张图。
pub(super) struct Looked {
    pub(super) asset_id: String,
    pub(super) content_key: String,
    pub(super) size_bytes: i64,
    /// 认不出、或者没什么可比的没有。
    pub(super) fingerprint: Option<Fingerprint>,
}

/// 看过的全部图，和一共有多少张。
pub(super) fn load(
    connection: &Connection,
    repo: &RepositoryRecord,
) -> Result<(Vec<Looked>, usize), rusqlite::Error> {
    let values = values(connection, repo)?;
    let sql = format!(
        "SELECT assets.asset_id, analysis.content_key, assets.size_bytes, analysis.payload {}",
        pictures()
    );
    let mut statement = connection.prepare(&sql)?;
    let mut rows = statement.query(rusqlite::params_from_iter(values))?;
    let (mut looked, mut total) = (Vec::new(), 0);
    while let Some(row) = rows.next()? {
        total += 1;
        let Some(content_key) = row.get(1)? else {
            continue;
        };
        let payload = hex::decode(row.get_ref(3)?.as_str()?).unwrap_or_default();
        looked.push(Looked {
            asset_id: row.get(0)?,
            content_key,
            size_bytes: row.get(2)?,
            fingerprint: Fingerprint::from_bytes(&payload),
        });
    }
    Ok((looked, total))
}

/// 还有几张没看过，一共有几张。不读指纹。
pub(super) fn count(
    connection: &Connection,
    repo: &RepositoryRecord,
) -> Result<(usize, usize), rusqlite::Error> {
    let sql = format!(
        "SELECT COUNT(*) - COUNT(analysis.asset_id), COUNT(*) {}",
        pictures()
    );
    connection.prepare(&sql)?.query_row(
        rusqlite::params_from_iter(values(connection, repo)?),
        |row| {
            let count = |at| row.get::<_, i64>(at).map(|count| count.max(0) as usize);
            Ok((count(0)?, count(1)?))
        },
    )
}

/// 还没看的一张。
struct Waiting {
    asset_id: String,
    extension: String,
    content_key: String,
    thumbnail: Option<PathBuf>,
    file: PathBuf,
}

fn load_waiting(
    connection: &Connection,
    repo: &RepositoryRecord,
) -> Result<Vec<Waiting>, rusqlite::Error> {
    let root = Path::new(&repo.summary.path);
    let sql = format!(
        "SELECT assets.asset_id, lower(assets.extension), {CONTENT_KEY}, assets.thumbnail_path,
                assets.local_absolute_path, assets.path
         {} AND analysis.asset_id IS NULL",
        pictures()
    );
    connection
        .prepare(&sql)?
        .query_map(
            rusqlite::params_from_iter(values(connection, repo)?),
            |row| {
                let local = row.get::<_, Option<String>>(4)?.map(PathBuf::from);
                Ok(Waiting {
                    asset_id: row.get(0)?,
                    extension: row.get(1)?,
                    content_key: row.get(2)?,
                    thumbnail: row.get::<_, Option<String>>(3)?.map(PathBuf::from),
                    file: match local {
                        Some(local) => local,
                        None => root.join(row.get::<_, String>(5)?),
                    },
                })
            },
        )?
        .collect()
}

/// 看一张，交回要存的内容：指纹，或者空的（认不出、没什么可比的）。文件一时打不开的没有。
fn look(picture: &Waiting) -> Option<String> {
    let thumbnail = picture.thumbnail.as_deref();
    let drawn = match thumbnail.map(|path| image_codec::decode_file(path, THUMBNAIL_SIZE)) {
        Some(Ok(image)) => Ok(image),
        // 缩略图没有了、坏了，看原图。
        _ => {
            if let Err(error) = File::open(&picture.file) {
                log(
                    "warn",
                    "pictureUnreadable",
                    "一张图打不开，下次再看。",
                    serde_json::json!({ "path": picture.file.to_string_lossy(), "error": error.to_string() }),
                );
                return None;
            }
            if image_codec::is_image_extension(&picture.extension) {
                image_codec::decode_file(&picture.file, THUMBNAIL_SIZE)
            } else {
                let extension = &picture.extension;
                mutsuki_host::decode_image_with_plugin(&picture.file, extension, THUMBNAIL_SIZE)
                    .map(|decoded| decoded.image)
            }
        }
    };
    match drawn {
        Ok(image) => {
            // 和存成缩略图的一样大，两种来路算出来的才一样。
            let image = image_codec::flatten(image).thumbnail(THUMBNAIL_SIZE, THUMBNAIL_SIZE);
            let fingerprint = Fingerprint::of(&image);
            Some(fingerprint.map_or_else(String::new, |found| hex::encode(found.to_bytes())))
        }
        Err(error) => {
            log(
                "info",
                "pictureNotDecoded",
                "一张图认不出，不拿它比。",
                serde_json::json!({ "path": picture.file.to_string_lossy(), "error": error }),
            );
            Some(String::new())
        }
    }
}

fn log(level: &str, action: &str, message: &str, context: serde_json::Value) {
    crate::app_log!(level, "repository.duplicates", action, message, context);
}

/// 各个库最近一次有人等着看是什么时候。
static ASKED: LazyLock<Mutex<HashMap<PathBuf, Instant>>> = LazyLock::new(Mutex::default);

fn asked() -> std::sync::MutexGuard<'static, HashMap<PathBuf, Instant>> {
    ASKED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// 有图没看过时在后台看。`waited_for` 是有人正等着结果。已经在看、或者有操作要独占这个库时什么也不做。
pub(super) fn start(connection: &Connection, repo: &RepositoryRecord, waited_for: bool) {
    let Some(path) = connection.path().filter(|path| !path.is_empty()) else {
        return;
    };
    let database = fs::canonicalize(path).unwrap_or_else(|_| PathBuf::from(path));
    if waited_for {
        asked().insert(database.clone(), Instant::now());
    }
    let Some(working) = Working::claim(&database, JOB) else {
        return;
    };
    let repo = repo.clone();
    working.spawn(move |working| {
        if let Err(error) = run(working, &repo) {
            log(
                "warn",
                "lookFailed",
                "后台看图没有做完，下次接着看。",
                serde_json::json!({ "repoId": repo.library.repo_id(), "error": error.to_string() }),
            );
        }
    });
}

fn run(working: &Working, repo: &RepositoryRecord) -> Result<(), rusqlite::Error> {
    if working.stopped() {
        return Ok(());
    }
    // 库可能刚被移走，不能顺手建一个空的。
    let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE;
    let mut connection = Connection::open_with_flags(&working.database, flags)?;
    configure_repository_connection(&connection)?;
    let mut unreadable = HashSet::new();
    loop {
        let mut waiting = load_waiting(&connection, repo)?;
        waiting.retain(|picture| !unreadable.contains(&picture.asset_id));
        if waiting.is_empty() {
            return Ok(());
        }
        for batch in waiting.chunks(BATCH) {
            if !give_way(working) {
                return Ok(());
            }
            let began = Instant::now();
            let waited_for = is_waited_for(&working.database);
            let found = look_at(batch, waited_for, working);
            let tx = connection.transaction()?;
            for (picture, payload) in batch.iter().zip(found) {
                match payload {
                    Some(payload) => {
                        let seen = (picture.asset_id.as_str(), picture.content_key.as_str());
                        store(&tx, repo, seen, &payload)?;
                    }
                    None => {
                        unreadable.insert(picture.asset_id.clone());
                    }
                }
            }
            tx.commit()?;
            if !waited_for && !rest(working, began.elapsed()) {
                return Ok(());
            }
        }
    }
}

fn is_waited_for(database: &Path) -> bool {
    asked()
        .get(database)
        .is_some_and(|at| at.elapsed() < WAITED_FOR)
}

/// 看一批，次序不变。有人等着时用一半的核。要停了，剩下的就不看了。
fn look_at(batch: &[Waiting], waited_for: bool, working: &Working) -> Vec<Option<String>> {
    let cores = thread::available_parallelism().map_or(1, usize::from);
    let threads = if waited_for { (cores / 2).max(1) } else { 1 };
    thread::scope(|scope| {
        let parts: Vec<_> = batch
            .chunks(batch.len().div_ceil(threads).max(1))
            .map(|part| {
                let look = |picture| (!working.stopped()).then(|| look(picture)).flatten();
                scope.spawn(move || part.iter().map(look).collect::<Vec<_>>())
            })
            .collect();
        parts
            .into_iter()
            .flat_map(|part| {
                part.join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
            })
            .collect()
    })
}

/// 有人在要缩略图时等着。要停了交回假。
fn give_way(working: &Working) -> bool {
    while !working.stopped() {
        if thumbnails_quiet_for(GIVE_WAY) {
            return true;
        }
        thread::sleep(GLANCE);
    }
    false
}

/// 歇这么久，中途有人等着看就不歇了。要停了交回假。
fn rest(working: &Working, time: Duration) -> bool {
    let until = Instant::now() + time;
    while Instant::now() < until && !working.stopped() && !is_waited_for(&working.database) {
        thread::sleep(GLANCE.min(time));
    }
    !working.stopped()
}

/// 记下这张看过了，重看的换成新的一行（`grouped` 靠行号认出有新的）。看的时候内容又变了的不要紧：
/// `content_key` 是看以前的，对不上就再看一遍。
pub(super) fn store(
    tx: &Transaction<'_>,
    repo: &RepositoryRecord,
    (asset_id, content_key): (&str, &str),
    payload: &str,
) -> Result<(), rusqlite::Error> {
    tx.prepare_cached(
        "INSERT OR REPLACE INTO analysis (
           repo_id, asset_id, analyzer_id, model_version, kind, payload, content_key
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
    )?
    .execute(params![
        repo.library,
        asset_id,
        ANALYZER,
        VERSION,
        KIND,
        payload,
        content_key,
    ])
    .map(|_| ())
}
