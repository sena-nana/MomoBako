//! 手动次序：一个合集、或者一个文件夹里，用户自己排的先后。
//!
//! 次序存在后端，每个地方记着「现在是不是照手动的看」。界面照它决定怎么读列表：目录由 [`FilesState`] 按路径取，
//! 按条件看的结果写进条件的排序里（[`align`]）。选别的排序就是不照手动的看，排过的先后后端留着，选回来还在。
//!
//! 拖动、按键挪动都落到 [`arrange`]：说挪哪几件、放到哪一件前面、现在屏幕上是什么次序，补齐别的全由后端做。
//!
//! [`FilesState`]: super::super::files::FilesState

use std::collections::BTreeSet;

use crate::backend::services::repository::{
    ArrangeRequest, ManualOrderRequest, OrderContainer, SearchSort,
};

use super::super::ShellViewModel;
use super::super::files::{DisplayMode, FileContext, FileRow, FileSort, Folded, SortField, fold};
use super::super::inspect::search::finder;
use super::super::workspace::WorkspacePanel;
use super::{CollectionEffect, Done, Place, writable_repo};

/// 条件算在哪个能排次序的地方：合集，或者限在的那个文件夹。在整个资源库里找时没有。
fn searched_place(model: &ShellViewModel) -> Option<Place> {
    let inspect = &model.inspect;
    if let Some(id) = inspect.searched_collection() {
        return Some(Place::Collection(id.to_string()));
    }
    let folder = inspect.search_ui.filter.scope.folder();
    let folder = folder.filter(|_| !inspect.search_ui.everywhere)?;
    Some(Place::Folder(folder))
}

/// 眼前的内容属于哪个能手动排的地方。回收站、压缩包、智能文件夹、分类和库类型视图里没有。
pub(crate) fn container(model: &ShellViewModel) -> Option<Place> {
    let ctx = FileContext::from_model(model);
    if !ctx.sortable || ctx.trash || model.files.layout() == DisplayMode::Timeline {
        return None;
    }
    match model.workspace.panel {
        WorkspacePanel::SmartFolder => {
            model.sidebar.filter_view()?;
            searched_place(model)
        }
        WorkspacePanel::Files => {
            let own = ctx.is_virtual()
                || model.library_views.sorting().is_some()
                || super::super::archive_page::inside(model).is_some();
            (!own).then(|| Place::Folder(model.files.current_path.clone()))
        }
        _ => None,
    }
}

impl super::CollectionsState {
    /// 这个地方现在照手动的次序看。
    pub(crate) fn manual(&self, place: &Place) -> bool {
        match place {
            Place::Collection(id) => self.get(id).is_some_and(|item| item.manual_order),
            Place::Folder(path) => self.folder(path).is_some_and(|info| info.manual_order),
        }
    }

    fn set_manual(&mut self, place: &Place, on: bool) {
        match place {
            Place::Collection(id) => {
                let mut list = self.shelf.collections.iter_mut();
                if let Some(item) = list.find(|item| item.collection_id == *id) {
                    item.manual_order = on;
                }
            }
            Place::Folder(path) => {
                let folders = &mut self.shelf.folders;
                folders.entry(path.clone()).or_default().manual_order = on;
            }
        }
    }
}

/// 手动的那个排序，写进请求里就是照手动的看。
fn manual_sort() -> FileSort {
    FileSort {
        field: SortField::Manual,
        descending: false,
    }
}

/// 条件的排序跟上它所在的地方：那里照手动的看就换成手动的，否则换回原来挑的。换了返回真。
pub(super) fn align(model: &mut ShellViewModel) -> bool {
    let manual = searched_place(model).is_some_and(|place| model.collections.manual(&place));
    let sort = &mut model.inspect.criteria.sort;
    let now = sort
        .first()
        .is_some_and(|sort| sort.field == SortField::Manual.value());
    if manual == now {
        return false;
    }
    *sort = if manual {
        model.collections.plain_sort = std::mem::replace(sort, vec![manual_sort().query()]);
        return true;
    } else {
        std::mem::take(&mut model.collections.plain_sort)
    };
    true
}

/// 要带到别处用的排序：手动的换回原来挑的。
pub(crate) fn plain(model: &ShellViewModel, sort: &mut Vec<SearchSort>) {
    let manual = SortField::Manual.value();
    if sort.iter().any(|sort| sort.field == manual) {
        sort.clone_from(&model.collections.plain_sort);
    }
}

