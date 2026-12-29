//! 已选文件的元数据编辑。
//!
//! 分三段，中间插着颜色和文件事实：[`metadata_words`] 是星级、备注和标签，都像正文一样直接点了改；
//! [`metadata_link`] 是「来自 链接」；[`metadata_more`] 是自定义字段，和收在「更多信息」里的时间、位置、来源和修改历史。
//! 详情卡：素材编号对得上才把详情叠到列表上。自定义行跟这几行同一份元数据，不跟编辑器里还没保存的草稿。
//! 预览页只读预览条目，不拿素材详情补列表里没有的值。索引标签和多归属位置仍只读列表条目。
//! 改动先进草稿，260ms 后自动保存；画面上不放保存按钮。
//! 自动保存撞上服务器的新版本时，最前面先写出冲突和「采用服务器版本」，草稿留在输入框里。
//! 文件详情和预览页共用这一块。
//!
//! 常驻：信号（[`MetadataSignals`]）在主区块的常驻作用域里，详情和预览页各建一份视图、读同一组信号。
//! 输入框受控（`.model` 加 [`DraftField`]），ViewModel 的值变了才写回，组合输入中不被别的更新打断；
//! 文字、星级、禁用态按字段绑定；可有可无的行用 `.visible`；标签和自定义字段是带键的 `each`。
//! 事件处理器只发消息，要用到当前值时现读信号。

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use nana_ui::icons_tabler::{ARROW_BACK_UP, ARROW_FORWARD_UP, COPY, EXTERNAL_LINK, STAR};
use nana_ui::runtime::view::{
    AnyView, El, IntoView, Signal, css, each, fields, signal, untrack, widget,
};
use nana_ui::runtime::{
    Activate, AlignSpec, FocusWithinChanged, IconButton, JustifySpec, LengthSpec, ListItem,
    NodeStyle, PaintContext, Painter, RadiusTier, SemanticColorRole, SemanticPaint, Stack,
    TextArea, TextChanged, TextInput, ValidationIntent, ValidationMessage,
};
use nana_ui_core::{ControlSize, Icon, IconData, IconPathCommand, IconShape, SpacingStep};
use serde_json::Value;

use crate::theme_map::tiers;

use crate::host_api::openable_url;

use super::archive_page::TakeSignals;
use super::completion::CompletionSignals;
use super::files::{FileContext, FileRow, FilesMessage, local_time};
use super::files_view::bind::{DraftField, StyleField, ValidationTextField};
use super::files_view::style::{self, ButtonLook};
use super::input::InputMessage;
use super::inspect::InspectMessage;
use super::operations::{OperationMessage, operation_message};
use super::tags::old_name;
use super::tags::old_name_view::OldNameView;
use super::{ShellMessage, ShellViewModel};

mod parts;
mod recorded;
mod tag_entry;

#[cfg(test)]
pub(super) use recorded::recorded_rows;
use recorded::*;
pub(super) use recorded::{current_card_metadata, unlisted_entry, viewed_blocks};
pub(super) use tag_entry::{TagEntry, tag_entry};

/// 点亮的星：主题的警告色（金色一档）。
const STAR_GOLD: SemanticColorRole = SemanticColorRole::Warning;
/// 星形图标 18px。主题没有图标尺寸档，照写像素。
const STAR_ICON: f32 = 18.0;
/// 一颗星的外框边长。控件档里没有这个高度，照写像素。
const STAR_BOX: f32 = 24.0;

/// 冲突说明、能不能编辑，以及能不能撤销和重做。
#[derive(Clone, Debug, Default, PartialEq)]
struct HeadView {
    conflict: String,
    /// 素材不能编辑（没有素材、虚拟素材或正在保存）。
    locked: bool,
    can_undo: bool,
    can_redo: bool,
}

/// 修改历史。编辑器忙着或还有没存的改动时不能恢复。
#[derive(Clone, Debug, Default, PartialEq)]
struct HistoryView {
    rows: Vec<super::inspect::history::RevisionRow>,
    open: bool,
    locked: bool,
}

