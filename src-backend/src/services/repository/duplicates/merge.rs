//! 并成一份：留一份，别的有的东西接过来，自己进回收站。
//!
//! 先不占写锁把每个文件从头读一遍，对得上的才并；再拿着写锁一组一组做，每组一个事务加几次移动，断在哪里都接得上。
//! 几千组要做好几秒，两组之间隔一会儿让出写锁。整批算一件事，能整件撤。中途取消时，并好的留着，后面的不动。

use std::cell::Cell;

use super::dismissed::content_of;
use super::handover::{hand_over, Copy, Extras};
use super::part_of::Sets;
use super::picture::describe;
use super::same::is_reached_by_link;
use super::*;
use crate::services::repository::operation::{
    entry_name, file_stamp, Kept, Pace, Stamp, WriteHold,
};

/// 文件归来源自己管时，来源的名字。文件进了它的回收站就不由这边撤，所以不能并。
pub(super) fn managed_by(repo: &RepositoryRecord) -> Option<String> {
    let backend = &repo.summary.backend;
    (!repository_supports_local_root_access(repo)).then(|| backend.name.clone())
}

/// 核对过的一组。
struct Checked {
    keep: Copy,
    drops: Vec<Copy>,
    /// 读完时每个文件的大小和修改时间，头一个是留下的那份。动手以前再对一遍，也写进操作记录。
    stamps: Vec<Stamp>,
}

impl RepositoryState {
    /// 并几组。`turn` 管写锁怎么占、怎么让，`report` 报进度。
    pub(crate) fn merge_duplicates(
        &self,
        request: DuplicateMergeRequest,
        turn: &dyn WriteHold,
        cancellation: &dyn CancellationCheck,
        report: &dyn Fn(DuplicateMergeProgress),
    ) -> Result<DuplicateMergeResponse, String> {
        self.ensure_initialized()?;
        refuse_repeats(&request.groups)?;
        let repo = self.load_repository_record(&request.repo_id)?;
        if let Some(source) = managed_by(&repo) {
            return Err(format!(
                "这个资源库的文件由「{source}」管，进了它的回收站就撤不回来，不能在这里并"
            ));
        }
        self.refuse_needed(&repo, &request)?;
        let mut response = DuplicateMergeResponse {
            repo_id: request.repo_id.clone(),
            merged: 0,
            trashed: 0,
            failures: Vec::new(),
            cancelled: false,
            operation_id: None,
        };
        let total = request.groups.len();
        let mut checked = Vec::with_capacity(total);
        for (done, group) in request.groups.iter().enumerate() {
            report(progress("check", "正在核对内容", done, total));
            match self.check(&repo, group, cancellation) {
                Ok(group) => checked.push(group),
                Err(_) if cancellation.is_cancelled() => {
                    response.cancelled = true;
                    return Ok(response);
                }
                Err(error) => response.refuse(&group.keep, error),
            }
        }
        if checked.is_empty() {
            return Ok(response);
        }
        let mut put_back = false;
        let done = turn.hold(&mut || {
            put_back = self.merge_checked(&checked, turn, cancellation, report, &mut response)?;
            Ok(())
        });
        if put_back {
            self.sync_put_back(&repo, turn);
        }
        match done {
            // 还没轮到写就取消了，什么都没动。
            Err(_) if cancellation.is_cancelled() && response.merged == 0 => {
                response.cancelled = true;
                Ok(response)
            }
            done => done.map(|()| response),
        }
    }

