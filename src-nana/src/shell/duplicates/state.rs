//! 「重复的」的状态：两份列表和各自的读取、每组选了留哪一份、正在比哪一组。
//!
//! 列表可能有几千组，读回来就放进 `Arc` 不再改，按组的编号查；归约和同步只换指针，每一行在露出来时才算。

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::backend::services::repository::{
    Closeness, DuplicatePicture, SameFiles, SameGroup, SimilarGroup, SimilarPictures,
    SimilarRequest,
};

use super::DuplicateEffect;
use super::large::LargePictures;

/// 还有图没看完时，至少隔这么久再问一次。
const POLL_MS: u64 = 3_000;
/// 列一次慢的，隔得比例放长，不让它占满磁盘。
const POLL_TIMES: u64 = 4;

/// 正看着哪一页。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(super) enum Page {
    /// 一样的。
    #[default]
    Same,
    /// 看着像的。
    Near,
}

/// 一样的那份列表，带着按编号查的表。
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct SameList {
    pub files: SameFiles,
    index: HashMap<String, usize>,
}

impl SameList {
    pub(super) fn new(files: SameFiles) -> Self {
        let keys = files.groups.iter().map(|group| group.key.clone());
        let index = keys.enumerate().map(|(at, key)| (key, at)).collect();
        Self { files, index }
    }

    pub(super) fn group(&self, key: &str) -> Option<&SameGroup> {
        self.index.get(key).map(|at| &self.files.groups[*at])
    }

    /// 这几组处理好了，不等重读先拿掉。
    fn without(&self, gone: &HashSet<String>) -> Self {
        let mut files = self.files.clone();
        files.groups.retain(|group| !gone.contains(&group.key));
        Self::new(files)
    }

    /// 「全部并好」会并几组、清空以后省多少；会拆散成套东西的要逐组定，不在里面。按现在选的留哪份算。
    pub(super) fn together(&self, chosen: &HashMap<String, String>) -> Together {
        let mut sum = Together::default();
        for group in &self.files.groups {
            // 有没看全的文件时哪一组都说不准。
            let unseen = self.files.unseen.is_some();
            if unseen || group.torn_from(kept(chosen, group)).is_some() {
                sum.apart += 1;
            } else {
                sum.groups += 1;
                sum.freeable += freed(group);
            }
        }
        sum
    }
}

/// 「全部并好」管的和不管的。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Together {
    pub groups: usize,
    pub freeable: i64,
    /// 要逐组定的有几组。
    pub apart: usize,
}

/// 一样的这一组留哪一份：选过的，没选过的留后端给的。
pub(super) fn kept<'a>(chosen: &'a HashMap<String, String>, group: &'a SameGroup) -> &'a str {
    chosen.get(&group.key).unwrap_or(&group.kept)
}

/// 一组并好、清空回收站以后省下多少：同一个文件的几个名字只算一次。
fn freed(group: &SameGroup) -> i64 {
    group.size_bytes * (disk_files(group) as i64 - 1)
}

/// 一组在磁盘上占几份。
pub(super) fn disk_files(group: &SameGroup) -> usize {
    let files = group.copies.iter().map(|copy| copy.disk_file);
    files.collect::<HashSet<_>>().len()
}

/// 看着像的那份列表。
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct NearList {
    pub pictures: SimilarPictures,
    index: HashMap<String, usize>,
}

impl NearList {
    pub(super) fn new(pictures: SimilarPictures) -> Self {
        let keys = pictures.groups.iter().map(|group| group.key.clone());
        let index = keys.enumerate().map(|(at, key)| (key, at)).collect();
        Self { pictures, index }
    }

    pub(super) fn group(&self, key: &str) -> Option<&SimilarGroup> {
        self.at(key).map(|at| &self.pictures.groups[at])
    }

    pub(super) fn at(&self, key: &str) -> Option<usize> {
        self.index.get(key).copied()
    }
}

/// 一份列表和它的读取。同时只读一次，读的时候又要读的等这一次回来再读。
#[derive(Clone, Debug)]
pub(super) struct Listing<T> {
    pub list: Option<Arc<T>>,
    pub error: String,
    reading: bool,
    again: bool,
    /// 读取的代次：换仓库、换档以后，先前的结果丢掉。
    pub generation: u64,
}

impl<T> Default for Listing<T> {
    fn default() -> Self {
        Self {
            list: None,
            error: String::new(),
            reading: false,
            again: false,
            generation: 0,
        }
    }
}

