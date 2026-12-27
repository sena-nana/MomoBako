//! 封面视图里选着哪几组，和它们合起来有多少。
//!
//! 选法和文件一样：单击只留这一组，Ctrl 加减，Shift 从锚点选到这里，还能全选和框选。这里只记组的标识；里面有哪些
//! 文件要用的时候由后端现查，几万个文件的路径不经过界面。合起来的文件数和大小在选择变了、内容重读了以后问一次；
//! 同时只问一次，问的时候又变了就等它回来再问最新的。

use std::collections::HashSet;
use std::sync::Arc;

use super::super::files::SelectionMode;
use super::*;
use crate::backend::services::repository::{ChosenGroups, GroupsSummary, GroupsSummaryRequest};

/// 选着的几组。
#[derive(Clone, Debug, Default)]
pub(super) struct Chosen {
    ids: HashSet<String>,
    /// 键盘从这一组接着走，画面跟着它。
    pub(super) primary: Option<String>,
    /// Shift 选一段时从哪一组起。
    anchor: Option<String>,
    /// 按显示的次序，和取用时交给后端的一样。
    groups: Option<Arc<ChosenGroups>>,
    summary: Option<Arc<GroupsSummary>>,
    generation: u64,
    /// 有一次还没回来。
    asking: bool,
    /// 那一次回来以后还要问一次。
    again: bool,
}

impl Chosen {
    /// 一组也不选。代次接着数，路上的结果回来不会算到后面选的头上；还在路上的也记着。
    pub(super) fn cleared(&self) -> Self {
        Self {
            generation: self.generation + 1,
            asking: self.asking,
            ..Self::default()
        }
    }

    /// 只选这一组。
    fn only(&mut self, group_id: &str) {
        self.ids = HashSet::from([group_id.to_string()]);
        self.primary = Some(group_id.to_string());
        self.anchor = self.primary.clone();
    }
}

impl LibraryViewsState {
    /// 正画着封面。
    pub(in crate::shell) fn shows_groups(&self) -> bool {
        matches!(self.body(), Some(ViewBody::Groups(_)))
    }

    pub(in crate::shell) fn is_chosen(&self, group_id: &str) -> bool {
        self.chosen.ids.contains(group_id)
    }

    /// 选着的几组，按显示的次序。没画着封面时没有。
    pub(in crate::shell) fn chosen_groups(&self) -> Option<&Arc<ChosenGroups>> {
        self.chosen.groups.as_ref().filter(|_| self.shows_groups())
    }

    /// 这几组合起来有多少，还没问回来时没有。
    pub(in crate::shell) fn summary_of(
        &self,
        groups: &ChosenGroups,
    ) -> Option<&Arc<GroupsSummary>> {
        let same = self.chosen.groups.as_deref() == Some(groups);
        self.chosen.summary.as_ref().filter(|_| same)
    }

    /// 这几组怎么说：一组写它的名字，几组写「2 张专辑」。
    pub(in crate::shell) fn name_of(&self, groups: &ChosenGroups) -> String {
        if let [only] = groups.group_ids.as_slice()
            && let Some(group) = self.groups.iter().find(|group| &group.group_id == only)
        {
            return group.label.clone();
        }
        let count = groups.group_ids.len();
        self.view()
            .map_or_else(|| format!("{count} 组"), |view| words::groups(view, count))
    }

    /// 键盘和画面跟着的那一组。
    pub(in crate::shell) fn primary_group(&self) -> Option<&EntryGroup> {
        if !self.shows_groups() {
            return None;
        }
        let primary = self.chosen.primary.as_deref()?;
        self.groups.iter().find(|group| group.group_id == primary)
    }

    /// 只选着一组时是它。
    pub(in crate::shell) fn selected_group(&self) -> Option<&EntryGroup> {
        self.primary_group().filter(|_| self.chosen.ids.len() == 1)
    }

    /// 点了一组，或者用方向键走到了一组。
    pub(super) fn choose(&mut self, group_id: &str, mode: SelectionMode) {
        let place = |id: &str| self.groups.iter().position(|group| group.group_id == id);
        let Some(at) = place(group_id) else {
            eprintln!("Nana 视图里没有这一组：{group_id}");
            return;
        };
        let from = self.chosen.anchor.as_deref().and_then(place);
        match (mode, from) {
            (SelectionMode::Range, Some(from)) => {
                let range = &self.groups[from.min(at)..=from.max(at)];
                self.chosen.ids = range.iter().map(|group| group.group_id.clone()).collect();
                self.chosen.primary = Some(group_id.to_string());
            }
            (SelectionMode::Toggle, _) if self.chosen.ids.remove(group_id) => self.follow(),
            (SelectionMode::Toggle, _) => {
                self.chosen.ids.insert(group_id.to_string());
                self.chosen.primary = Some(group_id.to_string());
                self.chosen.anchor = self.chosen.primary.clone();
            }
            _ => self.chosen.only(group_id),
        }
        self.chosen_changed();
    }

