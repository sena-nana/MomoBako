//! 字体页各处要画的，和它们的常驻信号。

use std::sync::Arc;

use nana_ui::runtime::view::{Signal, signal};

use super::file::{Cut, Guides};
use super::rows::{self, FontRow};
use super::{FontState, Opening, name, shown, table};
use crate::book_text::{Leading, Paper};
use crate::shell::ShellViewModel;
use crate::shell::hot::ModelField;
use crate::shell::inspect::PreviewBody;

/// 字重滑杆：在哪，从多少到多少，线上断开的几处（0 到 1）。
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Weights {
    pub at: f32,
    pub least: f32,
    pub most: f32,
    /// 有名字的几档在滑杆的哪里（0 到 1）。
    pub ticks: Arc<[f32]>,
}

/// 字表。
#[derive(Clone, Debug, PartialEq)]
pub(super) struct TableView {
    pub title: String,
    /// 共收了几个字。
    pub total: u32,
    /// 看哪一类，都有哪些。
    pub set: String,
    pub sets: Vec<String>,
    /// 正在找字。
    pub finding: bool,
    pub lacks: Vec<char>,
    pub glyphs: Arc<Vec<char>>,
    pub columns: usize,
    pub at: Option<char>,
    pub block: String,
    pub guides: Guides,
}

/// 字体页要画的。
#[derive(Clone, Debug, PartialEq)]
pub(super) struct FontView {
    /// 样张用哪一款；还没打开好时没有。
    pub cut: Option<Cut>,
    pub size: u16,
    pub leading: Leading,
    pub upright: bool,
    pub paper: Paper,
    pub picked_paper: super::PaperPick,
    /// 样张里这一款没有的字。
    pub lacks: Vec<char>,
    pub rows: Vec<FontRow>,
    /// 只有一档字重时没有。
    pub weights: Option<Weights>,
    /// 全屏左下角的一句。
    pub words: String,
    /// 收了几个字。
    pub glyphs: u32,
    /// 字号或者全屏的单子开着。
    pub menu: bool,
    /// 看不到样张时说为什么，和能不能重试。
    pub note: String,
    pub retry: bool,
    pub table: Option<TableView>,
}

impl FontView {
    /// `full` 是全屏还是页面上那一份。
    fn project(model: &ShellViewModel, full: bool) -> Self {
        let state = &model.fonts;
        let ways = &state.ways;
        let on = shown(model);
        let face = on.then(|| state.face()).flatten();
        let rows = if on { rows::rows(model) } else { Vec::new() };
        let (note, retry) = if on { note(model) } else { Default::default() };
        let weights = weights(state, &rows);
        Self {
            cut: face.map(|(face, weight)| face.cut(weight)),
            size: ways.sizes[usize::from(full)],
            leading: ways.leading,
            // 页面上总是横排，竖排留给全屏。
            upright: full && ways.upright,
            paper: ways.paper.paper(model.read.dark()),
            picked_paper: ways.paper,
            lacks: face
                .map(|(face, _)| face.lacks(&state.words))
                .unwrap_or_default(),
            words: caption(model, weights.is_some()),
            weights,
            glyphs: face.map_or(0, |(face, _)| face.about.glyphs as u32),
            menu: model.image_view.menu_open() && model.image_view.is_full() == full,
            note,
            retry,
            table: if full { None } else { table_view(model) },
            rows,
        }
    }
}

/// 看不到样张时的一句话。
fn note(model: &ShellViewModel) -> (String, bool) {
    if let PreviewBody::Failed(reason) = &model.inspect.body {
        return (reason.clone(), false);
    }
    match model.fonts.files.get(&model.fonts.path) {
        Some(Opening::Ready(_)) => Default::default(),
        Some(Opening::Failed(reason)) => (reason.clone(), true),
        Some(Opening::Asked(_)) | None => ("正在打开…".into(), false),
    }
}