impl<T: PartialEq> Listing<T> {
    /// 要读一次。正在读时记下，返回空。
    fn ask(&mut self) -> Option<u64> {
        if self.reading {
            self.again = true;
            return None;
        }
        self.reading = true;
        self.generation = self.generation.wrapping_add(1);
        Some(self.generation)
    }

    /// 丢掉内容，在途的读取作废。
    fn drop_list(&mut self) {
        *self = Self {
            generation: self.generation.wrapping_add(1),
            ..Self::default()
        };
    }

    /// 读回来了。返回是不是还要再读一次；过期的是 `None`。
    fn loaded(&mut self, what: &str, generation: u64, result: Result<T, String>) -> Option<bool> {
        if generation != self.generation || !self.reading {
            eprintln!("Nana 丢掉过期的「{what}」：第 {generation} 次读取");
            return None;
        }
        self.reading = false;
        match result {
            Ok(list) => {
                self.error.clear();
                // 和手上的一样就不换，画面不用重算。
                if self.list.as_deref() != Some(&list) {
                    self.list = Some(Arc::new(list));
                }
            }
            Err(error) => {
                eprintln!("Nana 读取「{what}」失败：{error}");
                self.error = error;
            }
        }
        Some(std::mem::take(&mut self.again))
    }

    pub(super) fn first_reading(&self) -> bool {
        self.reading && self.list.is_none()
    }
}

/// 正在比的那一组里有谁，列表换过以后靠它认回来。
#[derive(Clone, Debug, Default)]
struct Compared {
    members: Vec<String>,
    /// 在列表里排第几。
    place: usize,
    /// 列表是用户自己换的（换了要多像），认不回来时可以从头一组比起。
    anew: bool,
}

/// 记下了的「都留着」「不是一回事」。
#[derive(Clone, Debug, PartialEq)]
pub(super) struct KeptAll {
    pub words: String,
    pub operation_id: String,
}

/// 没并成、重读以后又不在列表里了的。
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Scattered {
    /// 各自的原因。
    pub errors: Vec<String>,
    /// 还在列表里、原因写在组里的有几组。
    pub left: usize,
    /// 是合并以后头一次重读，还没跟用户说过。
    pub untold: bool,
}

/// 「重复的」的状态。
#[derive(Clone, Debug)]
pub struct DuplicatesState {
    pub(super) page: Page,
    pub(super) closeness: Closeness,
    /// 列表是哪个资源库的。
    repo_id: String,
    pub(super) same: Listing<SameList>,
    pub(super) near: Listing<NearList>,
    /// 改过要留哪一份的组。没有的留后端给的那份。
    pub(super) chosen: Arc<HashMap<String, String>>,
    /// 上一次没并成的组和原因。
    pub(super) failures: Arc<HashMap<String, String>>,
    /// 上一次合并没并成的组还没照后端的重读过。
    unread_failures: bool,
    /// 正在比哪一组。没有列表、或者那一组已经不在了时是空的。
    pub(super) current: String,
    compared: Compared,
    /// 刚记下的「都留着」「不是一回事」，能撤。
    pub(super) kept: Option<KeptAll>,
    /// 列出来以后才做好的缩略图，按文件路径。
    pub(super) made: Arc<HashMap<String, String>>,
    pub(super) large: LargePictures,
    /// 交出去的合并或标记还没有结果。
    pub(super) working: bool,
    /// 看着像的有几组还没数好。
    counting: bool,
    /// 还有多久再问一次看完没有。
    poll_in: Option<u64>,
    pub(super) effects: Vec<DuplicateEffect>,
}

impl Default for DuplicatesState {
    fn default() -> Self {
        Self {
            page: Page::default(),
            closeness: Closeness::Very,
            repo_id: String::new(),
            same: Listing::default(),
            near: Listing::default(),
            chosen: Arc::default(),
            failures: Arc::default(),
            unread_failures: false,
            current: String::new(),
            compared: Compared::default(),
            kept: None,
            made: Arc::default(),
            large: LargePictures::default(),
            working: false,
            counting: false,
            poll_in: None,
            effects: Vec::new(),
        }
    }
}

impl DuplicatesState {
    pub(crate) fn take_effects(&mut self) -> Vec<DuplicateEffect> {
        std::mem::take(&mut self.effects)
    }

