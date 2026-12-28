//! 同组列表的卡片：头上是叫法、数量、「随机播放」和「加入播放集」，下面一行一个成员，列表自己滚。
//!
//! 常驻：卡片只建一次，没有同组成员时藏着；行按素材编号做键，放的时候只改那一行的进度和标记。

use nana_ui::icons_tabler::{CHECK, PLAYER_PLAY, PLUS};
use nana_ui::runtime::view::{
    AnyView, IntoView, Item, Signal, Store, StoreList, StorePath, computed, each, fields, signal,
    store, widget,
};
use nana_ui::runtime::{
    ActionMenu, ActionMenuItem, Activate, AlignSpec, Button, IconGlyph, LengthSpec, List, ListItem,
    NodeStyle, PopoverAlignment, Progress, RadiusTier, ScrollAxes, ScrollView, SemanticColorRole,
    Stack, Text, TextHorizontalAlignment,
};
use nana_ui_core::{ControlSize, SpacingStep, TextWeight};

use super::projection::{GroupHead, GroupRow, GroupView, RowMark};
use super::{GroupMessage, group_message};
use crate::shell::ShellViewModel;
use crate::shell::field_bind::StyleField;
use crate::shell::files_view::style::{self, ButtonLook, Height, Inset};
use crate::shell::row_sync::sync_rows;
use crate::theme_map::tiers::{self, Edge};

/// 行高。40 在大号控件档，行内不折行。
pub(super) const ROW_HEIGHT: f32 = 40.0;
/// 次序号、标记和时长三列的宽度，各行因此对齐。
const NUMBER_WIDTH: f32 = 22.0;
const MARK_WIDTH: f32 = 18.0;
const DURATION_WIDTH: f32 = 46.0;
/// 进度条的宽和粗细。
const BAR_WIDTH: f32 = 84.0;
const BAR: f32 = 3.0;
/// 卡片最矮留这么高：头和两行。窗口矮的时候先压预览框。
const CARD_MIN: f32 = 150.0;
/// 窄窗口上下排时整页一起滚，卡片固定这么高，列表仍在卡片里滚。
const STACKED_HEIGHT: f32 = 320.0;

/// 「随机播放」「加入播放集」：细边、中号控件高。
const ACTION: ButtonLook = ButtonLook {
    height: Height::Control(ControlSize::Medium),
    padding_x: Inset::Step(SpacingStep::Xl),
    radius: RadiusTier::Md,
    ..ButtonLook::TOOLBAR
};

/// 同组列表的常驻信号。
#[derive(Clone, Copy)]
pub(in crate::shell) struct GroupSignals {
    head: Signal<Option<GroupHead>>,
    rows: Store<Vec<GroupRow>>,
}

impl GroupSignals {
    pub(in crate::shell) fn new(model: &ShellViewModel) -> Self {
        let view = GroupView::project(model);
        Self {
            head: signal(view.head),
            rows: store(view.rows),
        }
    }

    pub(in crate::shell) fn write(&self, model: &ShellViewModel) {
        let view = GroupView::project(model);
        self.head.try_set_if_changed(view.head);
        sync_rows(self.rows, row_id, view.rows);
    }

    /// 有没有同组列表。
    pub(in crate::shell) fn shown(self) -> bool {
        self.head.with(Option::is_some)
    }
}

fn row_id(row: &GroupRow) -> String {
    row.key.clone()
}

