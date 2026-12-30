//! 查询结果的内容按需读取：清单先铺成只有编号、路径、大小和组的行，内容按编号一批批补上。
//!
//! 算法：
//! - 清单回来时带着开头一批内容，结果不多就全在里面。别的行是空白的（[`RowContent::Blank`]），卡片先占好位置。
//! - 要内容的依次是：挂着的卡片和它折着的成员、挂着的前后各一段、正在看的前后几个、选中的。同时只有一批在途，
//!   回来以后再挑下一批。翻过去没停下的不读。
//! - 重查以后同一个素材先沿用原来的内容，标成旧的（[`RowContent::Stale`]），露出来时再读一次。
//! - 在途时换了结果的，回来的整批丢掉；只改过几行（打分、加标签）的，那几行丢掉，都重读。
//! - 没读成的隔一会儿再读，[`RETRIES`] 次都不成就放下，这一份结果里不再试，请调用方写进状态区。
//! - 全选时只补前 [`SELECTED_READ`] 个。对话框要用全部字段的（批量重命名、按模板整理）自己把来源交过来读。
//! - 要的没有回来就是文件不在了，当场去掉。回来的版本和清单的不一样，次序和成员可能变了。
//!   这两样都请调用方静默重查，同一个版本只请一次。
//! - 进度另有版本，只在条件或排序用到进度时才看。正在放、正在看的时候不为它重查，免得文件自己从眼前挪走，停下以后再查。

use std::collections::{BTreeMap, HashMap, HashSet};

use serde_json::Value;

use super::{FileContext, FileDialog, FileRow, FilesEffect, FilesState};
use crate::backend::services::repository::{EntryList, EntryRow, WorkFolder, format_size_label};

/// 挂着的卡片变了以后等这么久再读，滚动中不一格一格地读。
const CONTENT_IDLE_MS: u64 = 80;
/// 挂着的卡片前后各多读几行。
const AHEAD: usize = 100;
/// 正在看的那一个前后各多读几个，全屏底下的一排要用。
const BESIDE: usize = 12;
/// 一批最多读几个。
const PAGE: usize = 400;
/// 选中的只补前几个：右侧的共同标签、评分用不着把全选的十万件都读回来。
const SELECTED_READ: usize = 400;
/// 给对话框读全部来源时一批最多几个。
const DIALOG_PAGE: usize = 1_000;
/// 没读成的过多久再读，每次多等一倍的这么久。
pub(in crate::shell) const RETRY_MS: u64 = 1_000;
/// 没读成的再读几次。
pub(in crate::shell) const RETRIES: u64 = 2;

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
    /// 看的是哪个合集里的，同样原样交回。
    pub collection: Option<String>,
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
            collection: None,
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
    collection: Option<String>,
    revision: Option<String>,
    progress_revision: Option<String>,
    /// 用到的进度变过了，等不在放也不在看的时候重查。
    progress_moved: bool,
    /// 为哪个版本请过静默重查，同一个版本只请一次。
    asked_again: Option<Option<String>>,
    /// 还有几行没有内容，或者内容是旧的。
    unread: usize,
    /// 挂着的卡片，和它变过几次。
    mounted: HashSet<String>,
    mounted_seq: u64,
    due_ms: Option<u64>,
    /// 正在看的那一个。
    focus: Option<String>,
    in_flight: Option<InFlight>,
    /// 连着几次没读成。
    tries: u64,
    /// 试过几次都没读回来的，这一份结果里不再试。
    failed: HashSet<String>,
    /// 上次挑的时候是什么样，没变就不用再挑一遍。
    settled: Option<Settled>,
}

#[derive(Clone, Debug)]
struct InFlight {
    /// 请求时行的版本。
    version: u64,
    ids: Vec<String>,
    /// 在途时改过的，回来的可能是改之前的，不用。
    edited: HashSet<String>,
}

