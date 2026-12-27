//! 把压缩包里的文件取出来，放进资源库。
//!
//! 分两段：解压时不占资源库的锁，一批解好以后拿着写锁把它们移到目标文件夹；全部放好再同步一次，给每个新素材记下
//! 是从哪个包取的（`extractedFrom`）。已有的文件不覆盖，重名的加编号。中途取消时放好的留着。

use super::*;
use crate::services::mutsuki_host::{sum_sizes, OpenArchive};

/// 新素材记着来自哪个包的字段，值是包在资源库里的路径。
const EXTRACTED_FROM: &str = "extractedFrom";

/// 资源库里要用到的几件事，由长任务照自己拿锁的方式做。
pub(crate) struct Extraction<'a> {
    pub(crate) state: &'a RepositoryState,
    pub(crate) cancellation: &'a dyn CancellationCheck,
    pub(crate) report: &'a dyn Fn(ArchiveExtractProgress),
    /// 拿着写锁做一件事。
    pub(crate) locked: &'a dyn Fn(&mut dyn FnMut() -> Result<(), String>) -> Result<(), String>,
}

impl Extraction<'_> {
    /// 取出来、放好、同步。
    pub(crate) fn run(
        &self,
        request: ArchiveExtractRequest,
    ) -> Result<ArchiveExtractResponse, String> {
        let state = self.state;
        self.cancellation.checkpoint()?;
        state.ensure_initialized()?;
        let repo = state.load_repository_record(&request.repo_id)?;
        ensure_repository_supports_local_write_access(&repo, "extracting archives")?;
        let repo_root = PathBuf::from(&repo.summary.path);
        let target_path = normalize_directory_path(&request.target_path)?;
        let target = resolve_repository_relative_path(&repo_root, &target_path)?;
        if target.is_file() {
            return Err(format!("{target_path} 是一个文件，不能放东西进去"));
        }

        let outer = state.resolve_file_path(FileReadRequest {
            repo_id: request.repo_id.clone(),
            path: outer_archive(&request.archive_path).to_string(),
        })?;
        let stop = || self.cancellation.checkpoint();
        let inside = format!("{}//", request.archive_path);
        let place = locate(&outer, &inside, &stop)?
            .map_err(|locked| format!("{} 有密码，先打开它输密码", locked.archive_path))?;
        let wanted = match request.entries.is_empty() {
            true => place.archive.files_under(&[String::new()]),
            false => place.archive.files_under(&request.entries),
        };
        if wanted.is_empty() {
            return Err("里面没有文件".to_string());
        }
        let mut layout = Layout::new(&target, &request.entries);
        let name = operation::entry_name(&request.archive_path).to_string();
        let mut operation = self.begin(&request.repo_id, name)?;
        let sizes = wanted.iter().map(|index| place.archive.files[*index].size);
        let total_bytes = sum_sizes(sizes);
        let placed = std::cell::RefCell::new(Vec::<String>::new());
        let report = |bytes: u64| {
            (self.report)(ArchiveExtractProgress {
                bytes,
                total_bytes,
                placed: placed.borrow().len(),
                total_files: wanted.len(),
            });
        };
        report(0);
        let handed = place
            .archive
            .hand_out(&wanted, &stop, &report, &mut |index, file| {
                let path = &place.archive.files[index].path;
                (self.locked)(&mut || {
                    let relative = layout.place(path);
                    let full = join_relative_path(&target_path, &relative);
                    operation.resume()?;
                    let new = std::iter::once((full.as_str(), false));
                    let put = operation
                        .expect(&Expected::outermost_new(&repo_root, new))
                        .and_then(|()| layout.put(&relative, file))
                        .and_then(|()| operation.placed(&full));
                    operation.pause();
                    put?;
                    placed.borrow_mut().push(full);
                    Ok(())
                })
            });
        let paths = placed.into_inner();
        // 半路停下时放好的已经在资源库里了，照样同步，不然要等下次扫描才看得到。
        if !paths.is_empty() {
            (self.locked)(&mut || {
                state.sync_repository(SyncRequest {
                    repo_id: request.repo_id.clone(),
                })?;
                remember_source(state, &repo, &paths, &request.archive_path)?;
                operation.resume()?;
                operation.settle()
            })?;
        }
        // 半路停下时，放好的也能一次撤掉。
        operation.finish(None)?;
        let failed = handed?;
        for (index, reason) in &failed {
            let path = &place.archive.files[*index].path;
            eprintln!("压缩包里有一个没取出来：{path}：{reason}");
        }
        if let ([], [(_, reason), ..]) = (&paths[..], &failed[..]) {
            return Err(reason.clone());
        }
        Ok(ArchiveExtractResponse {
            repo_id: request.repo_id,
            target_path,
            paths,
            failed: failures(&place.archive, failed),
        })
    }
}