/// 标签：草稿里的标签、菜单开没开着，以及菜单里的候选。
#[derive(Clone, Debug, Default, PartialEq)]
struct TagsView {
    tags: Vec<String>,
    menu_open: bool,
    /// 仓库的标签分组里还没加进草稿的标签，空的分组不列，不按输入过滤。
    groups: Vec<TagGroupOption>,
    /// 整个资源库（仓库摘要）和搜索结果里用过、还没加进草稿的标签，按 zh-CN 排序、按输入过滤，最多 18 个
    /// （和更多条件的标签候选同一批）。
    options: Vec<String>,
    /// 输入的新标签不空、也不重复时才能添加。
    can_create: bool,
    /// 「添加“…”」按钮上的字。
    add_label: String,
    /// 打的是并过的旧名字，在问怎么办。
    old_name: Option<OldNameView>,
}

/// 「更多信息」里的只读行。空字符串的行不占位。
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct RecordedView {
    pub(super) added: String,
    pub(super) created: String,
    pub(super) file_modified: String,
    pub(super) original: String,
    pub(super) indexed_tags: String,
    pub(super) aliases: String,
    pub(super) origin_title: String,
    pub(super) source_url: String,
}

/// 元数据区的常驻信号。文件详情和预览页共用一份。
#[derive(Clone, Copy)]
pub(super) struct MetadataSignals {
    head: Signal<HeadView>,
    history: Signal<HistoryView>,
    rating: Signal<i64>,
    tags: Signal<TagsView>,
    recorded: Signal<RecordedView>,
    /// 「补全」和元数据编辑一样，文件详情和预览页共用一份。
    completion: CompletionSignals,
    /// 自定义字段：键和值，按键名排序。
    custom: Signal<Vec<(String, String)>>,
    comment: DraftField,
    link: DraftField,
    tag_draft: DraftField,
    /// 「更多信息」展开没有。换一个素材也照着上次的。
    more_open: Signal<bool>,
    /// 还在压缩包里的文件，没有素材可改。
    packed: Signal<bool>,
    take: TakeSignals,
}

/// 元数据区的全部投影。
struct MetadataView {
    head: HeadView,
    history: HistoryView,
    rating: i64,
    tags: TagsView,
    recorded: RecordedView,
    custom: Vec<(String, String)>,
    comment: String,
    link: String,
    tag_draft: String,
}

impl MetadataView {
    /// 从 ViewModel 取元数据区的投影。
    fn project(model: &ShellViewModel) -> Self {
        let inspect = &model.inspect;
        let row = target_row(model);
        // 自定义行跟只读行同一份条目，不跟未保存草稿。
        let shown = card_entry_metadata(model, row);
        let kind = row
            .and_then(|row| row.asset_kind.as_deref())
            .or(inspect.current_asset_kind());
        let mut drawn = model.admin.plugin_uis.drawn_fields(kind);
        drawn.extend(super::font_page::drawn_fields(model));
        drawn.extend(super::model_page::drawn_fields(model));
        drawn.extend(super::design_page::drawn_fields(model));
        drawn.extend(super::launch_page::drawn_fields(model));
        Self {
            head: HeadView {
                conflict: inspect.conflict.clone(),
                locked: !inspect.can_edit(),
                can_undo: inspect.can_undo(),
                can_redo: inspect.can_redo(),
            },
            history: HistoryView {
                rows: inspect.history.rows.clone(),
                open: inspect.history.open,
                locked: !inspect.history_free(),
            },
            rating: inspect.draft_rating(),
            tags: tags_view(model),
            recorded: recorded_view(model, row),
            custom: custom_fields(&shown, &drawn),
            comment: inspect.draft_comment().to_string(),
            link: inspect.draft_link().to_string(),
            tag_draft: old_name::asset_draft(model),
        }
    }
}

impl MetadataSignals {
    /// 在常驻作用域里建信号，初值是这一刻的投影。
    pub(super) fn new(model: &ShellViewModel) -> Self {
        let view = MetadataView::project(model);
        Self {
            head: signal(view.head),
            history: signal(view.history),
            rating: signal(view.rating),
            tags: signal(view.tags),
            recorded: signal(view.recorded),
            completion: CompletionSignals::new(model),
            custom: signal(view.custom),
            comment: DraftField::new(&view.comment),
            link: DraftField::new(&view.link),
            tag_draft: DraftField::new(&view.tag_draft),
            more_open: signal(false),
            packed: signal(packed(model)),
            take: TakeSignals::new(model),
        }
    }

