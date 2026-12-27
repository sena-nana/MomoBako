//! 把各种来源取到暂存：说清楚内容的哈希、想叫什么、从哪来，别的不管。

use super::*;
use crate::services::mutsuki_host::sum_sizes;
use staging::{staged_bytes, Companion, StagedFile};

/// 取来的一件。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) enum Taken {
    Parcel(Box<Parcel>),
    /// 本来就在这个资源库里，不用取。
    Already(Already),
}

impl Taken {
    /// 是请求里的第几件。
    pub(super) fn index(&self) -> usize {
        match self {
            Self::Parcel(parcel) => parcel.index,
            Self::Already(already) => already.index,
        }
    }
}

/// 本来就在库里的一项，比如从自己这里拖出去又拖了回来。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Already {
    pub(super) index: usize,
    /// 现在在哪。
    pub(super) path: String,
    pub(super) parent: String,
    pub(super) name: String,
}

type Report<'r> = &'r dyn Fn(Option<f64>);
/// 一件里没取成的几项：名字和原因。压缩包里的文件才会只有几个取不出来。
type Failures = Vec<(String, Failure)>;

/// 复制时每块多大。
const CHUNK_BYTES: usize = 1024 * 1024;

pub(super) struct Taker<'t> {
    state: &'t RepositoryState,
    repo: &'t RepositoryRecord,
    staging: &'t Staging,
    cancellation: &'t dyn CancellationCheck,
    download: net::Download<'t>,
    pub(super) on_duplicate: DuplicateChoice,
}

impl<'t> Taker<'t> {
    pub(super) fn new(
        state: &'t RepositoryState,
        repo: &'t RepositoryRecord,
        staging: &'t Staging,
        cancellation: &'t dyn CancellationCheck,
        limits: net::DownloadLimits,
    ) -> Self {
        Self {
            state,
            repo,
            staging,
            cancellation,
            download: net::Download::new(limits, cancellation),
            on_duplicate: DuplicateChoice::default(),
        }
    }

