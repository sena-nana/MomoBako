//! 字体的预览页：左边是一段能直接改的样张，下面一档字重一行；右边和别的素材一样是名字、备注和标签。
//! 点「收了多少个字」换成字表，全屏是整页纸色的试排。
//!
//! 文件由字体插件打开（清单 `contributes.fontReader`），宿主把交回来的字体登记给界面排字用（`font_page/file.rs`），
//! 所以样张、字重行和字表都是界面自己的文字。一族字体分在几个文件里时，一个一个在后台打开，点哪一行就换到
//! 那个文件的素材。插件自己画预览的素材不用这一页。
//! - `font_page/ways.rs`：记住的样张、字号、行距、方向和纸色；
//! - `font_page/rows.rs`：各档字重的行；
//! - `font_page/table.rs`：字表里有哪些字、怎么找；
//! - `font_page/look.rs`：几处共用的投影和信号；
//! - `font_page/sample.rs`：样张和字重行；
//! - `font_page/sheet.rs`：字号和全屏的单子；
//! - `font_page/full.rs`：全屏试排；
//! - `font_page/table_view.rs`：字表和右边那一个字。

use std::collections::BTreeMap;

use super::files_view;
use super::group_list::{self, GroupMessage};
use super::inspect::search::finder::FinderMessage;
use super::plugin_ui::UiPlace;
use super::{ShellMessage, ShellViewModel, read_page};
use crate::book_text::Leading;

mod file;
mod full;
mod look;
mod rows;
mod sample;
mod sheet;
mod table;
mod table_view;
mod ways;

pub(super) use file::Cut as SampleCut;
pub use file::LoadedFont;
pub(super) use full::font_full;
pub(super) use look::FontSignals;
use rows::RowKey;
pub(super) use rows::family_size;
pub(super) use sample::{counted, page};
use table::Table;
pub(super) use table_view::one_glyph;
pub use ways::PaperPick;
pub(crate) use ways::{Ways, ways_path};

/// 一族的文件一共最多占这么多内存，再多的不排样子，只写名字。
const BUDGET: usize = 384 * 1024 * 1024;

#[derive(Clone, Debug)]
pub enum FontMessage {
    /// 打开了一个文件，字体已经登记好。
    Opened {
        ask: u64,
        path: String,
        result: Result<LoadedFont, String>,
    },
    Retry,
    /// 点了一档字重。
    Row(RowKey),
    /// 字重滑杆到了这里。
    Weight(f32),
    /// 样张改成了这些字。
    Write(String),
    /// 离开了样张。
    Written,
    Size(u16),
    Leading(Leading),
    Upright(bool),
    Paper(PaperPick),
    /// 打开或关上字表。
    Table(bool),
    /// 看哪一类字。
    Set(String),
    /// 点了一个字。
    Glyph(char),
    /// 在字表里找这些字。
    Find(String),
    /// 字表排版后多宽。
    TableSized(f32),
}

pub(crate) fn font_message(message: FontMessage) -> ShellMessage {
    ShellMessage::Font(message)
}

/// 归约留下、交给派发执行的事。
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum FontEffect {
    Open {
        ask: u64,
        repo_id: String,
        path: String,
        retry: bool,
    },
    PersistWays,
}

/// 一个文件打开到哪一步。
#[derive(Clone, Debug)]
enum Opening {
    /// 在路上的那一次。
    Asked(u64),
    Ready(LoadedFont),
    Failed(String),
}

/// 正在看的文件里选了哪一款、多重。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Pick {
    face: usize,
    /// 没选过时用这一款平常的字重。
    weight: Option<f32>,
}

/// 字体页的状态。
#[derive(Clone, Debug, Default)]
pub struct FontState {
    ways: Ways,
    repo_id: String,
    /// 正在看的文件，和它的修改时间；修改时间变了要重新打开。
    path: String,
    stamp: String,
    files: BTreeMap<String, Opening>,
    pick: Pick,
    /// 样张上现在写的字。
    words: String,
    /// 样张是替哪个文件定的，换到同一族的另一个文件时不改。
    worded: bool,
    table: Option<Table>,
    asks: u64,
    effects: Vec<FontEffect>,
}

impl FontState {
    pub(crate) fn load_ways(&mut self, ways: Ways) {
        self.ways = ways;
    }

    pub(crate) fn ways(&self) -> &Ways {
        &self.ways
    }

    pub(crate) fn take_effects(&mut self) -> Vec<FontEffect> {
        std::mem::take(&mut self.effects)
    }

    /// 正在看的文件，打开好了才有。
    fn font(&self) -> Option<&LoadedFont> {
        match self.files.get(&self.path)? {
            Opening::Ready(font) => Some(font),
            Opening::Asked(_) | Opening::Failed(_) => None,
        }
    }

