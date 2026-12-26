//! 搜索框面板里展开的「更多条件」。
//!
//! 先是按取值筛选的几行（`facet_view.rs`），再是类型、形状和库类型快捷方式的芯片，最后一行是还能加的
//! 条件：点一个就把它加进搜索框，在小片下面的浮层里填（`conditions/editor_view.rs`）。
//! 星级和颜色在面板底下那一排，这里不重复。
//!
//! 视图只建一次（[`filter_groups`]），只读 [`FilterBarSignals`]：候选芯片按值做键的 `each`，芯片的选中态绑在
//! 已选条件上。面板在 `finder_view.rs`。

use nana_ui::runtime::view::{
    AnyView, El, InlineStyle, IntoView, Signal, css, each, fields as node_fields, widget,
};
use nana_ui::runtime::{
    Activate, AlignSpec, Divider, LengthSpec, SemanticColorRole, Stack, Toolbar,
};
use nana_ui_core::{SpacingStep, TextWeight};

use super::super::ShellMessage;
use super::super::admin::style::key_part;
use super::super::conditions::editor::{self, EditorMessage, Place};
use super::super::conditions::fields::{self, FieldOption};
use super::super::files_view::style as files_style;
use super::super::inspect::InspectMessage;
use super::super::inspect_shortcuts::SearchShortcut;
use super::facet_state::FACET_CAPTION_WIDTH;
use super::filter_state::{FilterBarSignals, FilterSelection};
use super::presenter::KindOption;
use super::widgets::{self, CONTROL_HEIGHT};
use crate::theme_map::tiers;

/// 搜索框面板里展开的「更多条件」：只读 `signals`，不读 ViewModel。显隐由面板决定。
pub(crate) fn filter_groups(signals: FilterBarSignals) -> AnyView {
    widget(tiers::pad_xy(
        files_style::column(SpacingStep::Lg),
        SpacingStep::Md,
        SpacingStep::Xs,
    ))
    .children((
        super::facet_view::facet_rows(signals),
        kind_group(signals),
        shape_group(signals.selected),
        shortcut_group(signals.shortcuts),
        widget(Divider::horizontal()).key("workspace-filter-more-divider"),
        field_group(signals.fields),
    ))
    .key("workspace-filter-bar")
    .into_any()
}

/// 一组：左边是组名，和按取值筛选的字段名同宽，隔 `Md` 是内容。组名在 26px 的行盒里垂直居中。
fn group(
    title: &'static str,
    name: &'static str,
    key: &'static str,
    body: AnyView,
) -> El<Toolbar, (AnyView, AnyView)> {
    let caption = widget(
        Stack::row(0.0)
            .align(AlignSpec::Center)
            .width(LengthSpec::Px(FACET_CAPTION_WIDTH))
            .min_width(LengthSpec::Px(FACET_CAPTION_WIDTH))
            .min_height(LengthSpec::Px(CONTROL_HEIGHT))
            .grow(0.0)
            .shrink(0.0),
    )
    .children((widget(widgets::label(
        title,
        13.0,
        TextWeight::Bold,
        SemanticColorRole::Muted,
    ))
    .key(format!("workspace-filter-{key}-title")),))
    .key(format!("workspace-filter-{key}-caption"))
    .into_any();
    let style = Stack::bar(0.0)
        .gap_theme(SpacingStep::Md)
        .align(AlignSpec::Start)
        .node_style();
    widget(Toolbar::new().label(name).chrome(false).style(style))
        .children((caption, body))
        .key(format!("workspace-filter-{key}"))
}

/// 芯片行的排版：行列间距 `Sm`、可折行、占满组名右侧。芯片行是 `each` 的容器，`horizontal` 之外
/// 补上和 `Stack::row(..).wrap(true).width(Fill).min_width(0).grow(1).shrink(1)` 相同的字段，
/// 间距再写成主题档位，主题换刻度时跟着变。
fn options_row_style() -> InlineStyle {
    css! { flex-wrap: wrap; width: 100%; min-width: 0; flex-grow: 1; flex-shrink: 1; gap: theme(space-sm); }
}

