//! 要取的东西在本机的哪儿：资源库里的文件和文件夹、压缩包里的、别处的本机文件，和要先下载的在线条目。
//!
//! 磁盘上找不到的一起问一次库：文件按路径成批查，文件夹查一段区间，都用得上索引。要下载的先只记下
//! （[`Fetch`]），由写的那边一件一件下。

use super::*;
use crate::services::mutsuki_host::OpenArchive;
use std::cell::OnceCell;

/// 一次查多少条路径。
const BATCH: usize = 500;

/// 一项找到的地方。
pub(super) struct Place {
    /// 在资源库里的路径。
    pub(super) source: String,
    /// 交出去时叫什么。
    pub(super) name: String,
    pub(super) kind: PlaceKind,
    /// 文件在这个压缩包的临时目录里，拿着它就不会被删；包关掉以后文件跟着没，所以不能直接交给别人。
    pub(super) lent: Option<Arc<OpenArchive>>,
    pub(super) bounds: Bounds,
}

pub(super) enum PlaceKind {
    File(PathBuf),
    Folder(PathBuf),
    /// 资源库里的文件夹，文件却在磁盘上各处（例如 Eagle）。
    Listed(Vec<(String, PathBuf)>),
    /// 一组素材，散在资源库各处，放进以组名命名的文件夹。
    Gathered(Vec<Place>),
}

/// 里面的链接最远能指到哪。
#[derive(Clone)]
pub(super) enum Bounds {
    /// 资源库里面，除了宿主自己的数据。
    Library(PathBuf),
    /// 选中的这个文件夹里面。
    Itself,
}

/// 找到了，或者要先下载。
pub(super) enum Found {
    Here(Place),
    Fetch(Fetch),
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

/// 库里记的一个文件。
struct Known {
    file: Option<PathBuf>,
    bytes: u64,
}

impl Known {
    /// 本机上现在有没有；没有时说原因。`online` 是文件本来就在网上的资源库。
    fn present(self, online: bool) -> Result<PathBuf, String> {
        match self.file {
            Some(file) if file.is_file() => Ok(file),
            Some(file) => Err(format!("原件不在了：{}", file.display())),
            None if online => Err("还没下载到本机，没有带上".to_string()),
            None => Err("文件不在磁盘上了".to_string()),
        }
    }
}

pub(super) struct Finder<'a> {
    pub(super) state: &'a Arc<RepositoryState>,
    pub(super) repo: &'a RepositoryRecord,
    pub(super) staging: &'a Staging,
    pub(super) cancellation: &'a dyn CancellationCheck,
    connection: OnceCell<Connection>,
}

impl<'a> Finder<'a> {
    pub(super) fn new(
        state: &'a Arc<RepositoryState>,
        repo: &'a RepositoryRecord,
        staging: &'a Staging,
        cancellation: &'a dyn CancellationCheck,
    ) -> Self {
        Self {
            state,
            repo,
            staging,
            cancellation,
            connection: OnceCell::new(),
        }
    }

    /// 找到每一项，次序照旧。找不到的记进 `failed`；`show` 收到正在找的那一项。
    pub(super) fn find_all(
        &self,
        items: &[TakeItem],
        failed: &mut Vec<TakeFailure>,
        show: &dyn Fn(&str),
    ) -> Result<Vec<Found>, String> {
        let library = match repository_supports_local_read_access(self.repo) {
            true => {
                let root = PathBuf::from(&self.repo.summary.path);
                Some(
                    root.canonicalize()
                        .map_err(|error| format!("资源库的文件夹打不开：{error}"))?,
                )
            }
            false => None,
        };
        let changed = self.changed(items)?;
        // 磁盘上直接有的先找好，剩下的一起问库。
        let mut steps = Vec::with_capacity(items.len());
        for item in items {
            self.cancellation.checkpoint()?;
            show(&item.path);
            steps.push(match changed.contains(&item.path) {
                true => Err("它已经变了（改了名、移走了或者删掉了），没有带上".to_string()),
                false => self.on_disk(&item.path, library.as_deref()),
            });
        }
        let asked = steps.iter().filter_map(|step| match step {
            Ok(Step::Ask(path)) => Some(path.as_str()),
            _ => None,
        });
        let mut known = self.known(&asked.collect::<Vec<_>>())?;
        let mut found = Vec::with_capacity(items.len());
        for (item, step) in items.iter().zip(steps) {
            self.cancellation.checkpoint()?;
            let result = step.and_then(|step| match step {
                Step::Here(place) => Ok(Found::Here(place)),
                Step::Ask(path) => {
                    let record = known.remove(&path);
                    self.recorded(path, record, item.download.as_ref(), failed)
                }
            });
            match result {
                Ok(one) => found.push(one),
                Err(reason) => failed.push(TakeFailure {
                    path: item.path.clone(),
                    reason,
                }),
            }
        }
        Ok(found)
    }