/// 预览列下面的同组卡片。
pub(in crate::shell) fn group_card(signals: GroupSignals, stacked: bool) -> AnyView {
    let head = signals.head;
    let label = move || {
        head.with(|head| {
            head.as_ref()
                .map(|head| head.label.clone())
                .unwrap_or_default()
        })
    };
    let rows = signals.rows.keyed(row_id).each(row_view).container(
        widget(
            List::new().label("同组素材").style(
                Stack::column(0.0)
                    .width(LengthSpec::Fill)
                    .min_width(LengthSpec::Px(0.0))
                    .node_style(),
            ),
        )
        .key("group-list-rows"),
    );
    let scroll = widget(ScrollView::new(ScrollAxes::Vertical).with_layout(|layout| {
        layout.width = Some(LengthSpec::Fill);
        layout.flex_grow = Some(1.0);
        layout.flex_shrink = Some(1.0);
        layout.flex_basis = Some(LengthSpec::Px(0.0));
        layout.min_height = Some(LengthSpec::Px(0.0));
    }))
    .children((rows,))
    .key("group-list-scroll");
    let frame = Stack::fill_column(0.0)
        .gap_theme(SpacingStep::Xs)
        .surface(SemanticColorRole::Background)
        .radius(RadiusTier::Xl)
        .min_width(LengthSpec::Px(0.0))
        .with_layout(|layout| {
            layout.flex_basis = Some(LengthSpec::Px(0.0));
            let least = if stacked { STACKED_HEIGHT } else { CARD_MIN };
            layout.min_height = Some(LengthSpec::Px(least));
            tiers::padding_xy(layout, SpacingStep::Md, SpacingStep::Lg);
        });
    widget(frame)
        .visible(move || signals.shown())
        .children((header(head, label), scroll))
        .key("group-list")
        .into_any()
}

/// 头一行：叫法、数量，和两个动作。
fn header(
    head: Signal<Option<GroupHead>>,
    label: impl Fn() -> String + Send + Clone + 'static,
) -> AnyView {
    let count = move || {
        head.with(|head| {
            head.as_ref()
                .map(|head| head.count.clone())
                .unwrap_or_default()
        })
    };
    let title = widget(
        style::text(
            "",
            14.0,
            TextWeight::Bold,
            SemanticColorRole::Text,
            14.0 * style::LINE_BODY,
        )
        .nowrap(true),
    )
    .prop::<String, fields::text::value>(label)
    .key("group-list-label");
    let count = widget(filling(style::small_muted("").truncating()))
        .prop::<String, fields::text::value>(count)
        .key("group-list-count");
    let shuffle = widget(bordered(style::styled_button("随机播放", None, ACTION)))
        .visible(move || head.with(|head| head.as_ref().is_some_and(|head| head.shuffle)))
        .key("group-list-shuffle")
        .on_cx(|_, _: &Activate, cx| {
            cx.dispatch_program_all(group_message(GroupMessage::Shuffle));
        });
    let menu = playlist_menu(
        head,
        bordered(style::styled_button("", None, ACTION)).style,
        add_label(),
    );
    widget(
        style::row(SpacingStep::Md)
            .align(AlignSpec::Center)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0))
            .grow(0.0)
            .shrink(0.0)
            .with_layout(|layout| {
                layout.min_height = Some(LengthSpec::Px(ROW_HEIGHT));
                tiers::padding(layout, &[Edge::Left], SpacingStep::Xl);
                tiers::padding(layout, &[Edge::Right], SpacingStep::Sm);
            }),
    )
    .children((title, count, shuffle, menu))
    .key("group-list-head")
    .into_any()
}

/// 「加入播放集」：点开选一个放得下整组的播放集。一个都没有时写明原因。
/// `look` 是触发器的样子，`face` 是它里面画的东西。
pub(in crate::shell) fn playlist_menu(
    head: Signal<Option<GroupHead>>,
    look: NodeStyle,
    face: AnyView,
) -> AnyView {
    let playlists = computed(move || {
        head.with(|head| {
            head.as_ref()
                .map(|head| head.playlists.clone())
                .unwrap_or_default()
        })
    });
    let entries = each(
        playlists,
        |entry: &(String, String)| entry.clone(),
        |(playlist_id, name): (String, String)| {
            let key = format!("group-list-playlist-{}", style::key_part(&playlist_id));
            widget(ActionMenuItem::new(name))
                .key(key)
                .on_cx(move |_, _: &Activate, cx| {
                    cx.dispatch_program_all(group_message(GroupMessage::AddTo(
                        playlist_id.clone(),
                    )));
                })
                .into_any()
        },
    );
    let none = widget(ActionMenuItem::new("没有能放这一组的播放集").disabled(true))
        .visible(move || playlists.with(Vec::is_empty))
        .key("group-list-playlist-none");
    let mut menu = ActionMenu::new()
        .trigger("加入播放集")
        .bare_trigger(true)
        .width(200.0)
        .trigger_style(look);
    menu.popover.alignment = PopoverAlignment::End;
    widget(menu)
        .trigger(face)
        .children((entries, none))
        .key("group-list-add")
        .into_any()
}

