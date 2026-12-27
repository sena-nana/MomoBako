//! 取用：把素材交到资源库外面。复制、拖出、用别的软件打开和导出都从这里找文件、备文件。
//!
//! 一次取用分三步：找到每一项在本机的哪儿，数出全部文件、看盘放不放得下，再一个个转格式、写出去。在线的轮到它
//! 才下载，导出时写完就删，盘上最多多放一件。一个文件没成不碍别的；取消、盘满和压缩包写坏才停下。只读资源库，
//! 不占写锁。
//!
//! - `sources.rs`：找文件；
//! - `download.rs`：在线的下载回来；
//! - `groups.rs`：整组的换成里面的文件；
//! - `names.rs`：交出去叫什么；
//! - `write.rs`：一件一件写出去；
//! - `convert.rs`：转格式和改大小；
//! - `staging.rs`：暂存目录和它的清理；
//! - `output.rs`：写文件夹和压缩包；
//! - `details.rs`：标签、评分和来源；
//! - `disk.rs`：剩余空间。

use super::*;

mod convert;
mod details;
mod disk;
mod download;
mod groups;
mod names;
mod output;
mod sources;
mod staging;
#[cfg(test)]
mod tests;
mod write;

use convert::{is_picture, write_clipboard_picture, Converted, Converter};
pub(crate) use disk::free_bytes;
use disk::{ensure_room, size_text};
use download::Fetch;
use groups::{parcels, Parcel};
use names::Name;
use output::{ArchiveOutput, Copying, FolderOutput, Halt, Output};
use sources::{Finder, Found, Piece, Place, PlaceKind};
use staging::Staging;
pub(crate) use staging::{clear_secret_staging, clear_staging};
use write::{Batch, Export, Tally, Unit};

/// 失败的一项一项记日志，最多这么多条，再多的只记个数。
const LOGGED: usize = 20;

/// 取用什么时候停：任务取消了，或者软件正在退出。
struct Stopping<'a> {
    asked: &'a dyn CancellationCheck,
    service_root: PathBuf,
}

impl CancellationCheck for Stopping<'_> {
    fn is_cancelled(&self) -> bool {
        self.asked.is_cancelled() || staging::closed(&self.service_root)
    }
}

/// 取用要用到的外部世界，由长任务交进来，测试里换成假的。
pub(crate) struct Take<'a> {
    pub(crate) state: &'a Arc<RepositoryState>,
    pub(crate) cancellation: &'a dyn CancellationCheck,
    pub(crate) report: &'a dyn Fn(TakeProgress),
    /// 这个文件夹所在的盘还剩多少字节。
    pub(crate) free_bytes: &'a dyn Fn(&Path) -> Option<u64>,
}

