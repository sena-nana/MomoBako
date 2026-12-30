//! 「一样的」：一组一行，左边是几份、多的去哪和两个动作，右边是各份的缩略图，点哪份就留哪份。
//!
//! 行按组的编号做键，只建露出来的；字、圈和压暗跟着选的那一份原地换，行不重建，点过以后焦点留在那一张上。

use std::sync::Arc;

use nana_ui::runtime::view::fields::{self, HiddenWhenEmpty};
use nana_ui::runtime::view::{
    AnyView, Computed, IntoView, NodeRef, computed, css, each, each_virtual, node_ref, on_mount,
    untrack, widget,
};
use nana_ui::runtime::{
    Activate, AlignSpec, LengthSpec, ListItem, ListItemRole, NodeStyle, RadiusTier, ScrollAxes,
    ScrollView, SemanticColorRole, SemanticPaint, Stack, Text,
};
use nana_ui_core::{PositionSpec, SpacingStep, TextWeight};

use super::super::field_bind::StyleField;
use super::super::files_view::style;
use super::super::files_view::thumbnail_box;
use super::drawn::SHOWN;
use super::state::kept;
use super::view::DuplicateSignals;
use super::words::{CopyWords, GroupWords, group_words};
use super::{BarePicture, DuplicateMessage, duplicate_message};
use crate::backend::services::repository::{DuplicatePicture, SameGroup};
use crate::theme_map::tiers::{self, Edge};

/// 一行估多高：一排图，量过以后按内容。
const ROW: f32 = 235.0;
/// 左边写字的那一列。
const WORDS: f32 = 250.0;
/// 一份图多大，两份之间隔多远。画板给的尺寸，主题没有对应的档。
const WIDTH: f32 = 196.0;
const HEIGHT: f32 = 148.0;
/// 左边一列和图隔多远。
const COLUMNS: f32 = 28.0;
/// 圈离图几根发丝边宽，圈自己多粗。
const RING_GAP: f32 = 3.0;
const RING: f32 = 2.0;
/// 不留的那几份压到多淡。
const FADED: f32 = 0.5;

/// 一份图要画的。
#[derive(Clone, Debug, PartialEq)]
struct Copy {
    words: CopyWords,
    picture: DuplicatePicture,
    kept: bool,
}

/// 一组要画的。
#[derive(Clone, Debug, PartialEq)]
struct Row {
    words: GroupWords,
    copies: Vec<Copy>,
    /// 上次没并成的原因。
    error: String,
    managed: bool,
    /// 没画出来的有几份。
    more: usize,
}

impl Row {
    fn project(group: &SameGroup, kept: &str, managed: bool, reading: bool, error: &str) -> Self {
        let (words, copies) = group_words(group, kept, managed, reading);
        let copies = group.copies.iter().zip(copies).take(SHOWN);
        let copies = copies.map(|(copy, words)| Copy {
            words,
            kept: copy.picture.asset_id == kept,
            picture: copy.picture.clone(),
        });
        Self {
            words,
            copies: copies.collect(),
            error: match error {
                "" => String::new(),
                error => format!("没有并成：{error}"),
            },
            managed,
            more: group.copies.len().saturating_sub(SHOWN),
        }
    }
}

/// 现在这一组怎么画；组已经不在列表里时没有。
fn row_of(signals: DuplicateSignals, key: &str) -> Option<Row> {
    signals.same.with(|same| {
        let files = same.as_ref()?;
        let group = files.0.group(key)?;
        let managed = files.0.files.managed_by.is_some();
        let reading = files.0.files.reading;
        signals.chosen.with(|chosen| {
            signals.failures.with(|failures| {
                let error = failures.0.get(key).map_or("", String::as_str);
                let kept = kept(&chosen.0, group);
                Some(Row::project(group, kept, managed, reading, error))
            })
        })
    })
}

/// 一样的那份列表。
pub(super) fn list(signals: DuplicateSignals) -> AnyView {
    let keys = computed(move || {
        signals.same.with(|same| {
            let groups = same.iter().flat_map(|list| &list.0.files.groups);
            groups.map(|group| group.key.clone()).collect::<Vec<_>>()
        })
    });
    each_virtual(keys, String::clone, ROW, move |key: String| {
        row(signals, key)
    })
    .measured()
    .overscan(ROW)
    .scroll_view(ScrollView::new(ScrollAxes::Vertical).with_layout(|layout| {
        layout.width = Some(LengthSpec::Fill);
        layout.min_height = Some(LengthSpec::Px(0.0));
        layout.flex_grow = Some(1.0);
        layout.flex_shrink = Some(1.0);
        layout.flex_basis = Some(LengthSpec::Px(0.0));
    }))
    .key("duplicate-groups")
    .into_any()
}