/// 「加入播放集」触发器里的加号和字。
fn add_label() -> AnyView {
    widget(style::row(ACTION.gap).align(AlignSpec::Center))
        .children((
            widget(
                IconGlyph::new(PLUS)
                    .size(ACTION.icon_size)
                    .role(SemanticColorRole::Text),
            ),
            widget(
                style::text(
                    "加入播放集",
                    14.0,
                    TextWeight::Medium,
                    SemanticColorRole::Text,
                    14.0 * style::LINE_BODY,
                )
                .nowrap(true),
            ),
        ))
        .key("group-list-add-label")
        .into_any()
}

/// 按钮画一圈细边。
fn bordered(mut button: Button) -> Button {
    button.style.set_border(Some(SemanticColorRole::BorderSoft));
    tiers::border(std::sync::Arc::make_mut(&mut button.style.layout), 1);
    button
}

pub(in crate::shell) type RowItem = Item<Store<Vec<GroupRow>>, String, GroupRow>;

/// 一行：次序号、标题、进度条、标记和时长。缺号那一行只有号和一句话，不能点。
fn row_view(item: RowItem) -> AnyView {
    let row = item.get_untracked();
    let key = style::key_part(&row.key);
    let current = move || item.try_with(|row| row.current).unwrap_or_default();
    let missing = row.asset_id.is_none();
    let number = widget(cell(style::small_muted(""), NUMBER_WIDTH))
        .prop::<String, fields::text::value>(read(item, |row| row.number.clone()))
        .prop::<NodeStyle, StyleField>(move || {
            let role = if current() {
                SemanticColorRole::Accent
            } else {
                SemanticColorRole::Muted
            };
            cell(style::small_muted("").color(role), NUMBER_WIDTH).style
        })
        .key(format!("group-list-number-{key}"));
    let title = widget(title_text(missing, false))
        .prop::<String, fields::text::value>(read(item, |row| row.title.clone()))
        .prop::<NodeStyle, StyleField>(move || title_text(missing, current()).style)
        .key(format!("group-list-title-{key}"));
    let duration = widget(cell(style::small_muted(""), DURATION_WIDTH))
        .prop::<String, fields::text::value>(read(item, |row| row.duration.clone()))
        .key(format!("group-list-duration-{key}"));
    let trailing = widget(
        style::row(SpacingStep::Xl)
            .align(AlignSpec::Center)
            .grow(0.0)
            .shrink(0.0),
    )
    .children((row_progress(item, &key), row_mark(item), duration))
    .key(format!("group-list-side-{key}"));
    let asset_id = row.asset_id;
    let open = asset_id.clone();
    widget(row_frame(missing))
        .prop::<String, fields::list_item::label>(read(item, |row| row.title.clone()))
        .prop::<String, fields::list_item::accessible_name>(read(item, GroupRow::spoken))
        .prop::<bool, fields::list_item::selected>(current)
        .leading(number)
        .content(title)
        .trailing(trailing)
        .key(format!("group-list-row-{key}"))
        .on_cx(move |_, _: &Activate, cx| {
            if let Some(asset_id) = &open {
                cx.dispatch_program_all(group_message(GroupMessage::Open(asset_id.clone())));
            }
        })
        .into_any()
}

/// 行里的一段文字：行已经删掉时读空值。
fn read(item: RowItem, pick: fn(&GroupRow) -> String) -> impl Fn() -> String + Send {
    move || item.try_with(pick).unwrap_or_default()
}

