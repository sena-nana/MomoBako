//! 查询结果的内容按需读取：清单先铺成只有编号、路径、大小和组的行，内容按编号一批批补上。
//!
//! 算法：
//! - 清单回来时带着开头一批内容，结果不多就全在里面。别的行是空白的（[`RowContent::Blank`]），卡片先占好位置。
//! - 要内容的依次是：挂着的卡片和它折着的成员、挂着的前后各一段、正在看的前后几个、选中的。同时只有一批在途，
//!   回来以后再挑下一批。翻过去没停下的不读。
//! - 重查以后同一个素材先沿用原来的内容，标成旧的（[`RowContent::Stale`]），露出来时再读一次。
//! - 在途时行被改过（打分、换了结果），回来的可能是改之前的，丢掉重读。
//! - 要的没有回来就是文件不在了，当场去掉。回来的版本和清单的不一样，次序和成员可能变了，请调用方静默重查一次。
//! - 进度另有版本，只在条件或排序用到进度时才看。正在放、正在看的时候不为它重查，免得文件自己从眼前挪走，停下以后再查。
//! - 按路径动手的请求带上列出来时各是哪一件（[`FilesState::expected_of`]），路径换成别的文件时后端不动它。

use std::collections::{BTreeMap, HashMap, HashSet};

use serde_json::Value;

use super::{FileContext, FileRow, FilesEffect, FilesState};
use crate::backend::services::repository::{
    EntryList, EntryRow, ExpectedEntry, WorkFolder, format_size_label,
};

/// 挂着的卡片变了以后等这么久再读，滚动中不一格一格地读。
const CONTENT_IDLE_MS: u64 = 80;
/// 挂着的卡片前后各多读几行。
const AHEAD: usize = 100;
/// 正在看的那一个前后各多读几个，全屏底下的一排要用。
const BESIDE: usize = 12;
/// 一批最多读几个。
const PAGE: usize = 400;
/// 只剩选中的没读时一批最多读几个。
const SELECTED_PAGE: usize = 1_000;

/// 一行的内容读到哪了。
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum RowContent {
    #[default]
    Ready,
    /// 是重查以前读的，露出来时再读一次。
    Stale,
    /// 只有清单里的几样。
    Blank {
        /// 宽高比，按位存；不知道时没有。
        aspect: Option<u32>,
        /// 有缩略图，只是还不知道在哪。
        pictured: bool,
    },
}

impl FileRow {
    /// 只有清单里的几样，标题、标签和元数据都还没有。
    pub(in crate::shell) fn blank(&self) -> bool {
        matches!(self.content, RowContent::Blank { .. })
    }

    /// 元数据叠上读回的素材详情，同键以详情为准。行是重查以前读的时只认详情，删掉了的键不留。
    pub(in crate::shell) fn metadata_over(
        &self,
        detail: Option<&BTreeMap<String, Value>>,
    ) -> BTreeMap<String, Value> {
        match detail {
            Some(detail) if self.content == RowContent::Stale => detail.clone(),
            detail => {
                let mut metadata = self.metadata.clone();
                metadata.extend(detail.cloned().into_iter().flatten());
                metadata
            }
        }
    }

    /// 清单里的一行。收集时间和进度写进元数据，分段和「在看的」照常读它们。
    fn from_listed(row: EntryRow, list: &EntryList) -> Self {
        let group = list.group_of(&row);
        let whole = row.work_folder.as_deref();
        let name = |path: &str| path.rsplit('/').next().unwrap_or(path).to_string();
        let extension = name(&row.path);
        let extension = extension
            .rsplit_once('.')
            .map(|(_, end)| end.to_lowercase());
        let mut metadata = BTreeMap::new();
        metadata.insert("addedToLibraryAt".to_string(), row.collected_at.into());
        if let Some(progress) = row.progress {
            metadata.insert("progressPercent".to_string(), progress.into());
        }
        Self {
            name: name(whole.unwrap_or(&row.path)),
            kind: "file".into(),
            asset_kind: row.kind.and_then(|kind| list.kinds.get(kind).cloned()),
            asset_group: group,
            // 里面有几个文件取到内容才知道。
            work_folder: whole.map(|path| WorkFolder {
                path: path.to_string(),
                file_count: 0,
            }),
            asset_id: Some(row.asset_id),
            is_virtual: row.online,
            extension,
            size_bytes: row.size_bytes,
            size_label: format_size_label(row.size_bytes),
            alias_paths: vec![row.path.clone()],
            path: row.path,
            metadata,
            content: RowContent::Blank {
                aspect: row.aspect.map(f32::to_bits),
                pictured: row.pictured,
            },
            ..Self::default()
        }
    }

