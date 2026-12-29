//! 元数据编辑区里的标签、「更多信息」和修改历史。
//!
//! 标签片和可加的标签都是 NanaUI 的 `Chip`。
//!
//! 都常驻：折叠和菜单按 `.visible` 显隐；标签片、标签分组和已有标签是带键的 `each`，
//! 只有变了的那一片重建；输入框受控，处理器只发消息，要用到当前值时现读信号。

use std::sync::Arc;

use nana_ui::icons_tabler::{CHEVRON_DOWN, CHEVRON_RIGHT};
use nana_ui::runtime::view::fields;
use nana_ui::runtime::view::{
    AnyView, FieldWrite, IntoView, Signal, computed, css, dynamic, each, untrack, widget,
};
use nana_ui::runtime::{
    Activate, AlignSpec, Chip, ChipDismissed, IconGlyph, JustifySpec, LengthSpec, ListItem,
    NodeStyle, Popover, PopoverAlignment, PopoverToggled, SemanticColorRole, Stack, TextChanged,
    TextInput, TextSubmitted,
};
use nana_ui_core::{ControlSize, Icon, RadiusTier, SpacingRole, SpacingStep, TextWeight};

use super::super::ShellMessage;
use super::super::field_bind::GlyphIcon;
use super::super::files::FilesMessage;
use super::super::files_view::bind::DraftField;
use super::super::files_view::style::{self, ButtonLook, Height, Inset};
use super::super::inspect::InspectMessage;
use super::super::inspect::history::RevisionRow;
use super::super::tags::old_name_view;
use super::{HistoryView, MetadataSignals, TagGroupOption, inspect_message};
use crate::theme_map::tiers;

/// 标签区一行里的一片：标签，或者末尾的「+」。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum TagChip {
    Tag { index: usize, tag: String },
    Add,
}

/// 打标签的输入框多宽。
const TAG_INPUT_WIDTH: f32 = 120.0;

/// 收起来的「更多信息」：时间、位置、来源，最后是修改历史。
pub(super) fn more_section(signals: MetadataSignals) -> AnyView {
    let open = signals.more_open;
    let expanded = move || open.get();
    widget(super::block(SpacingStep::Md))
        .children((
            fold_header(
                "更多信息",
                "inspect-more-toggle",
                String::new,
                expanded,
                move || {
                    open.update(|open| *open = !*open);
                    None
                },
            ),
            widget(super::block(SpacingStep::Md))
                .visible(expanded)
                .children((
                    super::recorded::recorded_rows_view(signals.recorded),
                    history_section(signals),
                ))
                .key("inspect-more-panel"),
        ))
        .into_any()
}

