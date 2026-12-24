//! 联网查询的答复缓存：放在插件数据目录的 `lookup-cache/`，一个答复一个文件，留 30 天。
//!
//! 文件名是插件、动作和字段值的摘要，文件里只有答复，不写查的是哪个素材。缓存坏了、写不下都只记日志，
//! 不影响查询。

use super::super::*;
use super::Answer;

const CACHE_DIR: &str = "lookup-cache";
const RETENTION: Duration = Duration::from_secs(30 * 24 * 60 * 60);

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CachedAnswer {
    /// Unix 秒。
    saved_at: u64,
    /// 没找到时是空的。
    candidates: Vec<serde_json::Value>,
}

/// 一个插件的答复缓存。
pub(super) struct LookupCache {
    dir: PathBuf,
}

impl LookupCache {
    /// 打开缓存，顺手删掉过期和读不懂的文件。
    pub(super) fn open(root: &Path, plugin_id: &str, now: SystemTime) -> Result<Self, String> {
        let dir = ensure_plugin_data_dir(root, plugin_id)?.join(CACHE_DIR);
        fs::create_dir_all(&dir).map_err(io_error)?;
        let cache = Self { dir };
        cache.remove_expired(now);
        Ok(cache)
    }

    /// 同样的插件、动作和字段值得到同一个键。`payload` 的键已经排好序。
    pub(super) fn key(plugin_id: &str, action: &str, payload: &serde_json::Value) -> String {
        let text = serde_json::json!([plugin_id, action, payload]).to_string();
        hex::encode(Sha256::digest(text.as_bytes()))
    }

    pub(super) fn get(&self, key: &str, now: SystemTime) -> Option<Answer> {
        let path = self.path(key);
        if !path.exists() {
            return None;
        }
        let cached = read_fresh(&path, now)?;
        Some(if cached.candidates.is_empty() {
            Answer::NotFound
        } else {
            Answer::Found(cached.candidates)
        })
    }

    /// 存一个答复。先写临时文件再改名，写到一半退出不会留下坏文件。
    pub(super) fn put(&self, key: &str, candidates: &[serde_json::Value], now: SystemTime) {
        let cached = CachedAnswer {
            saved_at: unix_seconds(now),
            candidates: candidates.to_vec(),
        };
        let written = serde_json::to_vec(&cached)
            .map_err(json_error)
            .and_then(|bytes| {
                publish_reader_atomically(
                    &mut bytes.as_slice(),
                    &self.path(key),
                    &NeverCancelled,
                    |_| Ok(()),
                )
            });
        if let Err(error) = written {
            log_cache_problem("cacheWriteFailed", "联网查询的答复没有写进缓存。", &error);
        }
    }

    fn path(&self, key: &str) -> PathBuf {
        self.dir.join(format!("{key}.json"))
    }

    fn remove_expired(&self, now: SystemTime) {
        let entries = match fs::read_dir(&self.dir) {
            Ok(entries) => entries,
            Err(error) => {
                log_cache_problem(
                    "cacheSweepFailed",
                    "联网查询的缓存目录读不了。",
                    &io_error(error),
                );
                return;
            }
        };
        for path in entries.flatten().map(|entry| entry.path()) {
            if path
                .extension()
                .is_some_and(|extension| extension == "json")
                && read_fresh(&path, now).is_none()
            {
                if let Err(error) = fs::remove_file(&path) {
                    log_cache_problem(
                        "cacheSweepFailed",
                        "过期的联网查询缓存删不掉。",
                        &io_error(error),
                    );
                }
            }
        }
    }
}

/// 读一个还没过期的答复。过期、存于未来（改过系统时间）、读不懂的都当作没有。
fn read_fresh(path: &Path, now: SystemTime) -> Option<CachedAnswer> {
    let cached = fs::read(path)
        .map_err(io_error)
        .and_then(|bytes| serde_json::from_slice::<CachedAnswer>(&bytes).map_err(json_error))
        .map_err(|error| {
            log_cache_problem("cacheReadFailed", "联网查询的缓存读不懂，不用它。", &error)
        })
        .ok()?;
    let age = unix_seconds(now).checked_sub(cached.saved_at)?;
    (age < RETENTION.as_secs()).then_some(cached)
}

fn unix_seconds(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn log_cache_problem(action: &str, message: &str, error: &str) {
    crate::app_log!(
        "warn",
        "metadata.lookup",
        action,
        message,
        serde_json::json!({ "error": error })
    );
}
