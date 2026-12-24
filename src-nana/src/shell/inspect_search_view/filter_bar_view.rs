//! 资源筛选栏。
//!
//! 头部是「筛选「音乐」」（根目录写资源库名），右侧是条件数、清除和关闭。下面先是按取值筛选的几行
//! （`facet_view.rs`），再是默认收着的「标签、颜色、形状、评分和高级条件」，里面按组排：
//! 标签只在有候选时出现，是候选芯片；颜色、形状是候选芯片加输入框和「添加」；
//! 评分是「全部」和 1–5「星+」；库类型快捷方式在有匹配条目时出现；高级区是 12 个输入、
//! 排序方向下拉和「应用」，按 `repeat(auto-fit, minmax(132px, 1fr))` 网格排。
//!
//! 视图只建一次（[`resident_filter_bar`]），只读 [`FilterBarSignals`]：标题、条件数和按钮状态按字段
//! 绑定，候选芯片按值做键的 `each`，芯片的选中态绑在已选条件上；输入框 `.model` 受控，组合输入中
//! 不被打断。放在页面哪里由壳层决定，这里只画筛选栏本身。

use std::sync::Arc;

use nana_ui::icons_tabler::{CHEVRON_DOWN, CHEVRON_RIGHT};
use nana_ui::runtime::view::{
    AnyView, El, InlineStyle, IntoView, Signal, computed, css, each, fields, untrack, widget,
};
use nana_ui::runtime::{
    Activate, AlignSpec, Divider, IconGlyph, JustifySpec, LengthSpec, ListItem, RadiusTier, Select,
    SelectChanged, SelectOption, SemanticColorRole, Stack, TextChanged, TextSubmitted, Toolbar,
    TrailingAlign,
};
use nana_ui_core::{
    DisplaySpec, GridLine, GridRepeatAuto, GridTrack, GridTrackListUnsupported, Icon, TextWeight,
};

use super::super::ShellMessage;
use super::super::admin::style::key_part;
use super::super::field_bind::GlyphIcon;
use super::super::files_view::style as files_style;
use super::super::hot::ModelField;
use super::super::inspect::{
    AdvancedField, FilterList, InspectMessage, MetadataInput, SortDirection,
};
use super::super::inspect_shortcuts::SearchShortcut;
use super::filter_state::{FilterBarSignals, FilterSelection};
use super::presenter::{self, KindOption, RATING_OPTIONS};
use super::widgets::{self, CONTROL_HEIGHT, INPUT_WIDTH};
use crate::theme_map::tiers::{self, Edge, Hairline};
use nana_ui_core::SpacingStep;

/// 芯片、评分和高级格子之间的间距档。
const OPTION_GAP: SpacingStep = SpacingStep::Sm;
/// 展开箭头的边长。
const MORE_ICON: f32 = 14.0;
/// 组名列宽 42：组名的列宽不是间距，照写像素。
const CAPTION_WIDTH: f32 = 42.0;
/// 高级区格子最窄 132：列宽不是间距，照写像素。
const ADVANCED_MIN_COLUMN: f32 = 132.0;

/// 高级区一个输入：字段、稳定键、无障碍名称、占位文字和是否占两列。
/// 键只用 ASCII，按键路径找得到。
struct AdvancedInput {
    field: AdvancedField,
    key: &'static str,
    name: &'static str,
    placeholder: &'static str,
    wide: bool,
}

