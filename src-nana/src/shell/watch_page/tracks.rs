//! 控制条上的字幕和音轨：右组最前面写着现在的字幕，点开是一张深色的单子，上面选字幕，下面选音轨。
//!
//! 没有字幕、音轨也只有一条时不出现。选了就换，单子留着，点别处或按 Escape 收起；开着时画面上的控制不隐去。

use std::sync::Arc;

use nana_ui::icons_tabler::CHECK;
use nana_ui::runtime::view::{
    AnyView, Computed, FieldWrite, IntoView, Signal, computed, dynamic, fields, untrack, widget,
};
use nana_ui::runtime::{
    Activate, AlignSpec, IconGlyph, JustifySpec, LengthSpec, List, ListItem, NodeStyle, Popover,
    PopoverAlignment, PopoverPlacement, PopoverToggled, RadiusTier, RovingFocusGroup, ScrollAxes,
    ScrollView, SemanticColorRole, Stack, Text,
};
use nana_ui_core::{PaintColor, SpacingStep, TextWeight};

use super::stage::StageView;
use crate::shell::field_bind::StyleField;
use crate::shell::files_view::style::{self, row};
use crate::shell::image_view::{ImageViewMessage, dark_colors, image_message};
use crate::shell::page_track::control_style;
use crate::shell::player::{PlayerMessage, TrackName, TrackPick, Tracks};
use crate::shell::sidebar_view::parts::PopoverOpen;
use crate::shell::{ShellMessage, ShellViewModel};
use crate::theme_map::tiers::{self, Edge};

/// 单子里一行的宽和高。
const ROW: (f32, f32) = (208.0, 36.0);
/// 单子四周留的边。
const EDGE: SpacingStep = SpacingStep::Md;
/// 单子离按钮多远：让开进度线，落在深色带上面。
const GAP: f32 = 52.0;
/// 单子最高这么多，再长在里面滚动。
const TALLEST: f32 = 400.0;
/// 行尾说明最宽这么多，轨道原名可能很长。
const NOTE: f32 = 96.0;
/// 单子的底色，深浅主题一样。不透明：窗口小时单子会盖到画面外的浅色页面上。
const PANEL: PaintColor = PaintColor::srgb([0.082, 0.086, 0.122, 1.0]);
/// 按钮上的字最宽这么多。
const WORDS: f32 = 160.0;

/// 有什么可换的，和单子开在哪里。
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct TracksView {
    /// 没有可换的时为空。
    tracks: Option<Tracks>,
    open: bool,
    /// 单子开在全屏还是页面上。两边的画面可能同时在，只开看得见的那一张。
    full: bool,
}

impl TracksView {
    pub(super) fn project(model: &ShellViewModel) -> Self {
        Self {
            tracks: super::switchable(model).then(|| model.player.tracks().clone()),
            open: model.image_view.menu_open(),
            full: model.image_view.is_full(),
        }
    }

    /// 按钮上的字：现在的字幕；没有字幕只有音轨可换时写音轨。
    fn words(&self) -> String {
        let Some(tracks) = &self.tracks else {
            return String::new();
        };
        let name = |list: &[TrackName], index: usize| {
            list.get(index)
                .map_or_else(String::new, |track| track.name.clone())
        };
        if tracks.subtitles.is_empty() {
            return name(&tracks.sounds, tracks.sound);
        }
        tracks.subtitle.map_or_else(
            || "不显示字幕".into(),
            |index| name(&tracks.subtitles, index),
        )
    }

    fn picked(&self, pick: TrackPick) -> bool {
        self.tracks.as_ref().is_some_and(|tracks| match pick {
            TrackPick::Subtitle(index) => tracks.subtitle == index,
            TrackPick::Sound(index) => tracks.sound == index,
        })
    }
}