impl<'a> Extraction<'a> {
    /// 登记成一件事。解压要很久，两次移动之间把恢复锁让出来。
    fn begin(&self, repo_id: &str, archive: String) -> Result<Operation<'a>, String> {
        let state = self.state;
        let mut begun = None;
        (self.locked)(&mut || {
            let archive = archive.clone();
            let mut operation = Operation::begin(
                state,
                repo_id,
                state.desktop_origin(),
                OperationKind::Import,
                move |count| format!("从「{archive}」里取出来 {count} 项"),
            )?;
            operation.pause();
            begun = Some(operation);
            Ok(())
        })?;
        begun.ok_or_else(|| "没能开始解压".to_string())
    }
}

fn failures(archive: &OpenArchive, failed: Vec<(usize, String)>) -> Vec<ArchiveExtractFailure> {
    let failed = failed.into_iter().map(|(index, reason)| {
        let path = archive.files[index].path.clone();
        ArchiveExtractFailure { path, reason }
    });
    failed.collect()
}

/// 每个文件放到目标文件夹里的哪儿。
struct Layout<'a> {
    target: &'a Path,
    chosen: &'a [String],
    /// 包里最上面那一段名字 -> 放进来以后叫什么。同一个文件夹里的文件要跟着它一起改名。
    names: HashMap<String, String>,
}

impl<'a> Layout<'a> {
    fn new(target: &'a Path, chosen: &'a [String]) -> Self {
        Self {
            target,
            chosen,
            names: HashMap::new(),
        }
    }

    /// 包里的一个文件放在目标文件夹里的哪儿，交回相对路径。
    fn place(&mut self, path: &str) -> String {
        // 选中的那一项自己放在目标文件夹里，它在包里的上级不带。
        let chosen = self.chosen.iter().find(|chosen| {
            path.strip_prefix(chosen.as_str())
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        });
        let skipped = chosen.and_then(|chosen| chosen.rfind('/').map(|at| at + 1));
        let path = &path[skipped.unwrap_or(0)..];
        let (top, rest) = match path.split_once('/') {
            Some((top, rest)) => (top, Some(rest)),
            None => (path, None),
        };
        let name = match (rest, self.names.get(top)) {
            (Some(_), Some(name)) => name.clone(),
            _ => {
                let name = self.free_name(top, rest.is_some());
                self.names.insert(top.to_string(), name.clone());
                name
            }
        };
        match rest {
            Some(rest) => format!("{name}/{rest}"),
            None => name,
        }
    }

    /// 把取好的文件移到 `relative`。
    fn put(&self, relative: &str, file: &Path) -> Result<(), String> {
        let mut place = self.target.to_path_buf();
        place.extend(relative.split('/'));
        if place.exists() {
            return Err(format!("已经有同名的文件：{relative}"));
        }
        if let Some(parent) = place.parent() {
            fs::create_dir_all(parent).map_err(io_error)?;
        }
        move_file(file, &place)
    }

    /// 目标文件夹里还没有的名字：`a.png` 有了就叫 `a (2).png`。
    fn free_name(&self, name: &str, folder: bool) -> String {
        let (stem, end) = match name.rfind('.').filter(|at| *at > 0 && !folder) {
            Some(at) => name.split_at(at),
            None => (name, ""),
        };
        let numbered = (2..).map(|number| format!("{stem} ({number}){end}"));
        let mut names = std::iter::once(name.to_string()).chain(numbered);
        names
            .find(|name| !self.target.join(name).exists())
            .unwrap_or_else(|| name.to_string())
    }
}

/// 移到目标位置。临时目录和资源库不在同一个盘时改成复制，修改时间照旧。
fn move_file(file: &Path, place: &Path) -> Result<(), String> {
    if fs::rename(file, place).is_ok() {
        return Ok(());
    }
    let mut source = File::open(file).map_err(io_error)?;
    let modified = source.metadata().and_then(|info| info.modified());
    publish_reader_atomically(&mut source, place, &NeverCancelled, |written| {
        if let Ok(modified) = modified {
            let written = OpenOptions::new().write(true).open(written);
            if let Err(error) = written.and_then(|written| written.set_modified(modified)) {
                eprintln!("取出来的文件改不了修改时间：{}：{error}", place.display());
            }
        }
        Ok(())
    })
}

/// 给新素材记下是从哪个包里取的。
fn remember_source(
    state: &RepositoryState,
    repo: &RepositoryRecord,
    paths: &[String],
    archive_path: &str,
) -> Result<(), String> {
    let assets = state.asset_ids_at(&repo.summary.repo_id, paths)?;
    let mut connection = state.open_repository_connection(
        &repo.summary.repo_id,
        &repo.summary.path,
        &repo.backend_record,
    )?;
    let tx = connection.transaction().map_err(db_error)?;
    let source = serde_json::json!(archive_path);
    for asset_id in assets.values() {
        asset_store::put_metadata(&tx, asset_id, EXTRACTED_FROM, &source, &now_rfc3339())
            .map_err(db_error)?;
    }
    tx.commit().map_err(db_error)
}