/// 可折叠一组的标题行：组名在左，说明和箭头在右，整行可点。更多信息和修改历史共用。
/// `toggle` 自己记开合时返回 `None`。
fn fold_header(
    label: &'static str,
    key: &'static str,
    meta: impl Fn() -> String + Send + Copy + 'static,
    expanded: impl Fn() -> bool + Send + Copy + 'static,
    toggle: impl Fn() -> Option<ShellMessage> + Send + Sync + 'static,
) -> AnyView {
    let chevron = move || {
        if expanded() {
            CHEVRON_DOWN
        } else {
            CHEVRON_RIGHT
        }
    };
    let header = Stack::bar(0.0)
        .gap_theme(SpacingStep::Lg)
        .align(AlignSpec::Center)
        .justify(JustifySpec::SpaceBetween);
    let mut item_style = NodeStyle::default()
        .control_height(nana_ui_core::ControlHeight::Exact(ControlSize::Medium));
    let layout = Arc::make_mut(&mut item_style.layout);
    layout.width = Some(LengthSpec::Fill);
    tiers::control_height(layout, ControlSize::Medium, true);
    layout.min_height = None;
    layout.theme.min_height = None;
    layout.min_width = Some(LengthSpec::Px(0.0));
    item_style.painter = Some(
        crate::shell::focus_ring::ItemFocusRing {
            radius: RadiusTier::Sm,
        }
        .into(),
    );
    widget(ListItem::new(label).style(item_style))
        .content(
            widget(header).children((
                widget(style::text(
                    label,
                    13.0,
                    TextWeight::Medium,
                    SemanticColorRole::Muted,
                    13.0 * style::LINE_BODY,
                ))
                .key(format!("{key}-label")),
                widget(style::row(SpacingStep::Sm).align(AlignSpec::Center)).children((
                    widget(style::text(
                        untrack(meta),
                        12.0,
                        TextWeight::Medium,
                        SemanticColorRole::Muted,
                        18.6,
                    ))
                    .prop::<String, fields::text::value>(meta)
                    .key(format!("{key}-count")),
                    widget(
                        IconGlyph::new(untrack(chevron))
                            .size(style::TOOLBAR_ICON)
                            .role(SemanticColorRole::Muted),
                    )
                    .prop::<Icon, GlyphIcon>(chevron)
                    .key(format!("{key}-icon")),
                )),
            )),
        )
        .key(key)
        .on_cx(move |_, _: &Activate, cx| {
            if let Some(message) = toggle() {
                cx.dispatch_program_all(message);
            }
        })
        .into_any()
}

/// 修改历史：默认收起，展开后按时间倒序列出最近的修订，每一行能恢复到那次之后的样子。
/// 没有修订时整块不占位。
fn history_section(signals: MetadataSignals) -> AnyView {
    let history = signals.history;
    let meta = move || history.with(|view| format!("{} 次", view.rows.len()));
    let expanded = move || history.with(|view| view.open);
    let rows = each(
        computed(move || {
            history.with(|view| {
                if view.open {
                    view.rows.clone()
                } else {
                    Vec::new()
                }
            })
        }),
        |row: &RevisionRow| row.id.clone(),
        move |row| revision_row(row, history),
    )
    .css(css! { gap: theme(space-md); })
    .visible(expanded)
    .key("inspect-revisions");
    widget(super::block(SpacingStep::Sm))
        .visible(move || history.with(|view| !view.rows.is_empty()))
        .children((
            fold_header(
                "修改历史",
                "inspect-revision-group",
                meta,
                expanded,
                || Some(inspect_message(InspectMessage::ToggleHistory)),
            ),
            rows,
        ))
        .key("inspect-revisions-row")
        .into_any()
}

/// 历史的一行：动了什么、什么时候；右边是「恢复」，现在就是这样的那几行写「当前」。
fn revision_row(row: RevisionRow, history: Signal<HistoryView>) -> AnyView {
    let key = format!("inspect-revision-{}", style::key_part(&row.id));
    // 同一次修订是不是「当前」会随后来的修改变，按 id 现读。
    let id = row.id.clone();
    let current =
        move || history.with(|view| view.rows.iter().any(|item| item.id == id && item.current));
    let shown = current.clone();
    let restore = row.id;
    widget(
        style::row(SpacingStep::Md)
            .align(AlignSpec::Center)
            .justify(JustifySpec::SpaceBetween)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0)),
    )
    .children((
        widget(
            Stack::column(0.0)
                .width(LengthSpec::Fill)
                .min_width(LengthSpec::Px(0.0)),
        )
        .children((
            widget(style::value(row.what)).key(format!("{key}-what")),
            widget(style::subline(row.when)).key(format!("{key}-when")),
        )),
        widget(style::subline("当前"))
            .visible(shown)
            .key(format!("{key}-current")),
        widget(style::styled_button("恢复", None, ButtonLook::QUIET))
            .prop::<bool, fields::button::disabled>(move || history.with(|view| view.locked))
            .visible(move || !current())
            .key(format!("{key}-restore"))
            .on_cx(move |_, _: &Activate, cx| {
                cx.dispatch_program_all(inspect_message(InspectMessage::RestoreRevision(
                    restore.clone(),
                )))
            }),
    ))
    .key(key)
    .into_any()
}