    /// 框住了这几组。`append` 时接在已经选着的后面。
    pub(in crate::shell) fn choose_boxed(&mut self, group_ids: &[String], append: bool) {
        if !append {
            self.chosen.ids.clear();
        }
        self.chosen.ids.extend(group_ids.iter().cloned());
        self.follow();
        self.chosen_changed();
    }

    pub(super) fn choose_all(&mut self) {
        let ids = self.groups.iter().map(|group| group.group_id.clone());
        self.chosen.ids = ids.collect();
        self.follow();
        self.chosen_changed();
    }

    pub(super) fn choose_none(&mut self) {
        self.chosen.ids.clear();
        self.follow();
        self.chosen_changed();
    }

    /// 打开一组：回到封面时还选着它。
    pub(super) fn choose_opened(&mut self, group_id: &str) {
        self.chosen.only(group_id);
        self.chosen.groups = self.requested();
        self.chosen.summary = None;
        // 换了选的，路上的数目不是它的；回到封面时重读，那时再问。
        self.chosen.generation += 1;
        self.chosen.again = false;
    }

    /// 内容重读过：已经没有了的不再选着，数目重新问。问回来以前照旧显示。
    pub(super) fn reread_chosen(&mut self) {
        let groups = self.groups.iter().map(|group| group.group_id.as_str());
        let left = groups.collect::<HashSet<_>>();
        self.chosen.ids.retain(|id| left.contains(id.as_str()));
        self.follow();
        let groups = self.requested();
        if groups != self.chosen.groups {
            self.chosen.summary = None;
        }
        self.chosen.groups = groups;
        self.request_summary();
    }

    /// 后端问回来了。选的已经变了就丢掉，等着问的这时再问。
    pub(super) fn summarized(&mut self, generation: u64, result: Result<GroupsSummary, String>) {
        self.chosen.asking = false;
        if std::mem::take(&mut self.chosen.again) {
            self.request_summary();
        }
        if generation != self.chosen.generation {
            return;
        }
        match result {
            Ok(summary) => self.chosen.summary = Some(Arc::new(summary)),
            // 只少了数目，照样能取。
            Err(error) => eprintln!("Nana 数不出选中的组有多少文件：{error}"),
        }
    }

    /// 主选中的和锚点已经不选着时，换成选着的第一组。
    fn follow(&mut self) {
        let Chosen {
            ids,
            primary,
            anchor,
            ..
        } = &mut self.chosen;
        let first = || {
            let mut chosen = self
                .groups
                .iter()
                .filter(|group| ids.contains(&group.group_id));
            chosen.next().map(|group| group.group_id.clone())
        };
        if primary
            .as_ref()
            .is_none_or(|primary| !ids.contains(primary))
        {
            *primary = first();
        }
        if anchor.as_ref().is_none_or(|anchor| !ids.contains(anchor)) {
            anchor.clone_from(primary);
        }
    }

    /// 选着的变了：重新问数目，只剩一组时读它的前几个文件。
    fn chosen_changed(&mut self) {
        let groups = self.requested();
        if groups == self.chosen.groups {
            return;
        }
        self.chosen.groups = groups;
        self.chosen.summary = None;
        self.request_summary();
        if let Some(only) = self.selected_group().map(|group| group.group_id.clone())
            && only != self.tracks.group_id
        {
            self.request_tracks(&only);
        }
    }

    /// 交给后端的那一份：范围、怎么分组、哪几组、组里怎么排。
    fn requested(&self) -> Option<Arc<ChosenGroups>> {
        let view = self.view()?;
        let chosen = self
            .groups
            .iter()
            .filter(|group| self.is_chosen(&group.group_id));
        let group_ids = chosen
            .map(|group| group.group_id.clone())
            .collect::<Vec<_>>();
        (!group_ids.is_empty()).then(|| {
            Arc::new(ChosenGroups {
                condition: self.scope().condition,
                group_by: view.group_by.clone(),
                title: view.title.clone(),
                group_ids,
                sort: view.item_sort.clone(),
            })
        })
    }

    fn request_summary(&mut self) {
        self.chosen.generation += 1;
        self.chosen.again = false;
        let (Some(groups), Some(place)) = (&self.chosen.groups, &self.place) else {
            return;
        };
        if std::mem::replace(&mut self.chosen.asking, true) {
            self.chosen.again = true;
            return;
        }
        self.effects.push(LibraryViewEffect::Summarize {
            generation: self.chosen.generation,
            request: GroupsSummaryRequest {
                repo_id: place.repo_id.clone(),
                groups: (**groups).clone(),
                ..GroupsSummaryRequest::default()
            },
        });
    }
}