fn row(signals: DuplicateSignals, group: String) -> AnyView {
    let row = {
        let group = group.clone();
        computed(move || row_of(signals, &group))
    };
    let mounted = node_ref();
    want_thumbnails(signals, mounted, move || {
        row.with(|row| {
            let copies = row.iter().flat_map(|row| &row.copies);
            copies.map(|copy| copy.picture.clone()).collect()
        })
    });
    let key = style::key_part(&group);
    let copies = each(
        computed(move || {
            row.with(|row| {
                let copies = row.iter().flat_map(|row| &row.copies);
                let ids = copies.map(|copy| copy.picture.asset_id.clone());
                ids.collect::<Vec<_>>()
            })
        }),
        String::clone,
        {
            let group = group.clone();
            move |asset_id: String| copy(signals, row, group.clone(), asset_id)
        },
    )
    .css(css! { flex-direction: row; flex-wrap: wrap; column-gap: calc(theme(space-page-tight) + 2px); row-gap: theme(space-xxxl); })
    .key(format!("duplicate-copies-{key}"));
    let more = widget(style::small_muted(""))
        .prop::<String, HiddenWhenEmpty<fields::text::value>>(move || {
            row.with(|row| match row.as_ref().map_or(0, |row| row.more) {
                0 => String::new(),
                more => format!("还有 {more} 份没画出来"),
            })
        })
        .key(format!("duplicate-more-{key}"));
    let pictures = widget(
        style::column(SpacingStep::Md)
            .min_width(LengthSpec::Px(0.0))
            .grow(1.0)
            .shrink(1.0),
    )
    .children((copies, more));
    let line = Stack::row(0.0)
        .align(AlignSpec::Start)
        .width(LengthSpec::Fill)
        .shrink(0.0)
        .with_layout(|layout| {
            tiers::gap_px(layout, COLUMNS);
            // 圈画在图外面，左右不能被滚动区裁掉。
            tiers::pad_px(layout, 0.0, 18.0, 20.0);
        });
    widget(style::bottom_rule(line))
        .node_ref(mounted)
        .children((about(signals, row, group), pictures))
        .key(format!("duplicate-group-{key}"))
        .into_any()
}

/// 这一行挂好以后，还没有缩略图的才去做。`pictures` 是这一行画的几张。
pub(super) fn want_thumbnails(
    signals: DuplicateSignals,
    line: NodeRef,
    pictures: impl FnOnce() -> Vec<DuplicatePicture> + 'static,
) {
    on_mount(move |cx| {
        let pictures = bare(signals, untrack(pictures).iter());
        if pictures.is_empty() {
            return;
        }
        // 挂载回调里发不了消息，借这一行的节点发。
        let line = line
            .get_untracked()
            .and_then(|id| cx.view_entity::<Stack>(id));
        let sent = line.map(|line| {
            cx.update(line, |_, cx| {
                cx.dispatch_program_all(duplicate_message(DuplicateMessage::WantThumbnails(
                    pictures,
                )));
            })
        });
        match sent {
            Some(Ok(())) => {}
            Some(Err(error)) => eprintln!("Nana 没能排下重复的缩略图：{error}"),
            None => eprintln!("Nana 没能排下重复的缩略图：这一行没挂上"),
        }
    });
}

/// 这几张里还没有缩略图的。
fn bare<'a>(
    signals: DuplicateSignals,
    pictures: impl Iterator<Item = &'a DuplicatePicture>,
) -> Vec<BarePicture> {
    let bare = pictures.filter(|picture| untrack(|| signals.look(picture)).slot.is_none());
    let bare = bare.map(|picture| BarePicture {
        asset_id: picture.asset_id.clone(),
        path: picture.path.clone(),
        extension: picture.extension.clone(),
    });
    bare.collect()
}

fn line(size: f32, weight: TextWeight, role: SemanticColorRole, line: f32) -> Text {
    style::text("", size, weight, role, line)
}