/// 按钮和它的单子。`full` 是画在全屏里的那一份。
pub(super) fn menu(stage: Signal<StageView>, full: bool) -> AnyView {
    let view = computed(move || stage.with(|stage| stage.tracks.clone()));
    let words = move || view.with(TracksView::words);
    let text = style::text(
        "",
        13.0,
        TextWeight::Regular,
        SemanticColorRole::OnMedia,
        13.0 * style::LINE_BODY,
    )
    .nowrap(true)
    .ellipsis(true)
    .max_width(LengthSpec::Px(WORDS));
    let text = widget(text)
        .prop::<String, fields::text::value>(words)
        .key("watch-tracks-now");
    let popover = Popover::new()
        .trigger(untrack(move || spoken(&words())))
        .bare_trigger(true)
        .trigger_style(trigger_style(false))
        .placement(PopoverPlacement::Top)
        .alignment(PopoverAlignment::Center)
        .gap(GAP)
        .bare_surface(true)
        .padding(0.0)
        .width(ROW.0 + 2.0 * tiers::space_px(EDGE))
        .viewport_inset(tiers::space_px(EDGE));
    let lists = computed(move || {
        view.with(|view| {
            let tracks = view.tracks.as_ref()?;
            let open = view.open && view.full == full;
            open.then(|| (tracks.subtitles.clone(), tracks.sounds.clone()))
        })
    });
    let opened = move || lists.with(Option::is_some);
    let body = dynamic(lists, move |lists| match lists {
        Some((subtitles, sounds)) => panel(view, subtitles, sounds),
        None => ().into_any(),
    });
    let popover = widget(popover)
        .prop::<String, TriggerLabel>(move || spoken(&words()))
        .prop::<bool, TriggerLook>(opened)
        .prop::<bool, PopoverOpen>(opened)
        .trigger(widget(row(SpacingStep::Xs).align(AlignSpec::Center)).children((text,)))
        .children((body,))
        .key("watch-tracks")
        .on_cx(|_, toggled: &PopoverToggled, cx| {
            cx.dispatch_program_all(image_message(ImageViewMessage::MenuToggled(toggled.open)));
        });
    widget(row(SpacingStep::Xs).grow(0.0).shrink(0.0))
        .visible(move || view.with(|view| view.tracks.is_some()))
        .children((popover,))
        .into_any()
}

fn spoken(words: &str) -> String {
    format!("字幕和音轨，现在是{words}")
}

/// 按钮的样子：和旁边的图标钮一样高，宽跟着字走，单子开着时垫一层浅底。
fn trigger_style(open: bool) -> NodeStyle {
    let mut look = control_style(SemanticColorRole::OnMedia);
    let layout = Arc::make_mut(&mut look.layout);
    layout.width = None;
    layout.min_width = None;
    layout.max_width = None;
    tiers::padding(layout, &Edge::X, SpacingStep::Md);
    // 浮层自己的底色跟窗口主题走，画面上要的是深色，都写明。
    layout.paint_colors.background = Some(PaintColor::srgb([
        1.0,
        1.0,
        1.0,
        if open { 0.05 } else { 0.0 },
    ]));
    look
}

/// 按钮随单子开合换底。
struct TriggerLook;

impl FieldWrite<Popover, bool> for TriggerLook {
    const FIELD: &'static str = "Popover.trigger_style";

    fn write(target: &mut Popover, open: bool) {
        target.trigger_style = Some(trigger_style(open));
    }

    fn differs(target: &Popover, open: &bool) -> bool {
        target.trigger_style.as_ref() != Some(&trigger_style(*open))
    }
}

/// 按钮的读屏名，换了字幕时跟着改。
struct TriggerLabel;

impl FieldWrite<Popover, String> for TriggerLabel {
    const FIELD: &'static str = "Popover.trigger";

    fn write(target: &mut Popover, label: String) {
        target.trigger = label.into();
    }

    fn differs(target: &Popover, label: &String) -> bool {
        target.trigger.as_ref() != label.as_str()
    }
}

/// 两段单子，没有字幕时只有音轨。
fn panel(view: Computed<TracksView>, subtitles: &[TrackName], sounds: &[TrackName]) -> AnyView {
    let mut sections = Vec::new();
    if !subtitles.is_empty() {
        let mut rows: Vec<AnyView> = subtitles
            .iter()
            .enumerate()
            .map(|(index, track)| entry(view, track, TrackPick::Subtitle(Some(index))))
            .collect();
        let none = TrackName {
            name: "不显示".into(),
            note: String::new(),
        };
        rows.push(entry(view, &none, TrackPick::Subtitle(None)));
        sections.push(section("字幕", rows));
    }
    if !sounds.is_empty() {
        let rows = sounds
            .iter()
            .enumerate()
            .map(|(index, track)| entry(view, track, TrackPick::Sound(index)))
            .collect();
        sections.push(section("音轨", rows));
    }
    let content = widget(
        Stack::column(0.0)
            .gap_step(SpacingStep::Md)
            .width(LengthSpec::Fill),
    )
    .children(sections);
    let list = widget(ScrollView::new(ScrollAxes::Vertical).with_layout(|layout| {
        layout.width = Some(LengthSpec::Fill);
        layout.max_height = Some(LengthSpec::Px(TALLEST));
        layout.flex_grow = Some(0.0);
        layout.flex_shrink = Some(1.0);
    }))
    .children((content,))
    .key("watch-tracks-list");
    widget(
        Stack::column(0.0)
            .hittable()
            .width(LengthSpec::Fill)
            .radius(RadiusTier::Xl)
            .with_layout(|layout| {
                layout.paint_colors.background = Some(PANEL);
                tiers::padding_xy(layout, EDGE, EDGE);
            }),
    )
    .theme_colors(dark_colors())
    .children((list,))
    .into_any()
}