    /// 补上读回来的内容。组只有清单知道；读的途中刚生成的缩略图留着。
    pub(super) fn take_content(&mut self, content: FileRow) {
        let old = std::mem::replace(self, content);
        self.asset_group = old.asset_group;
        if self.thumbnail_path.is_none() && old.thumbnail_path.is_some() {
            self.thumbnail_path = old.thumbnail_path;
            self.thumbnail_custom = old.thumbnail_custom;
            self.texture_ready = old.texture_ready;
        }
    }
}

/// 智能文件夹查询交给文件列表的只读行。
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct VirtualQuery {
    pub count: usize,
    pub rows: Vec<FileRow>,
    /// 正在看的文件夹，取内容时原样交回。
    pub folder: String,
    /// 列的时候资源库内容的版本，说不准时没有。
    pub revision: Option<String>,
    /// 列的时候进度的版本，条件和排序都没用到进度时没有。
    pub progress_revision: Option<String>,
    /// 随机排用的种子，静默重查时传回去，次序才不变。
    pub seed: Option<u64>,
}

impl VirtualQuery {
    /// 清单铺成行，内容都还没有。
    pub fn of(mut list: EntryList) -> Self {
        let rows = std::mem::take(&mut list.rows);
        Self {
            count: rows.len(),
            rows: rows
                .into_iter()
                .map(|row| FileRow::from_listed(row, &list))
                .collect(),
            folder: list.folder,
            revision: list.revision,
            progress_revision: list.progress_revision,
            seed: list.seed,
        }
    }

    /// 随清单一起读的开头一批。
    pub fn first_page(&self, limit: usize) -> Vec<String> {
        let ids = self.rows.iter().filter_map(|row| row.asset_id.clone());
        ids.take(limit).collect()
    }

    /// 补上开头一批，没有回来的是刚删掉的。
    pub fn fill(&mut self, asked: &[String], page: Vec<FileRow>) {
        let mut found = by_asset(page);
        let asked = asked.iter().map(String::as_str).collect::<HashSet<_>>();
        self.rows.retain_mut(|row| {
            let Some(id) = row.asset_id.as_deref().filter(|id| asked.contains(id)) else {
                return true;
            };
            let content = found.remove(id);
            let there = content.is_some();
            if let Some(content) = content {
                row.take_content(content);
            }
            there
        });
        self.count = self.rows.len();
    }
}

/// 按编号读回来的一批内容。
#[derive(Clone, Debug, Default)]
pub struct ContentPage {
    pub revision: Option<String>,
    pub progress_revision: Option<String>,
    pub rows: Vec<FileRow>,
}

/// 查询结果的内容读到哪了。
#[derive(Clone, Debug, Default)]
pub(super) struct ContentQueue {
    folder: String,
    revision: Option<String>,
    progress_revision: Option<String>,
    /// 用到的进度变过了，等不在放也不在看的时候重查。
    progress_moved: bool,
    /// 为哪个版本请过静默重查，同一个版本只请一次。
    asked_again: Option<String>,
    /// 还有几行没有内容，或者内容是旧的。
    unread: usize,
    /// 挂着的卡片，和它变过几次。
    mounted: HashSet<String>,
    mounted_seq: u64,
    due_ms: Option<u64>,
    /// 正在看的那一个。
    focus: Option<String>,
    in_flight: Option<InFlight>,
    /// 没读回来的，这一份结果里不再试。
    failed: HashSet<String>,
    /// 上次挑的时候是什么样，没变就不用再挑一遍。
    settled: Option<Settled>,
}