/// 高级区输入的顺序和文案。排序方向下拉在「排序字段」之后，「结果数量」之前。
const ADVANCED_INPUTS: [AdvancedInput; 12] = [
    AdvancedInput {
        field: AdvancedField::ExcludeQuery,
        key: "exclude-query",
        name: "排除关键词",
        placeholder: "排除关键词",
        wide: false,
    },
    AdvancedInput {
        field: AdvancedField::ExcludePaths,
        key: "exclude-paths",
        name: "排除路径",
        placeholder: "排除路径",
        wide: false,
    },
    AdvancedInput {
        field: AdvancedField::ExcludeTags,
        key: "exclude-tags",
        name: "排除标签",
        placeholder: "排除标签",
        wide: false,
    },
    AdvancedInput {
        field: AdvancedField::ExcludeFormats,
        key: "exclude-formats",
        name: "排除格式",
        placeholder: "排除格式",
        wide: false,
    },
    AdvancedInput {
        field: AdvancedField::Metadata,
        key: "metadata",
        name: "元数据",
        placeholder: "libraryKind=audio",
        wide: true,
    },
    AdvancedInput {
        field: AdvancedField::ExcludeMetadata,
        key: "exclude-metadata",
        name: "排除元数据",
        placeholder: "status=archived",
        wide: true,
    },
    AdvancedInput {
        field: AdvancedField::ExcludeNumber,
        key: "exclude-number",
        name: "排除数值范围",
        placeholder: "排除 width=0..640",
        wide: true,
    },
    AdvancedInput {
        field: AdvancedField::ExcludeDate,
        key: "exclude-date",
        name: "排除日期范围",
        placeholder: "排除 fileCreatedAt=2024-01-01T00:00:00Z..",
        wide: true,
    },
    AdvancedInput {
        field: AdvancedField::Number,
        key: "number",
        name: "数值范围",
        placeholder: "width=1024..4096",
        wide: true,
    },
    AdvancedInput {
        field: AdvancedField::Date,
        key: "date",
        name: "日期范围",
        placeholder: "fileCreatedAt=2024-01-01T00:00:00Z..",
        wide: true,
    },
    AdvancedInput {
        field: AdvancedField::SortField,
        key: "sort-field",
        name: "排序字段",
        placeholder: "排序字段",
        wide: false,
    },
    AdvancedInput {
        field: AdvancedField::Limit,
        key: "limit",
        name: "结果数量",
        placeholder: "数量",
        wide: false,
    },
];

/// 常驻筛选栏：只读 `signals`，不读 ViewModel，别的常驻首页路由直接嵌进首页外框的筛选栏位置。
/// 显隐跟着 `signals.open`（有仓库且筛选栏打开），藏起时节点留着、不占布局。
pub(crate) fn resident_filter_bar(signals: FilterBarSignals) -> AnyView {
    widget(
        Hairline::hairline(
            crate::theme_map::tiers::pad_xy(
                files_style::column(SpacingStep::Lg),
                SpacingStep::Xxl,
                SpacingStep::Xl,
            )
            .surface(SemanticColorRole::Surface),
            SemanticColorRole::BorderSoft,
        )
        .radius(RadiusTier::Lg)
        .grow(0.0)
        .shrink(0.0)
        .with_layout(|layout| tiers::margin(layout, &[Edge::Bottom], SpacingStep::Xxl)),
    )
    .visible(signals.open)
    .children((
        head(signals),
        super::facet_view::facet_rows(signals),
        widget(Divider::horizontal()).key("workspace-filter-more-divider"),
        more_header(signals),
        widget(files_style::column(SpacingStep::Md))
            .visible(signals.more_open)
            .children((
                kind_group(signals),
                chip_group(
                    "标签",
                    "文件标签筛选",
                    "tag",
                    FilterList::Tags,
                    signals.tags,
                    signals,
                ),
                metadata_group(MetadataInput::Colors, signals),
                metadata_group(MetadataInput::Shapes, signals),
                rating_group(signals.min_rating),
                shortcut_group(signals.shortcuts),
                advanced_group(signals),
            ))
            .key("workspace-filter-groups"),
    ))
    .key("workspace-filter-bar")
    .into_any()
}

/// 「标签、颜色、形状、评分和高级条件」：整行可点，收着时写里面选了几个，免得条件藏起来看不见。
fn more_header(signals: FilterBarSignals) -> AnyView {
    let (open, head) = (signals.more_open, signals.head);
    let chevron = move || {
        if open.get() {
            CHEVRON_DOWN
        } else {
            CHEVRON_RIGHT
        }
    };
    let mut item = ListItem::new("标签、颜色、形状、评分和高级条件")
        .auto_height(true)
        .trailing_align(TrailingAlign::Center)
        .gap(tiers::space_px(SpacingStep::Md));
    item.style.set_radius(Some(RadiusTier::Sm));
    item.style.set_control_padding_x(None);
    {
        let layout = Arc::make_mut(&mut item.style.layout);
        tiers::padding(layout, &Edge::X, SpacingStep::Xs);
    }
    let row = widget(files_style::row(SpacingStep::Md).align(AlignSpec::Center)).children((
        widget(widgets::label(
            "标签、颜色、形状、评分和高级条件",
            13.0,
            TextWeight::Semibold,
            SemanticColorRole::Text,
        )),
        widgets::bound(
            widgets::label(
                String::new(),
                12.0,
                TextWeight::Regular,
                SemanticColorRole::Muted,
            ),
            move || head.with(|head| format!("已选 {} 个", head.hidden)),
        )
        .visible(move || !open.get() && head.with(|head| head.hidden > 0))
        .key("workspace-filter-more-count"),
    ));
    widget(item)
        .leading(
            widget(
                IconGlyph::new(untrack(chevron))
                    .size(MORE_ICON)
                    .role(SemanticColorRole::Muted),
            )
            .prop::<Icon, GlyphIcon>(chevron),
        )
        .content(row)
        .key("workspace-filter-more")
        .on_cx(|_, _: &Activate, cx| {
            cx.dispatch_program_all(message(InspectMessage::ToggleMoreFilters))
        })
        .into_any()
}

