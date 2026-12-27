//! 取用：把素材交到资源库外面。复制、拖出、用别的软件打开和导出都从这里找文件、备文件。
//!
//! 一次取用分三步：找到每一项在本机的哪儿（在线的先下载），数出全部文件、看目标盘放不放得下，再一个个转格式、
//! 写出去。一个文件没成不碍别的；取消、盘满和压缩包写坏才停下。只读资源库，不占写锁。
//!
//! - `sources.rs`：找文件；
//! - `names.rs`：交出去叫什么；
//! - `convert.rs`：转格式和改大小；
//! - `staging.rs`：暂存目录和它的清理；
//! - `output.rs`：写文件夹和压缩包；
//! - `details.rs`：标签、评分和来源；
//! - `disk.rs`：剩余空间。

use super::*;

mod convert;
mod details;
mod disk;
mod names;
mod output;
mod sources;
mod staging;
#[cfg(test)]
mod tests;

use convert::{is_picture, write_clipboard_picture, Converted, Converter};
pub(crate) use disk::free_bytes;
use disk::{ensure_room, size_text};
use names::Name;
use output::{ArchiveOutput, Copying, FolderOutput, Halt, Output};
use sources::{Finder, Piece, Place, PlaceKind};
pub(crate) use staging::clear_staging;
use staging::Staging;

const DISK_FULL: &str = "磁盘写满了。已经写好的留着，没写完的删掉了。";
/// 转格式失败时剩得比这还少，就当是盘满了。
const NEARLY_FULL: u64 = 4 * 1024 * 1024;

/// 取用要用到的外部世界，由长任务交进来，测试里换成假的。
pub(crate) struct Take<'a> {
    pub(crate) state: &'a RepositoryState,
    pub(crate) cancellation: &'a dyn CancellationCheck,
    pub(crate) report: &'a dyn Fn(TakeProgress),
    /// 这个文件夹所在的盘还剩多少字节。
    pub(crate) free_bytes: &'a dyn Fn(&Path) -> Option<u64>,
}

/// 已经写到哪了。
#[derive(Default)]
struct Tally {
    phase: &'static str,
    done: std::cell::Cell<usize>,
    total: std::cell::Cell<usize>,
    bytes: std::cell::Cell<u64>,
    current: std::cell::RefCell<String>,
}

impl Tally {
    fn new(phase: &'static str) -> Self {
        Self {
            phase,
            ..Self::default()
        }
    }
}

/// 一处东西和它里面的文件。
struct Batch {
    place: Place,
    pieces: Vec<Piece>,
}

