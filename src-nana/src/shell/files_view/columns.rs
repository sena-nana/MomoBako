//! 列表模式的列：放得下哪几列、列头和每行的单元格。
//!
//! 资源库类型声明的字段排在前面（见 `shell/library_fields.rs`），后面是类型、大小、修改时间。
//! 列头和每行用同一套宽度和间距，所以上下对齐。点列头按那一列排，再点一次换方向。

use std::sync::Arc;

use nana_ui::icons_tabler::{SORT_ASCENDING, SORT_DESCENDING};
use nana_ui::runtime::view::{
    AnyView, IntoView, Signal, StorePath, computed, dynamic, fields, widget,
};
use nana_ui::runtime::{Activate, AlignSpec, LengthSpec, SemanticColorRole, Stack};
use nana_ui_core::{Icon, SpacingStep};

use super::super::field_bind::ButtonIcon;
use super::super::files::{FileContext, FileSort, FilesMessage, SortField};
use super::super::{ShellMessage, ShellViewModel};
use super::cards::{self, CardFace, CardItem};
use super::file_message;
use super::style::{self, ButtonLook, Inset};
use crate::theme_map::tiers::{self, Edge};

/// 列之间的间距档。
pub(super) const COLUMN_GAP_STEP: SpacingStep = SpacingStep::Xl;
/// 卡片左右内边距的档。
pub(super) const ROW_PAD_STEP: SpacingStep = SpacingStep::Lg;
/// 标题列至少留这么宽，放不下的列让出来。
const TITLE_MIN: f32 = 96.0;

/// 列表的一列，用排序的字段来说。标题列始终在，不在这里；没有自己一列的字段不会出现。
pub(super) type Column = SortField;

/// 列宽。
fn width(column: &Column) -> f32 {
    match column {
        SortField::Name
        | SortField::AddedAt
        | SortField::Rating
        | SortField::Path
        | SortField::Random
        | SortField::Manual => 0.0,
        SortField::Metadata(_) => 96.0,
        SortField::Extension => 44.0,
        SortField::SizeBytes => 64.0,
        SortField::ModifiedAt => 124.0,
    }
}

/// 按列表内容宽挑放得下的列。
///
/// 算法：减去卡片边框、内边距、缩略图和标题列的最小宽，剩下的宽度按「第一个字段、大小、修改时间、
/// 第二个字段、类型、其余字段」的先后分，放不下的跳过；最后按固定的左右次序排好。
pub(super) fn fit(library: &[String], list_width: f32) -> Arc<[Column]> {
    let field = |index: usize| library.get(index).cloned().map(SortField::Metadata);
    let gap = tiers::space_px(COLUMN_GAP_STEP);
    let mut room = list_width
        - tiers::hairline_px() * 2.0
        - tiers::space_px(ROW_PAD_STEP) * 2.0
        - cards::LIST_BOX.preview_width
        - gap
        - TITLE_MIN;
    let mut taken = Vec::new();
    let wanted = [
        field(0),
        Some(SortField::SizeBytes),
        Some(SortField::ModifiedAt),
        field(1),
        Some(SortField::Extension),
    ]
    .into_iter()
    .chain((2..library.len()).map(field))
    .flatten();
    for column in wanted {
        let cost = width(&column) + gap;
        if cost <= room {
            room -= cost;
            taken.push(column);
        }
    }
    library
        .iter()
        .cloned()
        .map(SortField::Metadata)
        .chain([
            SortField::Extension,
            SortField::SizeBytes,
            SortField::ModifiedAt,
        ])
        .filter(|column| taken.contains(column))
        .collect()
}

/// 列头的样子。没有列表可看时不显示。
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct HeaderLook {
    pub shown: bool,
    pub columns: Arc<[Column]>,
    sort: FileSort,
    /// 分类视图有自己的顺序，列头只写名字，不能点。
    sortable: bool,
}

impl HeaderLook {
    pub(super) fn of(
        model: &ShellViewModel,
        ctx: &FileContext,
        shown: bool,
        columns: Arc<[Column]>,
    ) -> Self {
        Self {
            shown,
            columns,
            sort: super::toolbar::sort(model),
            sortable: model.view_sorting().map_or_else(
                || model.files.can_sort(ctx),
                |(_, fields)| !fields.is_empty(),
            ),
        }
    }
}