/// 头部：左边写筛选的是哪个文件夹，右边条件数、清除和关闭。
fn head(signals: FilterBarSignals) -> AnyView {
    let head = signals.head;
    let count = widgets::bound(
        widgets::label(
            String::new(),
            13.0,
            TextWeight::Regular,
            SemanticColorRole::Muted,
        ),
        move || head.with(|head| format!("{} 个条件", head.count)),
    )
    .key("workspace-filter-count")
    .visible(move || head.with(|head| head.count > 0));
    let clear = widget(widgets::bar_button("清除", false))
        .prop::<bool, fields::button::disabled>(move || head.with(|head| head.clear_disabled))
        .key("workspace-filter-clear")
        .on_cx(|_, _: &Activate, cx| {
            cx.dispatch_program_all(message(InspectMessage::ClearFilters))
        });
    let close = widget(widgets::close_button("关闭筛选栏"))
        .key("workspace-filter-close")
        .on_cx(|_, _: &Activate, cx| {
            cx.dispatch_program_all(message(InspectMessage::CloseFilterBar))
        });
    let title = widget(
        Stack::row(0.0)
            .align(AlignSpec::Center)
            .min_width(LengthSpec::Px(0.0))
            .grow(1.0)
            .shrink(1.0),
    )
    .children((widgets::bound(
        widgets::label(
            String::new(),
            14.0,
            TextWeight::Bold,
            SemanticColorRole::Text,
        ),
        move || head.with(|head| head.title.clone()),
    )
    .key("workspace-filter-title"),));
    widget(
        Stack::bar(0.0)
            .gap_theme(SpacingStep::Xl)
            .align(AlignSpec::Center)
            .justify(JustifySpec::SpaceBetween),
    )
    .children((
        title,
        widget(
            files_style::row(SpacingStep::Md)
                .align(AlignSpec::Center)
                .grow(0.0)
                .shrink(0.0)
                .wrap(true)
                .justify(JustifySpec::End),
        )
        .children((count, clear, close))
        .key("workspace-filter-actions"),
    ))
    .key("workspace-filter-head")
    .into_any()
}