    /// 换了仓库：清掉上一个仓库的列表，在途的读取作废。看哪一页、列多像的留着。
    pub(in crate::shell) fn clear(&mut self) {
        self.same.drop_list();
        self.near.drop_list();
        let last = std::mem::take(&mut self.repo_id);
        let last = Some(last).filter(|repo_id| !repo_id.is_empty());
        let forget = last.map(|repo_id| DuplicateEffect::Forget { repo_id });
        *self = Self {
            page: self.page,
            closeness: self.closeness,
            same: std::mem::take(&mut self.same),
            near: std::mem::take(&mut self.near),
            effects: forget.into_iter().collect(),
            ..Self::default()
        };
    }

    /// 换到另一页，没换时返回假。
    pub(super) fn turn(&mut self, page: Page) -> bool {
        self.kept = None;
        std::mem::replace(&mut self.page, page) != page
    }

    /// 换一档，没换时返回假。旧的那一档不留着，免得标题和内容对不上。
    pub(super) fn set_closeness(&mut self, closeness: Closeness) -> bool {
        if self.closeness == closeness {
            return false;
        }
        self.closeness = closeness;
        self.near.drop_list();
        self.compared.anew = true;
        true
    }

    /// 读这一页的列表。看着像的那一页的标题上还写着一样的有几组，两份都读。
    pub(super) fn load(&mut self, repo_id: &str) {
        self.poll_in = None;
        self.repo_id = repo_id.to_string();
        self.load_same();
        if self.page == Page::Near {
            self.load_near();
        }
    }

    fn load_same(&mut self) {
        if let Some(generation) = self.same.ask() {
            self.effects.push(DuplicateEffect::ListSame {
                repo_id: self.repo_id.clone(),
                generation,
            });
        }
    }

    fn load_near(&mut self) {
        if let Some(generation) = self.near.ask() {
            self.effects.push(DuplicateEffect::ListNear {
                request: SimilarRequest {
                    repo_id: self.repo_id.clone(),
                    closeness: self.closeness,
                },
                generation,
            });
        }
    }

    /// 一样的读回来了。交回没并成、现在又不在列表里了的那几组。
    pub(super) fn same_loaded(
        &mut self,
        generation: u64,
        took_ms: u64,
        result: Result<SameList, String>,
    ) -> Scattered {
        let result = result.map(|list| self.with_known_count(list));
        let read = result.is_ok();
        let again = match self.same.loaded("一样的", generation, result) {
            None => return Scattered::default(),
            Some(again) => again,
        };
        if again {
            self.load_same();
        }
        let Some(list) = self.same.list.clone() else {
            return Scattered::default();
        };
        // 不在了的组、不在组里了的那一份，选过的和没并成的都不留。
        self.chosen = kept_entries(&self.chosen, |key, asset_id| {
            let group = list.group(key);
            group.is_some_and(|group| has_copy(group, asset_id))
        });
        let gone = |key: &String| list.group(key).is_none();
        let gone = self.failures.iter().filter(|(key, _)| gone(key));
        let errors = gone.map(|(_, error)| error.clone()).collect();
        self.failures = kept_entries(&self.failures, |key, _| list.group(key).is_some());
        let scattered = Scattered {
            errors,
            left: self.failures.len(),
            untold: self.unread_failures,
        };
        if read && !again {
            self.unread_failures = false;
        }
        let counted = list.files.similar_pending == 0 && !self.counting && !list.files.reading;
        if self.page == Page::Same && !counted {
            self.poll_after(took_ms);
        }
        scattered
    }

    /// 记下没并成的几组和原因。
    pub(super) fn note_failures(&mut self, failed: HashMap<String, String>) {
        self.unread_failures = true;
        Arc::make_mut(&mut self.failures).extend(failed);
    }

    /// 看着像的有几组要在后台数，还没数好时先写着上一次的。
    fn with_known_count(&mut self, mut list: SameList) -> SameList {
        self.counting = list.files.similar_count.is_none();
        if self.counting {
            let known = self.same.list.as_ref();
            list.files.similar_count = known.and_then(|known| known.files.similar_count);
        }
        list
    }

    pub(super) fn near_loaded(
        &mut self,
        generation: u64,
        took_ms: u64,
        result: Result<NearList, String>,
    ) {
        match self.near.loaded("看着像的", generation, result) {
            None => return,
            Some(true) => self.load_near(),
            Some(false) => {}
        }
        self.find_compared();
        let list = self.near.list.as_ref().map(|list| &list.pictures);
        let unfinished = list.is_some_and(|list| list.pending > 0 || list.reading);
        if self.page == Page::Near && unfinished {
            self.poll_after(took_ms);
        }
    }