    /// 这些路径上已经不是调用方看到的那一件的。
    fn changed(&self, items: &[TakeItem]) -> Result<HashSet<String>, String> {
        let expected = items.iter().filter_map(|item| {
            Some(ExpectedEntry {
                path: item.path.clone(),
                asset_id: item.asset_id.clone()?,
            })
        });
        let expected = expected.collect::<Vec<_>>();
        if expected.is_empty() {
            return Ok(HashSet::new());
        }
        let changed =
            browser::changed_paths(self.connection()?, &self.repo.summary.repo_id, &expected)?;
        Ok(changed.into_iter().collect())
    }

    /// 压缩包里的和资源库文件夹里的。都不是时要问库。
    fn on_disk(&self, path: &str, library: Option<&Path>) -> Result<Step, String> {
        if is_archive_path(path) {
            return self.in_archive(path).map(Step::Here);
        }
        let path = normalize_directory_path(path)?;
        let Some(library) = library else {
            return Ok(Step::Ask(path));
        };
        let root = Path::new(&self.repo.summary.path);
        let file = resolve_repository_relative_path(root, &path)?;
        if !file.exists() {
            return Ok(Step::Ask(path));
        }
        let bounds = Bounds::Library(library.to_path_buf());
        bounds.hold(library, &file)?;
        let kind = match file.is_dir() {
            true => PlaceKind::Folder(file),
            false => PlaceKind::File(file),
        };
        Ok(Step::Here(self.place(path, kind, bounds)))
    }

    fn place(&self, source: String, kind: PlaceKind, bounds: Bounds) -> Place {
        Place {
            name: Place::name_of(&source, self.repo),
            source,
            kind,
            lent: None,
            bounds,
        }
    }