/// 一组：左边 42px 的组名，隔 `Md` 是内容。组名在 26px 的行盒里垂直居中。
fn group(
    title: &'static str,
    name: &'static str,
    key: &'static str,
    body: AnyView,
) -> El<Toolbar, (AnyView, AnyView)> {
    let caption = widget(
        Stack::row(0.0)
            .align(AlignSpec::Center)
            .width(LengthSpec::Px(CAPTION_WIDTH))
            .min_width(LengthSpec::Px(CAPTION_WIDTH))
            .min_height(LengthSpec::Px(CONTROL_HEIGHT))
            .grow(0.0)
            .shrink(0.0),
    )
    .children((widget(widgets::label(
        title,
        12.0,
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

/// 标签：候选芯片，点一下切换。没有候选时整组不显示。
fn chip_group(
    title: &'static str,
    name: &'static str,
    key: &'static str,
    list: FilterList,
    options: Signal<Vec<String>>,
    signals: FilterBarSignals,
) -> AnyView {
    let selected = signals.selected;
    let chips = each(options, String::clone, move |value| {
        let label = value.clone();
        toggle_chip(list, key, value, &label, selected, None)
    })
    .horizontal(tiers::space_px(OPTION_GAP))
    .css(options_row_style())
    .key(format!("workspace-filter-{key}-options"));
    group(title, name, key, chips.into_any())
        .visible(move || options.with(|options| !options.is_empty()))
        .into_any()
}

/// 素材类型。混排的目录靠它只看某几种，不拆成几处入口。
fn kind_group(signals: FilterBarSignals) -> AnyView {
    let (options, selected) = (signals.kinds, signals.selected);
    let chips = each(options, KindOption::clone, move |option| {
        toggle_chip(
            FilterList::Kinds,
            "kind",
            option.id,
            &option.label,
            selected,
            None,
        )
    })
    .horizontal(tiers::space_px(OPTION_GAP))
    .css(options_row_style())
    .key("workspace-filter-kind-options");
    group("类型", "素材类型筛选", "kind", chips.into_any())
        .visible(move || options.with(|options| !options.is_empty()))
        .into_any()
}

/// 一枚可切换的候选芯片。值是行的身份，处理器只带它和所属的列表。
fn toggle_chip(
    list: FilterList,
    key: &'static str,
    value: String,
    label: &str,
    selected: Signal<FilterSelection>,
    swatch: Option<presenter::SwatchColor>,
) -> AnyView {
    let current = value.clone();
    let toggled = value.clone();
    let chip = widget(widgets::chip(label, swatch));
    let chip = if swatch.is_some() {
        chip.inline_children(widgets::swatch_label(label))
    } else {
        chip
    };
    chip.prop::<bool, fields::chip::selected>(move || {
        selected.with(|selected| selected_in(selected, list).contains(&current))
    })
    .key(format!("workspace-filter-{key}-{}", key_part(&value)))
    .on_cx(move |_, _: &Activate, cx| {
        cx.dispatch_program_all(message(InspectMessage::ToggleFilter {
            key: list,
            value: toggled.clone(),
        }));
    })
    .into_any()
}

/// 某个筛选列表的已选值。
fn selected_in(selected: &FilterSelection, list: FilterList) -> &[String] {
    match list {
        FilterList::Kinds => &selected.kinds,
        FilterList::Tags => &selected.tags,
        FilterList::Colors => &selected.colors,
        FilterList::Shapes => &selected.shapes,
        FilterList::ExcludeTags | FilterList::ExcludeFormats => &[],
    }
}

/// 颜色、形状芯片行里的一项：候选芯片，或排在最后的输入胶囊。输入胶囊的键不变，
/// 候选怎么增删它都留在原节点上。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum MetadataItem {
    Chip(String),
    Field,
}

/// 颜色、形状：候选芯片（颜色带色块），后面是输入框和「添加」。回车和「添加」都提交。
fn metadata_group(input: MetadataInput, signals: FilterBarSignals) -> AnyView {
    let (title, name, key) = match input {
        MetadataInput::Colors => ("颜色", "文件颜色筛选", "color"),
        MetadataInput::Shapes => ("形状", "形状筛选", "shape"),
    };
    let (options, draft) = match input {
        MetadataInput::Colors => (signals.colors, signals.color),
        MetadataInput::Shapes => (signals.shapes, signals.shape),
    };
    let items = computed(move || {
        let mut items = options.with(|options| {
            options
                .iter()
                .cloned()
                .map(MetadataItem::Chip)
                .collect::<Vec<_>>()
        });
        items.push(MetadataItem::Field);
        items
    });
    let selected = signals.selected;
    let row = each(items, MetadataItem::clone, move |item| match item {
        MetadataItem::Chip(value) => {
            let swatch = (input == MetadataInput::Colors).then(|| presenter::swatch_color(&value));
            {
                let label = value.clone();
                toggle_chip(input.list(), key, value, &label, selected, swatch)
            }
        }
        MetadataItem::Field => metadata_field(input, key, draft),
    })
    .horizontal(tiers::space_px(OPTION_GAP))
    .css(options_row_style())
    .key(format!("workspace-filter-{key}-options"));
    group(title, name, key, row.into_any()).into_any()
}

/// 颜色、形状的输入胶囊：输入框受控，「添加」在输入为空时禁用。
fn metadata_field(input: MetadataInput, key: &'static str, draft: ModelField) -> AnyView {
    let (field_name, placeholder) = match input {
        MetadataInput::Colors => ("输入文件颜色", "输入颜色"),
        MetadataInput::Shapes => ("输入形状", "输入形状"),
    };
    let value = draft.signal();
    // 初值照信号建，光标在末尾，和旧视图一样；之后由 `.model` 受控。
    let field = widget(widgets::pill_input(
        &value.get_untracked(),
        placeholder,
        field_name,
        Some(INPUT_WIDTH),
    ))
    .model(value)
    .key(format!("workspace-filter-{key}-input"))
    .on_cx(move |_, event: &TextChanged, cx| {
        cx.dispatch_program_all(message(InspectMessage::SetMetadataInput {
            key: input,
            value: event.value.to_string(),
        }));
    })
    .on_cx(move |_, _: &TextSubmitted, cx| {
        cx.dispatch_program_all(message(InspectMessage::SubmitMetadataInput(input)))
    });
    let add = widget(widgets::pill_button("添加", false))
        .prop::<bool, fields::button::disabled>(move || value.with(|value| value.trim().is_empty()))
        .key(format!("workspace-filter-{key}-add"))
        .on_cx(move |_, _: &Activate, cx| {
            cx.dispatch_program_all(message(InspectMessage::SubmitMetadataInput(input)))
        });
    widget(widgets::input_pill(false))
        .children((
            field,
            widget(widgets::pill_divider()).key(format!("workspace-filter-{key}-divider")),
            add,
        ))
        .key(format!("workspace-filter-{key}-field"))
        .into_any()
}

/// 评分：「全部」清掉最低评分，「N 星+」设成 N。芯片固定，选中态绑在最低评分上。
fn rating_group(min_rating: Signal<Option<f64>>) -> AnyView {
    let mut chips = vec![
        widget(widgets::chip("全部", None))
            .prop::<bool, fields::chip::selected>(move || min_rating.with(Option::is_none))
            .key("workspace-filter-rating-all")
            .on_cx(|_, _: &Activate, cx| {
                cx.dispatch_program_all(message(InspectMessage::SetMinimumRating(None)))
            })
            .into_any(),
    ];
    for rating in RATING_OPTIONS {
        let value = f64::from(rating);
        chips.push(
            widget(widgets::chip(&format!("{rating} 星+"), None))
                .prop::<bool, fields::chip::selected>(move || {
                    min_rating.with(|current| *current == Some(value))
                })
                .key(format!("workspace-filter-rating-{rating}"))
                .on_cx(move |_, _: &Activate, cx| {
                    cx.dispatch_program_all(message(InspectMessage::SetMinimumRating(Some(value))));
                })
                .into_any(),
        );
    }
    let row = widget(
        files_style::row(OPTION_GAP)
            .align(AlignSpec::Center)
            .wrap(true)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0))
            .grow(1.0)
            .shrink(1.0),
    )
    .children(chips)
    .key("workspace-filter-rating-options");
    group("评分", "评分筛选", "rating", row.into_any()).into_any()
}

/// 一个快捷方式芯片的身份：插件、标识和它带的全部条件。条件变了芯片重建，处理器带的值不会过期。
fn shortcut_key(
    shortcut: &SearchShortcut,
) -> (String, String, String, String, String, &'static str) {
    (
        shortcut.plugin_id.clone(),
        shortcut.id.clone(),
        shortcut.label.clone(),
        shortcut.metadata.clone(),
        shortcut.sort_field.clone(),
        shortcut.sort_direction.value(),
    )
}

/// 库类型：每个快捷方式一个芯片，点下去改写元数据和排序。芯片不显示选中态。
/// 没有匹配条目时整组不显示。
fn shortcut_group(shortcuts: Signal<Vec<SearchShortcut>>) -> AnyView {
    let chips = each(shortcuts, shortcut_key, |shortcut: SearchShortcut| {
        let metadata = shortcut.metadata.clone();
        let sort_field = shortcut.sort_field.clone();
        let sort_direction = shortcut.sort_direction;
        widget(widgets::chip(&shortcut.label, None))
            .key(format!(
                "workspace-filter-shortcut-{}-{}",
                key_part(&shortcut.plugin_id),
                key_part(&shortcut.id)
            ))
            .on_cx(move |_, _: &Activate, cx| {
                cx.dispatch_program_all(message(InspectMessage::ApplyShortcut {
                    metadata: metadata.clone(),
                    sort_field: sort_field.clone(),
                    sort_direction,
                }));
            })
            .into_any()
    })
    .horizontal(tiers::space_px(OPTION_GAP))
    .css(options_row_style())
    .key("workspace-filter-shortcut-options");
    group("库类型", "库类型筛选", "shortcut", chips.into_any())
        .visible(move || shortcuts.with(|shortcuts| !shortcuts.is_empty()))
        .into_any()
}

/// 高级区：自适应列网格，宽输入占两列；回车和「应用」都把草稿写进条件。
fn advanced_group(signals: FilterBarSignals) -> AnyView {
    let mut cells: Vec<AnyView> = Vec::new();
    for input in &ADVANCED_INPUTS {
        cells.push(advanced_input(input, signals.advanced(input.field)));
        if input.field == AdvancedField::SortField {
            cells.push(sort_direction_select(signals.sort_direction));
        }
    }
    cells.push(
        widget(widgets::bar_button("应用", false))
            .key("workspace-filter-apply")
            .on_cx(|_, _: &Activate, cx| {
                cx.dispatch_program_all(message(InspectMessage::ApplyAdvanced))
            })
            .into_any(),
    );
    let grid = widget(
        Stack::column(0.0)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0))
            .grow(1.0)
            .shrink(1.0)
            .with_layout(|layout| {
                layout.display = Some(DisplaySpec::Grid);
                layout.grid.columns_repeat = Some(
                    GridRepeatAuto {
                        kind: GridTrackListUnsupported::RepeatAutoFit,
                        tracks: vec![GridTrack::MinMax {
                            min_px: ADVANCED_MIN_COLUMN,
                            fr: 1.0,
                            max_px: None,
                        }],
                        ..GridRepeatAuto::default()
                    }
                    .into(),
                );
                tiers::row_gap(layout, OPTION_GAP);
                tiers::column_gap(layout, OPTION_GAP);
            }),
    )
    .children(cells)
    .key("workspace-filter-advanced-grid")
    .into_any();
    group("高级", "高级筛选", "advanced", grid).into_any()
}

