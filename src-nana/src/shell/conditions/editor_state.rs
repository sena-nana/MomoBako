//! 条件浮层要显示的东西：从正在改的那一条算出来，按字段放进信号。
//!
//! 搜索框和智能文件夹的那句话各有一份信号，只投影改在自己这里的那一条，另一份是空的。

use nana_ui::runtime::view::{Signal, signal};

use super::super::ShellViewModel;
use super::super::hot::ModelField;
use super::editor::{Editing, Place, Wanted};
use super::fields::{self, Control};
use super::words::Words;
use super::{Path, alternative, can_join, leaves};
use crate::backend::services::repository::{FieldProfile, NumberSpread};

/// 浮层里是哪一种控件。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Kind {
    #[default]
    Values,
    Text,
    Number,
    Time,
}

/// 一个能挑的取值。选没选中另放，点一下不重建这一行。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct ValueRow {
    pub value: String,
    pub label: String,
    pub count: Option<usize>,
    /// 颜色前面画色点。
    pub color: bool,
}

/// 能直接点的一档。
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Preset {
    pub label: String,
    pub pick: Pick,
}

/// 点一档写成什么。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Pick {
    Range(Option<f64>, Option<f64>),
    Recent(f64),
}

/// 分组里有几条时，切换在改哪一条。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct Tab {
    pub path: Path,
    pub label: String,
}

/// 数值的分布，和两个滑块在第几格。
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Chart {
    /// 每一格两头的数和有多少项。
    pub bounds: Vec<f64>,
    pub counts: Vec<usize>,
    pub low: f64,
    pub high: f64,
    pub from: Option<f64>,
    pub to: Option<f64>,
    /// 一格一个整数：停在右边那条线上是「到前一个数为止」。
    pub one_by_one: bool,
}

impl Chart {
    fn of(spread: &NumberSpread, from: Option<f64>, to: Option<f64>) -> Self {
        let end = spread.counts.len() as f64;
        let upper = |to: f64| {
            step_of(
                &spread.bounds,
                if spread.one_by_one { to + 1.0 } else { to },
            )
        };
        Self {
            low: from.map_or(0.0, |from| step_of(&spread.bounds, from)),
            high: to.map_or(end, upper),
            bounds: spread.bounds.clone(),
            counts: spread.counts.clone(),
            from,
            to,
            one_by_one: spread.one_by_one,
        }
    }

    pub(super) fn steps(&self) -> usize {
        self.counts.len()
    }

    /// 滑块停在 `low`、`high` 时的两头。没动的一头保持原来的数，拖到底就不限。
    pub(super) fn picked(&self, low: f64, high: f64) -> (Option<f64>, Option<f64>) {
        let bound = |step: f64| self.bounds.get(step.round() as usize).copied();
        let same = |left: f64, right: f64| (left - right).abs() < 1e-6;
        let from = if same(low, self.low) {
            self.from
        } else {
            let last = if self.one_by_one {
                self.steps() as f64 - 1.0
            } else {
                low
            };
            bound(low.min(last)).filter(|_| low >= 0.5)
        };
        let to = if same(high, self.high) {
            self.to
        } else {
            // 一格一个数时，至少留下第一格的那个数。
            let step = if self.one_by_one {
                (high - 1.0).max(0.0)
            } else {
                high
            };
            bound(step).filter(|_| high < self.steps() as f64 - 0.5)
        };
        // 一格一个数时两个滑块停在同一条线上，就只剩那一个数。
        match (from, to) {
            (Some(low), Some(high)) if low > high => (from, from),
            both => both,
        }
    }
}

/// 一个数落在第几格，格子里按比例算。
fn step_of(bounds: &[f64], value: f64) -> f64 {
    let after = bounds.partition_point(|bound| *bound <= value);
    let Some(low) = after.checked_sub(1).and_then(|index| bounds.get(index)) else {
        return 0.0;
    };
    let Some(high) = bounds.get(after) else {
        return bounds.len().saturating_sub(1) as f64;
    };
    (after - 1) as f64 + (value - low) / (high - low)
}

