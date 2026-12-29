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
            if group.torn_from(kept(chosen, group)).is_some() {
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

    fn without(&self, gone: &str) -> Self {
        let mut pictures = self.pictures.clone();
        pictures.groups.retain(|group| group.key != gone);
        Self::new(pictures)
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
    /// 正在比哪一组。
    pub(super) current: String,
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
            current: String::new(),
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
        *self = Self {
            page: self.page,
            closeness: self.closeness,
            same: std::mem::take(&mut self.same),
            near: std::mem::take(&mut self.near),
            ..Self::default()
        };
    }

    /// 换到另一页，没换时返回假。
    pub(super) fn turn(&mut self, page: Page) -> bool {
        std::mem::replace(&mut self.page, page) != page
    }

    /// 换一档，没换时返回假。旧的那一档不留着，免得标题和内容对不上。
    pub(super) fn set_closeness(&mut self, closeness: Closeness) -> bool {
        if self.closeness == closeness {
            return false;
        }
        self.closeness = closeness;
        self.near.drop_list();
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

    pub(super) fn same_loaded(
        &mut self,
        generation: u64,
        took_ms: u64,
        result: Result<SameList, String>,
    ) {
        let result = result.map(|list| self.with_known_count(list));
        match self.same.loaded("一样的", generation, result) {
            None => return,
            Some(true) => self.load_same(),
            Some(false) => {}
        }
        let Some(list) = self.same.list.clone() else {
            return;
        };
        // 不在了的组、不在组里了的那一份，选过的和没并成的都不留。
        self.chosen = kept_entries(&self.chosen, |key, asset_id| {
            let group = list.group(key);
            group.is_some_and(|group| has_copy(group, asset_id))
        });
        self.failures = kept_entries(&self.failures, |key, _| list.group(key).is_some());
        let counted = list.files.similar_pending == 0 && !self.counting;
        if self.page == Page::Same && !counted {
            self.poll_after(took_ms);
        }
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
        let place = self.place();
        match self.near.loaded("看着像的", generation, result) {
            None => return,
            Some(true) => self.load_near(),
            Some(false) => {}
        }
        self.keep_place(place);
        let pending = self.near.list.as_ref().map(|list| list.pictures.pending);
        if self.page == Page::Near && pending.unwrap_or_default() > 0 {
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

    /// 正在比的那一组在第几。
    fn place(&self) -> usize {
        let list = self.near.list.as_ref();
        list.and_then(|list| list.at(&self.current)).unwrap_or(0)
    }

    /// 正在比的那一组没了，就比补到它位置上的那一组。
    fn keep_place(&mut self, place: usize) {
        let groups = self.near.list.iter().flat_map(|list| &list.pictures.groups);
        let keys = groups.map(|group| &group.key).collect::<Vec<_>>();
        if !keys.contains(&&self.current) {
            let next = keys.get(place).or(keys.last());
            self.current = next.map(|key| key.to_string()).unwrap_or_default();
        }
    }

    /// 比这一组。
    pub(super) fn compare(&mut self, group: String) {
        let list = self.near.list.as_ref();
        if list.is_some_and(|list| list.at(&group).is_some()) {
            self.current = group;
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
    }

    /// 看着像的这一组处理好了，先从列表里拿掉，接着比下一组。
    pub(super) fn drop_near(&mut self, gone: &str) {
        let place = self.place();
        if let Some(list) = &self.near.list {
            self.near.list = Some(Arc::new(list.without(gone)));
        }
        self.keep_place(place);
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