/// 左边：这一组叫什么、几份、多的去哪，和两个动作。
fn about(signals: DuplicateSignals, row: Computed<Option<Row>>, group: String) -> AnyView {
    let key = style::key_part(&group);
    let read = move |pick: fn(&Row) -> &String| {
        move || {
            row.with(|row| {
                row.as_ref()
                    .map(|row| pick(row).clone())
                    .unwrap_or_default()
            })
        }
    };
    let muted = move |name: &str, role: SemanticColorRole, pick: fn(&Row) -> &String| {
        let node = style::wrapping(line(13.0, TextWeight::Regular, role, 13.0 * 1.7));
        widget(node)
            .prop::<String, HiddenWhenEmpty<fields::text::value>>(read(pick))
            .key(format!("duplicate-{name}-{key}"))
    };
    let key = style::key_part(&group);
    let title = line(16.0, TextWeight::Bold, SemanticColorRole::Text, 24.0);
    let title = widget(style::wrapping(title))
        .prop::<String, fields::text::value>(read(|row| &row.words.title))
        .key(format!("duplicate-title-{key}"));
    let words = (
        title,
        muted("amount", SemanticColorRole::Muted, |row| &row.words.amount),
        muted("fate", SemanticColorRole::Muted, |row| &row.words.fate),
        muted("torn", SemanticColorRole::Warning, |row| &row.words.torn),
        muted("failure", SemanticColorRole::Danger, |row| &row.error),
    );
    let merge = {
        let group = group.clone();
        style::strong_action(
            format!("duplicate-merge-{key}"),
            "并成一份",
            SemanticColorRole::Accent,
            move || {
                let managed = row.with(|row| row.as_ref().is_none_or(|row| row.managed));
                (!managed).then(|| !signals.busy())
            },
            move || Some(duplicate_message(DuplicateMessage::MergeOne(group.clone()))),
        )
    };
    let keep = style::text_action(
        format!("duplicate-keep-{key}"),
        || "都留着".into(),
        SemanticColorRole::Muted,
        move || Some(!signals.busy()),
        move || Some(duplicate_message(DuplicateMessage::KeepAll(group.clone()))),
    );
    let actions = widget(
        style::row(SpacingStep::Xxxl)
            .with_layout(|layout| tiers::margin(layout, &[Edge::Top], SpacingStep::Lg)),
    )
    .children((merge, keep));
    widget(
        Stack::column(0.0)
            .width(LengthSpec::Px(WORDS))
            .min_width(LengthSpec::Px(0.0))
            .grow(0.0)
            .shrink(1.0),
    )
    .children((words, actions))
    .into_any()
}

/// 一份：缩略图、在哪个文件夹、要带过去什么。
fn copy(
    signals: DuplicateSignals,
    row: Computed<Option<Row>>,
    group: String,
    asset_id: String,
) -> AnyView {
    let key = format!("{}-{}", style::key_part(&group), style::key_part(&asset_id));
    let copy = {
        let asset_id = asset_id.clone();
        computed(move || {
            row.with(|row| {
                let mut copies = row.iter().flat_map(|row| &row.copies);
                let copy = copies.find(|copy| copy.picture.asset_id == asset_id);
                copy.cloned()
            })
        })
    };
    let managed = move || row.with(|row| row.as_ref().is_none_or(|row| row.managed));
    let kept = move || copy.with(|copy| copy.as_ref().is_some_and(|copy| copy.kept));
    let read = move |pick: fn(&Copy) -> String| {
        move || copy.with(|copy| copy.as_ref().map(pick).unwrap_or_default())
    };
    let look = move || {
        copy.with(|copy| copy.as_ref().map(|copy| signals.look(&copy.picture)))
            .unwrap_or_default()
    };
    let face = widget(Stack::column(0.0).style(faded(false)))
        .prop::<NodeStyle, StyleField>(move || faded(!managed() && !kept()))
        .children((thumbnail_box(
            look,
            WIDTH,
            HEIGHT,
            RadiusTier::Lg,
            &format!("duplicate-{key}"),
        ),));
    let layers = widget(
        style::fixed(Stack::column(0.0), WIDTH, HEIGHT)
            .with_layout(|layout| layout.position = PositionSpec::Relative),
    )
    .children((face, badge(move || !managed() && kept())));
    let mut entry = ListItem::new(String::new());
    entry.role = ListItemRole::ToggleButton;
    entry.style = ring();
    let picture = widget(entry)
        .prop::<String, fields::list_item::accessible_name>(read(|copy| {
            format!("留{}，{}", copy.words.place, copy.words.note)
        }))
        .prop::<bool, fields::list_item::selected>(move || !managed() && kept())
        .prop::<bool, fields::list_item::read_only>(managed)
        .content(layers)
        .key(format!("duplicate-copy-{key}"))
        .on_cx(move |_, _: &Activate, cx| {
            cx.dispatch_program_all(duplicate_message(DuplicateMessage::Choose {
                group: group.clone(),
                asset_id: asset_id.clone(),
            }));
        });
    let place = widget(place_text(false))
        .prop::<String, fields::text::value>(read(|copy| copy.words.place.clone()))
        .prop::<NodeStyle, StyleField>(move || place_text(!managed() && kept()).style)
        .key(format!("duplicate-place-{key}"));
    let note = widget(cut(line(
        12.0,
        TextWeight::Regular,
        SemanticColorRole::Muted,
        12.0 * 1.6,
    )))
    .prop::<String, fields::text::value>(read(|copy| copy.words.note.clone()))
    .key(format!("duplicate-note-{key}"));
    let words = widget(
        Stack::column(0.0)
            .width(LengthSpec::Fill)
            .with_layout(|layout| tiers::margin(layout, &[Edge::Top], SpacingStep::Md)),
    )
    .children((place, note));
    widget(
        Stack::column(0.0)
            .width(LengthSpec::Px(WIDTH))
            .grow(0.0)
            .shrink(0.0),
    )
    .children((picture, words))
    .key(format!("duplicate-cell-{key}"))
    .into_any()
}