/// 素材类型。混排的目录靠它只看某几种，不拆成几处入口。
fn kind_group(signals: FilterBarSignals) -> AnyView {
    let (options, selected) = (signals.kinds, signals.selected);
    let chips = each(options, KindOption::clone, move |option| {
        toggle_chip(fields::KIND, "kind", option.id, &option.label, move |id| {
            selected.with(|selected: &FilterSelection| selected.kinds.iter().any(|kind| kind == id))
        })
    })
    .horizontal(tiers::space_px(SpacingStep::Sm))
    .css(options_row_style())
    .key("workspace-filter-kind-options");
    group("类型", "素材类型筛选", "kind", chips.into_any())
        .visible(move || options.with(|options| !options.is_empty()))
        .into_any()
}

/// 横图、竖图、方图和全景，按宽高算，不看素材自己写了什么。
fn shape_group(selected: Signal<FilterSelection>) -> AnyView {
    let chips = fields::SHAPES.map(|(shape, label)| {
        toggle_chip(fields::SHAPE, "shape", shape.into(), label, move |id| {
            selected.with(|selected| selected.shapes.iter().any(|shape| shape == id))
        })
    });
    let row = widget(
        files_style::row(SpacingStep::Sm)
            .wrap(true)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0)),
    )
    .children(Vec::from(chips))
    .key("workspace-filter-shape-options");
    group("形状", "形状筛选", "shape", row.into_any()).into_any()
}

/// 一枚可切换的候选芯片。
fn toggle_chip(
    field: &'static str,
    key: &'static str,
    value: String,
    label: &str,
    chosen: impl Fn(&str) -> bool + Send + 'static,
) -> AnyView {
    let current = value.clone();
    widget(widgets::chip(label))
        .prop::<bool, node_fields::chip::selected>(move || chosen(&current))
        .key(format!("workspace-filter-{key}-{}", key_part(&value)))
        .on_cx(move |_, _: &Activate, cx| {
            cx.dispatch_program_all(message(InspectMessage::ToggleValue {
                field: field.into(),
                value: value.clone(),
            }));
        })
        .into_any()
}

/// 一个快捷方式芯片的身份：插件、标识和它带的全部条件。条件变了芯片重建，处理器带的值不会过期。
fn shortcut_key(shortcut: &SearchShortcut) -> String {
    format!("{shortcut:?}")
}

/// 库类型：每个快捷方式一个芯片，点下去换上它的条件和顺序。芯片不显示选中态。
/// 没有匹配条目时整组不显示。
fn shortcut_group(shortcuts: Signal<Vec<SearchShortcut>>) -> AnyView {
    let chips = each(shortcuts, shortcut_key, |shortcut: SearchShortcut| {
        widget(widgets::chip(&shortcut.label))
            .key(format!(
                "workspace-filter-shortcut-{}-{}",
                key_part(&shortcut.plugin_id),
                key_part(&shortcut.id)
            ))
            .on_cx(move |_, _: &Activate, cx| {
                cx.dispatch_program_all(message(InspectMessage::ApplyShortcut {
                    conditions: shortcut.conditions.clone(),
                    sort: shortcut.sort.clone(),
                }));
            })
            .into_any()
    })
    .horizontal(tiers::space_px(SpacingStep::Sm))
    .css(options_row_style())
    .key("workspace-filter-shortcut-options");
    group("库类型", "库类型筛选", "shortcut", chips.into_any())
        .visible(move || shortcuts.with(|shortcuts| !shortcuts.is_empty()))
        .into_any()
}

/// 还能加的条件。
fn field_group(options: Signal<Vec<FieldOption>>) -> AnyView {
    let chips = each(options, FieldOption::clone, |option| {
        let FieldOption { field, label } = option;
        widget(widgets::chip(&label))
            .key(format!("workspace-filter-field-{}", key_part(&field)))
            .on_cx(move |_, _: &Activate, cx| {
                cx.dispatch_program_all(editor::message(EditorMessage::Add {
                    place: Place::Search,
                    field: field.clone(),
                }));
            })
            .into_any()
    })
    .horizontal(tiers::space_px(SpacingStep::Sm))
    .css(options_row_style())
    .key("workspace-filter-field-options");
    group("再加", "再加一条条件", "field", chips.into_any()).into_any()
}

pub(super) fn message(message: InspectMessage) -> ShellMessage {
    ShellMessage::Inspect(message)
}