/// 高级区的输入胶囊，输入框填满整个格子，受控于这个字段的草稿。
/// 不沿用颜色形状输入的 120px 列宽，否则占两列的宽输入也只用左边 120px、长占位被截断。
fn advanced_input(input: &AdvancedInput, draft: ModelField) -> AnyView {
    let field = input.field;
    let pill = widgets::input_pill(true).with_layout(|layout| {
        if input.wide {
            layout.grid.placement.column_start = GridLine::Span(2);
        }
    });
    widget(pill)
        .children((widget(widgets::pill_input(
            &draft.signal().get_untracked(),
            input.placeholder,
            input.name,
            None,
        ))
        .model(draft.signal())
        .key(format!("workspace-filter-advanced-{}-input", input.key))
        .on_cx(move |_, event: &TextChanged, cx| {
            cx.dispatch_program_all(message(InspectMessage::SetAdvanced {
                field,
                value: event.value.to_string(),
            }));
        })
        .on_cx(|_, _: &TextSubmitted, cx| {
            cx.dispatch_program_all(message(InspectMessage::ApplyAdvanced))
        }),))
        .key(format!("workspace-filter-advanced-{}", input.key))
        .into_any()
}

/// 排序方向下拉：升序、降序。选中只改草稿，「应用」后才生效。没有可见标题，读屏名称写「排序方向」。
fn sort_direction_select(direction: Signal<SortDirection>) -> AnyView {
    let options = [SortDirection::Asc, SortDirection::Desc]
        .into_iter()
        .map(|item| SelectOption::new(item.value(), item.label()))
        .collect::<Vec<_>>();
    let mut select = Select::new(Some(direction.get_untracked().value()))
        .options(options)
        .label("排序方向");
    select.style.set_background(None);
    select.style.set_border(None);
    select.style.set_radius(None);
    select.style.set_control_height(None);
    select.style.set_control_padding_x(None);
    select.style.interaction.hovered = Default::default();
    select.style.interaction.focused = Default::default();
    {
        let layout = Arc::make_mut(&mut select.style.layout);
        layout.height = Some(LengthSpec::Px(CONTROL_HEIGHT - tiers::hairline_px() * 2.0));
        layout.min_height = Some(LengthSpec::Px(0.0));
        layout.width = Some(LengthSpec::Fill);
        layout.min_width = Some(LengthSpec::Px(0.0));
        tiers::padding(layout, &Edge::X, SpacingStep::Md);
        layout.border_width = Some(0.0);
        layout.theme.border_width = None;
        crate::theme_map::control_weight(layout, TextWeight::Regular);
        layout.flex_grow = Some(1.0);
    }
    widget(widgets::input_pill(true))
        .children((widget(select)
            .prop::<Option<Arc<str>>, fields::select::value>(move || {
                Some(Arc::from(direction.with(|direction| direction.value())))
            })
            .key("workspace-filter-sort-direction")
            .on_cx(|_, event: &SelectChanged, cx| {
                cx.dispatch_program_all(message(InspectMessage::SetSortDirection(
                    SortDirection::parse(&event.value),
                )));
            }),))
        .key("workspace-filter-sort-direction-field")
        .into_any()
}

pub(super) fn message(message: InspectMessage) -> ShellMessage {
    ShellMessage::Inspect(message)
}