    /// 写入投影，只写变了的；输入框的草稿只在 ViewModel 的值变了时写回。
    pub(super) fn write(&self, model: &ShellViewModel) {
        let view = MetadataView::project(model);
        self.head.try_set_if_changed(view.head);
        self.history.try_set_if_changed(view.history);
        self.rating.try_set_if_changed(view.rating);
        self.tags.try_set_if_changed(view.tags);
        self.recorded.try_set_if_changed(view.recorded);
        self.completion.write(model);
        self.custom.try_set_if_changed(view.custom);
        self.comment.sync(&view.comment);
        self.link.sync(&view.link);
        self.tag_draft.sync(&view.tag_draft);
        self.packed.try_set_if_changed(packed(model));
        self.take.write(model);
    }

    /// 从压缩包里取出来的那一段。
    pub(super) fn take(&self) -> TakeSignals {
        self.take
    }

    pub(super) fn completion(&self) -> CompletionSignals {
        self.completion
    }

    /// 素材现在能不能编辑，绑定和事件处理器用。
    fn locked(&self) -> impl Fn() -> bool + Send + Clone + 'static {
        let head = self.head;
        move || head.with(|head| head.locked)
    }
}

/// 正在看的是压缩包里的文件，还不是素材。
fn packed(model: &ShellViewModel) -> bool {
    let path = model.inspect.target_path.as_deref();
    path.is_some_and(super::archive_page::is_inside)
}

/// 整列宽、各行隔 `step` 的一块。
fn block(step: SpacingStep) -> Stack {
    style::column(step)
        .width(LengthSpec::Fill)
        .min_width(LengthSpec::Px(0.0))
}

/// 星级、备注和标签，直接在上面改。撞上别的修改时，最前面写出冲突。
pub(super) fn metadata_words(signals: MetadataSignals) -> AnyView {
    words_around(signals, ().into_any())
}

/// 同上，`between` 放在星级和备注之间。
pub(super) fn words_around(signals: MetadataSignals, between: AnyView) -> AnyView {
    let packed = signals.packed;
    widget(block(SpacingStep::Xl))
        .visible(move || !packed.get())
        .children((
            conflict_notice(signals.head),
            rating_row(signals),
            between,
            comment_field(signals),
            parts::tag_panel(signals),
        ))
        .key("inspect-metadata")
        .into_any()
}

/// 自定义字段，和收起来的「更多信息」。
pub(super) fn metadata_more(signals: MetadataSignals) -> AnyView {
    let custom = signals.custom;
    let custom_rows = each(
        custom,
        |(key, value): &(String, String)| (key.clone(), value.clone()),
        |(key, value)| {
            fact(
                super::field_labels::field_label(&key),
                value,
                &format!("inspect-custom-{}", style::key_part(&key)),
            )
        },
    )
    .css(css! { gap: theme(space-md); })
    .key("inspect-custom")
    .visible(move || custom.with(|rows| !rows.is_empty()));
    let packed = signals.packed;
    widget(block(SpacingStep::Lg))
        .visible(move || !packed.get())
        .children((custom_rows, parts::more_section(signals)))
        .key("inspect-more")
        .into_any()
}

/// 撤销和重做。改动自动保存，改错了从这里退回去；没有可退的时候不占位。
fn history_steps(head: Signal<HeadView>) -> AnyView {
    let step = |icon,
                label: &'static str,
                key: &'static str,
                enabled: fn(&HeadView) -> bool,
                message: fn() -> OperationMessage| {
        widget(
            IconButton::new(icon, label)
                .size(ControlSize::Small)
                .with_tooltip(label)
                .disabled(!head.with_untracked(enabled)),
        )
        .prop::<bool, fields::icon_button::disabled>(move || !head.with(enabled))
        .key(key)
        .on_cx(move |_, _: &Activate, cx| cx.dispatch_program_all(operation_message(message())))
    };
    widget(style::row(SpacingStep::Xs))
        .visible(move || head.with(|head| head.can_undo || head.can_redo))
        .children((
            step(
                ARROW_BACK_UP,
                "撤销",
                "inspect-undo",
                |head| head.can_undo,
                || OperationMessage::Undo,
            ),
            step(
                ARROW_FORWARD_UP,
                "重做",
                "inspect-redo",
                |head| head.can_redo,
                || OperationMessage::Redo,
            ),
        ))
        .key("inspect-history")
        .into_any()
}