impl Take<'_> {
    pub(crate) fn run(&self, request: TakeRequest) -> Result<TakeResponse, String> {
        self.cancellation.checkpoint()?;
        self.state.ensure_initialized()?;
        if request.items.is_empty() {
            return Err("没有选中东西".to_string());
        }
        let repo = self.state.load_repository_record(&request.repo_id)?;
        let converter = Converter::new(request.convert.as_ref())?;
        let staging = Staging::create(&self.state.root_path(), staging::LIMIT)?;
        let result = match &request.target {
            TakeTarget::Staging => self.stage(&request, &repo, converter.as_ref(), &staging),
            TakeTarget::Folder {
                path,
                naming,
                metadata,
            } => {
                let folder = self.destination(&repo, path)?;
                let plan = Export::new(&repo, converter.as_ref(), *naming, *metadata, &staging);
                self.export(&request.items, plan, &folder, || {
                    Ok(Output::Folder(FolderOutput::new(folder.clone())))
                })
            }
            TakeTarget::Archive {
                path,
                naming,
                metadata,
            } => {
                let place = self.destination(&repo, path)?;
                let folder = place.parent().unwrap_or(&place).to_path_buf();
                let plan = Export::new(&repo, converter.as_ref(), *naming, *metadata, &staging);
                self.export(&request.items, plan, &folder, || {
                    ArchiveOutput::create(&place).map(Output::Archive)
                })
            }
        };
        match &result {
            Ok(response) => {
                for failure in &response.failed {
                    crate::app_log!(
                        "warn",
                        "take",
                        "itemFailed",
                        "有一个没取出来。",
                        serde_json::json!({ "path": failure.path, "reason": failure.reason })
                    );
                }
            }
            Err(error) => crate::app_log!(
                "warn",
                "take",
                "stopped",
                "取用没有做完。",
                serde_json::json!({ "repoId": request.repo_id, "reason": error })
            ),
        }
        result
    }

    /// 目标要是完整的路径，而且不在这个资源库里面：放进去会被当成新素材收进来。
    fn destination(&self, repo: &RepositoryRecord, path: &str) -> Result<PathBuf, String> {
        let path = PathBuf::from(path.trim());
        let climbs = path
            .components()
            .any(|part| part == std::path::Component::ParentDir);
        if !path.is_absolute() || climbs {
            return Err("要给出目标的完整路径".to_string());
        }
        let existing = path.ancestors().find(|folder| folder.exists());
        let existing = existing.ok_or_else(|| "目标所在的盘打不开".to_string())?;
        let real = existing.canonicalize().map_err(io_error)?;
        if let Ok(root) = Path::new(&repo.summary.path).canonicalize() {
            if real.starts_with(&root) {
                return Err("目标在这个资源库里面，请选外面的文件夹".to_string());
            }
        }
        Ok(path)
    }

    /// 找到每一项。找不到的记下来，全都找不到才算失败。
    fn find_all(
        &self,
        items: &[TakeItem],
        repo: &RepositoryRecord,
        staging: &Staging,
        failed: &mut Vec<TakeFailure>,
        tally: &Tally,
    ) -> Result<Vec<Place>, String> {
        let finder = Finder {
            state: self.state,
            repo,
            staging,
        };
        tally.total.set(items.len());
        let mut places = Vec::new();
        for item in items {
            self.cancellation.checkpoint()?;
            self.show(tally, &item.path);
            match finder.find(item) {
                Ok(found) => places.extend(found),
                Err(reason) => failed.push(TakeFailure {
                    path: item.path.clone(),
                    reason,
                }),
            }
        }
        match (&places[..], &failed[..]) {
            ([], [failure, ..]) => Err(failure.reason.clone()),
            _ => Ok(places),
        }
    }

    fn show(&self, tally: &Tally, current: &str) {
        let name = current.trim_end_matches('/').rsplit('/').next();
        *tally.current.borrow_mut() = name.unwrap_or(current).to_string();
        self.tell(tally);
    }

    fn tell(&self, tally: &Tally) {
        let (done, total) = (tally.done.get(), tally.total.get());
        (self.report)(TakeProgress {
            phase: tally.phase.to_string(),
            label: tally.current.borrow().clone(),
            current: done,
            total,
            percent: (total > 1).then(|| done as f32 / total as f32 * 100.0),
        });
    }

    /// 备给剪贴板、拖放和别的软件：不用转的直接交原来的位置，不复制。
    fn stage(
        &self,
        request: &TakeRequest,
        repo: &RepositoryRecord,
        converter: Option<&Converter>,
        staging: &Staging,
    ) -> Result<TakeResponse, String> {
        let tally = Tally::new("stage");
        let mut failed = Vec::new();
        let places = self.find_all(&request.items, repo, staging, &mut failed, &tally)?;
        let picture = match &places[..] {
            [place] if request.picture => self.clipboard_picture(place, staging),
            _ => None,
        };
        let mut response = match converter {
            Some(converter) => {
                let mut plan =
                    Export::new(repo, Some(converter), TakeNaming::Original, false, staging);
                plan.leave_untouched = true;
                let folder = staging.path().join("out");
                fs::create_dir_all(&folder).map_err(io_error)?;
                let output = Output::Folder(FolderOutput::new(folder));
                self.write_out(places, plan, output, failed, &tally)?
            }
            None => {
                let mut files = Vec::new();
                for place in places {
                    let file = |source: String, path: &Path| TakenFile {
                        source,
                        path: path.display().to_string(),
                        ..TakenFile::default()
                    };
                    match &place.kind {
                        PlaceKind::Folder(_) if place.source.is_empty() => {
                            return Err("整个资源库请用导出".to_string())
                        }
                        PlaceKind::File(path) | PlaceKind::Folder(path) => {
                            files.push(file(place.source.clone(), path));
                        }
                        PlaceKind::Listed(listed) => {
                            files.extend(listed.iter().map(|(inside, path)| {
                                file(join_relative_path(&place.source, inside), path)
                            }))
                        }
                    }
                }
                TakeResponse {
                    files,
                    failed,
                    ..TakeResponse::default()
                }
            }
        };
        staging.check_size()?;
        response.output = None;
        response.picture = picture;
        let staged = staging.path().to_string_lossy();
        let used = |path: &String| path.starts_with(staged.as_ref());
        if response.picture.is_some() || response.files.iter().any(|file| used(&file.path)) {
            staging.keep();
        }
        Ok(response)
    }

    /// 单张图另做一张给剪贴板。做不出来不碍文件。
    fn clipboard_picture(&self, place: &Place, staging: &Staging) -> Option<String> {
        let PlaceKind::File(file) = &place.kind else {
            return None;
        };
        let extension = extension_of(&place.name);
        if !is_picture(&extension) {
            return None;
        }
        let output = staging.work_file().ok()?;
        match write_clipboard_picture(file, &extension, &output) {
            Ok(()) => Some(output.display().to_string()),
            Err(error) => {
                crate::app_log!(
                    "warn",
                    "take",
                    "pictureFailed",
                    "复制时画面没做出来，只给文件。",
                    serde_json::json!({ "path": place.source, "error": error })
                );
                None
            }
        }
    }

    /// 导出到文件夹或压缩包。先看放不放得下，再开始写。
    fn export(
        &self,
        items: &[TakeItem],
        plan: Export<'_>,
        folder: &Path,
        open: impl FnOnce() -> Result<Output, String>,
    ) -> Result<TakeResponse, String> {
        let tally = Tally::new("export");
        let mut failed = Vec::new();
        let places = self.find_all(items, plan.repo, plan.staging, &mut failed, &tally)?;
        let batches = self.batches(places, &mut failed)?;
        // 转格式的大小事先不知道，只算照原样复制的。
        let pieces = batches.iter().flat_map(|batch| &batch.pieces);
        let copied = pieces
            .filter(|piece| plan.converter.is_none() || !is_picture(&extension_of(&piece.name)));
        let needed = copied.map(|piece| piece.bytes).sum();
        // 文件夹到真要写的时候才建，之前问它所在的盘。
        let existing = folder.ancestors().find(|folder| folder.exists());
        ensure_room(needed, (self.free_bytes)(existing.unwrap_or(folder)))?;
        fs::create_dir_all(folder).map_err(|error| format!("文件夹建不了：{error}"))?;
        self.write_batches(batches, plan, open()?, failed, &tally)
    }

    fn batches(
        &self,
        places: Vec<Place>,
        failed: &mut Vec<TakeFailure>,
    ) -> Result<Vec<Batch>, String> {
        let mut batches = Vec::new();
        for place in places {
            let pieces = place.pieces(failed, self.cancellation)?;
            batches.push(Batch { place, pieces });
        }
        Ok(batches)
    }

    fn write_out(
        &self,
        places: Vec<Place>,
        plan: Export<'_>,
        output: Output,
        mut failed: Vec<TakeFailure>,
        tally: &Tally,
    ) -> Result<TakeResponse, String> {
        let batches = self.batches(places, &mut failed)?;
        self.write_batches(batches, plan, output, failed, tally)
    }

    fn write_batches(
        &self,
        batches: Vec<Batch>,
        plan: Export<'_>,
        mut output: Output,
        mut failed: Vec<TakeFailure>,
        tally: &Tally,
    ) -> Result<TakeResponse, String> {
        let count = batches.iter().map(|batch| batch.pieces.len()).sum();
        tally.total.set(count);
        // 在资源库里的路径和写好以后在输出里的路径，写信息用。
        let mut written = Vec::new();
        let mut files = Vec::new();
        let digits = batches.len().to_string().len().max(2);
        for (index, batch) in batches.iter().enumerate() {
            let number = format!("{:0digits$}", index + 1);
            let whole = !matches!(batch.place.kind, PlaceKind::File(_));
            let mut top = None;
            for piece in &batch.pieces {
                self.cancellation.checkpoint()?;
                self.show(tally, &piece.source);
                let name = match whole {
                    true => Name::file(&piece.name),
                    false => plan.name(Name::file(&piece.name), &number),
                };
                let folder = match (&top, whole) {
                    (_, false) => String::new(),
                    (Some(top), true) => String::clone(top),
                    (None, true) => {
                        let wanted = plan.name(Name::folder(&batch.place.name), &number);
                        let opened = output.open_folder(&wanted).map_err(Halt::reason)?;
                        top.insert(opened).clone()
                    }
                };
                let folder = piece.folders.iter().fold(folder, |parent, name| {
                    join_relative_path(&parent, &Name::folder(name).attempt(1))
                });
                match self.write_piece(&plan, piece, name, &folder, &mut output, tally) {
                    Ok(file) => {
                        if let Some(inside) = &file.inside {
                            written.push((piece.source.clone(), inside.clone()));
                        }
                        files.push(file.taken);
                    }
                    Err(Halt::Stop(reason)) => return Err(reason),
                    Err(Halt::Skip(reason)) => failed.push(TakeFailure {
                        path: piece.source.clone(),
                        reason,
                    }),
                }
                tally.done.set(tally.done.get() + 1);
                self.tell(tally);
            }
        }
        if files.is_empty() {
            let reason = failed.first().map(|failure| failure.reason.clone());
            return Err(reason.unwrap_or_else(|| "里面没有文件".to_string()));
        }
        if plan.metadata {
            let place = plan.staging.work_file()?;
            let details = details::describe(self.state, plan.repo, &written)?;
            fs::write(&place, details).map_err(io_error)?;
            output
                .put(
                    "",
                    &Name::file(details::FILE_NAME),
                    &place,
                    &self.copying(&|_| {}),
                )
                .map_err(Halt::reason)?;
        }
        self.cancellation.checkpoint()?;
        Ok(TakeResponse {
            output: Some(output.finish()?.display().to_string()),
            files,
            failed,
            bytes: tally.bytes.get(),
            picture: None,
        })
    }

    fn copying<'b>(&'b self, wrote: &'b dyn Fn(u64)) -> Copying<'b> {
        Copying {
            cancellation: self.cancellation,
            wrote,
        }
    }

    /// 要转就先转到临时文件，再写进输出；临时文件用完就删。
    fn write_piece(
        &self,
        plan: &Export<'_>,
        piece: &Piece,
        name: Name,
        folder: &str,
        output: &mut Output,
        tally: &Tally,
    ) -> Result<WrittenFile, Halt> {
        let mut note = None;
        let mut name = name;
        let mut converted = None;
        if let Some(converter) = plan.converter {
            let work = Scratch(plan.staging.work_file().map_err(Halt::Stop)?);
            let spare = Scratch(plan.staging.work_file().map_err(Halt::Stop)?);
            let extension = extension_of(&piece.name);
            let done = converter.apply(&piece.file, &extension, &work.0, &spare.0);
            match done.map_err(|reason| self.blame_disk(plan.staging.path(), reason))? {
                Converted::AsIs(said) => note = said,
                Converted::Written(extension, said) => {
                    note = said;
                    name = name.with_extension(&extension);
                    converted = Some(work);
                }
            }
        }
        if converted.is_none()
            && plan.leave_untouched
            && piece.folders.is_empty()
            && folder.is_empty()
        {
            return Ok(WrittenFile {
                inside: None,
                taken: TakenFile {
                    source: piece.source.clone(),
                    path: piece.file.display().to_string(),
                    converted: false,
                    note,
                },
            });
        }
        let wrote = |bytes: u64| {
            tally.bytes.set(tally.bytes.get() + bytes);
            self.tell(tally);
        };
        let file = converted.as_ref().map_or(&piece.file, |work| &work.0);
        let inside = output.put(folder, &name, file, &self.copying(&wrote))?;
        Ok(WrittenFile {
            taken: TakenFile {
                source: piece.source.clone(),
                path: output.shown(&inside),
                converted: converted.is_some(),
                note,
            },
            inside: Some(inside),
        })
    }

    /// 转不成时分清是这个文件的问题还是盘满了：编码库和插件报的原因各种各样，看剩余空间最准。
    fn blame_disk(&self, folder: &Path, reason: String) -> Halt {
        match (self.free_bytes)(folder) {
            Some(free) if free < NEARLY_FULL => Halt::Stop(DISK_FULL.to_string()),
            _ => Halt::Skip(reason),
        }
    }
}