    /// 正在看的那一款和它的字重。
    fn face(&self) -> Option<(&file::LoadedFace, f32)> {
        let face = self.font()?.faces().get(self.pick.face)?;
        Some((face, self.pick.weight.unwrap_or_else(|| face.usual())))
    }

    fn ask(&mut self, path: String, retry: bool) {
        self.asks += 1;
        self.effects.push(FontEffect::Open {
            ask: self.asks,
            repo_id: self.repo_id.clone(),
            path: path.clone(),
            retry,
        });
        self.files.insert(path, Opening::Asked(self.asks));
    }

    fn persist(&mut self) {
        if !self.effects.contains(&FontEffect::PersistWays) {
            self.effects.push(FontEffect::PersistWays);
        }
    }

    /// 离开字体页：字体跟着撤掉，只留记住的试排方式。
    fn close(&mut self) {
        *self = Self {
            ways: std::mem::take(&mut self.ways),
            asks: self.asks,
            effects: std::mem::take(&mut self.effects),
            ..Self::default()
        };
        self.effects
            .retain(|effect| matches!(effect, FontEffect::PersistWays));
    }
}

/// 正在预览的字体用这一页。
pub(super) fn shown(model: &ShellViewModel) -> bool {
    files_view::previewing(model)
        && model.plugin_ui.surface(&UiPlace::Preview).is_none()
        && model
            .inspect
            .open_path()
            .and_then(|path| path.rsplit_once('.'))
            .is_some_and(|(_, extension)| {
                read_page::declares(model, "fontReader", extension, false)
            })
}

/// 字体页上已经看得到的字段：标题、各档字重和收了几个字，右栏不再重复列。
pub(super) fn drawn_fields(model: &ShellViewModel) -> &'static [&'static str] {
    if can_full(model) {
        &["family", "style", "weight", "variable", "glyphCoverage"]
    } else {
        &[]
    }
}

/// 字体打开好了才能全屏。
pub(super) fn can_full(model: &ShellViewModel) -> bool {
    shown(model) && model.fonts.font().is_some()
}

/// 字表开着。
pub(super) fn table_open(model: &ShellViewModel) -> bool {
    model.fonts.table.is_some() && shown(model)
}

/// 开着字表时搜索框里的字：在这一款里找字。
pub(super) fn finding(model: &ShellViewModel) -> Option<&str> {
    let table = model.fonts.table.as_ref().filter(|_| table_open(model))?;
    Some(&table.query)
}

/// 开着字表时搜索框的动作。返回要不要照平常处理：展开筛选先关上字表，别的都不出面板。
pub(super) fn found(model: &mut ShellViewModel, message: &FinderMessage) -> bool {
    match message {
        FinderMessage::OpenMore => {
            close_table(model);
            return true;
        }
        // 早先问的数量，照平常收下。
        FinderMessage::TextCounted { .. } => return true,
        FinderMessage::SetText(words) => reduce(model, FontMessage::Find(words.clone())),
        _ => {}
    }
    false
}

/// 关上字表，回到样张。
pub(super) fn close_table(model: &mut ShellViewModel) {
    model.fonts.table = None;
}

/// 这一族叫什么：成组时是组的标题，不然是元数据里的字族名，再没有时是字体自己写的。
pub(super) fn name(model: &ShellViewModel) -> Option<String> {
    let recorded = || {
        let metadata = super::inspect_metadata_view::current_card_metadata(model);
        let family = metadata.get("family")?.as_str()?.trim().to_string();
        (!family.is_empty()).then_some(family)
    };
    let written = || Some(model.fonts.face()?.0.about.family.clone());
    group_list::shown_heading(model)
        .map(|(title, _)| title)
        .or_else(recorded)
        .or_else(written)
        .filter(|name| !name.is_empty())
}

pub(super) fn reduce(model: &mut ShellViewModel, message: FontMessage) {
    let full = model.image_view.is_full();
    let state = &mut model.fonts;
    match message {
        FontMessage::Opened { ask, path, result } => {
            let waiting = matches!(state.files.get(&path), Some(Opening::Asked(id)) if *id == ask);
            if !waiting {
                eprintln!("Nana 忽略过期的字体：{path}");
                return;
            }
            let opened = match result {
                Ok(font) if font.faces().is_empty() => {
                    Opening::Failed("这个文件里没有能用的字体".into())
                }
                Ok(font) => Opening::Ready(font),
                Err(reason) => {
                    eprintln!("Nana 打不开字体 {path}：{reason}");
                    Opening::Failed(reason)
                }
            };
            state.files.insert(path, opened);
        }
        FontMessage::Retry => {
            if matches!(state.files.get(&state.path), Some(Opening::Failed(_))) {
                state.ask(state.path.clone(), true);
            }
        }
        FontMessage::Row(key) => pick_row(model, key),
        FontMessage::Weight(weight) => rows::weigh(model, weight),
        FontMessage::Write(words) => {
            state.ways.sample = Some(words.clone());
            state.words = words;
        }
        FontMessage::Written => {
            // 删空了就回到默认的样张。
            if state.words.trim().is_empty() {
                state.ways.sample = None;
                state.worded = false;
            }
            state.persist();
        }
        FontMessage::Size(size) => {
            state.ways.sizes[usize::from(full)] = size.clamp(ways::SIZES.0, ways::SIZES.1);
            state.persist();
        }
        FontMessage::Leading(leading) => {
            state.ways.leading = leading;
            state.persist();
        }
        FontMessage::Upright(upright) => {
            state.ways.upright = upright;
            state.persist();
        }
        FontMessage::Paper(paper) => {
            state.ways.paper = paper;
            state.persist();
        }
        FontMessage::Table(open) => {
            state.table = open.then(Table::default);
        }
        FontMessage::Set(title) => table::change(state, |table| table.show(title)),
        FontMessage::Glyph(one) => table::change(state, |table| table.at = Some(one)),
        FontMessage::Find(words) => table::change(state, |table| table.find(words)),
        FontMessage::TableSized(width) => table::change(state, |table| table.width = width),
    }
}