#[derive(Clone, Debug)]
struct InFlight {
    /// 请求时行的版本。
    version: u64,
    ids: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
struct Settled {
    version: u64,
    mounted: u64,
    focus: Option<String>,
    selected: Vec<String>,
}

fn by_asset(rows: Vec<FileRow>) -> HashMap<String, FileRow> {
    rows.into_iter()
        .filter_map(|row| Some((row.asset_id.clone()?, row)))
        .collect()
}

impl FilesState {
    /// 换上一次查询的结果。同一个素材沿用原来读到的内容，标成旧的；选择按新的结果修剪。
    pub(in crate::shell) fn set_found(&mut self, mut found: VirtualQuery) {
        self.carry_thumbnails(&mut found.rows);
        self.follow_moved(&found.rows);
        let mut known = by_asset(std::mem::take(&mut self.virtual_rows).into_iter().collect());
        for row in found.rows.iter_mut().filter(|row| row.blank()) {
            let old = row.asset_id.as_deref().and_then(|id| known.remove(id));
            // 改过名或者内容换了的，原来的不能再用。
            let same = |old: &FileRow| old.path == row.path && old.size_bytes == row.size_bytes;
            if let Some(old) = old.filter(|old| !old.blank() && same(old)) {
                row.take_content(old);
                row.content = RowContent::Stale;
            }
        }
        self.content = ContentQueue {
            folder: found.folder,
            revision: found.revision,
            progress_revision: found.progress_revision,
            asked_again: self.content.asked_again.take(),
            unread: count_unread(&found.rows),
            mounted: std::mem::take(&mut self.content.mounted),
            mounted_seq: self.content.mounted_seq,
            focus: self.content.focus.take(),
            // 在途的那一批回来时按版本认，这里不清，免得同时有两批。
            in_flight: self.content.in_flight.take(),
            ..ContentQueue::default()
        };
        self.virtual_rows = found.rows.into();
        self.virtual_seq += 1;
        self.prune_decode_requests();
        self.prune_found();
    }

    /// 选着的认素材不认路径：改了名的跟过去，原来的路径上换成别的文件时不算选着。
    fn follow_moved(&mut self, incoming: &[FileRow]) {
        if self.selected.is_empty() && self.primary.is_none() {
            return;
        }
        let id_of = |row: &FileRow| Some((row.path.clone(), row.asset_id.clone()?));
        let chosen = self.selected.iter().chain(&self.primary);
        let chosen = chosen.map(String::as_str).collect::<HashSet<_>>();
        let known = self.virtual_rows.iter();
        let known = known
            .filter(|row| chosen.contains(row.path.as_str()))
            .filter_map(id_of)
            .collect::<HashMap<_, _>>();
        if known.is_empty() {
            return;
        }
        let ids = known.values().map(String::as_str).collect::<HashSet<_>>();
        let now = incoming
            .iter()
            .filter_map(|row| Some((row.asset_id.as_deref()?, row.path.as_str())))
            .filter(|(id, _)| ids.contains(id))
            .collect::<HashMap<_, _>>();
        // 从结果里没有了的留着原来的路径会认到别的文件上，直接去掉。
        let place = |path: &String| match known.get(path) {
            Some(id) => now.get(id.as_str()).map(|path| path.to_string()),
            None => Some(path.clone()),
        };
        let selected = self.selected.iter().filter_map(place).collect();
        let primary = self.primary.as_ref().and_then(place);
        let anchor = self.anchor.as_ref().and_then(place);
        self.selected = selected;
        self.primary = primary.or_else(|| self.selected.first().cloned());
        self.anchor = anchor;
    }

    /// 按现在的结果修剪选择。
    fn prune_found(&mut self) {
        let rows = std::mem::take(&mut self.virtual_rows);
        self.prune_against(&rows);
        self.virtual_rows = rows;
    }

    /// 宿主报告文档里挂着哪些条目的卡片。
    pub(crate) fn note_mounted_cards(&mut self, mounted: HashSet<String>) {
        let content = &mut self.content;
        if content.mounted == mounted {
            return;
        }
        content.mounted = mounted;
        content.mounted_seq += 1;
        if content.unread > 0 && content.due_ms.is_none() {
            content.due_ms = Some(self.prefetch_clock.saturating_add(CONTENT_IDLE_MS));
        }
    }

