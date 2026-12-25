//! 深色带上的单子：右边写着现在选的是什么，点开是一张深色的单子，一段一个标题，选中的打勾加粗。
//! 视频页的字幕和音轨、阅读页的翻页方式都用它。
//!
//! 选了就换，单子留着，点别处或按 Escape 收起；开着时画面上的控制不隐去。

use std::sync::Arc;

use nana_ui::icons_tabler::CHECK;
use nana_ui::runtime::view::{
    AnyView, FieldWrite, IntoView, computed, dynamic, fields, untrack, widget,
};
use nana_ui::runtime::{
    Activate, AlignSpec, IconGlyph, JustifySpec, LengthSpec, List, ListItem, NodeStyle, Popover,
    PopoverAlignment, PopoverPlacement, PopoverToggled, RadiusTier, RovingFocusGroup, ScrollAxes,
    ScrollView, SemanticColorRole, Stack, Text,
};
use nana_ui_core::{PaintColor, SemanticColor, SemanticColorMix, SpacingStep, TextWeight};

use crate::shell::ShellMessage;
use crate::shell::field_bind::StyleField;
use crate::shell::files_view::style::{self, row};
use crate::shell::image_view::{ImageViewMessage, dark_colors, image_message};
use crate::shell::page_track::control_style;
use crate::shell::sidebar_view::parts::PopoverOpen;
use crate::theme_map::tiers::{self, Edge};

/// 单子里一行的宽和高。
const ROW: (f32, f32) = (208.0, 36.0);
/// 单子四周留的边。
const EDGE: SpacingStep = SpacingStep::Md;
/// 单子离按钮多远：让开进度线，落在深色带上面。
pub(in crate::shell) const GAP: f32 = 52.0;
/// 单子最高这么多，再长在里面滚动。
const TALLEST: f32 = 400.0;
/// 行尾说明最宽这么多，轨道原名可能很长。
const NOTE: f32 = 96.0;
/// 单子的底色，深浅主题一样。不透明：窗口小时单子会盖到画面外的浅色页面上。
pub(in crate::shell) const PANEL: PaintColor = PaintColor::srgb([0.082, 0.086, 0.122, 1.0]);
/// 按钮上的字最宽这么多。
const WORDS: f32 = 160.0;

/// 单子里的一行。
#[derive(Clone, Debug, PartialEq)]
pub(in crate::shell) struct Choice {
    pub key: String,
    pub name: String,
    /// 行尾的补充说明，可以是空的。
    pub note: String,
}

/// 一段：标题和几行。
#[derive(Clone, Debug, PartialEq)]
pub(in crate::shell) struct Section {
    pub title: &'static str,
    pub rows: Vec<Choice>,
}

/// 一个弹出的单子：键，和按钮哪边对齐，里面多宽，按钮上的字最宽多少，离按钮多远。
#[derive(Clone, Copy)]
pub(in crate::shell) struct Drop {
    pub key: &'static str,
    pub alignment: PopoverAlignment,
    pub width: f32,
    pub words: f32,
    /// 单子离按钮多远，画面底下的用 [`GAP`]。
    pub gap: f32,
}

/// 按钮和它的单子。`words` 是按钮上的字，空着时整个不出现；`spoken` 接上它是读屏名；`sections` 有值时单子开着。
/// `picked` 看一行选没选中，点一行发 `pick` 给的消息。
pub(in crate::shell) fn menu(
    key: &'static str,
    spoken: &'static str,
    words: impl Fn() -> String + Copy + Send + 'static,
    sections: impl Fn() -> Option<Vec<Section>> + Copy + Send + Sync + 'static,
    picked: impl Fn(&str) -> bool + Copy + Send + Sync + 'static,
    pick: fn(&str) -> Option<ShellMessage>,
) -> AnyView {
    let lists = computed(sections);
    let opened = move || lists.with(Option::is_some);
    let body = dynamic(lists, move |lists| match lists {
        Some(lists) => panel(key, lists, picked, pick),
        None => ().into_any(),
    });
    let at = Drop {
        key,
        alignment: PopoverAlignment::Center,
        width: ROW.0,
        words: WORDS,
        gap: GAP,
    };
    drop(
        at,
        words,
        move || format!("{spoken}，现在是{}", words()),
        opened,
        body,
        |open| image_message(ImageViewMessage::MenuToggled(open)),
    )
}