/// 自定义行：键和值的文字。编辑器自己画的、后端种下的，以及插件信息块已经画出来的（`drawn`）不重复列，没填的不列。
/// 动图放一遍多久在文件信息里说过了，也不列。
fn custom_fields(
    metadata: &BTreeMap<String, Value>,
    drawn: &BTreeSet<&str>,
) -> Vec<(String, String)> {
    let moving = super::motion::frame_count(metadata).is_some_and(|count| count > 1);
    metadata
        .iter()
        .filter(|(key, _)| !(moving && *key == "durationMs"))
        .filter(|(key, _)| {
            !super::inspect::is_reserved_metadata(key) && !drawn.contains(key.as_str())
        })
        .map(|(key, value)| (key.clone(), super::field_labels::field_text(key, value)))
        .filter(|(_, text)| !text.is_empty())
        .collect()
}

/// 自动保存撞上服务器的新版本：警告色写明冲突，右边是「采用服务器版本」。没有冲突时不占位。
/// 放在星级和备注前面，紧挨着被拒绝写入的字段，不沉到只读事实下面（DESIGN.md：冲突必须靠近字段出现）。
fn conflict_notice(head: Signal<HeadView>) -> AnyView {
    let conflict = head.with_untracked(|head| head.conflict.clone());
    let notice = Stack::bar(0.0)
        .gap_theme(SpacingStep::Md)
        .align(AlignSpec::Center)
        .justify(JustifySpec::SpaceBetween)
        .width(LengthSpec::Fill)
        .min_width(LengthSpec::Px(0.0));
    widget(notice)
        .visible(move || head.with(|head| !head.conflict.is_empty()))
        .children((
            widget(ValidationMessage::new(conflict, ValidationIntent::Warning))
                .prop::<String, ValidationTextField>(move || {
                    head.with(|head| head.conflict.clone())
                })
                .key("inspect-conflict"),
            widget(style::styled_button(
                "采用服务器版本",
                None,
                ButtonLook::TOOLBAR,
            ))
            .key("inspect-adopt")
            .on_cx(|_, _: &Activate, cx| {
                cx.dispatch_program_all(inspect_message(InspectMessage::AdoptConflict))
            }),
        ))
        .key("inspect-conflict-row")
        .into_any()
}

/// 当前检视目标在文件列表里的那一行。预览页从播放集打开时可能不在列表里。
fn target_row(model: &ShellViewModel) -> Option<&FileRow> {
    let path = model.inspect.target_path.as_deref()?;
    let ctx = FileContext::from_model(model);
    let files = &model.files;
    if let Some(row) = files
        .listed_rows(&ctx)
        .into_iter()
        .find(|row| row.path == path)
    {
        return Some(row);
    }
    // 分类行还没从摘要投影出来时，检视仍认当前目录里的这一条，避免把已经打开的文件说成不在列表里。
    if ctx.smart_folder {
        return None;
    }
    // 打开着的压缩包自己不在它里面的列表上。
    if let Some(row) = super::archive_page::pack_row(model).filter(|row| row.path == path) {
        return Some(row);
    }
    files
        .rows
        .iter()
        .filter(|row| !ctx.category_virtual || row.kind != "directory")
        .find(|row| row.path == path)
}

/// 备注：和正文一样的字，点了就能改，写几行就占几行。
fn comment_field(signals: MetadataSignals) -> AnyView {
    let locked = signals.locked();
    let mut area = TextArea::new(signals.comment.current())
        .placeholder("写点备注")
        .label("备注")
        .auto_grow(1, COMMENT_ROWS)
        .bare(true)
        .disabled(untrack(&locked));
    Arc::make_mut(&mut area.style.layout).width = Some(LengthSpec::Fill);
    widget(area)
        .model(signals.comment.signal())
        .prop::<bool, fields::text_area::disabled>(locked)
        .key("inspect-comment")
        .on_cx(|_, event: &FocusWithinChanged, cx| {
            cx.dispatch_program_all(inspect_message(InspectMessage::Writing(event.focused)));
        })
        .on_cx(|_, event: &TextChanged, cx| {
            cx.dispatch_program_all(inspect_message(InspectMessage::SetComment(
                event.value.to_string(),
            )));
        })
        .into_any()
}

