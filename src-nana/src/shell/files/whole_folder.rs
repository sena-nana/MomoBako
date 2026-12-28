//! 代表整个文件夹的条目：游戏、软件和项目在列表里只有一条，路径是里面的主文件。
//!
//! 看、打分和写元数据都照主文件；移动、改名、复制和删除换成文件夹的路径（[`FilesState::disk_paths`]）。
//! 从第几层文件夹算起写在主文件的元数据 `folderLevels` 里：正数是当成一件，负数是用户改回了普通文件夹，
//! 绝对值记着原来是几层，改回来时照旧。

use std::collections::BTreeMap;

use serde_json::Value;

use super::batch::{NotePlace, write_fields};
use super::{FileContext, FileRow, FilesState};
use crate::shell::ShellViewModel;

/// 往上第几层文件夹开始是一件。
const LEVELS: &str = "folderLevels";

impl FileRow {
    fn levels(&self) -> i64 {
        let levels = self.metadata.get(LEVELS).and_then(Value::as_i64);
        // 清单里的行还没有元数据，照文件夹和主文件差几层算。
        let counted = || {
            let folder = self.work_folder.as_ref()?.path.trim_end_matches('/');
            let below = self.path.strip_prefix(folder)?;
            i64::try_from(below.matches('/').count()).ok()
        };
        levels.or_else(counted).unwrap_or_default()
    }

    /// 原来代表整个文件夹，用户改回了普通文件夹。
    pub(in crate::shell) fn was_whole(&self) -> bool {
        self.levels() < 0
    }
}

impl FilesState {
    /// 磁盘上要动的路径：代表整个文件夹的换成那个文件夹，别的照旧。
    ///
    /// 同一个文件走进去以后只是普通文件，所以只看现在画着的列表，别的列表里留着的不算。
    pub(in crate::shell) fn disk_paths(&self, ctx: &FileContext, paths: &[String]) -> Vec<String> {
        let whole = self
            .listed_rows(ctx)
            .into_iter()
            .filter_map(|row| Some((row.path.as_str(), row.work_folder.as_ref()?)))
            .collect::<BTreeMap<_, _>>();
        paths
            .iter()
            .map(|path| match whole.get(path.as_str()) {
                Some(folder) => folder.path.clone(),
                None => path.clone(),
            })
            .collect()
    }
}

/// 改回普通文件夹，或者再当成一件。写完重读目录，说明和撤销跟着这个文件。
pub(super) fn set_whole(model: &mut ShellViewModel, ctx: &FileContext, path: &str, whole: bool) {
    let rows = model.files.listed_rows(ctx);
    let found = rows.into_iter().find(|row| row.path == path);
    let Some((asset_id, levels)) =
        found.and_then(|row| Some((row.asset_id.clone()?, row.levels().abs())))
    else {
        eprintln!("Nana 找不到要改的文件夹：{path}");
        return;
    };
    let levels = if whole { levels } else { -levels };
    let patch = BTreeMap::from([(LEVELS.to_string(), Value::from(levels))]);
    let patches = BTreeMap::from([(asset_id.clone(), patch)]);
    if let Err(error) = write_fields(model, &asset_id, patches, NotePlace::Completion) {
        model.files.note_error(error);
    }
}

#[cfg(test)]
#[path = "whole_folder_tests.rs"]
mod tests;
