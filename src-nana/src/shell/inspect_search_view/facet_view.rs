//! 按取值筛选的几行：左边字段名，右边带数量的取值芯片，放不下时行尾是「全部 N 个」。
//!
//! 行按字段做键，行里的芯片按「取值加数量」做键：点选只换选中态，重新统计以后只有数量变了的芯片重建。

use nana_ui::icons_tabler::ALERT_CIRCLE;
use nana_ui::runtime::view::{
    AnyView, IntoView, Item, Store, StoreList, StorePath, callout, computed, css, each, fields,
    widget,
};
use nana_ui::runtime::{
    Activate, AlignSpec, Button, Chip, InlineContent, LengthSpec, SemanticColorRole, Stack, Toolbar,
};
use nana_ui_core::{RichSpanStyle, RichTextBuilder, SpacingStep, StatusTone, TextWeight};

use super::super::admin::style::key_part;
use super::super::files_view::style as files_style;
use super::super::inspect::InspectMessage;
use super::facet_state::{FACET_CAPTION_WIDTH, FacetChip, FacetRow};
use super::filter_bar_view::message;
use super::filter_state::FilterBarSignals;
use super::widgets::{self, CONTROL_HEIGHT};
use crate::theme_map::tiers;

/// 字段行在 Store 里的句柄。
type RowItem = Item<Store<Vec<FacetRow>>, String, FacetRow>;

/// 全部字段行，加上统计中、没有取值和失败的说明。
pub(super) fn facet_rows(signals: FilterBarSignals) -> AnyView {
    let (rows, note, error) = (signals.facets, signals.facet_note, signals.facet_error);
    let list = rows
        .keyed(|row| row.key.clone())
        .each(facet_row)
        .container(widget(files_style::column(SpacingStep::Lg)).key("workspace-filter-facets"));
    let failed =
        widget(
            files_style::row(SpacingStep::Md)
                .align(AlignSpec::Center)
                .width(LengthSpec::Fill),
        )
        .visible(move || error.with(|error| !error.is_empty()))
        .children((
            widget(Stack::column(0.0).min_width(LengthSpec::Px(0.0)).grow(1.0)).children((
                callout(ALERT_CIRCLE, StatusTone::Danger, move || error.get()),
            )),
            widget(widgets::bar_button("重试", false))
                .key("workspace-filter-facets-retry")
                .on_cx(|_, _: &Activate, cx| {
                    cx.dispatch_program_all(message(InspectMessage::RetryFacets))
                }),
        ))
        .key("workspace-filter-facets-error");
    widget(files_style::column(SpacingStep::Lg))
        .children((
            widgets::bound(
                widgets::label(
                    String::new(),
                    13.0,
                    TextWeight::Regular,
                    SemanticColorRole::Muted,
                ),
                move || note.get(),
            )
            .visible(move || note.with(|note| !note.is_empty()))
            .key("workspace-filter-facets-note"),
            failed,
            list,
        ))
        .into_any()
}

fn facet_row(item: RowItem) -> AnyView {
    let row = item.get_untracked();
    let (field, key) = (row.key.clone(), key_part(&row.key));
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
        row.label.clone(),
        13.0,
        TextWeight::Bold,
        SemanticColorRole::Muted,
    )),));
    // 行尾的「全部 N 个」跟在芯片后面，一起折行。
    let parts = computed(move || {
        item.try_with(|row| {
            let mut parts = row
                .chips
                .iter()
                .cloned()
                .map(RowPart::Chip)
                .collect::<Vec<_>>();
            if !row.more.is_empty() {
                parts.push(RowPart::More(row.more.clone()));
            }
            parts
        })
        .unwrap_or_default()
    });
    let chips = each(parts, RowPart::clone, move |part| match part {
        RowPart::Chip(chip) => value_chip(item, &field, chip),
        RowPart::More(text) => more_link(&field, &text),
    })
    .horizontal(tiers::space_px(SpacingStep::Sm))
    .css(css! { flex-wrap: wrap; width: 100%; min-width: 0; flex-grow: 1; flex-shrink: 1; gap: theme(space-sm); })
    .key(format!("workspace-filter-facet-{key}-options"));
    let style = Stack::bar(0.0)
        .gap_theme(SpacingStep::Md)
        .align(AlignSpec::Start)
        .node_style();
    widget(
        Toolbar::new()
            .label(format!("{}筛选", row.label))
            .chrome(false)
            .style(style),
    )
    .children((caption, chips))
    .key(format!("workspace-filter-facet-{key}"))
    .into_any()
}

/// 芯片行里的一项。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum RowPart {
    Chip(FacetChip),
    More(String),
}

/// 芯片里名字和数量的字重：名字突出，数量退后。
const NAME_WEIGHT: u16 = 600;
const COUNT_WEIGHT: u16 = 400;

/// 一个取值：名字加粗，数量用小一点的常规字重。
fn value_chip(item: RowItem, field: &str, chip: FacetChip) -> AnyView {
    let mut content = RichTextBuilder::default();
    content.push(&chip.text, RichSpanStyle::new().weight(NAME_WEIGHT));
    if let Some(count) = chip.count {
        content.push(
            &format!("  {count}"),
            RichSpanStyle::new().weight(COUNT_WEIGHT).size_em(0.92),
        );
    }
    let lower = chip.value.to_lowercase();
    let node_key = format!(
        "workspace-filter-facet-{}-{}",
        key_part(field),
        key_part(&chip.value)
    );
    let (field, value) = (field.to_string(), chip.value);
    widget(Chip::new(chip.text).content(InlineContent::StyledText(content.build())))
        .prop::<bool, fields::chip::selected>(move || {
            item.try_with(|row| row.selected.contains(&lower))
                .unwrap_or_default()
        })
        .key(node_key)
        .on_cx(move |_, _: &Activate, cx| {
            cx.dispatch_program_all(message(InspectMessage::ToggleValue {
                field: field.clone(),
                value: value.clone(),
            }));
        })
        .into_any()
}

/// 「全部 9 个」和「收起」。
fn more_link(field: &str, text: &str) -> AnyView {
    let key = format!("workspace-filter-facet-{}-more", key_part(field));
    let field = field.to_string();
    let button: Button = widgets::link_button(text);
    widget(button)
        .key(key)
        .on_cx(move |_, _: &Activate, cx| {
            cx.dispatch_program_all(message(InspectMessage::ToggleFacetValues(field.clone())));
        })
        .into_any()
}