/// 备注最多占几行，再长在里面滚动。
const COMMENT_ROWS: usize = 8;

/// 链接：「来自」后面跟着地址，点了就能改；能打开的地址右边有「打开链接」。
pub(super) fn metadata_link(signals: MetadataSignals) -> AnyView {
    let locked = signals.locked();
    let link = signals.link.signal();
    let mut input = TextInput::new(signals.link.current())
        .placeholder("加链接")
        .label("链接")
        .disabled(untrack(&locked));
    style::bare_input(&mut input);
    input.style.set_foreground(Some(SemanticColorRole::Accent));
    let row = style::row(SpacingStep::Sm)
        .align(AlignSpec::Center)
        .width(LengthSpec::Fill)
        .min_width(LengthSpec::Px(0.0));
    let packed = signals.packed;
    widget(row)
        .visible(move || !packed.get())
        .children((
            widget(style::row_label("来自"))
                .visible(move || link.with(|link| !link.trim().is_empty()))
                .key("inspect-link-label"),
            widget(input)
                .model(link)
                .prop::<bool, fields::text_input::disabled>(locked)
                .key("inspect-link")
                .on_cx(|_, event: &FocusWithinChanged, cx| {
                    cx.dispatch_program_all(inspect_message(InspectMessage::Writing(
                        event.focused,
                    )));
                })
                .on_cx(|_, event: &TextChanged, cx| {
                    cx.dispatch_program_all(inspect_message(InspectMessage::SetLink(
                        event.value.to_string(),
                    )));
                }),
            widget(
                IconButton::new(EXTERNAL_LINK, "打开链接")
                    .size(ControlSize::Small)
                    .with_tooltip("打开链接"),
            )
            .visible(move || link.with(|link| openable_url(link.trim())))
            .key("inspect-link-open")
            .on_cx(move |_, _: &Activate, cx| {
                let url = link.with_untracked(|link| link.trim().to_string());
                cx.dispatch_program_all(ShellMessage::Input(InputMessage::OpenExternalUrl { url }));
            }),
        ))
        .key("inspect-link-row")
        .into_any()
}

/// 五颗星，右边是撤销和重做。再点同一颗回到 0。
fn rating_row(signals: MetadataSignals) -> AnyView {
    let rating = signals.rating;
    let stars = stars(
        move || rating.get(),
        signals.locked(),
        "inspect-rate",
        StarLook::DETAIL,
        |value| inspect_message(InspectMessage::SetRating(value)),
    );
    widget(
        style::row(SpacingStep::Md)
            .align(AlignSpec::Center)
            .justify(JustifySpec::SpaceBetween)
            .width(LengthSpec::Fill)
            .with_layout(|layout| {
                // 撤销出来时这一行不变高。
                tiers::min_height(layout, style::Height::Control(ControlSize::Small));
            }),
    )
    .key("inspect-rating-row")
    .children((
        widget(style::row(SpacingStep::Xxs).align(AlignSpec::Center))
            .key("inspect-rating-stars")
            .children(stars),
        history_steps(signals.head),
    ))
    .into_any()
}

/// 五颗可以点的星。`rating` 是现在点亮到第几颗，`send` 把点的那一颗换成消息；批量编辑也用它。
pub(super) fn stars(
    rating: impl Fn() -> i64 + Send + Clone + 'static,
    locked: impl Fn() -> bool + Send + Clone + 'static,
    key: &str,
    look: StarLook,
    send: impl Fn(i64) -> ShellMessage + Clone + Send + 'static,
) -> Vec<AnyView> {
    let (rating_now, locked_now) = (untrack(&rating), untrack(&locked));
    (1_i64..=5)
        .map(|value| {
            let (rating, send) = (rating.clone(), send.clone());
            let glyph_active = move || rating() >= value;
            let style_locked = locked.clone();
            let active_now = rating_now >= value;
            let glyph = Stack::column(0.0).style(star_glyph_style(active_now, look));
            widget(
                ListItem::new(format!("{value} 星"))
                    .disabled(locked_now)
                    .style(star_style(locked_now, look)),
            )
            .prop::<bool, fields::list_item::disabled>(locked.clone())
            .prop::<NodeStyle, StyleField>(move || star_style(style_locked(), look))
            .content(
                widget(glyph)
                    .prop::<NodeStyle, StyleField>(move || star_glyph_style(glyph_active(), look)),
            )
            .key(format!("{key}-{value}"))
            .on_cx(move |_, _: &Activate, cx| cx.dispatch_program_all(send(value)))
            .into_any()
        })
        .collect()
}