/// 列头：空出缩略图的位置，标题列撑开，后面每列和下面的单元格对齐。
pub(super) fn header(look: Signal<HeaderLook>, padding: SpacingStep) -> AnyView {
    let columns = computed(move || look.with(|look| look.columns.clone()));
    let cells = dynamic(columns, move |columns: &Arc<[Column]>| {
        let mut cells = vec![
            widget(style::fixed(
                Stack::column(0.0),
                cards::LIST_BOX.preview_width,
                1.0,
            ))
            .into_any(),
            widget(title_column().align(AlignSpec::Start))
                .children((header_cell(look, SortField::Name),))
                .into_any(),
        ];
        cells.extend(columns.iter().map(|column| {
            widget(cell_frame(column))
                .children((header_cell(look, column.clone()),))
                .into_any()
        }));
        widget(
            style::row(COLUMN_GAP_STEP)
                .align(AlignSpec::Center)
                .width(LengthSpec::Fill)
                .min_width(LengthSpec::Px(0.0)),
        )
        .children(cells)
        .into_any()
    });
    widget(
        Stack::column(0.0)
            .grow(0.0)
            .shrink(0.0)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0))
            .with_layout(move |layout| {
                // 和卡片内容对齐：列表内边距、卡片内边距，再加一根卡片边框。
                let mut inset = tiers::space_expr(padding);
                inset.terms.extend(tiers::space_expr(ROW_PAD_STEP).terms);
                inset.terms.extend(tiers::hairline_expr(1.0).terms);
                tiers::padding_by(layout, &Edge::X, inset);
                tiers::padding(layout, &[Edge::Top], SpacingStep::Lg);
            }),
    )
    .visible(move || look.with(|look| look.shown))
    .children((cells,))
    .key("file-list-header")
    .into_any()
}

/// 一个列头：文字，正按着它排时前面画方向。
fn header_cell(look: Signal<HeaderLook>, column: Column) -> AnyView {
    let direction = {
        let column = column.clone();
        move || -> Option<Icon> {
            look.with(|look| {
                (look.sortable && look.sort.field == column).then_some(if look.sort.descending {
                    SORT_DESCENDING
                } else {
                    SORT_ASCENDING
                })
            })
        }
    };
    let key = format!("file-list-header-{}", style::key_part(&column.value()));
    widget(style::styled_button(
        column.label(),
        None,
        ButtonLook {
            padding_x: Inset::None,
            hover: None,
            icon_size: 12.0,
            ..ButtonLook::QUIET
        },
    ))
    .prop::<Option<Icon>, ButtonIcon>(direction)
    .prop::<bool, fields::button::disabled>(move || look.with(|look| !look.sortable))
    .key(key)
    .on_cx(move |_, _: &Activate, cx| {
        let sort = look.with_untracked(|look| look.sort.toggled(column.clone()));
        cx.dispatch_program_all::<ShellMessage>(file_message(FilesMessage::SetSort(sort)));
    })
    .into_any()
}

/// 标题列：撑满剩下的宽度，窄了可以收。
pub(super) fn title_column() -> Stack {
    style::column(SpacingStep::Xs)
        .grow(1.0)
        .shrink(1.0)
        .min_width(LengthSpec::Px(0.0))
        .width(LengthSpec::Px(0.0))
        .with_layout(|layout| layout.flex_basis = Some(LengthSpec::Px(0.0)))
}

/// 定宽的一格。
fn cell_frame(column: &Column) -> Stack {
    Stack::row(0.0)
        .align(AlignSpec::Center)
        .width(LengthSpec::Px(width(column)))
        .min_width(LengthSpec::Px(0.0))
        .grow(0.0)
        .shrink(0.0)
}

/// 一行里的单元格，跟着卡片仓里的那一张变。放不下的字用省略号截断。
pub(super) fn cells(
    columns: &[Column],
    item: CardItem,
    current: &CardFace,
    key: &str,
) -> Vec<AnyView> {
    columns
        .iter()
        .map(|column| {
            let bound = column.clone();
            let mut text = style::small_muted(current.column_text(column)).truncating();
            if matches!(column, SortField::Metadata(_)) {
                text.style.set_foreground(Some(SemanticColorRole::Text));
            }
            let layout = Arc::make_mut(&mut text.style.layout);
            layout.min_width = Some(LengthSpec::Px(0.0));
            layout.width = Some(LengthSpec::Fill);
            widget(cell_frame(column))
                .children((widget(text)
                    .prop::<String, fields::text::value>(move || {
                        item.try_with(|card| card.face.column_text(&bound))
                            .unwrap_or_default()
                    })
                    .key(format!("{key}-{}", style::key_part(&column.value()))),))
                .into_any()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(library: &[&str], width: f32) -> Vec<String> {
        let library = library
            .iter()
            .map(|key| key.to_string())
            .collect::<Vec<_>>();
        fit(&library, width).iter().map(SortField::value).collect()
    }

    /// 宽的时候全在，窄了先让次要的列，第一个字段和大小留到最后。
    #[test]
    fn columns_give_way_when_the_list_narrows() {
        let library = ["artist", "album", "trackNumber"];
        assert_eq!(
            names(&library, 1000.0),
            [
                "metadata.artist",
                "metadata.album",
                "metadata.trackNumber",
                "extension",
                "sizeBytes",
                "modifiedAt"
            ]
        );
        assert_eq!(
            names(&library, 514.0),
            ["metadata.artist", "sizeBytes", "modifiedAt"]
        );
        assert_eq!(names(&library, 274.0), ["sizeBytes"]);
        assert_eq!(names(&library, 120.0), [""; 0]);
        assert_eq!(names(&[], 514.0), ["extension", "sizeBytes", "modifiedAt"]);
    }
}
