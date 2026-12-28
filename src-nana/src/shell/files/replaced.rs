//! 文件内容换了以后，正在看的跟着换：列表重读回来时大小或修改时间变了的文件，缩略图重新生成、重新解码，
//! 打开着的图重新读一遍，正在放的动图放掉，由归约收尾按新内容重开。

use std::collections::{HashMap, HashSet};

use super::super::ShellViewModel;
use super::super::inspect_view::{draws_image, seed_preview_facts};
use super::{FileRow, FilesState};

impl FilesState {
    /// 换上新列表以前，和现在的行比大小和修改时间，记下内容可能换了的文件。它们可以再排一次缩略图生成。
    pub(super) fn note_replaced(&mut self, incoming: &[FileRow]) {
        let known: HashMap<&str, (i64, &str)> = self
            .each_listed_row()
            .filter(|row| row.kind == "file" && !row.modified_at.is_empty() && !row.blank())
            .map(|row| {
                (
                    row.path.as_str(),
                    (row.size_bytes, row.modified_at.as_str()),
                )
            })
            .collect();
        let replaced: Vec<String> = incoming
            .iter()
            .filter(|row| !row.blank())
            .filter(|row| {
                known
                    .get(row.path.as_str())
                    .is_some_and(|known| *known != (row.size_bytes, row.modified_at.as_str()))
            })
            .map(|row| row.path.clone())
            .collect();
        for path in &replaced {
            self.ensure.forget(path);
        }
        self.replaced.extend(replaced);
    }

    fn take_replaced(&mut self) -> HashSet<String> {
        std::mem::take(&mut self.replaced)
    }
}

/// 归约收尾：内容换了的文件里有正在看的，重读它的详情和画面。编辑框里没存的改动不动。
pub(in crate::shell) fn settle(model: &mut ShellViewModel) {
    let replaced = model.files.take_replaced();
    if replaced.is_empty() {
        return;
    }
    model.motion.drop_card(|path| replaced.contains(path));
    let Some(path) = model.inspect.open_path().map(str::to_string) else {
        return;
    };
    let Some(repo_id) = model
        .workspace
        .active_repo_id
        .clone()
        .filter(|_| replaced.contains(&path))
    else {
        return;
    };
    seed_preview_facts(model, &path);
    if let Some(asset_id) = model.inspect.current_asset_id().map(str::to_string) {
        model.inspect.queue_refresh_asset(repo_id.clone(), asset_id);
    }
    if draws_image(model) {
        model.inspect.reload_image(&repo_id, &path);
    }
}