    fn in_archive(&self, path: &str) -> Result<Place, String> {
        let outer = self.state.resolve_file_path(FileReadRequest {
            repo_id: self.repo.summary.repo_id.clone(),
            path: outer_archive(path).to_string(),
        })?;
        let (file, archive) = archive_file(&outer, path, &|| self.cancellation.checkpoint())?;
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
            lent: Some(archive),
            bounds: Bounds::Itself,
        })
    }

    /// 库里记着、在磁盘别处的：这个文件自己，或者这个文件夹下面的。本机没有的去下载，不能下载的说清楚。
    fn recorded(
        &self,
        path: String,
        record: Option<Known>,
        download: Option<&TakeDownload>,
        failed: &mut Vec<TakeFailure>,
    ) -> Result<Found, String> {
        let online = !repository_supports_local_read_access(self.repo);
        let fetch = |path: String, bytes: u64, folder: bool| {
            download.map(|download| {
                Found::Fetch(Fetch {
                    path,
                    download: download.clone(),
                    bytes,
                    folder,
                })
            })
        };
        if let Some(record) = record {
            let bytes = record.bytes;
            return match record.present(online) {
                Ok(file) => {
                    let place = self.place(path, PlaceKind::File(file), Bounds::Itself);
                    Ok(Found::Here(place))
                }
                Err(reason) => fetch(path, bytes, false).ok_or(reason),
            };
        }
        let below = self.below(&path)?;
        let bytes = below.iter().map(|(_, known)| known.bytes).sum();
        let (mut files, mut missing) = (Vec::new(), Vec::new());
        for (inside, known) in below {
            match known.present(online) {
                Ok(file) => files.push((inside, file)),
                Err(reason) => missing.push(TakeFailure {
                    path: join_relative_path(&path, &inside),
                    reason,
                }),
            }
        }
        if files.is_empty() || !missing.is_empty() {
            let folder = !files.is_empty() || !missing.is_empty();
            if let Some(fetch) = fetch(path.clone(), bytes, folder) {
                return Ok(fetch);
            }
        }
        if files.is_empty() {
            return Err(match missing.len() {
                0 => "本机没有这个文件，也没有办法下载".to_string(),
                count => format!("里面的 {count} 个文件都不在本机，也没有办法下载"),
            });
        }
        failed.extend(missing);
        let place = self.place(path, PlaceKind::Listed(files), Bounds::Itself);
        Ok(Found::Here(place))
    }

    fn connection(&self) -> Result<&Connection, String> {
        if let Some(connection) = self.connection.get() {
            return Ok(connection);
        }
        let summary = &self.repo.summary;
        let opened = self.state.open_repository_connection(
            &summary.repo_id,
            &summary.path,
            &self.repo.backend_record,
        )?;
        Ok(self.connection.get_or_init(|| opened))
    }

    /// 这几条路径在库里记的。
    fn known(&self, paths: &[&str]) -> Result<HashMap<String, Known>, String> {
        let mut known = HashMap::new();
        for batch in paths.chunks(BATCH) {
            self.cancellation.checkpoint()?;
            let marks = vec!["?"; batch.len()].join(", ");
            let sql = format!(
                "SELECT path, local_absolute_path, size_bytes FROM assets
                 WHERE repo_id = ? AND status != 'deleted' AND path IN ({marks})"
            );
            let values = std::iter::once(&*self.repo.summary.repo_id).chain(batch.iter().copied());
            known.extend(self.records(&sql, rusqlite::params_from_iter(values))?);
        }
        Ok(known)
    }

    /// 这个文件夹下面全部文件在库里记的，路径从它开始算。
    fn below(&self, folder: &str) -> Result<Vec<(String, Known)>, String> {
        let repo_id = &self.repo.summary.repo_id;
        let columns = "SELECT path, local_absolute_path, size_bytes FROM assets
             WHERE repo_id = ?1 AND status != 'deleted'";
        if folder.is_empty() {
            let sql = format!("{columns} ORDER BY path COLLATE NOCASE");
            return self.records(&sql, [repo_id]);
        }
        let (from, to) = below(folder);
        let sql = format!("{columns} AND path >= ?2 AND path < ?3 ORDER BY path COLLATE NOCASE");
        let mut found = self.records(&sql, [repo_id, &from, &to])?;
        for (path, _) in &mut found {
            *path = path[from.len()..].to_string();
        }
        Ok(found)
    }

    fn records(
        &self,
        sql: &str,
        values: impl rusqlite::Params,
    ) -> Result<Vec<(String, Known)>, String> {
        let connection = self.connection()?;
        let mut statement = connection.prepare_cached(sql).map_err(db_error)?;
        let rows = statement.query_map(values, |row| {
            let file = row.get::<_, Option<String>>(1)?;
            let known = Known {
                file: file.filter(|file| !file.is_empty()).map(PathBuf::from),
                bytes: u64::try_from(row.get::<_, i64>(2)?).unwrap_or(0),
            };
            Ok((row.get(0)?, known))
        });
        let rows = rows.map_err(db_error)?.collect::<Result<Vec<_>, _>>();
        rows.map_err(db_error)
    }
}

enum Step {
    Here(Place),
    /// 磁盘上没有，要问库。
    Ask(String),
}