    /// 几组一起并时没有人逐组看过：移走的在成套东西里、被别的文件用着，或者引用还没读完，整批不做。
    ///
    /// 只并一组的是用户看着那一组定的，列表里已经照实说过；请求里说了 `even_if_needed` 的也照做。
    fn refuse_needed(
        &self,
        repo: &RepositoryRecord,
        request: &DuplicateMergeRequest,
    ) -> Result<(), String> {
        if request.even_if_needed || request.groups.len() < 2 {
            return Ok(());
        }
        let connection = self.open_repository_connection(repo)?;
        let members = |group: &DuplicateMergeGroup| {
            let members = std::iter::once(&group.keep).chain(&group.drop);
            members.cloned().collect::<Vec<_>>()
        };
        let ids: Vec<_> = request.groups.iter().flat_map(members).collect();
        let mut described = describe(self, repo, &connection, &ids)?;
        let copies = described.values();
        let paths: Vec<_> = copies.map(|copy| copy.picture.path.clone()).collect();
        let paths: Vec<_> = paths.iter().map(String::as_str).collect();
        let kinds = AssetKinds::load(self);
        let sets = Sets::load(self, repo, &connection, &kinds, &paths).map_err(db_error)?;
        if !sets.complete {
            return Err(
                "还没看完有没有别的文件用着它们，没有动。过一会儿再试，或者逐组并".to_string(),
            );
        }
        if let Some(UnseenFiles { count, name }) = &sets.unseen {
            let name = short_name(name);
            let files = match count {
                1 => format!("「{name}」"),
                count => format!("「{name}」等 {count} 个文件"),
            };
            return Err(format!(
                "{files}打不开或者太大，不知道用没用着要移走的，要逐组定。一组都没有动"
            ));
        }
        for group in &request.groups {
            let ids = members(group);
            let copies = ids.iter().filter_map(|id| described.remove(id));
            let mut copies: Vec<_> = copies.map(|copy| copy.picture).collect();
            sets.mark(copies.iter_mut());
            let mut gone = copies.iter().filter(|copy| copy.asset_id != group.keep);
            let needed = gone.find_map(|copy| Some((&copy.path, copy.part_of.as_ref()?)));
            if let Some((path, part_of)) = needed {
                let name = short_name(&part_of.name);
                let why = match part_of.link {
                    PartLink::Member => format!("「{path}」是「{name}」里的"),
                    PartLink::Uses => format!("「{name}」用着「{path}」"),
                    PartLink::Beside => format!("「{name}」可能用着「{path}」"),
                };
                return Err(format!("{why}，移走会缺文件，要单独定那一组。一组都没有动"));
            }
        }
        Ok(())
    }

    /// 有几组退了回来，把它们重新扫进索引。没扫成的下次同步会补上，不算合并失败。
    fn sync_put_back(&self, repo: &RepositoryRecord, turn: &dyn WriteHold) {
        let request = SyncRequest {
            repo_id: repo.summary.repo_id.clone(),
        };
        let locked = |work: &mut dyn FnMut() -> Result<(), String>| turn.hold(work);
        if let Err(error) = self.sync_repository_in_steps(request, &locked, &NeverCancelled) {
            crate::app_log!(
                "warn",
                "repository.duplicates",
                "syncAfterMergeFailed",
                "有几组退了回来，随后的同步没有做完。",
                serde_json::json!({ "repoId": repo.summary.repo_id, "error": error })
            );
        }
    }

    /// 把一组的文件都读一遍。一样的要一个字节不差，看着像的只要和列出来时一样。
    fn check(
        &self,
        repo: &RepositoryRecord,
        group: &DuplicateMergeGroup,
        cancellation: &dyn CancellationCheck,
    ) -> Result<Checked, String> {
        let connection = self.open_repository_connection(repo)?;
        let root = Path::new(&repo.summary.path);
        let mut copies = Vec::with_capacity(group.drop.len() + 1);
        let mut stamps = Vec::with_capacity(group.drop.len() + 1);
        let mut first: Option<String> = None;
        for asset_id in std::iter::once(&group.keep).chain(&group.drop) {
            let known = content_of(&connection, &repo.library, asset_id)?;
            let path = connection
                .query_row(
                    "SELECT path FROM assets WHERE asset_id = ?1",
                    [asset_id],
                    |row| row.get::<_, String>(0),
                )
                .map_err(db_error)?;
            if is_reached_by_link(root, &path) {
                return Err(format!("「{path}」是一个链接，不是另一份文件，没有动它们"));
            }
            let file = root.join(&path);
            let stamp = file_stamp(&file).map_err(|error| format!("「{path}」读不到：{error}"))?;
            let hash = file_sha256_until(&file, cancellation)?;
            let content = format!("sha256:{hash}:{}", stamp.0);
            let expected = match &group.seen {
                None => first.get_or_insert_with(|| content.clone()).clone(),
                Some(seen) => {
                    let seen = seen.get(asset_id).cloned();
                    seen.filter(|seen| *seen == known).unwrap_or_default()
                }
            };
            if content != expected {
                return Err(match group.seen {
                    None => "文件的内容已经不一样了，没有动它们".to_string(),
                    Some(_) => format!("「{path}」列出来以后又改过，没有动它们"),
                });
            }
            stamps.push(stamp);
            copies.push(Copy {
                asset_id: asset_id.clone(),
                path,
            });
        }
        Ok(Checked {
            keep: copies.remove(0),
            drops: copies,
            stamps,
        })
    }