/// 归约结束：清单变过的告诉文件列表，条件的排序对不上就换，正看着结果的重查。
pub(super) fn settle(model: &mut ShellViewModel) {
    let folders = model.collections.shelf.folders.iter();
    let manual = folders
        .filter(|(_, info)| info.manual_order)
        .map(|(path, _)| path.clone())
        .collect::<BTreeSet<_>>();
    if model.files.set_manual_folders(manual) {
        let ctx = FileContext::from_model(model);
        model.files.restore_order(&ctx);
    }
    let looking = model.workspace.panel == WorkspacePanel::SmartFolder
        && model.sidebar.filter_view().is_some();
    if align(model) && looking {
        finder::rerun(model);
    }
}

/// 眼前的列表按什么排。
fn shown_sort(model: &ShellViewModel) -> FileSort {
    model
        .view_sorting()
        .map_or_else(|| model.files.order(), |(sort, _)| sort)
}

/// 随机排用的种子，后端照着它还原屏幕上的次序。
fn seed(model: &ShellViewModel) -> Option<u64> {
    let result = model.sidebar.shown_result()?;
    result
        .seed
        .filter(|_| model.workspace.panel == WorkspacePanel::SmartFolder)
}

fn container_of(place: &Place) -> OrderContainer {
    match place {
        Place::Collection(id) => OrderContainer::Collection(id.clone()),
        Place::Folder(path) => OrderContainer::Folder(path.clone()),
    }
}

/// 在排序菜单里选了 `sort`。和手动次序有关的在这里接走；没关系的返回假，由原来的地方接着做。
pub(crate) fn choose(model: &mut ShellViewModel, sort: &FileSort) -> bool {
    let wants = sort.field == SortField::Manual;
    let Some(place) = container(model) else {
        if wants {
            eprintln!("Nana 这里没有手动次序");
        }
        return wants;
    };
    let manual = model.collections.manual(&place);
    if wants == manual {
        // 已经照手动的看，再选一次什么也不变。
        return wants;
    }
    let Some(repo_id) = writable_repo(model, "换次序") else {
        return true;
    };
    let shown = shown_sort(model);
    if !wants {
        // 先记下挑了什么，后端记好了再照它重读。
        if model.workspace.panel == WorkspacePanel::SmartFolder {
            model.collections.plain_sort = vec![sort.query()];
        } else {
            model.files.keep_sort(sort.clone());
        }
    }
    let request = ManualOrderRequest {
        repo_id,
        container: container_of(&place),
        on: wants,
        sort: vec![shown.query()],
        seed: seed(model),
    };
    let done = Done::Ordered { place, on: wants };
    let effects = &mut model.collections.effects;
    effects.push(CollectionEffect::SetOrder(request, done));
    true
}

/// 后端记好了：先改手上的标记，正看着那里就重读，看见的就是新次序。
pub(super) fn ordered(model: &mut ShellViewModel, place: &Place, on: bool) {
    let was = model.collections.manual(place);
    model.collections.set_manual(place, on);
    if was == on && container(model).as_ref() == Some(place) {
        relist(model);
    }
}

/// 重读眼前的列表：名单或次序变了。
pub(super) fn relist(model: &mut ShellViewModel) {
    let ctx = FileContext::from_model(model);
    if ctx.is_virtual() {
        model.sidebar.requery_quietly();
    } else {
        model.files.reload_silent(&ctx);
    }
}

/// 在这个地方能不能排：文件夹里只排直接在里面的文件，子文件夹和更深的不排。
fn ordered_here(place: &Place, row: &FileRow) -> bool {
    let work = row.work_folder.as_ref().map(|work| work.path.as_str());
    let path = work.unwrap_or(&row.path);
    row.asset_id.is_some()
        && match place {
            Place::Collection(_) => true,
            Place::Folder(folder) => path.rsplit_once('/').map_or("", |(above, _)| above) == folder,
        }
}

/// 眼前的卡片里能排的，照屏幕上的先后。
fn cards<'a>(model: &'a ShellViewModel, place: &Place) -> Vec<Folded<'a>> {
    let ctx = FileContext::from_model(model);
    let rows = model.files.listed_rows(&ctx);
    let mut cards = fold(rows, model.files.folds_groups());
    cards.retain(|card| ordered_here(place, card.lead));
    cards
}

fn holds(card: &Folded<'_>, paths: &[String]) -> bool {
    let mut members = card.members.iter();
    members.any(|row| paths.contains(&row.path))
}

/// 列表全读出来了，最后一张后面就是真的最后。
fn complete(model: &ShellViewModel) -> bool {
    model.workspace.panel == WorkspacePanel::SmartFolder || !model.files.has_more
}