/// 看到一半的那一条进度；没打开过和看完了的不画。
pub(in crate::shell) fn row_progress(item: RowItem, key: &str) -> AnyView {
    let percent = move || item.try_with(|row| row.percent).flatten();
    let bar = widget(Progress::new(0.0, 100.0).track(SemanticColorRole::Active))
        .value(move || percent().unwrap_or_default())
        .thickness(BAR)
        .key(format!("group-list-progress-{key}"));
    widget(style::fixed(Stack::column(0.0), BAR_WIDTH, BAR))
        .visible(move || percent().is_some())
        .children((bar,))
        .into_any()
}

/// 看完打勾，播放条里的那一项画播放图标，别的空着占位。
pub(in crate::shell) fn row_mark(item: RowItem) -> AnyView {
    let shown =
        move |mark: RowMark| move || item.try_with(|row| row.mark == mark).unwrap_or_default();
    let glyph = |icon, size| {
        IconGlyph::new(icon)
            .size(size)
            .role(SemanticColorRole::Accent)
    };
    widget(style::fixed(Stack::column(0.0), MARK_WIDTH, MARK_WIDTH).align(AlignSpec::Center))
        .children((
            widget(glyph(CHECK, 15.0)).visible(shown(RowMark::Finished)),
            widget(glyph(PLAYER_PLAY, 13.0)).visible(shown(RowMark::Playing)),
        ))
        .into_any()
}

/// 行：高 40，左右 12，正在预览的那一行铺弱强调底。
fn row_frame(missing: bool) -> ListItem {
    let mut item = ListItem::new(String::new())
        .read_only(missing)
        .gap(tiers::space_px(SpacingStep::Xl));
    let style = &mut item.style;
    style.set_radius(Some(RadiusTier::Md));
    style.set_control_height(None);
    style.set_control_padding_x(None);
    style.interaction.selected.background = Some(SemanticColorRole::AccentSoft);
    style.interaction.selected_hovered.background = Some(SemanticColorRole::AccentSoft);
    style.interaction.selected_hovered.border = None;
    let layout = std::sync::Arc::make_mut(&mut style.layout);
    layout.width = Some(LengthSpec::Fill);
    layout.min_width = Some(LengthSpec::Px(0.0));
    layout.height = Some(LengthSpec::Px(ROW_HEIGHT));
    layout.min_height = Some(LengthSpec::Px(ROW_HEIGHT));
    layout.flex_grow = Some(0.0);
    layout.flex_shrink = Some(0.0);
    tiers::padding(layout, &Edge::X, SpacingStep::Xl);
    item
}

fn title_text(missing: bool, current: bool) -> Text {
    let (weight, role) = if current {
        (TextWeight::Semibold, SemanticColorRole::Accent)
    } else if missing {
        (TextWeight::Regular, SemanticColorRole::Muted)
    } else {
        (TextWeight::Regular, SemanticColorRole::Text)
    };
    filling(style::text("", 14.0, weight, role, 14.0 * style::LINE_BODY).truncating())
}

/// 固定宽、右对齐的一格。
pub(in crate::shell) fn cell(text: Text, width: f32) -> Text {
    let mut text = text.nowrap(true);
    let layout = std::sync::Arc::make_mut(&mut text.style.layout);
    layout.width = Some(LengthSpec::Px(width));
    layout.min_width = Some(LengthSpec::Px(width));
    layout.flex_shrink = Some(0.0);
    text.style.text_horizontal_alignment = TextHorizontalAlignment::End;
    text
}

/// 占满一行里剩下的宽度，放不下就截断。
pub(in crate::shell) fn filling(mut text: Text) -> Text {
    let layout = std::sync::Arc::make_mut(&mut text.style.layout);
    layout.flex_grow = Some(1.0);
    layout.flex_shrink = Some(1.0);
    layout.flex_basis = Some(LengthSpec::Px(0.0));
    layout.min_width = Some(LengthSpec::Px(0.0));
    text
}