/// 一颗星的外框：圆，悬停时浅强调底；不能编辑时淡到主题的停用档。
fn star_style(locked: bool, look: StarLook) -> NodeStyle {
    let mut style = NodeStyle::default();
    style.set_radius(None);
    style.interaction.hovered = SemanticPaint {
        background: look.hover,
        ..SemanticPaint::default()
    };
    style.interaction.pressed = style.interaction.hovered;
    style.interaction.disabled = SemanticPaint::default();
    let layout = Arc::make_mut(&mut style.layout);
    for edge in [
        &mut layout.width,
        &mut layout.height,
        &mut layout.min_width,
        &mut layout.min_height,
    ] {
        *edge = Some(LengthSpec::Px(look.side));
    }
    layout.flex_grow = Some(0.0);
    layout.flex_shrink = Some(0.0);
    layout.opacity = locked.then_some(crate::theme_map::tiers::DISABLED_OPACITY);
    style.painter = Some(
        super::focus_ring::ItemFocusRing {
            radius: RadiusTier::Full,
        }
        .into(),
    );
    style.radius(RadiusTier::Full)
}

/// 星形图标所在的一层：铺满外框，自绘星形。
fn star_glyph_style(active: bool, look: StarLook) -> NodeStyle {
    Stack::column(0.0)
        .width(LengthSpec::Fill)
        .height(LengthSpec::Fill)
        .painter(StarPainter { active, look })
        .node_style()
}

/// 实心星。Tabler 目录里只有描边的，用同一条轮廓填满。
static STAR_FILLED: IconData = IconData {
    name: "star-filled",
    shapes: &[IconShape::Fill(&[
        IconPathCommand::MoveTo([12.0, 17.75]),
        IconPathCommand::LineTo([5.828, 20.995]),
        IconPathCommand::LineTo([7.007, 14.122]),
        IconPathCommand::LineTo([2.007, 9.255]),
        IconPathCommand::LineTo([8.907, 8.255]),
        IconPathCommand::LineTo([11.993, 2.002]),
        IconPathCommand::LineTo([15.079, 8.255]),
        IconPathCommand::LineTo([21.979, 9.255]),
        IconPathCommand::LineTo([16.979, 14.122]),
        IconPathCommand::LineTo([18.158, 20.995]),
        IconPathCommand::LineTo([12.0, 17.75]),
    ])],
    svg: "",
};

/// 星星画多大、没点亮的用什么颜色、悬停垫不垫底。
#[derive(Clone, Copy, Debug)]
pub(super) struct StarLook {
    side: f32,
    glyph: f32,
    idle: SemanticColorRole,
    hover: Option<SemanticColorRole>,
}

impl StarLook {
    /// 详情里的一排。
    pub(super) const DETAIL: Self = Self {
        side: STAR_BOX,
        glyph: STAR_ICON,
        idle: SemanticColorRole::Faint,
        hover: Some(SemanticColorRole::AccentSoft),
    };
    /// 叠在卡片图上的一排，后面是压暗的图。
    pub(super) const ON_MEDIA: Self = Self {
        side: 16.0,
        glyph: 14.0,
        idle: SemanticColorRole::OnMedia,
        hover: None,
    };
}

/// 星形图标：到达分数时是警告色（金色）的实心星，否则是描边星。
#[derive(Clone, Copy, Debug)]
struct StarPainter {
    active: bool,
    look: StarLook,
}