fn section(title: &'static str, rows: Vec<AnyView>) -> AnyView {
    let title_row = widget(
        row(SpacingStep::Xs)
            .width(LengthSpec::Fill)
            .with_layout(|layout| tiers::padding_xy(layout, SpacingStep::Md, SpacingStep::Xs)),
    )
    .children((widget(style::text(
        title,
        12.0,
        TextWeight::Regular,
        SemanticColorRole::Muted,
        12.0 * style::LINE_BODY,
    )),));
    let list = widget(
        List::new()
            .label(title)
            .style(Stack::column(0.0).gap_step(SpacingStep::Xxs).node_style()),
    )
    .roving_focus(RovingFocusGroup::vertical())
    .children(rows);
    widget(Stack::column(0.0).width(LengthSpec::Fill))
        .children((title_row, list))
        .into_any()
}

/// 单子里的一行：勾、名字，右边是补充说明。
fn entry(view: Computed<TracksView>, track: &TrackName, pick: TrackPick) -> AnyView {
    let picked = move || view.with(|view| view.picked(pick));
    let mut item = ListItem::new(track.name.clone()).gap(tiers::space_px(SpacingStep::Md));
    if !track.note.is_empty() {
        item.accessible_name = format!("{}，{}", track.name, track.note);
    }
    {
        let layout = Arc::make_mut(&mut item.style.layout);
        layout.width = Some(LengthSpec::Fill);
        layout.min_width = Some(LengthSpec::Px(0.0));
        layout.height = Some(LengthSpec::Px(ROW.1));
    }
    let mark = widget(row(SpacingStep::Xs).with_layout(|layout| {
        layout.width = Some(LengthSpec::Px(15.0));
        layout.align_items = AlignSpec::Center;
    }))
    .children((widget(
        IconGlyph::new(CHECK)
            .size(15.0)
            .role(SemanticColorRole::Text),
    )
    .visible(picked),));
    let look = move || name_style(picked());
    let mut name = Text::new(track.name.clone());
    name.style = untrack(look);
    // 整行已经有读屏名。
    name.decorative = true;
    let mut note = style::text(
        track.note.clone(),
        12.0,
        TextWeight::Regular,
        SemanticColorRole::Muted,
        12.0 * style::LINE_BODY,
    )
    .nowrap(true)
    .ellipsis(true)
    .max_width(LengthSpec::Px(NOTE));
    note.decorative = true;
    let content = widget(
        row(SpacingStep::Md)
            .align(AlignSpec::Center)
            .justify(JustifySpec::SpaceBetween)
            .grow(1.0)
            .min_width(LengthSpec::Px(0.0)),
    )
    .children((
        widget(name).prop::<NodeStyle, StyleField>(look),
        widget(note),
    ));
    let key = match pick {
        TrackPick::Subtitle(Some(index)) => format!("watch-subtitle-{index}"),
        TrackPick::Subtitle(None) => "watch-subtitle-none".into(),
        TrackPick::Sound(index) => format!("watch-sound-{index}"),
    };
    widget(item)
        .prop::<bool, fields::list_item::selected>(picked)
        .leading(mark)
        .content(content)
        .key(key)
        .on_cx(move |_, _: &Activate, cx| {
            cx.dispatch_program_all(ShellMessage::Player(PlayerMessage::PickTrack(pick)));
        })
        .into_any()
}

/// 行里的名字，选中的加粗；太长时收窄，把说明留出来。
fn name_style(picked: bool) -> NodeStyle {
    let weight = if picked {
        TextWeight::Semibold
    } else {
        TextWeight::Regular
    };
    let size = 13.0;
    let color = SemanticColorRole::Text;
    let mut look = style::text("", size, weight, color, size * style::LINE_BODY)
        .nowrap(true)
        .ellipsis(true)
        .style;
    let layout = Arc::make_mut(&mut look.layout);
    layout.min_width = Some(LengthSpec::Px(0.0));
    layout.flex_shrink = Some(1.0);
    look
}