/// 一批内容回来以后要调用方做的。
#[derive(Debug, Default, Eq, PartialEq)]
pub(super) struct ContentNews {
    /// 次序和成员可能变了，该静默重查。
    pub(super) requery: bool,
    /// 试过几次都没读成，写进状态区的话。
    pub(super) failure: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
struct Settled {
    version: u64,
    mounted: u64,
    focus: Option<String>,
    selected: Vec<String>,
    dialog: FileDialog,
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
            collection: found.collection,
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
        if content.unread > 0 {
            // 每变一次重新等；没读成在等着重试的不提前。
            let idle = self.prefetch_clock.saturating_add(CONTENT_IDLE_MS);
            content.due_ms = Some(content.due_ms.map_or(idle, |due| due.max(idle)));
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
                && settled.dialog == self.dialog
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
                dialog: self.dialog,
            });
            return;
        }
        self.content.in_flight = Some(InFlight {
            version,
            ids: ids.clone(),
            edited: HashSet::new(),
        });
        self.effects.push(FilesEffect::LoadContent {
            repo_id: repo_id.to_string(),
            folder: self.content.folder.clone(),
            collection: self.content.collection.clone(),
            asset_ids: ids,
        });
    }

    /// 现在要内容的素材，先看得到的，再是前后的，然后是对话框要的，最后是选中的。
    fn wanted_content(&self) -> Vec<String> {
        let content = &self.content;
        let rows = self
            .virtual_rows
            .iter()
            .filter(|row| self.in_view(row))
            .collect::<Vec<_>>();
        let selected = self.selected.iter().collect::<HashSet<_>>();
        let sources = self.dialog_reads();
        let mut needed = Vec::new();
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
            if sources.contains(row.path.as_str()) {
                needed.push(index);
            }
            if chosen.len() < SELECTED_READ && selected.contains(&row.path) {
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
        let rest = needed.into_iter().chain(chosen).filter_map(wanted);
        rest.take(DIALOG_PAGE).collect()
    }

    /// 打开着的对话框要用哪些文件的字段。
    fn dialog_reads(&self) -> HashSet<&str> {
        match self.dialog {
            FileDialog::RenameBatch => self.rename_batch.paths().collect(),
            FileDialog::Organize => self.organize.paths().iter().map(String::as_str).collect(),
            _ => HashSet::new(),
        }
    }

    /// 这一行的内容还没到，读到以后会变。
    pub(super) fn awaits_content(&self, row: &FileRow) -> bool {
        let failed = |id: &String| self.content.failed.contains(id);
        row.content != RowContent::Ready && !row.asset_id.as_ref().is_none_or(failed)
    }

    /// 改这些素材的行，三份列表里都改。正在读它们的内容时，回来的不用，再读一次。
    pub(super) fn edit_assets(
        &mut self,
        hit: impl Fn(&str) -> bool,
        mut edit: impl FnMut(&mut FileRow),
    ) {
        for rows in [
            &mut self.rows,
            &mut self.virtual_rows,
            &mut self.category_rows,
        ] {
            rows.edit_content(|row| row.asset_id.as_deref().is_some_and(&hit), &mut edit);
        }
        self.note_edited(hit);
    }

    /// 在途的内容里有这些素材：回来的可能是改之前的。
    fn note_edited(&mut self, hit: impl Fn(&str) -> bool) {
        if let Some(reading) = &mut self.content.in_flight {
            let edited = reading.ids.iter().filter(|id| hit(id));
            reading.edited.extend(edited.cloned());
        }
    }

    /// 一个素材的进度变了。取用的说明用不着进度，不跟着重算。
    pub(in crate::shell) fn edit_progress(
        &mut self,
        asset_id: &str,
        edit: impl FnMut(&mut FileRow),
    ) {
        self.edit_listed_rows(|row| row.asset_id.as_deref() == Some(asset_id), edit);
        self.note_edited(|id| id == asset_id);
    }

    /// 一批内容回来了。
    pub(super) fn note_content(&mut self, result: Result<ContentPage, String>) -> ContentNews {
        let Some(asked) = self.content.in_flight.take() else {
            eprintln!("Nana 没有在等的条目内容，丢掉");
            return ContentNews::default();
        };
        self.content.settled = None;
        let current = self.virtual_rows.version() == asked.version;
        let page = match result {
            Ok(page) => page,
            Err(error) => return self.content_failed(asked, current, &error),
        };
        self.content.tries = 0;
        if !current {
            return ContentNews::default();
        }
        let mut rows = page.rows;
        rows.retain(|row| {
            let id = row.asset_id.as_ref();
            id.is_some_and(|id| !asked.edited.contains(id))
        });
        self.carry_thumbnails(&mut rows);
        if self.dialog == FileDialog::RenameBatch {
            self.rename_batch.refill(&rows);
        }
        let mut found = by_asset(rows);
        let gone = asked
            .ids
            .iter()
            .filter(|id| !found.contains_key(*id) && !asked.edited.contains(*id))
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
        let content = &mut self.content;
        content.progress_moved |= content.progress_revision.is_some()
            && page.progress_revision.is_some()
            && page.progress_revision != content.progress_revision;
        // 清单没有版本、现在有了，也要重查：列的时候索引还没赶上。
        let moved = page.revision.is_some() && page.revision != content.revision;
        let requery =
            (moved || !gone.is_empty()) && content.asked_again.as_ref() != Some(&page.revision);
        if requery {
            content.asked_again = Some(page.revision);
        }
        ContentNews {
            requery,
            failure: None,
        }
    }

    /// 没读成：隔一会儿再读。行没换过、试够了次数的放下，读后面的。
    fn content_failed(&mut self, asked: InFlight, current: bool, error: &str) -> ContentNews {
        eprintln!("Nana 读取 {} 个条目的内容失败：{error}", asked.ids.len());
        let content = &mut self.content;
        if current {
            content.tries += 1;
        }
        if content.tries <= RETRIES {
            let wait = RETRY_MS * content.tries.max(1);
            content.due_ms = Some(self.prefetch_clock.saturating_add(wait));
            return ContentNews::default();
        }
        content.tries = 0;
        let count = asked.ids.len();
        content.failed.extend(asked.ids);
        ContentNews {
            requery: false,
            failure: Some(format!("{count} 个文件的信息没有读出来：{error}")),
        }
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
}

fn count_unread(rows: &[FileRow]) -> usize {
    let unread = rows.iter().filter(|row| row.content != RowContent::Ready);
    unread.count()
}

#[cfg(test)]
mod edit_tests;
#[cfg(test)]
mod held_tests;
#[cfg(test)]
mod read_tests;
#[cfg(test)]
pub(in crate::shell) mod tests;