    /// 一组一组并，交回有没有退回来、要再同步一次的。
    fn merge_checked(
        &self,
        groups: &[Checked],
        turn: &dyn WriteHold,
        cancellation: &dyn CancellationCheck,
        report: &dyn Fn(DuplicateMergeProgress),
        response: &mut DuplicateMergeResponse,
    ) -> Result<bool, String> {
        // 收尾以前不知道并成了几组；中途断了，按原来要并的说。
        let merged = Cell::new(groups.len());
        let copies = groups[0].drops.len() + 1;
        let name = entry_name(&groups[0].keep.path).to_string();
        let sentence = |_| match (groups.len(), merged.get()) {
            (1, _) => format!("把「{name}」的 {copies} 份并成一份"),
            (_, 1) => "把 1 组重复的并成一份".to_string(),
            (_, count) => format!("把 {count} 组重复的各并成一份"),
        };
        let origin = self.desktop_origin();
        let kind = OperationKind::Duplicate;
        let mut operation = Operation::begin(self, &response.repo_id, origin, kind, sentence)?;
        let pace = Pace::new(turn);
        for (done, group) in groups.iter().enumerate() {
            operation.rest_if_due(&pace)?;
            if cancellation.is_cancelled() {
                response.cancelled = true;
                break;
            }
            report(progress("merge", "正在合并", done, groups.len()));
            match self.merge_group(&mut operation, group) {
                Ok(()) => {
                    response.merged += 1;
                    response.trashed += group.drops.len();
                }
                Err(error) => response.refuse(&group.keep.asset_id, error),
            }
        }
        merged.set(response.merged);
        let put_back = operation.needs_sync();
        response.operation_id = operation.finish(None)?;
        Ok(put_back)
    }

    fn merge_group(&self, operation: &mut Operation<'_>, group: &Checked) -> Result<(), String> {
        let repo = operation.repo().clone();
        let root = Path::new(&repo.summary.path);
        let copies = std::iter::once(&group.keep).chain(&group.drops);
        for (copy, stamp) in copies.zip(&group.stamps) {
            if file_stamp(&root.join(&copy.path)).ok().as_ref() != Some(stamp) {
                return Err("核对完以后文件又改过，没有动它们".to_string());
            }
            let connection = operation.connection();
            if asset_id_at(connection, &repo.library, &copy.path)
                .map_err(db_error)?
                .as_ref()
                != Some(&copy.asset_id)
            {
                return Err("核对完以后文件又挪过，没有动它们".to_string());
            }
        }
        let extras = Extras {
            cover: self.cover_to_take(operation.connection(), &repo, group)?,
            folders: linked_folders(&repo, group),
        };
        let kept = Kept {
            asset_id: group.keep.asset_id.clone(),
            stamp: group.stamps[0].clone(),
        };
        let paths = group.drops.iter().map(|copy| copy.path.clone());
        let moves: Vec<_> = paths.zip(group.stamps[1..].iter().cloned()).collect();
        let done = operation.hand_over(kept, &moves, |tx, touched| {
            hand_over(tx, touched, &group.keep, &group.drops, &extras)
        });
        if done.is_err() {
            if let Some(cover) = &extras.cover {
                self.drop_unused_cover(operation.connection(), &repo, &group.keep, cover);
            }
        }
        done
    }