/// 「思源宋体，可变字重」；一档一个文件时写现在是哪一档。
fn caption(model: &ShellViewModel, several: bool) -> String {
    let name = name(model).unwrap_or_default();
    let Some((face, weight)) = model.fonts.face() else {
        return name;
    };
    let detail = match face.weights() {
        Some(_) => "可变字重".into(),
        None if several => format!("{} {weight}", rows::weight_name(weight.round() as u16)),
        None => face.about.style.clone(),
    };
    [name, detail]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("，")
}

/// 可变字体从头滑到尾，断开的是命名字重；一档一个文件的停在各档上。
fn weights(state: &FontState, rows: &[FontRow]) -> Option<Weights> {
    let (face, at) = state.face()?;
    let stops = match face.weights() {
        Some(_) => {
            let named = face.about.instances.iter();
            named.map(|one| f32::from(one.weight)).collect::<Vec<_>>()
        }
        None => {
            let open = rows.iter().filter(|row| row.line.is_some());
            open.filter_map(|row| row.weight.map(f32::from)).collect()
        }
    };
    let ends = stops.iter().copied();
    let (least, most) = face.weights().unwrap_or((
        ends.clone().fold(f32::INFINITY, f32::min),
        ends.fold(f32::NEG_INFINITY, f32::max),
    ));
    if least >= most {
        return None;
    }
    let ticks = stops
        .into_iter()
        .filter(|one| least <= *one && *one <= most)
        .map(|one| (one - least) / (most - least));
    Some(Weights {
        at,
        least,
        most,
        ticks: ticks.collect(),
    })
}

fn table_view(model: &ShellViewModel) -> Option<TableView> {
    let state = &model.fonts;
    let table = state.table.as_ref().filter(|_| shown(model))?;
    let (face, _) = state.face()?;
    let sets = &face.about.sets;
    let titles = sets.iter().map(|set| set.title.clone()).collect::<Vec<_>>();
    let set = table
        .set
        .clone()
        .filter(|set| titles.contains(set))
        .or_else(|| titles.first().cloned());
    let block = table.at.and_then(|one| table::block_of(face, one));
    Some(TableView {
        title: name(model).unwrap_or_default(),
        total: face.about.glyphs as u32,
        set: set.unwrap_or_default(),
        sets: titles,
        finding: !table.query.trim().is_empty(),
        lacks: table.lacks.clone(),
        glyphs: table.glyphs.clone(),
        columns: table.columns(),
        at: table.at,
        block: block.unwrap_or_default().to_string(),
        guides: face.guides,
    })
}

/// 常驻信号。
#[derive(Clone, Copy)]
pub(in crate::shell) struct FontSignals {
    pub(super) view: Signal<FontView>,
    /// 样张上的字，两边都会改。
    pub(super) words: ModelField,
    pub(super) full: bool,
}

impl FontSignals {
    pub(in crate::shell) fn new(model: &ShellViewModel, full: bool) -> Self {
        Self {
            view: signal(FontView::project(model, full)),
            words: ModelField::new(&model.fonts.words),
            full,
        }
    }

    pub(in crate::shell) fn write(&self, model: &ShellViewModel) {
        self.view
            .try_set_if_changed(FontView::project(model, self.full));
        self.words.sync(&model.fonts.words);
    }
}

/// 30,924。
pub(super) fn grouped(number: u32) -> String {
    let digits = number.to_string();
    let mut words = String::with_capacity(digits.len() + digits.len() / 3);
    for (at, digit) in digits.chars().enumerate() {
        if at > 0 && (digits.len() - at).is_multiple_of(3) {
            words.push(',');
        }
        words.push(digit);
    }
    words
}

/// 列出几个字，多了省掉：「灯塔」、「灯塔海边的又…」。
pub(super) fn listed(all: &[char]) -> String {
    let mut words = all.iter().take(8).collect::<String>();
    if all.len() > 8 {
        words.push('…');
    }
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_grouped_by_thousands() {
        assert_eq!(
            [7, 999, 1000, 30_924, 1_234_567].map(grouped),
            ["7", "999", "1,000", "30,924", "1,234,567"]
        );
        assert_eq!(listed(&['灯', '塔']), "灯塔");
        assert_eq!(listed(&['灯'; 9]), "灯灯灯灯灯灯灯灯…");
    }
}
