//! 要取的东西在本机的哪儿：资源库里的文件和文件夹、压缩包里的、别处的本机文件，和要先下载的在线条目。

use super::*;

/// 一项找到的地方。下载回来的可能不止一处。
pub(super) struct Place {
    /// 在资源库里的路径。
    pub(super) source: String,
    /// 交出去时叫什么。
    pub(super) name: String,
    pub(super) kind: PlaceKind,
}

pub(super) enum PlaceKind {
    File(PathBuf),
    Folder(PathBuf),
    /// 资源库里的文件夹，文件却在磁盘上各处（例如 Eagle）。
    Listed(Vec<(String, PathBuf)>),
}

/// 一个要交出去的文件。
pub(super) struct Piece {
    pub(super) source: String,
    pub(super) file: PathBuf,
    /// 在选中的文件夹里的上级，一段一段；选中的就是它自己时为空。
    pub(super) folders: Vec<String>,
    pub(super) name: String,
    pub(super) bytes: u64,
}

pub(super) struct Finder<'a> {
    pub(super) state: &'a RepositoryState,
    pub(super) repo: &'a RepositoryRecord,
    pub(super) staging: &'a Staging,
}

impl Finder<'_> {
    /// 找到一项；本机没有、又给了下载动作的，先下载到暂存目录。
    pub(super) fn find(&self, item: &TakeItem) -> Result<Vec<Place>, String> {
        if is_archive_path(&item.path) {
            return self.in_archive(&item.path).map(|place| vec![place]);
        }
        let path = normalize_directory_path(&item.path)?;
        let local = repository_supports_local_read_access(self.repo);
        let place = |kind| {
            let name = match path.rsplit('/').next() {
                Some(name) if !name.is_empty() => name.to_string(),
                _ => self.repo.summary.name.clone(),
            };
            vec![Place {
                source: path.clone(),
                name,
                kind,
            }]
        };
        if local {
            let root = PathBuf::from(&self.repo.summary.path);
            let file = resolve_repository_relative_path(&root, &path)?;
            if file.exists() {
                ensure_inside(&root, &file)?;
                return Ok(place(match file.is_dir() {
                    true => PlaceKind::Folder(file),
                    false => PlaceKind::File(file),
                }));
            }
        }
        let listed = self.listed(&path)?;
        if let Some((_, file)) = listed.iter().find(|(below, _)| below.is_empty()) {
            return Ok(place(PlaceKind::File(file.clone())));
        }
        if !listed.is_empty() {
            return Ok(place(PlaceKind::Listed(listed)));
        }
        match &item.download {
            Some(download) => self.download(&path, download),
            None => Err("本机没有这个文件，也没有办法下载".to_string()),
        }
    }

    fn in_archive(&self, path: &str) -> Result<Place, String> {
        let outer = self.state.resolve_file_path(FileReadRequest {
            repo_id: self.repo.summary.repo_id.clone(),
            path: outer_archive(path).to_string(),
        })?;
        let file = archive_file(&outer, path)?;
        // `a.zip//` 是整个包，名字用包的。
        let shown = path.trim_end_matches('/');
        let name = shown.rsplit('/').next().unwrap_or(shown).to_string();
        Ok(Place {
            source: path.to_string(),
            name,
            kind: match file.is_dir() {
                true => PlaceKind::Folder(file),
                false => PlaceKind::File(file),
            },
        })
    }

    /// 库里记着、在磁盘别处的文件：这个路径自己（上级为空），或者这个文件夹下面的。
    fn listed(&self, path: &str) -> Result<Vec<(String, PathBuf)>, String> {
        let summary = &self.repo.summary;
        let connection = self.state.open_repository_connection(
            &summary.repo_id,
            &summary.path,
            &self.repo.backend_record,
        )?;
        let below = match path {
            "" => String::new(),
            path => format!("{path}/"),
        };
        let mut statement = connection
            .prepare(
                "SELECT path, local_absolute_path FROM assets
                 WHERE repo_id = ?1 AND status != 'deleted' AND local_absolute_path IS NOT NULL
                   AND (path = ?2 OR substr(path, 1, length(?3)) = ?3)
                 ORDER BY path COLLATE NOCASE",
            )
            .map_err(db_error)?;
        let rows = statement
            .query_map([&summary.repo_id, path, &below], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(db_error)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(db_error)?;
        let present = rows.into_iter().filter_map(|(found, file)| {
            let file = PathBuf::from(file);
            let inside = match found == path {
                true => String::new(),
                false => found[below.len()..].to_string(),
            };
            file.is_file().then_some((inside, file))
        });
        Ok(present.collect())
    }

    /// 用来源插件自己的下载动作取到暂存目录。
    fn download(&self, path: &str, download: &TakeDownload) -> Result<Vec<Place>, String> {
        let folder = self.staging.download_folder()?;
        let mut payload = download.payload.clone();
        let target = payload
            .as_object_mut()
            .ok_or_else(|| "下载动作的参数不对".to_string())?;
        target.insert(
            "destination".to_string(),
            serde_json::json!({ "kind": "localFolder", "path": folder }),
        );
        // 凭据只给管着这个库的插件，别的插件的动作不带资源库。
        let own = download.plugin_id == self.repo.summary.backend.plugin_id;
        let reply = self.state.call_plugin(PluginCallRequest {
            plugin_id: download.plugin_id.clone(),
            method: download.method.clone(),
            repository_id: own.then(|| self.repo.summary.repo_id.clone()),
            payload,
        })?;
        self.staging.check_size()?;
        let reply = serde_json::to_value(reply).map_err(json_error)?;
        let mut places = Vec::new();
        for file in downloaded_paths(&reply) {
            let file = PathBuf::from(file);
            // 只收真的写进暂存目录的，插件报别处的文件不交出去。
            ensure_inside(&folder, &file)?;
            let Some(name) = file
                .file_name()
                .map(|name| name.to_string_lossy().to_string())
            else {
                continue;
            };
            places.push(Place {
                source: path.to_string(),
                name,
                kind: match file.is_dir() {
                    true => PlaceKind::Folder(file),
                    false => PlaceKind::File(file),
                },
            });
        }
        if places.is_empty() {
            return Err("插件没有交回下载的文件".to_string());
        }
        Ok(places)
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

/// 顺着链接走到底还在 `root` 里面。
fn ensure_inside(root: &Path, file: &Path) -> Result<(), String> {
    let root = root.canonicalize().map_err(io_error)?;
    let real = file.canonicalize().map_err(io_error)?;
    match real.starts_with(&root) {
        true => Ok(()),
        false => Err("它链接到了资源库外面".to_string()),
    }
}

impl Place {
    /// 这一处的全部文件；读不出来的记进 `failed`。
    pub(super) fn pieces(
        &self,
        failed: &mut Vec<TakeFailure>,
        cancellation: &dyn CancellationCheck,
    ) -> Result<Vec<Piece>, String> {
        let mut pieces = Vec::new();
        match &self.kind {
            PlaceKind::File(file) => pieces.push(Piece::of(
                self.source.clone(),
                file.clone(),
                Vec::new(),
                self.name.clone(),
            )),
            PlaceKind::Listed(files) => {
                for (inside, file) in files {
                    let mut folders = inside.split('/').map(str::to_string).collect::<Vec<_>>();
                    let name = folders.pop().unwrap_or_default();
                    let source = join_relative_path(&self.source, inside);
                    pieces.push(Piece::of(source, file.clone(), folders, name));
                }
            }
            PlaceKind::Folder(folder) => {
                let mut walk = Walk {
                    root: folder,
                    source: &self.source,
                    pieces: &mut pieces,
                    failed,
                    cancellation,
                };
                walk.folder(folder, &[])?;
            }
        }
        Ok(pieces)
    }
}

impl Piece {
    fn of(source: String, file: PathBuf, folders: Vec<String>, name: String) -> Self {
        let bytes = fs::metadata(&file).map_or(0, |info| info.len());
        Self {
            source,
            file,
            folders,
            name,
            bytes,
        }
    }
}

/// 走一遍文件夹。宿主自己的数据不带，链接不跟出去。
struct Walk<'a> {
    root: &'a Path,
    source: &'a str,
    pieces: &'a mut Vec<Piece>,
    failed: &'a mut Vec<TakeFailure>,
    cancellation: &'a dyn CancellationCheck,
}

impl Walk<'_> {
    fn folder(&mut self, folder: &Path, folders: &[String]) -> Result<(), String> {
        self.cancellation.checkpoint()?;
        let mut entries =
            match fs::read_dir(folder).and_then(|found| found.collect::<Result<Vec<_>, _>>()) {
                Ok(entries) => entries,
                Err(error) => {
                    self.fail(&folders.join("/"), io_error(error));
                    return Ok(());
                }
            };
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            let name = entry.file_name().to_string_lossy().to_string();
            if is_internal_repository_dir(&name) {
                continue;
            }
            let inside = join_relative_path(&folders.join("/"), &name);
            let kind = match entry.file_type() {
                Ok(kind) => kind,
                Err(error) => {
                    self.fail(&inside, io_error(error));
                    continue;
                }
            };
            let path = entry.path();
            if kind.is_symlink() {
                // 链接到文件夹的可能绕回上级，不进去；链接到里面文件的照常拿内容。
                let checked = match path.is_dir() {
                    true => Err("它是文件夹的链接，没有跟进去".to_string()),
                    false => ensure_inside(self.root, &path),
                };
                if let Err(reason) = checked {
                    self.fail(&inside, reason);
                    continue;
                }
            }
            if kind.is_dir() {
                let below = [folders, &[name]].concat();
                self.folder(&path, &below)?;
            } else {
                let source = self.source_of(&inside);
                self.pieces
                    .push(Piece::of(source, path, folders.to_vec(), name));
            }
        }
        Ok(())
    }

    fn source_of(&self, inside: &str) -> String {
        match self.source.ends_with("//") {
            true => format!("{}{inside}", self.source),
            false => join_relative_path(self.source, inside),
        }
    }

    fn fail(&mut self, inside: &str, reason: String) {
        let path = self.source_of(inside);
        self.failed.push(TakeFailure { path, reason });
    }
}