    /// 下一批内容的到期时刻。
    pub(super) fn content_due_ms(&self) -> Option<u64> {
        self.content.due_ms
    }

    /// 等的时间到了就挑下一批。
    pub(crate) fn poll_content(&mut self, repo_id: Option<&str>, now_ms: u64) {
        if self.content.due_ms.is_some_and(|due| now_ms >= due) {
            self.content.due_ms = None;
            self.read_content(repo_id);
        }
    }

    /// 归约收尾：`focus` 是正在看的文件，跟着它和选择挑下一批。挂着的卡片变了另外等空闲。
    pub(in crate::shell) fn settle_content(&mut self, repo_id: Option<&str>, focus: Option<&str>) {
        if self.content.unread == 0 {
            return;
        }
        let focus = focus.or(self.primary.as_deref());
        if self.content.focus.as_deref() != focus {
            self.content.focus = focus.map(str::to_string);
        }
        if self.content.due_ms.is_none() {
            self.read_content(repo_id);
        }
    }

    /// 没有在途的就挑一批要内容的，排一次读取。
    fn read_content(&mut self, repo_id: Option<&str>) {
        let Some(repo_id) = repo_id.filter(|_| self.content.unread > 0) else {
            return;
        };
        if self.content.in_flight.is_some() {
            return;
        }
        let version = self.virtual_rows.version();
        let settled = self.content.settled.as_ref().is_some_and(|settled| {
            settled.version == version
                && settled.mounted == self.content.mounted_seq
                && settled.focus == self.content.focus
                && settled.selected == self.selected
        });
        if settled {
            return;
        }
        let ids = self.wanted_content();
        if ids.is_empty() {
            self.content.settled = Some(Settled {
                version,
                mounted: self.content.mounted_seq,
                focus: self.content.focus.clone(),
                selected: self.selected.clone(),
            });
            return;
        }
        self.content.in_flight = Some(InFlight {
            version,
            ids: ids.clone(),
        });
        self.effects.push(FilesEffect::LoadContent {
            repo_id: repo_id.to_string(),
            folder: self.content.folder.clone(),
            asset_ids: ids,
        });
    }

    /// 现在要内容的素材，先看得到的，再是前后的，最后是选中的。
    fn wanted_content(&self) -> Vec<String> {
        let content = &self.content;
        let rows = self
            .virtual_rows
            .iter()
            .filter(|row| self.in_view(row))
            .collect::<Vec<_>>();
        let selected = self.selected.iter().collect::<HashSet<_>>();
        let mut groups = HashSet::new();
        let (mut shown, mut focus, mut chosen) = (Vec::new(), None, Vec::new());
        for (index, row) in rows.iter().enumerate() {
            if content.mounted.contains(&row.path) {
                shown.push(index);
                groups.extend(row.asset_group.as_ref().map(|group| group.key.as_str()));
            }
            if content.focus.as_ref() == Some(&row.path) {
                focus = Some(index);
            }
            if selected.contains(&row.path) {
                chosen.push(index);
            }
        }
        let folded = rows.iter().enumerate().filter(|(_, row)| {
            let group = row.asset_group.as_ref();
            group.is_some_and(|group| groups.contains(group.key.as_str()))
        });
        let folded = folded.map(|(index, _)| index).collect::<Vec<_>>();
        let around = |first: usize, last: usize, reach: usize| {
            let end = (last + reach + 1).min(rows.len());
            (last..end).chain((first.saturating_sub(reach)..last).rev())
        };
        let near = shown.first().zip(shown.last());
        let near = near.map(|(&first, &last)| around(first, last, AHEAD));
        let beside = focus.map(|index| around(index, index, BESIDE));

        let mut seen = HashSet::new();
        let mut wanted = |index: usize| {
            let row = rows[index];
            let id = row.asset_id.as_ref()?;
            let unread = row.content != RowContent::Ready && !content.failed.contains(id);
            (unread && seen.insert(index)).then(|| id.clone())
        };
        let on_screen = shown.iter().copied().chain(folded);
        let on_screen = on_screen.chain(near.into_iter().flatten());
        let ids = on_screen
            .chain(beside.into_iter().flatten())
            .filter_map(&mut wanted)
            .take(PAGE)
            .collect::<Vec<_>>();
        if !ids.is_empty() {
            return ids;
        }
        let chosen = chosen.into_iter().filter_map(wanted);
        chosen.take(SELECTED_PAGE).collect()
    }