    fn poll_after(&mut self, took_ms: u64) {
        self.poll_in = Some(took_ms.saturating_mul(POLL_TIMES).max(POLL_MS));
    }

    /// 离下一次再问还有多久。
    pub(crate) fn due_in(&self) -> Option<u64> {
        self.poll_in
    }

    /// 走过 `step_ms`，不触发。
    pub(crate) fn pass_time(&mut self, step_ms: u64) {
        if let Some(left) = &mut self.poll_in {
            *left = left.saturating_sub(step_ms);
        }
    }

    /// 走过 `step_ms`，到点就再问一次。只读这一页自己的那份。
    pub(crate) fn tick(&mut self, step_ms: u64) {
        self.pass_time(step_ms);
        if self.poll_in != Some(0) {
            return;
        }
        self.poll_in = None;
        match self.page {
            Page::Same => self.load_same(),
            Page::Near => self.load_near(),
        }
    }

    /// 一样的这一组留哪一份。
    pub(super) fn choose(&mut self, group: &str, asset_id: &str) {
        let known = self.same.list.as_ref().and_then(|list| list.group(group));
        if !known.is_some_and(|group| has_copy(group, asset_id)) {
            eprintln!("Nana 要留的那一份已经不在组里：{group} {asset_id}");
            return;
        }
        Arc::make_mut(&mut self.chosen).insert(group.to_string(), asset_id.to_string());
    }

    /// 列表换过了，按成员认回正在比的那一组：排第一的可能换成了更大的，编号跟着变。
    ///
    /// 认不回来就空着，不拿别的组顶上：用户正要点下去的可能是那一组。
    fn find_compared(&mut self) {
        let Some(list) = self.near.list.clone() else {
            return;
        };
        let shared = |group: &SimilarGroup| {
            let known =
                |member: &&DuplicatePicture| self.compared.members.contains(&member.asset_id);
            group.members.iter().filter(known).count()
        };
        let mut found: Option<(usize, &String)> = None;
        for group in &list.pictures.groups {
            let shared = shared(group);
            // 只有一张一样的可能是拆到了别处，不当成同一组。
            if shared > 1 && found.is_none_or(|(most, _)| shared > most) {
                found = Some((shared, &group.key));
            }
        }
        match found {
            Some((_, key)) => {
                self.current = key.clone();
                self.note_compared();
            }
            None if self.compared.anew || self.compared.members.is_empty() => self.compare_at(0),
            None => {
                if !self.current.is_empty() {
                    eprintln!("Nana 正在比的那一组不在了：{}", self.current);
                }
                self.current.clear();
            }
        }
    }

    /// 比排在第几的，没有那么多时比最后一组。
    fn compare_at(&mut self, place: usize) {
        let groups = self.near.list.iter().flat_map(|list| &list.pictures.groups);
        let keys = groups.map(|group| &group.key).collect::<Vec<_>>();
        let next = keys.get(place).or(keys.last());
        self.current = next.map(|key| key.to_string()).unwrap_or_default();
        self.note_compared();
    }

    /// 记下正在比的有谁、排第几。
    fn note_compared(&mut self) {
        let Some(list) = &self.near.list else {
            return;
        };
        let group = list.group(&self.current).into_iter();
        let members = group.flat_map(|group| &group.members);
        self.compared = Compared {
            members: members.map(|member| member.asset_id.clone()).collect(),
            place: list.at(&self.current).unwrap_or(0),
            anew: false,
        };
    }

    /// 刚才在比的那一组已经不在了，等用户挑一组。
    pub(super) fn lost(&self) -> bool {
        let groups = self.near.list.iter().flat_map(|list| &list.pictures.groups);
        self.current.is_empty() && groups.count() > 0
    }

    /// 比这一组。
    pub(super) fn compare(&mut self, group: String) {
        let list = self.near.list.as_ref();
        if list.is_some_and(|list| list.at(&group).is_some()) {
            self.current = group;
            self.note_compared();
        } else {
            eprintln!("Nana 要比的那一组已经不在了：{group}");
        }
    }

    /// 正在比的那一组。
    pub(super) fn comparing(&self) -> Option<&SimilarGroup> {
        self.near.list.as_ref()?.group(&self.current)
    }