/// 最后一张的后面。还有没读出来的时候不知道哪张是最后。
fn last_slot(model: &ShellViewModel, cards: &[Folded<'_>]) -> Option<Slot> {
    let last = cards.last().filter(|_| complete(model))?;
    Some(Slot::Last {
        after: last.lead.path.clone(),
    })
}

/// 放下的地方：哪张卡片前面，或者最后。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Slot {
    /// 领头的那个文件的路径和标题。
    Before { path: String, title: String },
    /// 排在这一张（现在的最后一张）后面。
    Last { after: String },
}

/// 拖着 `paths` 停在 `target` 那张卡片上，会排到哪。`after` 是停在它的后半边：只有最后一张分前后，别的都是
/// 排到它前面。停在自己上、停在不能排的上面时没有。`target` 空着是停在所有卡片的下面。
pub(crate) fn slot(
    model: &ShellViewModel,
    paths: &[String],
    target: Option<&str>,
    after: bool,
) -> Option<Slot> {
    let place = container(model)?;
    let cards = cards(model, &place);
    if !cards.iter().any(|card| holds(card, paths)) {
        return None;
    }
    let last = |card: &Folded<'_>| {
        cards
            .last()
            .is_some_and(|last| last.lead.path == card.lead.path)
    };
    let Some(target) = target else {
        return last_slot(model, &cards)
            .filter(|_| cards.last().is_some_and(|card| !holds(card, paths)));
    };
    let target = [target.to_string()];
    let card = cards.iter().find(|card| holds(card, &target))?;
    if holds(card, paths) {
        return None;
    }
    if after && last(card) {
        if let Some(slot) = last_slot(model, &cards) {
            return Some(slot);
        }
    }
    Some(Slot::Before {
        path: card.lead.path.clone(),
        title: card.lead.display_title(),
    })
}

/// 指针旁边那句话。正按别的次序看着时，说清松手以后换成自己排的。
pub(crate) fn words(model: &ShellViewModel, slot: &Slot) -> String {
    let whither = match slot {
        Slot::Before { title, .. } => format!("排到「{title}」前面"),
        Slot::Last { .. } => "排到最后".into(),
    };
    let manual = container(model).is_some_and(|place| model.collections.manual(&place));
    if manual {
        whither
    } else {
        format!("{whither}，以后按你排的顺序")
    }
}

/// 把 `paths` 所在的卡片排到 `slot`。折起来的整组一起，按组里的先后挨着放。
pub(crate) fn arrange(model: &mut ShellViewModel, paths: &[String], slot: &Slot) {
    let Some(place) = container(model) else {
        eprintln!("Nana 这里不能排次序");
        return;
    };
    let cards = cards(model, &place);
    let moved = cards
        .iter()
        .filter(|card| holds(card, paths))
        .flat_map(|card| &card.members)
        .filter(|row| ordered_here(&place, row))
        .filter_map(|row| row.asset_id.clone())
        .collect::<Vec<_>>();
    let before = match slot {
        Slot::Before { path, .. } => {
            let mut leads = cards.iter().map(|card| card.lead);
            let lead = leads.find(|row| row.path == *path);
            let id = lead.and_then(|row| row.asset_id.clone());
            if id.is_none() {
                eprintln!("Nana 要排到的那张已经不在列表里：{path}");
                return;
            }
            id
        }
        Slot::Last { .. } => None,
    };
    if moved.is_empty() {
        eprintln!("Nana 拖着的里面没有能排次序的");
        return;
    }
    let sort: Vec<SearchSort> = vec![shown_sort(model).query()];
    let Some(repo_id) = writable_repo(model, "排次序") else {
        return;
    };
    let request = ArrangeRequest {
        repo_id,
        container: container_of(&place),
        move_ids: moved,
        before,
        sort,
        seed: seed(model),
    };
    let done = Done::Ordered { place, on: true };
    let effects = &mut model.collections.effects;
    effects.push(CollectionEffect::Arrange(request, done));
}

/// 选中的往前或往后挪一张会排到哪。已经在头上、在尾上时没有。
pub(crate) fn step(model: &ShellViewModel, forward: bool) -> Option<Slot> {
    let place = container(model)?;
    let paths = model.files.selected_paths();
    let cards = cards(model, &place);
    let chosen = |card: &Folded<'_>| holds(card, paths);
    let first = cards.iter().position(chosen)?;
    let before = |index: usize| {
        let card: &Folded<'_> = &cards[index];
        Slot::Before {
            path: card.lead.path.clone(),
            title: card.lead.display_title(),
        }
    };
    if !forward {
        return first.checked_sub(1).map(before);
    }
    // 越过最后一张选中的后面那张，放到再后面一张前面。
    let last = cards.iter().rposition(chosen)?;
    if last + 1 >= cards.len() {
        return None;
    }
    if last + 2 < cards.len() {
        return Some(before(last + 2));
    }
    last_slot(model, &cards)
}

#[cfg(test)]
mod tests;