    /// 这一组没并成，先复制好的封面没有人用，拿掉。库里还写着它的（退回时没退干净）留着。
    fn drop_unused_cover(
        &self,
        connection: &Connection,
        repo: &RepositoryRecord,
        keep: &Copy,
        cover: &str,
    ) {
        let used = load_entry_thumbnail_record(connection, &repo.library, &keep.path, "file")
            .map_err(db_error)
            .map(|record| record.is_some_and(|record| record.path == cover));
        let removed = match used {
            Ok(true) => return,
            Ok(false) => fs::remove_file(cover).map_err(io_error),
            Err(error) => Err(error),
        };
        if let Err(error) = removed {
            crate::app_log!(
                "warn",
                "repository.duplicates",
                "unusedCoverLeft",
                "一组重复的没有并成，先复制好的封面没能拿掉。",
                serde_json::json!({ "path": keep.path, "cover": cover, "error": error })
            );
        }
    }

    /// 留下的那份没有换过封面、别的有时，把头一张复制到它名下，交回图在哪。
    fn cover_to_take(
        &self,
        connection: &Connection,
        repo: &RepositoryRecord,
        group: &Checked,
    ) -> Result<Option<String>, String> {
        let cover = |copy: &Copy| {
            load_entry_thumbnail_record(connection, &repo.library, &copy.path, "file")
                .map(|record| record.filter(|record| record.custom))
                .map_err(db_error)
        };
        if cover(&group.keep)?.is_some() {
            return Ok(None);
        }
        for copy in &group.drops {
            let Some(cover) = cover(copy)? else {
                continue;
            };
            let bytes = match fs::read(&cover.path) {
                Ok(bytes) => bytes,
                Err(error) => {
                    crate::app_log!(
                        "warn",
                        "repository.duplicates",
                        "coverUnreadable",
                        "一份重复的自定义封面读不到，不接过去。",
                        serde_json::json!({ "path": copy.path, "error": error.to_string() })
                    );
                    continue;
                }
            };
            let root = self.repository_thumbnail_root(repo)?;
            return save_custom_thumbnail_bytes(&root, repo, &group.keep.path, "file", &bytes)
                .map(Some);
        }
        Ok(None)
    }
}

impl DuplicateMergeResponse {
    fn refuse(&mut self, keep: &str, error: String) {
        crate::app_log!(
            "warn",
            "repository.duplicates",
            "groupNotMerged",
            "有一组重复的没有并，文件没有动。",
            serde_json::json!({ "repoId": self.repo_id, "keep": keep, "error": error })
        );
        self.failures.push(DuplicateMergeFailure {
            keep: keep.to_string(),
            error,
        });
    }
}

/// 和留下的那份是同一个文件、又在别的文件夹里的，它们各在哪个文件夹。最外层没有名字，不算。
fn linked_folders(repo: &RepositoryRecord, group: &Checked) -> Vec<String> {
    let root = Path::new(&repo.summary.path);
    let kept = disk_file_of(&root.join(&group.keep.path));
    let home = parent_relative_path(&group.keep.path);
    let mut folders: Vec<_> = group
        .drops
        .iter()
        .filter(|copy| kept.is_some() && disk_file_of(&root.join(&copy.path)) == kept)
        .map(|copy| parent_relative_path(&copy.path))
        .filter(|folder| !folder.is_empty() && *folder != home)
        .collect();
    folders.sort();
    folders.dedup();
    folders
}

/// 一件素材在这一批里只能出现一次，否则留哪份说不清。
fn refuse_repeats(groups: &[DuplicateMergeGroup]) -> Result<(), String> {
    let mut seen = HashSet::new();
    for group in groups {
        if group.drop.is_empty() {
            return Err("一组里至少要两份才能并".to_string());
        }
        if !std::iter::once(&group.keep)
            .chain(&group.drop)
            .all(|asset_id| seen.insert(asset_id))
        {
            return Err("同一件素材不能并两次".to_string());
        }
    }
    Ok(())
}

fn progress(phase: &str, label: &str, done: usize, total: usize) -> DuplicateMergeProgress {
    DuplicateMergeProgress {
        phase: phase.to_string(),
        label: label.to_string(),
        current: done,
        total,
        percent: done as f32 * 100.0 / total.max(1) as f32,
    }
}