/// 标签片，末尾是「加标签」。
pub(super) fn tag_panel(signals: MetadataSignals) -> AnyView {
    let tags = signals.tags;
    let locked = signals.locked();
    let chips = computed(move || {
        tags.with(|view| {
            let mut chips = view
                .tags
                .iter()
                .enumerate()
                .map(|(index, tag)| TagChip::Tag {
                    index,
                    tag: tag.clone(),
                })
                .collect::<Vec<_>>();
            chips.push(TagChip::Add);
            chips
        })
    });
    each(chips, TagChip::clone, move |chip| match chip {
        TagChip::Tag { index, tag } => tag_chip(index, &tag, locked.clone()),
        TagChip::Add => tag_menu(signals),
    })
    .horizontal(tiers::space_px(SpacingStep::Md))
    .css(css! { flex-wrap: wrap; align-items: center; gap: theme(space-md); })
    .key("inspect-tags")
    .into_any()
}
/// 标签片：NanaUI 的可关闭 `Chip`，关闭钮由框架装在片尾，点它发 [`ChipDismissed`]，换成 `RemoveTag`。
/// 不能编辑时整片禁用，关闭钮一并不发事件。键带序号，重复标签也不撞键。
fn tag_chip(
    index: usize,
    tag: &str,
    locked: impl Fn() -> bool + Send + Clone + 'static,
) -> AnyView {
    let remove = tag.to_string();
    let chip = Chip::new(tag)
        .dismissible(true)
        .close_label(format!("移除标签“{tag}”"))
        .disabled(untrack(&locked));
    widget(chip)
        .prop::<bool, fields::chip::disabled>(locked)
        .key(format!("inspect-tag-{index}-{}", style::key_part(tag)))
        .on_cx(move |_, _: &ChipDismissed, cx| {
            cx.dispatch_program_all(inspect_message(InspectMessage::RemoveTag(remove.clone())))
        })
        .into_any()
}