struct WrittenFile {
    /// 在输出里的路径；直接交原来位置的没有。
    inside: Option<String>,
    taken: TakenFile,
}

/// 转格式的临时文件，用完就删。
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        match fs::remove_file(&self.0) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => crate::app_log!(
                "warn",
                "take",
                "scratchLeft",
                "转格式的临时文件删不掉。",
                serde_json::json!({
                    "path": self.0.display().to_string(),
                    "error": error.to_string(),
                })
            ),
            _ => {}
        }
    }
}

/// 往外写时照着做的几件事。
struct Export<'a> {
    repo: &'a RepositoryRecord,
    converter: Option<&'a Converter>,
    naming: TakeNaming,
    metadata: bool,
    staging: &'a Staging,
    /// 不用转的单个文件直接交原来的位置，不复制。
    leave_untouched: bool,
}

impl<'a> Export<'a> {
    fn new(
        repo: &'a RepositoryRecord,
        converter: Option<&'a Converter>,
        naming: TakeNaming,
        metadata: bool,
        staging: &'a Staging,
    ) -> Self {
        Self {
            repo,
            converter,
            naming,
            metadata,
            staging,
            leave_untouched: false,
        }
    }

    fn name(&self, mut name: Name, number: &str) -> Name {
        name.stem = match self.naming {
            TakeNaming::Original => return name,
            TakeNaming::Numbered => number.to_string(),
            TakeNaming::NumberedOriginal => format!("{number} {}", name.stem),
        };
        name
    }
}

fn extension_of(name: &str) -> String {
    let extension = Name::file(name).extension;
    extension.trim_start_matches('.').to_ascii_lowercase()
}