impl Bounds {
    /// 顺着链接走到底还在许可的范围里。`folder` 是选中的文件夹。
    pub(super) fn hold(&self, folder: &Path, file: &Path) -> Result<(), String> {
        let real = file.canonicalize().map_err(io_error)?;
        match self {
            Self::Library(root) => {
                let inside = real
                    .strip_prefix(root)
                    .map_err(|_| "它链接到了资源库外面".to_string())?;
                let own = |part: std::path::Component<'_>| {
                    is_internal_repository_dir(&part.as_os_str().to_string_lossy())
                };
                match inside.components().any(own) {
                    true => Err("它链接到了资源库自己的数据".to_string()),
                    false => Ok(()),
                }
            }
            Self::Itself => match real.starts_with(folder.canonicalize().map_err(io_error)?) {
                true => Ok(()),
                false => Err("它链接到了外面".to_string()),
            },
        }
    }
}

impl Place {
    /// 找到的这些合成一组。名字一样的文件夹加数字，不混在一起。
    pub(super) fn gathered(name: String, found: Vec<Found>) -> Self {
        let mut taken = HashSet::new();
        let mut places = Vec::with_capacity(found.len());
        for one in found {
            // 只有单独选的才带下载办法，组里的都已经在本机上。
            let Found::Here(mut place) = one else {
                continue;
            };
            if !matches!(place.kind, PlaceKind::File(_)) {
                let wanted = Name::folder(&place.name);
                let mut names = (1..).map(|number| wanted.attempt(number));
                place.name = names
                    .find(|name| taken.insert(name.to_lowercase()))
                    .expect("数字用不完");
            }
            places.push(place);
        }
        Self {
            source: name.clone(),
            name,
            kind: PlaceKind::Gathered(places),
            lent: None,
            bounds: Bounds::Itself,
        }
    }

    /// 路径最后一段，整个资源库用资源库的名字。
    pub(super) fn name_of(path: &str, repo: &RepositoryRecord) -> String {
        match path.rsplit('/').next() {
            Some(name) if !name.is_empty() => name.to_string(),
            _ => repo.summary.name.clone(),
        }
    }

    /// 整个交出去，不进文件夹里看。
    pub(super) fn whole(&self) -> Vec<TakenFile> {
        let file = |source: String, path: &Path| TakenFile {
            source,
            path: path.display().to_string(),
            ..TakenFile::default()
        };
        match &self.kind {
            PlaceKind::File(path) | PlaceKind::Folder(path) => {
                vec![file(self.source.clone(), path)]
            }
            PlaceKind::Listed(listed) => {
                let files = listed
                    .iter()
                    .map(|(inside, path)| file(join_relative_path(&self.source, inside), path));
                files.collect()
            }
            PlaceKind::Gathered(places) => places.iter().flat_map(Self::whole).collect(),
        }
    }

    /// 里面一个文件也没有，不悄悄略过。
    pub(super) fn empty(&self) -> TakeFailure {
        TakeFailure {
            path: self.source.clone(),
            reason: "是空文件夹，里面没有文件".to_string(),
        }
    }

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
            PlaceKind::Gathered(places) => {
                for place in places {
                    let before = failed.len();
                    let mut inside = place.pieces(failed, cancellation)?;
                    if inside.is_empty() && failed.len() == before {
                        failed.push(place.empty());
                    }
                    if !matches!(place.kind, PlaceKind::File(_)) {
                        for piece in &mut inside {
                            piece.folders.insert(0, place.name.clone());
                        }
                    }
                    pieces.append(&mut inside);
                }
            }
            PlaceKind::Folder(folder) => {
                let mut walk = Walk {
                    root: folder,
                    bounds: &self.bounds,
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
    bounds: &'a Bounds,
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
                // 链接到文件夹的可能绕回上级，不进去；链接到许可范围里的文件照常拿内容。
                let checked = match path.is_dir() {
                    true => Err("它是文件夹的链接，没有跟进去".to_string()),
                    false => self.bounds.hold(self.root, &path),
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