fn faded(faded: bool) -> NodeStyle {
    let stack = style::fixed(Stack::column(0.0), WIDTH, HEIGHT);
    let stack = stack.with_layout(|layout| layout.opacity = faded.then_some(FADED));
    stack.node_style()
}

/// 图外面隔着一圈空白的强调色圈。留着的那份画圈，别的指着、停着时画淡的；圈往外让，图还对齐。
fn ring() -> NodeStyle {
    let around = RING + RING_GAP;
    let mut node = NodeStyle::default();
    node.set_radius(Some(RadiusTier::Xl));
    let edge = |role| SemanticPaint {
        border: Some(role),
        ..SemanticPaint::default()
    };
    node.interaction.hovered = edge(SemanticColorRole::BorderStrong);
    node.interaction.pressed = node.interaction.hovered;
    node.interaction.selected = edge(SemanticColorRole::Accent);
    node.interaction.selected_hovered = node.interaction.selected;
    node.interaction.selected_pressed = node.interaction.selected;
    let layout = Arc::make_mut(&mut node.layout);
    tiers::border(layout, RING as u8);
    layout.width = Some(LengthSpec::Px(WIDTH + around * 2.0));
    layout.height = Some(LengthSpec::Px(HEIGHT + around * 2.0));
    layout.flex_shrink = Some(0.0);
    tiers::padding_by(layout, &Edge::ALL, tiers::hairline_expr(RING_GAP));
    tiers::margin_by(layout, &Edge::ALL, tiers::hairline_expr(-around));
    node
}

/// 「留这份」。
fn badge(shown: impl Fn() -> bool + Send + 'static) -> AnyView {
    let mut label = style::text(
        "留这份",
        12.0,
        TextWeight::Semibold,
        SemanticColorRole::AccentText,
        18.0,
    );
    label.decorative = true;
    let label = widget(label.nowrap(true));
    widget(
        Stack::row(0.0)
            .surface(SemanticColorRole::Accent)
            .radius(RadiusTier::Full)
            .with_layout(|layout| {
                layout.position = PositionSpec::Absolute;
                tiers::offset(layout, &[Edge::Left, Edge::Top], SpacingStep::Md);
                tiers::padding_xy(layout, SpacingStep::Lg, SpacingStep::Xxs);
            }),
    )
    .visible(shown)
    .children((label,))
    .into_any()
}

fn place_text(kept: bool) -> Text {
    let weight = match kept {
        true => TextWeight::Semibold,
        false => TextWeight::Regular,
    };
    cut(line(13.0, weight, SemanticColorRole::Text, 13.0 * 1.6))
}

/// 一行写不下就截断。
fn cut(text: Text) -> Text {
    let mut text = text.truncating();
    let layout = Arc::make_mut(&mut text.style.layout);
    layout.width = Some(LengthSpec::Fill);
    layout.min_width = Some(LengthSpec::Px(0.0));
    text
}