/// 浮层的头尾和各处文字。
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Body {
    pub kind: Kind,
    /// 「有 / 没有 / 一个都没标」三个词，不给选时为空。
    pub wants: Vec<(Wanted, &'static str)>,
    pub wanted: Option<Wanted>,
    pub chosen: Vec<String>,
    /// 现在一共有多少项符合。
    pub found: String,
    /// 列不全，可以把取值打出来。
    pub typed: bool,
    pub wrong: String,
    /// 读取中、没有取值或读取失败时的一句话。
    pub note: String,
    pub failed: bool,
    pub chart: Option<Chart>,
    /// 「改成「或」」「改成「并且」」。
    pub join: Option<bool>,
    pub removable: bool,
}

/// 投影一次的全部内容。
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct EditorView {
    at: Option<(Place, Path)>,
    body: Body,
    values: Vec<ValueRow>,
    presets: Vec<Preset>,
    tabs: Vec<Tab>,
    from: String,
    to: String,
    text: String,
}

impl EditorView {
    /// 正在改的条件不在 `here` 说的地方时是空的。
    pub(crate) fn project(model: &ShellViewModel, here: impl Fn(&Place) -> bool) -> Self {
        let editing = model.conditions.editing.as_ref();
        let Some(editing) = editing.filter(|editing| here(&editing.place)) else {
            return Self::default();
        };
        let (Some(leaf), Some(control)) = (editing.leaf(), editing.control()) else {
            return Self::unread(editing);
        };
        let words = Words::of(model);
        let searching = editing.place == Place::Search;
        let mut body = Body {
            wanted: Some(editing.wanted()),
            found: found(model),
            wrong: editing.wrong.clone(),
            join: if alternative(&editing.items, &editing.path) {
                Some(false)
            } else {
                can_join(&editing.items, &editing.path).then_some(true)
            },
            // 搜索框里的小片自己带着叉。
            removable: !searching || editing.path.len() > 1,
            ..Body::default()
        };
        let mut values = Vec::new();
        let mut presets = Vec::new();
        match control {
            Control::Values => {
                body.wants = wants(&leaf.field);
                if leaf.op == fields::choosing_op(&leaf.field) {
                    body.chosen = fields::values(leaf);
                }
                values = value_rows(editing.profile.as_ref(), &leaf.field, &body.chosen, &words);
                body.typed = editing
                    .profile
                    .as_ref()
                    .is_some_and(|profile| profile.distinct > profile.values.len());
            }
            Control::Text => body.kind = Kind::Text,
            Control::Number(unit) => {
                body.kind = Kind::Number;
                let (from, to) = fields::bounds(leaf);
                let spread = editing.profile.as_ref().and_then(|at| at.spread.as_ref());
                body.chart = spread
                    .filter(|spread| !spread.counts.is_empty())
                    .map(|spread| Chart::of(spread, from.as_f64(), to.as_f64()));
                presets.extend(unit.presets().iter().map(|&(from, to)| Preset {
                    label: unit.range(from, to),
                    pick: Pick::Range(from, to),
                }));
            }
            Control::Time => {
                body.kind = Kind::Time;
                presets.extend(fields::RECENT.map(|days| Preset {
                    label: fields::recent(days),
                    pick: Pick::Recent(days),
                }));
            }
        }
        // 「不要」和「没写」已经写着的数、时间和文字，也要能改回来。
        if body.kind != Kind::Values && body.wanted != Some(Wanted::Yes) {
            body.wants = wants(&leaf.field);
        }
        (body.note, body.failed) = note(editing, body.kind, values.is_empty());
        let top = &editing.path[..1];
        let mut tabs = leaves(&editing.items, top)
            .into_iter()
            .filter_map(|path| {
                let label = words.short(super::at(&editing.items, &path)?);
                Some(Tab { path, label })
            })
            .collect::<Vec<_>>();
        // 句子里的每一条都能直接点，只有搜索框把一组收成一枚。
        if !searching || tabs.len() < 2 {
            tabs.clear();
        }
        Self {
            at: Some((editing.place.clone(), editing.path.clone())),
            body,
            values,
            presets,
            tabs,
            from: editing.from.clone(),
            to: editing.to.clone(),
            text: editing.text.clone(),
        }
    }
}

impl EditorView {
    /// 认不出来的一条：说明白，只能去掉。
    fn unread(editing: &Editing) -> Self {
        Self {
            at: Some((editing.place.clone(), editing.path.clone())),
            body: Body {
                note: "这一条的写法这里认不出来，结果里不会有东西。去掉它，或者换新版本打开。"
                    .into(),
                removable: true,
                ..Body::default()
            },
            ..Self::default()
        }
    }
}

/// 有、没有、没写，各写成什么。宿主自己记的字段不会没写，标签写成平常的说法。
fn wants(field: &str) -> Vec<(Wanted, &'static str)> {
    let mut found = match field {
        fields::TAGS => vec![
            (Wanted::Yes, "有"),
            (Wanted::No, "没有"),
            (Wanted::Missing, "一个都没标"),
        ],
        _ => vec![
            (Wanted::Yes, "是"),
            (Wanted::No, "不是"),
            (Wanted::Missing, "没有写"),
        ],
    };
    if field.starts_with("asset.") {
        found.pop();
    }
    found
}

/// 现在一共有多少项符合；正在查时照旧写上一次的。
fn found(model: &ShellViewModel) -> String {
    let result = model.sidebar.smart_result.as_ref();
    result.map_or_else(String::new, |result| format!("{} 项", result.count))
}

/// 能挑的取值。已经挑了却没数出来的（换过别的条件、或者排在后面）放在最前。
fn value_rows(
    profile: Option<&FieldProfile>,
    field: &str,
    chosen: &[String],
    words: &Words<'_>,
) -> Vec<ValueRow> {
    let listed = profile.map_or(&[][..], |profile| &profile.values);
    let row = |value: &str, count| ValueRow {
        value: value.into(),
        label: words.value(field, value),
        count,
        color: field == fields::COLOR,
    };
    let known = |value: &String| {
        let mut listed = listed.iter();
        listed.any(|listed| listed.value.to_lowercase() == value.to_lowercase())
    };
    let extra = chosen.iter().filter(|value| !known(value));
    extra
        .map(|value| row(value, None))
        .chain(
            listed
                .iter()
                .map(|listed| row(&listed.value, Some(listed.count))),
        )
        .collect()
}

fn note(editing: &Editing, kind: Kind, blank: bool) -> (String, bool) {
    if !editing.error.is_empty() {
        return (format!("没能读出取值：{}", editing.error), true);
    }
    let text = match (kind, &editing.profile) {
        (Kind::Values | Kind::Number, None) if editing.loading => "正在数…",
        (Kind::Values, Some(_)) if blank => "这里的文件都没有写这一项",
        _ => "",
    };
    (text.into(), false)
}

/// 浮层的信号。
#[derive(Clone, Copy)]
pub(crate) struct EditorSignals {
    pub(super) at: Signal<Option<(Place, Path)>>,
    pub(super) body: Signal<Body>,
    pub(super) values: Signal<Vec<ValueRow>>,
    pub(super) presets: Signal<Vec<Preset>>,
    pub(super) tabs: Signal<Vec<Tab>>,
    pub(super) from: ModelField,
    pub(super) to: ModelField,
    pub(super) text: ModelField,
}

impl EditorSignals {
    pub(crate) fn new(view: EditorView) -> Self {
        Self {
            at: signal(view.at),
            body: signal(view.body),
            values: signal(view.values),
            presets: signal(view.presets),
            tabs: signal(view.tabs),
            from: ModelField::new(&view.from),
            to: ModelField::new(&view.to),
            text: ModelField::new(&view.text),
        }
    }

    /// 写入投影，只写变了的。收起时先收起，里面的内容留到下次打开再换。
    pub(crate) fn write(&self, view: EditorView) {
        if view.at.is_some() {
            self.body.try_set_if_changed(view.body);
            self.values.try_set_if_changed(view.values);
            self.presets.try_set_if_changed(view.presets);
            self.tabs.try_set_if_changed(view.tabs);
        }
        self.from.sync(&view.from);
        self.to.sync(&view.to);
        self.text.sync(&view.text);
        self.at.try_set_if_changed(view.at);
    }

    /// 正在改的是不是这个位置上的，或者它里面的。
    pub(crate) fn editing(&self, place: &Place, path: &[usize]) -> bool {
        self.at.with(|at| {
            at.as_ref()
                .is_some_and(|(open, inner)| open == place && inner.starts_with(path))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 滑块按格子走：没动的一头不改，拖到底就是不限。
    #[test]
    fn sliders_map_to_the_buckets() {
        let spread = NumberSpread {
            bounds: vec![0.0, 1.0, 10.0, 100.0],
            counts: vec![1, 2, 3],
            one_by_one: false,
            min: 0.5,
            max: 90.0,
        };
        let chart = Chart::of(&spread, Some(5.5), None);
        assert_eq!((chart.low, chart.high), (1.5, 3.0));
        assert_eq!(chart.picked(1.5, 3.0), (Some(5.5), None));
        assert_eq!(chart.picked(1.5, 2.0), (Some(5.5), Some(10.0)));
        assert_eq!(chart.picked(0.0, 3.0), (None, None));
        let whole = Chart::of(&spread, None, Some(500.0));
        assert_eq!((whole.low, whole.high), (0.0, 3.0));
        assert_eq!(whole.picked(2.0, 3.0), (Some(10.0), Some(500.0)));
    }

    /// 一格一个整数：框住哪几格就是哪几个数，不多出下一格的。
    #[test]
    fn whole_number_buckets_do_not_reach_into_the_next() {
        let stars = NumberSpread {
            bounds: vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0],
            counts: vec![1, 0, 1, 0, 2],
            one_by_one: true,
            min: 1.0,
            max: 5.0,
        };
        let chart = Chart::of(&stars, None, Some(3.0));
        assert_eq!((chart.low, chart.high), (0.0, 3.0));
        assert_eq!(chart.picked(0.0, 2.0), (None, Some(2.0)));
        assert_eq!(chart.picked(0.0, 0.0), (None, Some(1.0)));
        assert_eq!(chart.picked(2.0, 5.0), (Some(3.0), None));
        assert_eq!(chart.picked(5.0, 5.0), (Some(5.0), None));
        // 两个滑块停在同一条线上时只剩那一个数。
        let chart = Chart::of(&stars, None, None);
        assert_eq!(chart.picked(3.0, 3.0), (Some(4.0), Some(4.0)));
    }
}
