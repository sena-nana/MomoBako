//! 选中、打开对话框那一刻，各个路径上是哪一件素材。
//!
//! 列表随时会换：别处改了名、同步认出新文件，同一个路径可能已经是别的文件。用户点「删除」时想的是选中时看到的
//! 那一件，所以编号在选中、打开对话框时就记下，一直用到这次选择或者对话框结束，请求带着它让后端核对
//! （[`FilesState::expected_of`]）。
//!
//! 算法：每次归约收尾看一遍「拿着的路径」：选择、主选中项和对话框记下的来源。新拿起的照现在的列表记编号，
//! 还拿着的不改，放下的去掉。

use std::collections::{HashMap, HashSet};

use super::{FileContext, FileDialog, FileRow, FilesState};
use crate::backend::services::repository::ExpectedEntry;

/// 一件拿着的素材。
#[derive(Clone, Debug)]
struct Held {
    asset_id: String,
    /// 它代表的整个文件夹，动手时按这个路径。
    folder: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub(super) struct HeldEntries {
    ids: HashMap<String, Held>,
    /// 上次记的时候拿着哪些，没变就不用再记。
    selected: Vec<String>,
    others: Vec<String>,
    /// 有几个路径在列表里没找到，和当时三份列表的版本：列表换了再找一遍。
    missing: usize,
    versions: [u64; 3],
}

fn folder_of(row: &FileRow) -> Option<&str> {
    row.work_folder.as_ref().map(|folder| folder.path.as_str())
}

impl FilesState {
    /// 归约收尾：记下新选中的和对话框里的各是哪一件。
    pub(in crate::shell) fn settle_held(&mut self, ctx: &FileContext) {
        let others = self.dialog_sources();
        let versions =
            [&self.rows, &self.virtual_rows, &self.category_rows].map(|rows| rows.version());
        let held = &self.held;
        let kept = held.selected == self.selected && held.others == others;
        if kept && (held.missing == 0 || held.versions == versions) {
            return;
        }
        let mut ids = std::mem::take(&mut self.held.ids);
        let wanted = self.selected.iter().chain(&others);
        let mut wanted = wanted.map(String::as_str).collect::<HashSet<_>>();
        ids.retain(|path, _| wanted.remove(path.as_str()));
        let rows = if wanted.is_empty() {
            Vec::new()
        } else {
            self.listed_rows(ctx)
        };
        for row in rows {
            let Some(asset_id) = row.asset_id.clone().filter(|_| row.kind == "file") else {
                continue;
            };
            for path in [Some(row.path.as_str()), folder_of(row)]
                .into_iter()
                .flatten()
            {
                if wanted.remove(path) {
                    let held = Held {
                        asset_id: asset_id.clone(),
                        folder: folder_of(row).map(str::to_string),
                    };
                    ids.insert(path.to_string(), held);
                }
            }
        }
        self.held = HeldEntries {
            missing: wanted.len(),
            ids,
            selected: self.selected.clone(),
            others,
            versions,
        };
    }

    /// 主选中项和打开着的对话框记下的来源。
    fn dialog_sources(&self) -> Vec<String> {
        let mut paths = self.primary.iter().cloned().collect::<Vec<_>>();
        paths.extend(self.rename_path.clone());
        match self.dialog {
            FileDialog::Copy | FileDialog::Move => paths.extend(self.copy_sources.iter().cloned()),
            FileDialog::RenameBatch => paths.extend(self.rename_batch.paths().map(str::to_string)),
            FileDialog::Organize => paths.extend(self.organize.paths().iter().cloned()),
            _ => {}
        }
        paths
    }

    /// 这些路径各该是哪一件素材：拿着的照拿起来时记的，列表里已经没有了也算；没拿着的照现在的列表。
    /// 文件夹、哪都找不到的不写，后端就不核对它们。
    pub(crate) fn expected_of<'a>(
        &self,
        paths: impl IntoIterator<Item = &'a String>,
    ) -> Vec<ExpectedEntry> {
        let paths = paths.into_iter().map(String::as_str).collect::<Vec<_>>();
        let held = self.held.ids.iter().flat_map(|(path, held)| {
            let folder = held.folder.as_deref();
            let paths = [Some(path.as_str()), folder].into_iter().flatten();
            paths.map(|path| (path, held.asset_id.as_str()))
        });
        let mut known = held.collect::<HashMap<_, _>>();
        if paths.iter().any(|path| !known.contains_key(path)) {
            let lists = [&self.virtual_rows, &self.category_rows, &self.rows];
            let rows = lists.into_iter().flat_map(|rows| rows.iter());
            for row in rows.filter(|row| row.kind == "file") {
                let Some(asset_id) = row.asset_id.as_deref() else {
                    continue;
                };
                for path in [Some(row.path.as_str()), folder_of(row)]
                    .into_iter()
                    .flatten()
                {
                    known.entry(path).or_insert(asset_id);
                }
            }
        }
        let mut seen = HashSet::new();
        paths
            .into_iter()
            .filter(|path| seen.insert(*path))
            .filter_map(|path| {
                Some(ExpectedEntry {
                    path: path.to_string(),
                    asset_id: known.get(path)?.to_string(),
                })
            })
            .collect()
    }

    /// 换上新列表以前：选着的认素材不认路径。改了名的跟过去，原来的路径上换成别的文件时不算选着。
    /// 新列表里没有的照旧留着，整份列表的由调用方随后修剪。
    pub(in crate::shell) fn follow_moved(&mut self, incoming: &[FileRow]) {
        if self.selected.is_empty() && self.primary.is_none() {
            return;
        }
        let chosen = self.selected.iter().chain(&self.primary);
        let chosen = chosen.map(String::as_str).collect::<HashSet<_>>();
        let mut known = HashMap::new();
        for row in self.each_listed_row() {
            if let (Some(id), true) = (&row.asset_id, chosen.contains(row.path.as_str())) {
                known.insert(row.path.clone(), id.clone());
            }
        }
        // 选中时记下的比现在列表上的准。
        for path in &chosen {
            if let Some(held) = self.held.ids.get(*path) {
                known.insert(path.to_string(), held.asset_id.clone());
            }
        }
        if known.is_empty() {
            return;
        }
        let ids = known.values().map(String::as_str).collect::<HashSet<_>>();
        let (mut now, mut taken) = (HashMap::new(), HashSet::new());
        for row in incoming {
            let (path, Some(id)) = (row.path.as_str(), row.asset_id.as_deref()) else {
                continue;
            };
            if known.contains_key(path) {
                taken.insert(path);
            }
            if ids.contains(id) {
                now.insert(id, path);
            }
        }
        let place = |path: &String| {
            let Some(id) = known.get(path) else {
                return Some(path.clone());
            };
            let kept = || (!taken.contains(path.as_str())).then(|| path.clone());
            now.get(id.as_str())
                .map(|path| path.to_string())
                .or_else(kept)
        };
        let selected = self.selected.iter().filter_map(place).collect();
        let primary = self.primary.as_ref().and_then(place);
        let anchor = self.anchor.as_ref().and_then(place);
        self.selected = selected;
        self.primary = primary.or_else(|| self.selected.first().cloned());
        self.anchor = anchor;
    }
}