/// 标签片末尾的「加标签」：点了就在原地打字，下面的浮层里是「添加“…”」、标签分组和已有标签；打的是并过的
/// 旧名字时，浮层里换成怎么办的两个选择。点外面、Escape 收起由 NanaUI 的 `Popover` 负责，收起时发
/// [`PopoverToggled`]；ViewModel 不让开（没有素材、虚拟素材、保存中）时 `open` 写回假，浮层随即收起。
fn tag_menu(signals: MetadataSignals) -> AnyView {
    let tags = signals.tags;
    let draft = signals.tag_draft;
    let locked = signals.locked();
    // 打的是并过的旧名字时，浮层里只剩怎么办的两个选择。
    let asking = move || tags.with(|view| view.old_name.is_some());
    let label = move || tags.with(|view| view.add_label.clone());
    let create_locked = locked.clone();
    let create_disabled = move || !tags.with(|view| view.can_create) || create_locked();
    let create = widget(
        style::styled_button(
            untrack(&label),
            None,
            ButtonLook {
                height: Height::Control(ControlSize::Medium),
                ..ButtonLook::TOOLBAR
            },
        )
        .disabled(untrack(&create_disabled)),
    )
    .prop::<String, fields::button::label>(label)
    .prop::<bool, fields::button::disabled>(create_disabled)
    .visible(move || !asking())
    .key("inspect-tag-create")
    .on_cx(move |_, _: &Activate, cx| {
        cx.dispatch_program_all(ShellMessage::Files(FilesMessage::SubmitTagDraft(
            draft.current().trim().to_string(),
        )));
    });
    let groups = computed(move || tags.with(|view| view.groups.clone()));
    let group_locked = locked.clone();
    let grouped = widget(style::column(SpacingStep::Md).width(LengthSpec::Fill))
        .visible(move || !asking() && tags.with(|view| !view.groups.is_empty()))
        .children((
            widget(style::row_label("标签分组")).key("inspect-tag-groups-label"),
            each(groups, TagGroupOption::clone, move |group| {
                tag_group(group, group_locked.clone())
            })
            .css(css! { gap: theme(space-md); })
            .key("inspect-tag-groups-list"),
        ))
        .key("inspect-tag-groups");
    let options = computed(move || {
        tags.with(|view| view.options.iter().cloned().enumerate().collect::<Vec<_>>())
    });
    let option_locked = locked.clone();
    let existing = widget(style::column(SpacingStep::Md).width(LengthSpec::Fill))
        .visible(move || !asking() && tags.with(|view| !view.options.is_empty()))
        .children((
            widget(style::row_label("已有标签")).key("inspect-tag-existing-label"),
            each(
                options,
                |option: &(usize, String)| option.clone(),
                move |(index, tag)| {
                    option_chip(
                        &format!("inspect-tag-choice-{index}"),
                        &tag,
                        option_locked.clone(),
                    )
                },
            )
            .horizontal(tiers::space_px(SpacingStep::Md))
            .css(css! { flex-wrap: wrap; gap: theme(space-md); })
            .key("inspect-tag-existing-chips"),
        ))
        .key("inspect-tag-existing");
    let body = widget(style::column(SpacingStep::Lg).width(LengthSpec::Fill))
        .children((
            old_name_view::options(move || tags.with(|view| view.old_name.clone())),
            create,
            grouped,
            existing,
        ))
        .key("inspect-tag-menu-panel");
    let open = computed(move || tags.with(|view| view.menu_open));
    let trigger = dynamic(open, move |open: &bool| match open {
        true => tag_input(draft, locked.clone()),
        false => tag_word(),
    })
    .css(css! { width: auto; });
    let popover = Popover::new()
        .trigger("加标签")
        .bare_trigger(true)
        .toggle_on_activate(false)
        .padding(tiers::space_px(SpacingStep::Md))
        .alignment(PopoverAlignment::Start)
        .width(300.0)
        .trigger_style(tag_trigger_style());
    widget(popover)
        .prop::<bool, TagMenuOpen>(move || tags.with(|view| view.menu_open))
        .trigger(trigger)
        .children((body,))
        .key("inspect-tag-menu")
        .on_cx(|_, _: &Activate, cx| {
            cx.dispatch_program_all(ShellMessage::Files(FilesMessage::TagMenuToggled(true)));
        })
        .on_cx(|_, toggled: &PopoverToggled, cx| {
            cx.dispatch_program_all(ShellMessage::Files(FilesMessage::TagMenuToggled(
                toggled.open,
            )))
        })
        .into_any()
}

/// 没点开时的「加标签」。
fn tag_word() -> AnyView {
    let word = style::text(
        "加标签",
        13.0,
        TextWeight::Regular,
        SemanticColorRole::Muted,
        13.0 * style::LINE_BODY,
    );
    let room = tiers::pad(
        Stack::row(0.0).align(AlignSpec::Center),
        &tiers::Edge::X,
        SpacingStep::Sm,
    );
    widget(room)
        .children((widget(word.nowrap(true)),))
        .key("inspect-tag-menu-trigger")
        .into_any()
}