impl Take<'_> {
    pub(crate) fn run(&self, request: TakeRequest) -> Result<TakeResponse, String> {
        let stopping = Stopping {
            asked: self.cancellation,
            service_root: self.state.root_path(),
        };
        let take = Take {
            cancellation: &stopping,
            ..*self
        };
        take.go(request)
    }

    fn go(&self, request: TakeRequest) -> Result<TakeResponse, String> {
        self.cancellation.checkpoint()?;
        self.state.ensure_initialized()?;
        let repo = self.state.load_repository_record(&request.repo_id)?;
        let mut failed = Vec::new();
        let parcels = parcels(self.state, &request, &mut failed)?;
        if parcels.iter().all(|parcel| parcel.items.is_empty()) {
            let reason = failed.first().map(|failure| failure.reason.clone());
            return Err(reason.unwrap_or_else(|| "没有选中东西".to_string()));
        }
        let converter = Converter::new(request.convert.as_ref())?;
        let staging = Staging::new(&self.state.root_path(), staging::LIMIT);
        let finder = Finder::new(self.state, &repo, &staging, self.cancellation);
        let result = match &request.target {
            TakeTarget::Staging => {
                self.stage(&request, parcels, &finder, converter.as_ref(), failed)
            }
            TakeTarget::Folder {
                path,
                naming,
                metadata,
            } => {
                let folder = self.destination(&repo, path)?;
                let plan = Export::new(&finder, converter.as_ref(), *naming, *metadata);
                self.export(parcels, plan, &folder, failed, || {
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
                let plan = Export::new(&finder, converter.as_ref(), *naming, *metadata);
                self.export(parcels, plan, &folder, failed, || {
                    ArchiveOutput::create(&place).map(Output::Archive)
                })
            }
        };
        self.log(&request.repo_id, &result);
        result
    }

    fn log(&self, repo_id: &str, result: &Result<TakeResponse, String>) {
        match result {
            Ok(response) => {
                for failure in response.failed.iter().take(LOGGED) {
                    crate::app_log!(
                        "warn",
                        "take",
                        "itemFailed",
                        "有一个没取出来。",
                        serde_json::json!({ "path": failure.path, "reason": failure.reason })
                    );
                }
                if response.failed.len() > LOGGED {
                    crate::app_log!(
                        "warn",
                        "take",
                        "moreFailed",
                        "没取出来的太多，后面的不再一条条记。",
                        serde_json::json!({ "repoId": repo_id, "failed": response.failed.len() })
                    );
                }
            }
            Err(error) => crate::app_log!(
                "warn",
                "take",
                "stopped",
                "取用没有做完。",
                serde_json::json!({ "repoId": repo_id, "reason": error })
            ),
        }
    }

    /// 目标要是完整的路径，而且不在任何一个资源库里面：放进去会被当成新素材收进来。
    /// 盯着的文件夹里也一样，暂停的规则继续以后会把这段时间里多出来的也收走。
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
        for other in self.state.load_repository_records()? {
            let other = &other.summary;
            // 断开的资源库打不开，也就不可能把目标放在里面。
            let Ok(root) = Path::new(&other.path).canonicalize() else {
                continue;
            };
            if !real.starts_with(&root) {
                continue;
            }
            return Err(match other.repo_id == repo.summary.repo_id {
                true => "目标在这个资源库里面，请选外面的文件夹".to_string(),
                false => format!(
                    "目标在资源库「{}」里面，会被当成新素材收进去，请选别的文件夹",
                    other.name
                ),
            });
        }
        if let Some(watched) = gather::watching(self.state, &path)? {
            return Err(format!(
                "目标在盯着的文件夹「{}」里面，导出的会被自动收进资源库，请选别的文件夹",
                watched.display()
            ));
        }
        Ok(path)
    }

    /// 找到每一项，数出里面的文件。找不到的记下来，全都找不到才算失败。`together` 时一组合成一个文件夹。
    fn find_all(
        &self,
        parcels: Vec<Parcel>,
        together: bool,
        finder: &Finder<'_>,
        failed: &mut Vec<TakeFailure>,
        tally: &Tally,
    ) -> Result<Vec<Found>, String> {
        let count = parcels.iter().map(|parcel| parcel.items.len());
        tally.total.set(count.sum());
        let mut found = Vec::new();
        for parcel in parcels {
            let show = |path: &str| self.show(tally, path);
            let mut inside = finder.find_all(&parcel.items, failed, &show)?;
            match parcel.name.filter(|_| together && !inside.is_empty()) {
                Some(name) => found.push(Found::Here(Place::gathered(name, inside))),
                None => found.append(&mut inside),
            }
        }
        for one in &found {
            if let Found::Here(place) = one {
                if place.lent.as_ref().is_some_and(|archive| archive.secret()) {
                    finder.staging.mark_secret()?;
                }
            }
        }
        match (&found[..], &failed[..]) {
            ([], [failure, ..]) => Err(failure.reason.clone()),
            _ => Ok(found),
        }
    }

    /// 备给剪贴板、拖放和别的软件：不用转的直接交原来的位置，不复制。压缩包里的例外：包一关它的临时文件就没了，
    /// 要另抄一份。
    fn stage(
        &self,
        request: &TakeRequest,
        parcels: Vec<Parcel>,
        finder: &Finder<'_>,
        converter: Option<&Converter>,
        mut failed: Vec<TakeFailure>,
    ) -> Result<TakeResponse, String> {
        if request.items.iter().any(|item| item.path.is_empty()) {
            return Err("整个资源库请用导出".to_string());
        }
        let staging = finder.staging;
        let tally = Tally::new("stage");
        let found = self.find_all(parcels, false, finder, &mut failed, &tally)?;
        let mut picture = match &found[..] {
            [Found::Here(place)] if request.picture => match &place.kind {
                PlaceKind::File(file) => self.clipboard_picture(file, &place.name, staging),
                _ => None,
            },
            _ => None,
        };
        let (mut units, mut files) = (Vec::new(), Vec::new());
        for one in found {
            match one {
                Found::Here(place) if converter.is_none() && place.lent.is_none() => {
                    files.extend(place.whole())
                }
                Found::Here(place) => units.extend(self.unit(place, &mut failed)?),
                Found::Fetch(fetch) => units.push(Unit::Fetch(fetch)),
            }
        }
        let mut response = TakeResponse::default();
        if !units.is_empty() {
            // 只有要写进暂存的才数：在线的，和压缩包里要另抄的。
            let sizes = units.iter().map(|unit| match unit {
                Unit::Fetch(fetch) => fetch.bytes,
                Unit::Here(batch) if batch.place.lent.is_some() => batch.bytes(),
                Unit::Here(_) => 0,
            });
            let needed = sizes.sum();
            staging.check_size(needed)?;
            ensure_room(needed, self.free_near(&staging.path()))?;
            let mut plan = Export::new(finder, converter, TakeNaming::Original, false);
            plan.handing = true;
            let output = Output::Folder(FolderOutput::staged(staging.work_folder()?));
            response = self.write_units(units, plan, output, &mut failed, &tally, files.len())?;
        }
        files.append(&mut response.files);
        if files.is_empty() {
            let reason = failed.first().map(|failure| failure.reason.clone());
            return Err(reason.unwrap_or_else(|| "里面没有文件".to_string()));
        }
        // 下载回来的这时才有画面。
        if let ([file], true, None) = (&files[..], request.picture, &picture) {
            let place = Path::new(&file.path);
            let name = place.file_name().unwrap_or_default().to_string_lossy();
            picture = self.clipboard_picture(place, &name, staging);
        }
        if picture.is_some() || files.iter().any(|file| staging.holds(&file.path)) {
            staging.keep();
        }
        Ok(TakeResponse {
            output: None,
            files,
            failed,
            bytes: response.bytes,
            picture,
        })
    }

    /// 单张图另做一张给剪贴板。做不出来不碍文件。
    fn clipboard_picture(&self, file: &Path, name: &str, staging: &Staging) -> Option<String> {
        let extension = extension_of(name);
        if !is_picture(&extension) || !file.is_file() {
            return None;
        }
        let made = staging.work_file().and_then(|output| {
            write_clipboard_picture(file, &extension, &output)?;
            Ok(output.display().to_string())
        });
        match made {
            Ok(picture) => Some(picture),
            Err(error) => {
                crate::app_log!(
                    "warn",
                    "take",
                    "pictureFailed",
                    "复制时画面没做出来，只给文件。",
                    serde_json::json!({ "path": file.display().to_string(), "error": error })
                );
                None
            }
        }
    }

    /// 导出到文件夹或压缩包。先看放不放得下，再开始写。
    fn export(
        &self,
        parcels: Vec<Parcel>,
        plan: Export<'_>,
        folder: &Path,
        mut failed: Vec<TakeFailure>,
        open: impl FnOnce() -> Result<Output, String>,
    ) -> Result<TakeResponse, String> {
        let tally = Tally::new("export");
        let found = self.find_all(parcels, true, plan.finder, &mut failed, &tally)?;
        let mut units = Vec::new();
        for one in found {
            match one {
                Found::Here(place) => units.extend(self.unit(place, &mut failed)?),
                Found::Fetch(fetch) => units.push(Unit::Fetch(fetch)),
            }
        }
        if let ([], [failure, ..]) = (&units[..], &failed[..]) {
            return Err(failure.reason.clone());
        }
        // 转格式的大小事先不知道，只算照原样复制的。
        let copied = |name: &str| plan.converter.is_none() || !is_picture(&extension_of(name));
        let needed = units.iter().map(|unit| match unit {
            Unit::Here(batch) => batch.bytes_of(|piece| copied(&piece.name)),
            Unit::Fetch(fetch) if copied(&fetch.path) => fetch.bytes,
            Unit::Fetch(_) => 0,
        });
        ensure_room(needed.sum(), self.free_near(folder))?;
        // 下载写完一件删一件，暂存的盘放得下最大的一件就行。
        let largest = units.iter().filter_map(|unit| match unit {
            Unit::Fetch(fetch) => Some(fetch.bytes),
            Unit::Here(_) => None,
        });
        if let Some(largest) = largest.max() {
            ensure_room(largest, self.free_near(&plan.finder.staging.path()))?;
        }
        // 文件夹到真要写的时候才建。
        fs::create_dir_all(folder).map_err(|error| format!("文件夹建不了：{error}"))?;
        let mut response = self.write_units(units, plan, open()?, &mut failed, &tally, 0)?;
        response.failed = failed;
        Ok(response)
    }

    /// 文件夹可能还没有，问它所在的盘。
    fn free_near(&self, folder: &Path) -> Option<u64> {
        let existing = folder.ancestors().find(|folder| folder.exists());
        (self.free_bytes)(existing.unwrap_or(folder))
    }

    /// 数出这一处的文件。一个也没有时记成没取出来，不悄悄略过。
    fn unit(&self, place: Place, failed: &mut Vec<TakeFailure>) -> Result<Option<Unit>, String> {
        let before = failed.len();
        let pieces = place.pieces(failed, self.cancellation)?;
        if !pieces.is_empty() {
            return Ok(Some(Unit::Here(Batch { place, pieces })));
        }
        if failed.len() == before {
            failed.push(place.empty());
        }
        Ok(None)
    }
}

fn extension_of(name: &str) -> String {
    let extension = Name::file(name).extension;
    extension.trim_start_matches('.').to_ascii_lowercase()
}
