//! 在线的条目：用来源插件自己的下载动作取到暂存目录。
//!
//! 插件的调用没有取消的办法，所以放在另一个线程里等：取消了马上走，那次调用自己做完，暂存文件夹等它放手才删。
//! 选中的是文件夹时，下载回来的还是一个文件夹，里面的层级照旧。

use super::sources::Bounds;
use super::*;
use std::sync::mpsc::{sync_channel, RecvTimeoutError};

/// 等插件时隔多久看一次取消。
const POLL: Duration = Duration::from_millis(100);

/// 本机没有、来源插件能下载的一项。
pub(super) struct Fetch {
    pub(super) path: String,
    pub(super) download: TakeDownload,
    /// 库里记的大小，不一定有。
    pub(super) bytes: u64,
    /// 库里它是一个文件夹。
    pub(super) folder: bool,
}

/// 下载好的一项，都在 `folder` 里。
pub(super) struct Fetched {
    pub(super) folder: PathBuf,
    pub(super) places: Vec<Place>,
}

impl Finder<'_> {
    /// 下载一项。没成的当场把下到一半的删掉。
    pub(super) fn download(&self, fetch: &Fetch) -> Result<Fetched, String> {
        let folder = self.staging.work_folder()?;
        let places = self.download_into(fetch, &folder);
        match places {
            Ok(places) => Ok(Fetched { folder, places }),
            // 取消时插件可能还在往里写，留给它放手以后一起删。
            Err(error) if self.cancellation.is_cancelled() => Err(error),
            Err(error) => {
                staging::remove(&folder);
                Err(error)
            }
        }
    }

    fn download_into(&self, fetch: &Fetch, folder: &Path) -> Result<Vec<Place>, String> {
        let name = Place::name_of(&fetch.path, self.repo);
        let target = match fetch.folder {
            true => folder.join(Name::folder(&name).attempt(1)),
            false => folder.to_path_buf(),
        };
        if fetch.folder {
            fs::create_dir(&target).map_err(io_error)?;
        }
        let reply = self.call(fetch, &target)?;
        let mut files = Vec::new();
        for file in downloaded_paths(&reply) {
            let file = PathBuf::from(file);
            // 只收真的写进暂存目录的，插件报别处的文件不交出去。
            Bounds::Itself.hold(&target, &file)?;
            files.push(file);
        }
        if files.is_empty() {
            return Err("插件没有交回下载的文件".to_string());
        }
        let place = |name: String, file: PathBuf| Place {
            source: fetch.path.clone(),
            name,
            kind: match file.is_dir() {
                true => PlaceKind::Folder(file),
                false => PlaceKind::File(file),
            },
            lent: None,
            bounds: Bounds::Itself,
        };
        if !fetch.folder {
            let named = files.into_iter().filter_map(|file| {
                let name = file.file_name()?.to_string_lossy().to_string();
                Some(place(name, file))
            });
            return Ok(named.collect());
        }
        let reported = files.iter().map(|file| file.canonicalize());
        let reported = reported.collect::<Result<Vec<_>, _>>().map_err(io_error)?;
        drop_unreported(&target, &reported).map_err(io_error)?;
        Ok(vec![place(name, own_folder(target))])
    }

    /// 在另一个线程里调用插件。取消了就不等它。
    fn call(&self, fetch: &Fetch, target: &Path) -> Result<serde_json::Value, String> {
        let download = &fetch.download;
        let mut payload = download.payload.clone();
        payload
            .as_object_mut()
            .ok_or_else(|| "下载动作的参数不对".to_string())?
            .insert(
                "destination".to_string(),
                serde_json::json!({ "kind": "localFolder", "path": target }),
            );
        // 凭据只给管着这个库的插件，别的插件的动作不带资源库。
        let own = download.plugin_id == self.repo.summary.backend.plugin_id;
        let request = PluginCallRequest {
            plugin_id: download.plugin_id.clone(),
            method: download.method.clone(),
            repository_id: own.then(|| self.repo.summary.repo_id.clone()),
            payload,
        };
        let (state, guard) = (self.state.clone(), self.staging.guard());
        let (sender, reply) = sync_channel(1);
        let work = crate::services::mutsuki_host::with_this_host(move || {
            let result = state.call_plugin(request);
            // 先放手再交结果：等着的那边接着删它时，这里已经不拿着了。
            drop(guard);
            if sender.send(result).is_err() {
                log_abandoned("取消了的下载做完了，下载的不要了。", None);
            }
        });
        std::thread::Builder::new()
            .name("take-download".to_string())
            .spawn(work)
            .map_err(|error| format!("下载开始不了：{error}"))?;
        loop {
            match reply.recv_timeout(POLL) {
                Ok(result) => return serde_json::to_value(result?).map_err(json_error),
                Err(RecvTimeoutError::Timeout) => {
                    self.cancellation.checkpoint().inspect_err(|_| {
                        log_abandoned("取消了，不等插件把这一个下完。", Some(&fetch.path));
                    })?;
                }
                Err(RecvTimeoutError::Disconnected) => {
                    return Err("插件下载时出错了".to_string());
                }
            }
        }
    }
}

fn log_abandoned(message: &str, path: Option<&str>) {
    crate::app_log!(
        "info",
        "take",
        "downloadAbandoned",
        message,
        serde_json::json!({ "path": path })
    );
}

/// 文件夹整个交出去，里面插件没报的（没下完的、临时的）先删掉。`reported` 是真正的位置。
fn drop_unreported(folder: &Path, reported: &[PathBuf]) -> std::io::Result<()> {
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let (path, is_dir) = (entry.path(), entry.file_type()?.is_dir());
        // 断了的链接找不到真正的位置，也就没人报过。
        let real = path.canonicalize().unwrap_or_else(|_| path.clone());
        if reported.iter().any(|file| real.starts_with(file)) {
            continue;
        }
        match is_dir {
            true if reported.iter().any(|file| file.starts_with(&real)) => {
                drop_unreported(&path, reported)?
            }
            true => fs::remove_dir_all(&path)?,
            false => fs::remove_file(&path)?,
        }
    }
    Ok(())
}

/// 有的插件会在给它的文件夹里再建一个同名的，用里面那个，不然会套两层。
fn own_folder(folder: PathBuf) -> PathBuf {
    let mut inside = fs::read_dir(&folder).into_iter().flatten().flatten();
    match (inside.next(), inside.next()) {
        (Some(only), None)
            if only.path().is_dir() && Some(&*only.file_name()) == folder.file_name() =>
        {
            only.path()
        }
        _ => folder,
    }
}

/// 插件报的文件：`paths`，和一批里每首的 `completed[].paths`。结果可能包在 `payload` 里。
fn downloaded_paths(reply: &serde_json::Value) -> Vec<String> {
    let reply = reply.get("payload").unwrap_or(reply);
    let list = |value: &serde_json::Value| {
        let paths = value.get("paths").and_then(|paths| paths.as_array());
        let paths = paths.into_iter().flatten();
        paths
            .filter_map(|path| path.as_str().map(str::to_string))
            .collect::<Vec<_>>()
    };
    let mut paths = list(reply);
    let completed = reply.get("completed").and_then(|items| items.as_array());
    paths.extend(completed.into_iter().flatten().flat_map(list));
    let mut seen = HashSet::new();
    paths.retain(|path| seen.insert(path.clone()));
    paths
}