    /// 一批内容回来了。返回真时次序和成员可能变了，该静默重查。
    pub(super) fn note_content(&mut self, result: Result<ContentPage, String>) -> bool {
        let Some(asked) = self.content.in_flight.take() else {
            eprintln!("Nana 没有在等的条目内容，丢掉");
            return false;
        };
        self.content.settled = None;
        let page = match result {
            Ok(page) => page,
            Err(error) => {
                eprintln!("Nana 读取条目内容失败：{error}");
                self.content.failed.extend(asked.ids);
                return false;
            }
        };
        if self.virtual_rows.version() != asked.version {
            return false;
        }
        let mut rows = page.rows;
        self.carry_thumbnails(&mut rows);
        if self.dialog == super::FileDialog::RenameBatch {
            self.rename_batch.refill(&rows);
        }
        let mut found = by_asset(rows);
        let gone = asked
            .ids
            .iter()
            .filter(|id| !found.contains_key(*id))
            .cloned()
            .collect::<HashSet<_>>();
        self.virtual_rows.fill(&mut found);
        if !gone.is_empty() {
            eprintln!("Nana 有 {} 个文件已经不在，从结果里去掉", gone.len());
            let there = |row: &FileRow| row.asset_id.as_ref().is_none_or(|id| !gone.contains(id));
            self.virtual_rows.retain(there);
            self.prune_found();
        }
        self.content.unread = count_unread(&self.virtual_rows);
        self.ensure.mark_rows_changed();
        // 清单没有版本、现在有了，也要重查：列的时候索引还没赶上。
        let content = &mut self.content;
        content.progress_moved |= content.progress_revision.is_some()
            && page.progress_revision.is_some()
            && page.progress_revision != content.progress_revision;
        let moved = page.revision.is_some()
            && page.revision != self.content.revision
            && page.revision != self.content.asked_again;
        if moved {
            self.content.asked_again = page.revision;
        }
        moved || !gone.is_empty()
    }

    /// 用到的进度变过、现在也不在放不在看：该重查一次。只答应一次。
    pub(in crate::shell) fn take_progress_moved(&mut self, busy: bool) -> bool {
        !busy && std::mem::take(&mut self.content.progress_moved)
    }

    /// 查询结果的内容是第几版：都读全了时没有，由看的人照内容自己算。
    pub(in crate::shell) fn found_revision(&self, ctx: &FileContext) -> Option<String> {
        let version = || format!("#{}", self.virtual_seq);
        (ctx.smart_folder && self.content.unread > 0)
            .then(|| self.content.revision.clone().unwrap_or_else(version))
    }

    /// 正在看的文件夹，按编号向后端要东西时原样交回。
    pub(in crate::shell) fn found_folder(&self) -> &str {
        &self.content.folder
    }

    /// 这些路径在列表上各是哪一件素材。文件夹、列表里没有的不写，后端就不核对它们。
    pub(crate) fn expected_of<'a>(
        &self,
        ctx: &FileContext,
        paths: impl IntoIterator<Item = &'a String>,
    ) -> Vec<ExpectedEntry> {
        let paths = paths.into_iter().map(String::as_str);
        let paths = paths.collect::<HashSet<_>>();
        let expected = |row: &&FileRow| {
            let whole = row.work_folder.as_ref().map(|folder| folder.path.as_str());
            let path = [whole, Some(row.path.as_str())].into_iter().flatten();
            let path = path.into_iter().find(|path| paths.contains(path))?;
            Some(ExpectedEntry {
                path: path.to_string(),
                asset_id: row.asset_id.clone()?,
            })
        };
        let rows = self.listed_rows(ctx);
        let files = rows.iter().filter(|row| row.kind == "file");
        files.filter_map(expected).collect()
    }
}

fn count_unread(rows: &[FileRow]) -> usize {
    let unread = rows.iter().filter(|row| row.content != RowContent::Ready);
    unread.count()
}

#[cfg(test)]
mod edit_tests;
#[cfg(test)]
pub(in crate::shell) mod tests;