/// 点开以后就在标签片后面打字：和标签片一样高的胶囊，外面一圈强调色。
fn tag_input(draft: DraftField, locked: impl Fn() -> bool + Send + Clone + 'static) -> AnyView {
    let mut input = TextInput::new(draft.current())
        .label("加标签")
        .placeholder("输入新标签")
        .disabled(untrack(&locked));
    input.size = ControlSize::Small;
    style::bare_input(&mut input);
    // `.style` 才压得过主题给输入框的底色。
    let bare = input.style.clone();
    let input = widget(input.style(bare))
        .model(draft.signal())
        .auto_focus_select()
        .prop::<bool, fields::text_input::disabled>(locked)
        .key("inspect-tag-draft")
        .on_cx(|_, event: &TextChanged, cx| {
            cx.dispatch_program_all(ShellMessage::Files(FilesMessage::SetTagDraft(
                event.value.to_string(),
            )));
        })
        .on_cx(|_, event: &TextSubmitted, cx| {
            cx.dispatch_program_all(ShellMessage::Files(FilesMessage::SubmitTagDraft(
                event.value.clone(),
            )));
        });
    let pill = tiers::pad(
        Stack::row(0.0).align(AlignSpec::Center),
        &tiers::Edge::X,
        SpacingStep::Lg,
    )
    .width(LengthSpec::Px(TAG_INPUT_WIDTH))
    .surface(SemanticColorRole::Background)
    .border(SemanticColorRole::Accent, tiers::hairline_px())
    .radius(RadiusTier::Full)
    .with_layout(|layout| {
        tiers::border(layout, 2);
        tiers::control_height(layout, ControlSize::Small, true);
    });
    widget(pill)
        .children((input,))
        .key("inspect-tag-draft-group")
        .into_any()
}

/// 触发器：和标签片一样高的一个词，悬停 `--bg-active` 底。
fn tag_trigger_style() -> NodeStyle {
    let look = ButtonLook {
        height: Height::Control(ControlSize::Small),
        padding_x: Inset::None,
        foreground: SemanticColorRole::Muted,
        hover: Some(SemanticColorRole::Active),
        radius: RadiusTier::Full,
        ..ButtonLook::TOOLBAR
    };
    style::styled_button("", None, look).style
}

/// 标签菜单开没开着。
struct TagMenuOpen;

impl FieldWrite<Popover, bool> for TagMenuOpen {
    const FIELD: &'static str = "Popover.open";

    fn write(target: &mut Popover, open: bool) {
        target.open = open;
    }

    fn differs(target: &Popover, open: &bool) -> bool {
        target.open != *open
    }
}

/// 一个仓库标签分组：11px 半粗的分组名，下面是可加的标签片；名字和标签片按「归属」关系隔 `Sm`。
fn tag_group(group: TagGroupOption, locked: impl Fn() -> bool + Send + Clone + 'static) -> AnyView {
    let key = format!("inspect-tag-group-{}", style::key_part(&group.id));
    let chips = group
        .tags
        .iter()
        .enumerate()
        .map(|(index, tag)| option_chip(&format!("{key}-{index}"), tag, locked.clone()))
        .collect::<Vec<_>>();
    widget(
        Stack::column(0.0)
            .gap_theme(SpacingRole::Attach.step())
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0)),
    )
    .children((
        widget(style::text(
            group.name.clone(),
            11.0,
            TextWeight::Semibold,
            SemanticColorRole::Muted,
            11.0 * style::LINE_BODY,
        ))
        .key(format!("{key}-name")),
        widget(
            style::row(SpacingStep::Md)
                .wrap(true)
                .width(LengthSpec::Fill)
                .min_width(LengthSpec::Px(0.0))
                .with_layout(|layout| tiers::row_gap(layout, SpacingStep::Md)),
        )
        .children(chips)
        .key(format!("{key}-chips")),
    ))
    .key(key)
    .into_any()
}

/// 可加的标签片：NanaUI 的 `Chip`，点一下加进草稿。键是 `{prefix}-{标签}`。
fn option_chip(
    prefix: &str,
    tag: &str,
    locked: impl Fn() -> bool + Send + Clone + 'static,
) -> AnyView {
    let add = tag.to_string();
    widget(Chip::new(tag).disabled(untrack(&locked)))
        .prop::<bool, fields::chip::disabled>(locked)
        .key(format!("{prefix}-{}", style::key_part(tag)))
        .on_cx(move |_, _: &Activate, cx| {
            cx.dispatch_program_all(inspect_message(InspectMessage::AddTag(add.clone())))
        })
        .into_any()
}