    /// 一样的这几组处理好了，先从列表里拿掉。
    pub(super) fn drop_same(&mut self, gone: &HashSet<String>) {
        if let Some(list) = &self.same.list {
            self.same.list = Some(Arc::new(list.without(gone)));
        }
        self.failures = kept_entries(&self.failures, |key, _| !gone.contains(key));
    }

    /// 看着像的这几张（`seen`）处理好了，其中 `gone` 进了回收站，不等重读先从列表里拿掉。
    ///
    /// 整组都处理了就接着比下一组；一组太大只处理了一部分的，剩下的留在组里接着比。
    pub(super) fn drop_near(&mut self, seen: &HashSet<&String>, gone: &HashSet<&String>) {
        let handled = |ids: &[String]| !ids.is_empty() && ids.iter().all(|id| seen.contains(id));
        let compared = handled(&self.compared.members);
        if let Some(list) = &self.near.list {
            let mut pictures = list.pictures.clone();
            pictures.groups.retain_mut(|group| {
                let whole = group
                    .members
                    .iter()
                    .all(|member| seen.contains(&member.asset_id));
                // 处理过的只剩一张跟没处理的接着比，再点下去带不到别的。
                let mut kept = false;
                group.members.retain(|member| {
                    if gone.contains(&member.asset_id) {
                        return false;
                    }
                    let handled = seen.contains(&member.asset_id);
                    !handled || !std::mem::replace(&mut kept, true)
                });
                !whole && group.members.len() > 1
            });
            self.near.list = Some(Arc::new(NearList::new(pictures)));
        }
        if compared || (!self.current.is_empty() && self.comparing().is_none()) {
            self.compare_at(self.compared.place);
        } else {
            self.note_compared();
        }
    }

    /// 后来做好的缩略图。
    pub(super) fn note_cover(&mut self, path: &str, cover: Option<&str>) {
        if let Some(cover) = cover {
            Arc::make_mut(&mut self.made).insert(path.to_string(), cover.to_string());
        }
    }

    /// 这一页要画的缩略图文件。
    pub(super) fn covers(&self) -> Vec<String> {
        let made = self.made.values().cloned();
        let listed = |picture: &DuplicatePicture| picture.thumbnail_path.clone();
        match self.page {
            Page::Same => {
                let groups = self.same.list.iter().flat_map(|list| &list.files.groups);
                let copies = groups.flat_map(|group| &group.copies);
                let copies = copies.filter_map(|copy| listed(&copy.picture));
                copies.chain(made).collect()
            }
            Page::Near => {
                let groups = self.near.list.iter().flat_map(|list| &list.pictures.groups);
                let members = groups.flat_map(|group| &group.members);
                members.filter_map(listed).chain(made).collect()
            }
        }
    }
}

fn has_copy(group: &SameGroup, asset_id: &str) -> bool {
    let mut copies = group.copies.iter();
    copies.any(|copy| copy.picture.asset_id == asset_id)
}

/// 只留 `stays` 说还作数的；都作数时原样交回，画面不用重算。
fn kept_entries(
    entries: &Arc<HashMap<String, String>>,
    stays: impl Fn(&str, &str) -> bool,
) -> Arc<HashMap<String, String>> {
    if entries.iter().all(|(key, value)| stays(key, value)) {
        return entries.clone();
    }
    let mut kept = HashMap::clone(entries);
    kept.retain(|key, value| stays(key, value));
    Arc::new(kept)
}

/// 对照场景和测试要用的。
#[cfg(any(test, feature = "acceptance"))]
impl DuplicatesState {
    /// 两份列表现在的读取代次。
    pub(in crate::shell) fn generations(&self) -> (u64, u64) {
        (self.same.generation, self.near.generation)
    }

    /// 当作这一组上次没并成。
    pub(in crate::shell) fn fail_for_scene(&mut self, group: &str, error: &str) {
        Arc::make_mut(&mut self.failures).insert(group.to_string(), error.to_string());
    }

    /// 正在比的几张：内容和多大。
    pub(in crate::shell) fn compared_for_scene(&self) -> Vec<(String, (f64, f64))> {
        let members = self
            .comparing()
            .into_iter()
            .flat_map(|group| &group.members);
        let shape = |member: &DuplicatePicture| {
            let (width, height) = (member.width.unwrap_or(4.0), member.height.unwrap_or(3.0));
            (member.content_key.clone(), (width, height))
        };
        members.map(shape).collect()
    }
}