    fn root(&self) -> &'t Path {
        Path::new(&self.repo.summary.path)
    }

    /// 取一件。压缩包一件能取出好几项。
    pub(super) fn take(
        &mut self,
        wanted: Wanted,
        report: Report<'_>,
        failures: &mut Failures,
    ) -> Result<Vec<Taken>, Failure> {
        let found = match wanted.source.clone() {
            Source::Local { path, link } => self.local(wanted, &path, link, report)?,
            Source::Library { path, link } => self.library(wanted, &path, link, report)?,
            Source::Bytes { token } => {
                let path = staged_bytes(&self.state.root, &token)?;
                Taken::Parcel(Box::new(self.parcel(wanted, &path, token, true, report)?))
            }
            Source::Url {
                url,
                headers,
                from,
                refuse_pages,
            } => {
                let request = net::Request {
                    url: &url,
                    headers: &headers,
                    from: &from,
                    refuse_pages,
                };
                let parcel = self.url(wanted, &request, report)?;
                Taken::Parcel(Box::new(parcel))
            }
            Source::Archive { path, entries } => {
                return self.archive(wanted, &path, &entries, report, failures);
            }
        };
        Ok(vec![found])
    }

    /// 本机上的文件或文件夹。
    fn local(
        &self,
        wanted: Wanted,
        path: &Path,
        link: bool,
        report: Report<'_>,
    ) -> Result<Taken, Failure> {
        // 顺着链接找到真正的文件：给链接本身建硬链接，收进来的还是个链接。
        let real = canonicalize_local_path(path)
            .map_err(|_| Failure::new("sourceGone", format!("找不到 {}", path.display())))?;
        let root = canonicalize_local_path(self.root())?;
        if let Ok(inside) = real.strip_prefix(&root) {
            let inside = inside.to_string_lossy().replace('\\', "/");
            if inside.is_empty() {
                return Err(Failure::new("importRejected", "不能把资源库收进它自己"));
            }
            if !is_unlisted_path(&inside) {
                return self.library(wanted, &inside, link, report);
            }
        }
        if real.is_dir() && root.starts_with(&real) {
            return Err(Failure::new(
                "importRejected",
                "这个文件夹里装着资源库，不能收进它自己",
            ));
        }
        // 名字按用户看到的那个，不按链接指着的。
        let name = path.file_name().or(real.file_name());
        let name = name
            .map(|name| name.to_string_lossy().to_string())
            .ok_or_else(|| Failure::new("importRejected", "不能收整个磁盘"))?;
        let parcel = self.parcel(wanted, &real, name, link, report)?;
        Ok(Taken::Parcel(Box::new(parcel)))
    }

    /// 已经在库里的一项：要都留就复制一份，不然它自己就是「库里已经有的那件」。
    fn library(
        &self,
        wanted: Wanted,
        path: &str,
        link: bool,
        report: Report<'_>,
    ) -> Result<Taken, Failure> {
        let path = normalize_entry_path(path)?;
        let source = resolve_repository_relative_path(self.root(), &path)?;
        let name = operation::entry_name(&path).to_string();
        if !source.exists() {
            return Err(Failure::new("sourceGone", format!("「{name}」不在了")));
        }
        if self.on_duplicate != DuplicateChoice::KeepBoth {
            return Ok(Taken::Already(Already {
                index: wanted.index,
                path,
                parent: wanted.parent,
                name: wanted.name.unwrap_or(name),
            }));
        }
        if source.is_dir() && format!("{}/", wanted.parent).starts_with(&format!("{path}/")) {
            return Err(Failure::new(
                "importRejected",
                "不能把文件夹复制到它自己里面",
            ));
        }
        let mut parcel = self.parcel(wanted, &source, name, link, report)?;
        parcel.compare = false;
        parcel.copied_from = Some(path);
        Ok(Taken::Parcel(Box::new(parcel)))
    }

    /// 取一个网址。
    fn url(
        &mut self,
        mut wanted: Wanted,
        request: &net::Request<'_>,
        report: Report<'_>,
    ) -> Result<Parcel, Failure> {
        let (staged, target) = self.staging.slot();
        let received = self.download.fetch(request, &target, &|bytes, total| {
            let total = total.filter(|total| *total > 0);
            report(total.map(|total| bytes as f64 / total as f64));
        })?;
        // 写标记会动修改时间，在看它的样子以前写。
        web_mark::mark_from_internet(&target);
        let name = wanted.name.take().unwrap_or(received.name);
        let source = wanted.metadata.entry(origin::SOURCE_URL.to_string());
        source.or_insert_with(|| serde_json::json!(origin::plain_address(request.url)));
        let file = StagedFile {
            path: String::new(),
            size: received.size,
            hash: received.hash,
            stamp: operation::file_stamp(&target)?,
            linked: false,
        };
        self.finish(wanted, staged, name, false, vec![file])
    }

    /// 把一个文件或文件夹取到暂存。
    fn parcel(
        &self,
        mut wanted: Wanted,
        source: &Path,
        name: String,
        link: bool,
        report: Report<'_>,
    ) -> Result<Parcel, Failure> {
        let (staged, target) = self.staging.slot();
        let is_folder = source.is_dir();
        let total = total_bytes(source)?;
        let done = std::cell::Cell::new(0_u64);
        let moved = |bytes: u64| {
            done.set(done.get() + bytes);
            report((total > 0).then(|| done.get() as f64 / total as f64));
        };
        let mut files = Vec::new();
        if is_folder {
            self.bring_folder(source, &target, "", link, &moved, &mut files)?;
        } else {
            files.push(self.bring(source, &target, link, &moved)?);
        }
        let name = wanted.name.take().unwrap_or(name);
        self.finish(wanted, staged, name, is_folder, files)
    }

    /// 取好了，写成一项。同一份内容要放在几处的，另外几份也先备好。
    fn finish(
        &self,
        wanted: Wanted,
        staged: String,
        name: String,
        is_folder: bool,
        files: Vec<StagedFile>,
    ) -> Result<Parcel, Failure> {
        let mut companions = Vec::with_capacity(wanted.companions.len());
        for (parent, name) in wanted.companions {
            let (other, target) = self.staging.slot();
            let copied = self.bring(&self.staging.path(&staged), &target, true, &|_| {})?;
            companions.push(Companion {
                staged: other,
                parent,
                name: naming::usable(&name),
                linked: copied.linked,
                target: None,
            });
        }
        Ok(Parcel {
            index: wanted.index,
            staged,
            parent: wanted.parent,
            name: naming::usable(&name),
            is_folder,
            files,
            metadata: wanted.metadata,
            origins: wanted.origins,
            tags: wanted.tags,
            companions,
            compare: !wanted.trashed,
            instead_of: wanted.instead_of,
            trashed: wanted.trashed,
            copied_from: None,
            target: None,
        })
    }

    fn bring_folder(
        &self,
        source: &Path,
        target: &Path,
        inside: &str,
        link: bool,
        moved: &dyn Fn(u64),
        files: &mut Vec<StagedFile>,
    ) -> Result<(), Failure> {
        fs::create_dir(target).map_err(io_error)?;
        for entry in fs::read_dir(source).map_err(io_error)? {
            self.cancellation.checkpoint()?;
            let entry = entry.map_err(io_error)?;
            let name = entry.file_name();
            let shown = name.to_string_lossy();
            if is_internal_repository_dir(&shown) {
                continue;
            }
            // 不顺着链接走：链接能指到任何地方，也能绕成一圈。
            let kind = entry.file_type().map_err(io_error)?;
            let path = join_relative_path(inside, &shown);
            let to = target.join(&name);
            if kind.is_dir() {
                self.bring_folder(&entry.path(), &to, &path, link, moved, files)?;
            } else if kind.is_file() {
                let file = self.bring(&entry.path(), &to, link, moved)?;
                files.push(StagedFile { path, ..file });
            }
        }
        Ok(())
    }

    /// 取一个文件，边取边算哈希。取的时候它变了就重来一次，还在变就不收：半截的文件不能进库。
    fn bring(
        &self,
        source: &Path,
        target: &Path,
        link: bool,
        moved: &dyn Fn(u64),
    ) -> Result<StagedFile, Failure> {
        for _ in 0..2 {
            let before = operation::file_stamp(source)?;
            let linked = link && fs::hard_link(source, target).is_ok();
            let (size, hash) = if linked {
                self.read_through(target, None, moved)?
            } else {
                let mut output = File::create_new(target).map_err(io_error)?;
                let read = self.read_through(source, Some(&mut output), moved)?;
                web_mark::carry_web_mark(source, target);
                if let Ok(modified) = fs::metadata(source).and_then(|source| source.modified()) {
                    output.set_modified(modified).map_err(io_error)?;
                }
                // 之后这一份可能是唯一的一份，断电不能只剩一个空壳。
                output.sync_all().map_err(io_error)?;
                read
            };
            #[cfg(test)]
            test_support::gather_taken(source);
            if operation::file_stamp(source)? == before && size == before.0 as u64 {
                return Ok(StagedFile {
                    path: String::new(),
                    size,
                    hash,
                    // 硬链接两边是同一份，这会儿再看可能已经是改过的，用读以前的。
                    stamp: match linked {
                        true => before,
                        false => operation::file_stamp(target)?,
                    },
                    linked,
                });
            }
            fs::remove_file(target).map_err(io_error)?;
        }
        Err(Failure::passing(
            "sourceChanged",
            "文件还在变，等它写完再收",
        ))
    }

    /// 从头读到尾，交回大小和哈希；给了 `output` 就同时写进去。
    fn read_through(
        &self,
        source: &Path,
        mut output: Option<&mut File>,
        moved: &dyn Fn(u64),
    ) -> Result<(u64, String), Failure> {
        let mut input = File::open(source).map_err(io_error)?;
        let mut hash = Sha256::new();
        let mut size = 0_u64;
        let mut chunk = vec![0; CHUNK_BYTES];
        loop {
            self.cancellation.checkpoint()?;
            let read = input.read(&mut chunk).map_err(io_error)?;
            if read == 0 {
                return Ok((size, format!("sha256:{}", hex::encode(hash.finalize()))));
            }
            hash.update(&chunk[..read]);
            if let Some(output) = output.as_mut() {
                #[cfg(test)]
                test_support::gather_space(read as u64).map_err(io_error)?;
                output.write_all(&chunk[..read]).map_err(io_error)?;
            }
            size += read as u64;
            moved(read as u64);
        }
    }

    /// 压缩包里的几项。选中的每一项各算一项，它在包里的上级不带；没选就是包里最外面的每一项。
    fn archive(
        &mut self,
        wanted: Wanted,
        path: &str,
        entries: &[String],
        report: Report<'_>,
        failures: &mut Failures,
    ) -> Result<Vec<Taken>, Failure> {
        let outer = outer_archive(path);
        let name = operation::entry_name(&path.replace('\\', "/")).to_string();
        let (outer, known_as) = if Path::new(outer).is_absolute() {
            (PathBuf::from(outer), name.clone())
        } else {
            let file = self.state.resolve_file_path(FileReadRequest {
                repo_id: self.repo.summary.repo_id.clone(),
                path: outer.to_string(),
            })?;
            (file, path.to_string())
        };
        let stop = || self.cancellation.checkpoint();
        let place = locate(&outer, &format!("{path}//"), &stop)?
            .map_err(|_| Failure::new("archiveLocked", format!("{name} 有密码，先打开它输密码")))?;
        let archive = &place.archive;
        let indexes = match entries.is_empty() {
            true => archive.files_under(&[String::new()]),
            false => archive.files_under(entries),
        };
        if indexes.is_empty() {
            return Err(Failure::new("importRejected", "里面没有文件"));
        }
        let total = sum_sizes(indexes.iter().map(|index| archive.files[*index].size));
        let mut found = BTreeMap::<(String, String), (String, bool, Vec<StagedFile>)>::new();
        let handed = archive.hand_out(
            &indexes,
            &stop,
            &|bytes| {
                let total = total.filter(|total| *total > 0);
                report(total.map(|total| bytes as f64 / total as f64));
            },
            &mut |index, file| {
                let (above, top, rest) = split_chosen(&archive.files[index].path, entries);
                let (staged, is_folder, files) = found
                    .entry((above.to_string(), top.to_string()))
                    .or_insert_with(|| (self.staging.slot().0, rest.is_some(), Vec::new()));
                let mut target = self.staging.path(staged);
                if let Some(rest) = rest.filter(|_| *is_folder) {
                    target.extend(rest.split('/'));
                    fs::create_dir_all(target.parent().unwrap_or(&target)).map_err(io_error)?;
                }
                // 从网上下载来的包，里面的也算从网上来。
                web_mark::carry_web_mark(&outer, file);
                let file = self
                    .bring(file, &target, true, &|_| {})
                    .map_err(|failure| failure.reason)?;
                files.push(StagedFile {
                    path: rest.unwrap_or_default().to_string(),
                    ..file
                });
                Ok(())
            },
        )?;
        for (index, reason) in handed {
            let path = archive.files[index].path.clone();
            failures.push((path, Failure::new("importRejected", reason)));
        }
        let mut taken = Vec::with_capacity(found.len());
        for ((_, name), (staged, is_folder, files)) in found {
            // 一个文件都没取成的不收。
            if files.is_empty() {
                continue;
            }
            let mut wanted = wanted.clone();
            wanted.metadata.insert(
                origin::EXTRACTED_FROM.to_string(),
                serde_json::json!(known_as),
            );
            let parcel = self.finish(wanted, staged, name, is_folder, files)?;
            taken.push(Taken::Parcel(Box::new(parcel)));
        }
        Ok(taken)
    }
}

/// 包里的一个文件属于选中的哪一项：那一项在包里的上级、它的名字、文件在它里面的路径。
fn split_chosen<'p>(path: &'p str, chosen: &[String]) -> (&'p str, &'p str, Option<&'p str>) {
    let chosen = chosen.iter().find(|chosen| {
        path.strip_prefix(chosen.as_str())
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    });
    let at = chosen.and_then(|chosen| chosen.rfind('/').map(|at| at + 1));
    let (above, below) = path.split_at(at.unwrap_or(0));
    match below.split_once('/') {
        Some((top, rest)) => (above, top, Some(rest)),
        None => (above, below, None),
    }
}

/// 一共多少字节，报进度用。
fn total_bytes(path: &Path) -> Result<u64, String> {
    let metadata = fs::symlink_metadata(path).map_err(io_error)?;
    if !metadata.is_dir() {
        return Ok(if metadata.is_file() {
            metadata.len()
        } else {
            0
        });
    }
    let mut total = 0;
    for entry in fs::read_dir(path).map_err(io_error)? {
        total += total_bytes(&entry.map_err(io_error)?.path())?;
    }
    Ok(total)
}