impl Painter for StarPainter {
    fn paint(&self, cx: &mut PaintContext<'_>) {
        let bounds = cx.bounds();
        let side = self.look.glyph;
        let rect = nana_ui::runtime::LayoutBox {
            x: bounds.x + (bounds.width - side) / 2.0,
            y: bounds.y + (bounds.height - side) / 2.0,
            width: side,
            height: side,
        };
        let (icon, color) = if self.active {
            (Icon::from_data(&STAR_FILLED), STAR_GOLD)
        } else {
            (STAR, self.look.idle)
        };
        cx.icon(rect, icon, color);
    }

    fn paint_key(&self) -> u64 {
        u64::from(self.active)
    }
}

/// 标签菜单里的一个仓库标签分组：分组 id、名称和可加的标签。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct TagGroupOption {
    id: String,
    name: String,
    tags: Vec<String>,
}

/// 标签的投影：菜单里先列仓库的标签分组，再列已有标签（按输入过滤）。
fn tags_view(model: &ShellViewModel) -> TagsView {
    let inspect = &model.inspect;
    let tags = inspect.draft_tags().to_vec();
    let trimmed = old_name::asset_draft(model).trim().to_string();
    let keyword = trimmed.to_lowercase();
    let menu_open = inspect.tag_menu_open();
    // 候选要扫整个资源库的标签，只在菜单开着时算；菜单收着时画面上没有它们。
    let (groups, options) = if menu_open {
        let options = available_tags(model)
            .into_iter()
            .filter(|tag| {
                !tags.contains(tag) && (keyword.is_empty() || tag.to_lowercase().contains(&keyword))
            })
            .take(18)
            .collect();
        let groups = repository_tag_groups(model)
            .iter()
            .map(|group| TagGroupOption {
                id: group.tag_group_id.clone(),
                name: group.name.clone(),
                tags: group
                    .tags
                    .iter()
                    .filter(|tag| !tag.trim().is_empty() && !tags.contains(tag))
                    .cloned()
                    .collect(),
            })
            .filter(|group| !group.tags.is_empty())
            .collect();
        (groups, options)
    } else {
        (Vec::new(), Vec::new())
    };
    let can_create = !trimmed.is_empty() && !tags.iter().any(|tag| tag == &trimmed);
    let add_label = format!(
        "添加“{}”",
        if trimmed.is_empty() {
            "新标签"
        } else {
            trimmed.as_str()
        }
    );
    TagsView {
        menu_open,
        groups,
        options,
        can_create,
        add_label,
        old_name: OldNameView::asset(model),
        tags,
    }
}

/// 当前资源库的摘要已经读到时，它的标签分组；还是别的仓库的摘要时没有。
fn repository_tag_groups(
    model: &ShellViewModel,
) -> &[crate::backend::services::repository::RepositoryTagGroup] {
    let search = &model.inspect.search_ui;
    let active = model.workspace.active_repo_id.as_deref();
    if active.is_some() && search.facets_repo.as_deref() == active {
        &search.tag_groups
    } else {
        &[]
    }
}

/// 整个资源库用过的标签（仓库摘要里每项素材的索引标签）加上搜索结果的标签，去空白、去重，按 zh-CN 排序。
/// 和更多条件的标签候选同一来源，不只看当前目录读到的那一批。
pub(super) fn available_tags(model: &ShellViewModel) -> Vec<String> {
    let search = &model.inspect.search_ui;
    let active = model.workspace.active_repo_id.as_deref();
    let summary = (active.is_some() && search.facets_repo.as_deref() == active)
        .then_some(&search.facets)
        .into_iter()
        .flatten()
        .flat_map(|facet| &facet.tags);
    let results = model.inspect.results.iter().flat_map(|row| &row.tags);
    let unique = summary
        .chain(results)
        .map(|tag| tag.trim())
        .filter(|tag| !tag.is_empty())
        .collect::<std::collections::BTreeSet<_>>();
    let mut tags = unique.into_iter().map(str::to_string).collect::<Vec<_>>();
    tags.sort_by(|left, right| super::search_collate::compare_zh(left, right));
    tags
}

fn inspect_message(message: InspectMessage) -> ShellMessage {
    ShellMessage::Inspect(message)
}

/// 测试读自定义行。
#[cfg(test)]
pub(super) fn custom_rows(model: &ShellViewModel) -> Vec<(String, String)> {
    MetadataView::project(model).custom
}

#[cfg(test)]
mod tests;