/// 弹出单子的外壳：带子上的按钮，和上面打开的 `body`。开合发 `toggled` 给的消息，照 `opened` 显示。
pub(in crate::shell) fn drop(
    at: Drop,
    words: impl Fn() -> String + Copy + Send + 'static,
    label: impl Fn() -> String + Copy + Send + 'static,
    opened: impl Fn() -> bool + Copy + Send + 'static,
    body: impl IntoView,
    toggled: fn(bool) -> ShellMessage,
) -> AnyView {
    let key = at.key;
    let text = style::text(
        "",
        13.0,
        TextWeight::Regular,
        SemanticColorRole::OnMedia,
        13.0 * style::LINE_BODY,
    )
    .nowrap(true)
    .ellipsis(true)
    .max_width(LengthSpec::Px(at.words));
    let text = widget(text)
        .prop::<String, fields::text::value>(words)
        .key(format!("{key}-now"));
    let popover = Popover::new()
        .trigger(untrack(label))
        .bare_trigger(true)
        .trigger_style(trigger_style(false))
        .placement(PopoverPlacement::Top)
        .alignment(at.alignment)
        .gap(at.gap)
        .bare_surface(true)
        .padding(0.0)
        .width(at.width + 2.0 * tiers::space_px(EDGE))
        .viewport_inset(tiers::space_px(SpacingStep::Xxxl));
    let popover = widget(popover)
        .prop::<String, TriggerLabel>(label)
        .prop::<bool, TriggerLook>(opened)
        .prop::<bool, PopoverOpen>(opened)
        .trigger(widget(row(SpacingStep::Xs).align(AlignSpec::Center)).children((text,)))
        .children((body,))
        .key(key)
        .on_cx(move |_, event: &PopoverToggled, cx| {
            cx.dispatch_program_all(toggled(event.open));
        });
    widget(row(SpacingStep::Xs).grow(0.0).shrink(0.0))
        .visible(move || !words().is_empty())
        .children((popover,))
        .into_any()
}

/// 按钮的样子：和旁边的图标钮一样高，宽跟着字走，单子开着时垫一层淡淡的字色。
fn trigger_style(open: bool) -> NodeStyle {
    let mut look = control_style(SemanticColorRole::OnMedia);
    let layout = Arc::make_mut(&mut look.layout);
    layout.width = None;
    layout.min_width = None;
    layout.max_width = None;
    tiers::padding(layout, &Edge::X, SpacingStep::Md);
    // 浮层自己的底色跟窗口主题走，这里跟着画面上的字色，都写明。
    let depth = if open { 0.11 } else { 0.0 };
    layout.paint_colors.background = Some(PaintColor::ThemeMix(SemanticColorMix::alpha(
        SemanticColorRole::OnMedia,
        depth,
    )));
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

fn panel(
    key: &'static str,
    sections: &[Section],
    picked: impl Fn(&str) -> bool + Copy + Send + 'static,
    pick: fn(&str) -> Option<ShellMessage>,
) -> AnyView {
    let sections = sections
        .iter()
        .map(|part| {
            let rows = part.rows.iter().map(|row| entry(row, picked, pick));
            section(part.title, rows.collect())
        })
        .collect::<Vec<_>>();
    sheet(key, sections)
}

/// 单子里从上到下的几段，太长时在里面滚动。
pub(in crate::shell) fn sheet(key: &'static str, sections: Vec<AnyView>) -> AnyView {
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
    .key(format!("{key}-list"));
    frame(list.into_any())
}

/// 单子的深色底，不管画面上是什么颜色。
pub(in crate::shell) fn frame(content: AnyView) -> AnyView {
    let colors = dark_colors().with(
        SemanticColorRole::OnMedia,
        SemanticColor::rgb8(0xff, 0xff, 0xff),
    );
    let mut panel = Stack::column(0.0)
        .hittable()
        .width(LengthSpec::Fill)
        .radius(RadiusTier::Xl)
        .with_layout(|layout| {
            layout.paint_colors.background = Some(PANEL);
            tiers::padding_xy(layout, EDGE, EDGE);
            tiers::border(layout, 1);
        })
        .node_style();
    // 底下也是深色时靠这条边分开。
    panel.set_border(Some(SemanticColorRole::BorderSoft));
    widget(Stack::column(0.0).hittable().style(panel))
        .theme_colors(colors)
        .children((content,))
        .into_any()
}

fn section(title: &'static str, rows: Vec<AnyView>) -> AnyView {
    let list = widget(
        List::new()
            .label(title)
            .style(Stack::column(0.0).gap_step(SpacingStep::Xxs).node_style()),
    )
    .roving_focus(RovingFocusGroup::vertical())
    .children(rows);
    titled(title, list.into_any())
}

/// 一段：小标题和下面的内容。
pub(in crate::shell) fn titled(title: &'static str, content: AnyView) -> AnyView {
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
    widget(Stack::column(0.0).width(LengthSpec::Fill))
        .children((title_row, content))
        .into_any()
}

/// 单子里的一行：勾、名字，右边是补充说明。
fn entry(
    choice: &Choice,
    picked: impl Fn(&str) -> bool + Copy + Send + 'static,
    pick: fn(&str) -> Option<ShellMessage>,
) -> AnyView {
    let key = choice.key.clone();
    let chosen = key.clone();
    let picked = move || picked(&chosen);
    let mut item = ListItem::new(choice.name.clone()).gap(tiers::space_px(SpacingStep::Md));
    if !choice.note.is_empty() {
        item.accessible_name = format!("{}，{}", choice.name, choice.note);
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
    .visible(picked.clone()),));
    let look = {
        let picked = picked.clone();
        move || name_style(picked())
    };
    let mut name = Text::new(choice.name.clone());
    name.style = untrack(look.clone());
    // 整行已经有读屏名。
    name.decorative = true;
    let mut note = style::text(
        choice.note.clone(),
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
    let picks = key.clone();
    widget(item)
        .prop::<bool, fields::list_item::selected>(picked)
        .leading(mark)
        .content(content)
        .key(key)
        .on_cx(move |_, _: &Activate, cx| match pick(&picks) {
            Some(message) => cx.dispatch_program_all(message),
            None => eprintln!("Nana 单子里没有这一行：{picks}"),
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