/// 点了一行：同一个文件里的换过去，别的文件打开那个素材。
fn pick_row(model: &mut ShellViewModel, key: RowKey) {
    if key.path == model.fonts.path {
        model.fonts.pick = Pick {
            face: key.face,
            weight: key.weight.map(f32::from),
        };
        return;
    }
    let repo_id = model.fonts.repo_id.clone();
    let Some(asset_id) = group_list::member_at(model, &repo_id, &key.path) else {
        eprintln!("Nana 这一族里没有这个文件：{}", key.path);
        return;
    };
    group_list::reduce(model, GroupMessage::Open(asset_id));
}

/// 归约收尾：打开正在看的文件，再一个一个打开同一族的，不要的丢掉。
pub(super) fn settle(model: &mut ShellViewModel) {
    if !shown(model) {
        if !model.fonts.path.is_empty() {
            model.fonts.close();
        }
        return;
    }
    let path = model.inspect.open_path().unwrap_or_default().to_string();
    let repo_id = model
        .inspect
        .current_repo_id()
        .or(model.workspace.active_repo_id.as_deref())
        .unwrap_or_default()
        .to_string();
    let family = rows::members(model, &path);
    // 详情读回来以后才知道修改时间，换文件的那一会儿事实还是上一个的。
    let stamp = model
        .inspect
        .current_asset_id()
        .map(|_| model.inspect.facts.modified_at.clone())
        .unwrap_or_default();
    let state = &mut model.fonts;
    if state.repo_id != repo_id {
        state.close();
        state.repo_id = repo_id;
    }
    if state.path != path {
        if !state.files.contains_key(&path) {
            // 换到了不相干的字体。
            state.worded = false;
            state.table = None;
        }
        state.path = path.clone();
        state.pick = Pick::default();
        state.stamp.clear();
    }
    if !stamp.is_empty() && state.stamp != stamp {
        if !state.stamp.is_empty() {
            state.files.remove(&path);
        }
        state.stamp = stamp;
    }
    state.files.retain(|known, _| family.contains(known));
    if !state.files.contains_key(&path) {
        state.ask(path, false);
    }
    open_next(state, &family);
    if !state.worded && state.font().is_some() {
        state.words = sample_words(state);
        state.worded = true;
    }
    if state.table.is_some() {
        table::settle(state);
    }
}

/// 没有在路上的时打开同一族的下一个文件，先看的这个打开好了才轮到别的。
fn open_next(state: &mut FontState, family: &[String]) {
    let files = state.files.values();
    if files.clone().any(|one| matches!(one, Opening::Asked(_))) {
        return;
    }
    let held = files
        .map(|one| match one {
            Opening::Ready(font) => font.bytes(),
            Opening::Asked(_) | Opening::Failed(_) => 0,
        })
        .sum::<usize>();
    let next = family.iter().find(|path| !state.files.contains_key(*path));
    if let Some(next) = next.filter(|_| held < BUDGET) {
        state.ask(next.clone(), false);
    }
}

/// 没写过样张时用的一句。
const SAMPLE: &str = "海边的灯塔又亮了";

/// 样张上先写什么：用户写过的，一多半写得出来才用；再是默认的一句；都不行时写插件挑的几个字。
fn sample_words(state: &FontState) -> String {
    let Some((face, _)) = state.face() else {
        return String::new();
    };
    let written = |words: &str| {
        let all = words.chars().filter(|one| !one.is_whitespace());
        let has = all.clone().filter(|one| face.covers(*one)).count();
        has * 2 > all.count()
    };
    let kept = state.ways.sample.clone().filter(|words| written(words));
    kept.or_else(|| face.lacks(SAMPLE).is_empty().then(|| SAMPLE.to_string()))
        .unwrap_or_else(|| face.about.sample.clone())
}

#[cfg(test)]
mod tests;
