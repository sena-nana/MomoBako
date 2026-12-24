//! 筛选栏里按取值筛选的几行：每个字段一行，取值带数量，一行放不下的先收着。

use nana_ui_core::SpacingStep;

use super::super::ShellViewModel;
use super::super::field_labels::{facet_label, facet_value_text};
use crate::backend::services::repository::{Facet, FacetFilter};
use crate::theme_map::tiers;

/// 字段名那一列的宽度：列宽不是间距，照写像素。
pub(crate) const FACET_CAPTION_WIDTH: f32 = 60.0;
/// 给「全部 N 个」留的宽度。
const MORE_WIDTH: f32 = 90.0;
/// 芯片里文字以外的宽度：左右内边距、数量前的空隙和芯片之间的间距。
const CHIP_CHROME: f32 = 32.0;

/// 按取值筛选的区域。
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct FacetPanel {
    pub rows: Vec<FacetRow>,
    /// 还没有结果、或者没有可选的取值时的一句话。
    pub note: String,
    pub error: String,
}

/// 一个字段。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct FacetRow {
    pub key: String,
    pub label: String,
    pub chips: Vec<FacetChip>,
    /// 已选的取值，小写。
    pub selected: Vec<String>,
    /// 行尾「全部 9 个」或「收起」，都放得下时为空。
    pub more: String,
}

/// 一个取值。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct FacetChip {
    pub value: String,
    pub text: String,
    /// 选着、但现在一个文件都对不上的取值没有数量。
    pub count: Option<usize>,
}

impl FacetPanel {
    pub(super) fn project(model: &ShellViewModel) -> Self {
        let inspect = &model.inspect;
        let state = &inspect.search_ui.filter;
        let facets = state.board.as_ref().map(|board| board.facets.as_slice());
        let budget = row_budget(model);
        let rows = facets
            .unwrap_or_default()
            .iter()
            .filter_map(|facet| {
                let chosen = inspect
                    .filters
                    .facets
                    .iter()
                    .find(|filter| filter.key == facet.key);
                FacetRow::of(facet, chosen, state.expanded.contains(&facet.key), budget)
            })
            .collect::<Vec<_>>();
        let note = if !rows.is_empty() || !state.error.is_empty() {
            ""
        } else if state.loading {
            "正在统计可选的取值…"
        } else if facets.is_some() {
            "这里没有可以按取值筛选的文件。"
        } else {
            ""
        };
        Self {
            rows,
            note: note.into(),
            error: if state.error.is_empty() {
                String::new()
            } else {
                format!("统计取值失败：{}", state.error)
            },
        }
    }
}

impl FacetRow {
    /// 没有取值的字段不占一行。
    ///
    /// 收着时从数量最多的取起，估算宽度放得下几个就显示几个，已选的不管排在哪都留着，随时能点掉。
    fn of(
        facet: &Facet,
        chosen: Option<&FacetFilter>,
        expanded: bool,
        budget: f32,
    ) -> Option<Self> {
        let selected = chosen
            .iter()
            .flat_map(|filter| &filter.values)
            .map(|value| value.to_lowercase())
            .collect::<Vec<_>>();
        let mut chips = facet
            .values
            .iter()
            .map(|value| FacetChip {
                text: facet_value_text(&facet.key, &value.value),
                value: value.value.clone(),
                count: Some(value.count),
            })
            .collect::<Vec<_>>();
        for value in chosen.iter().flat_map(|filter| &filter.values) {
            let lower = value.to_lowercase();
            if !chips.iter().any(|chip| chip.value.to_lowercase() == lower) {
                chips.push(FacetChip {
                    text: facet_value_text(&facet.key, value),
                    value: value.clone(),
                    count: None,
                });
            }
        }
        if chips.is_empty() {
            return None;
        }
        let whole = chips.iter().map(chip_width).sum::<f32>();
        let mut more = String::new();
        if whole > budget {
            if expanded {
                more = "收起".into();
            } else {
                let mut left = budget - MORE_WIDTH;
                let mut fitting = true;
                let mut first = true;
                chips.retain(|chip| {
                    left -= chip_width(chip);
                    fitting &= first || left >= 0.0;
                    first = false;
                    fitting || selected.contains(&chip.value.to_lowercase())
                });
                more = if facet.distinct > facet.values.len() {
                    format!("前 {} 个", facet.values.len())
                } else {
                    format!("全部 {} 个", facet.distinct)
                };
            }
        }
        Some(Self {
            label: facet_label(&facet.key).to_string(),
            key: facet.key.clone(),
            chips,
            selected,
            more,
        })
    }
}

/// 芯片区一行有多宽：窗口宽减去侧栏、主区和筛选栏的内边距、字段名那一列。
fn row_budget(model: &ShellViewModel) -> f32 {
    let workspace = &model.workspace;
    let sidebar = if workspace.sidebar_collapsed {
        0.0
    } else {
        workspace.sidebar_width
    };
    let padding =
        tiers::space_px(SpacingStep::Page) * 2.0 + tiers::space_px(SpacingStep::Xxl) * 2.0;
    (model.viewport_width
        - sidebar
        - padding
        - FACET_CAPTION_WIDTH
        - tiers::space_px(SpacingStep::Md))
    .max(MORE_WIDTH)
}

/// 估算芯片宽：汉字一个 14，其余一个 8，偏宽一点，免得最后一个折到第二行。
fn chip_width(chip: &FacetChip) -> f32 {
    let text = |text: &str| {
        text.chars()
            .map(|ch| if ch.is_ascii() { 8.0 } else { 14.0 })
            .sum::<f32>()
    };
    CHIP_CHROME + text(&chip.text) + chip.count.map_or(0.0, |count| text(&count.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::services::repository::FacetValue;

    fn facet(values: &[(&str, usize)]) -> Facet {
        Facet {
            key: "artist".into(),
            values: values
                .iter()
                .map(|(value, count)| FacetValue {
                    value: (*value).into(),
                    count: *count,
                })
                .collect(),
            distinct: values.len(),
            missing: 0,
        }
    }

    fn texts(row: &FacetRow) -> Vec<&str> {
        row.chips.iter().map(|chip| chip.text.as_str()).collect()
    }

    /// 放不下时收着，已选的留着；展开以后全部显示。
    #[test]
    fn long_rows_fold_but_keep_the_selection() {
        let facet = facet(&[
            ("林间", 10),
            ("北纬", 7),
            ("山谷合唱团", 4),
            ("多位艺术家", 2),
        ]);
        let wide = FacetRow::of(&facet, None, false, 900.0).unwrap();
        assert_eq!((wide.chips.len(), wide.more.as_str()), (4, ""));
        assert_eq!(wide.label, "艺术家");
        let chosen = FacetFilter {
            key: "artist".into(),
            values: vec!["多位艺术家".into()],
        };
        let narrow = FacetRow::of(&facet, Some(&chosen), false, 260.0).unwrap();
        assert_eq!(texts(&narrow), ["林间", "北纬", "多位艺术家"]);
        assert_eq!(narrow.more, "全部 4 个");
        let open = FacetRow::of(&facet, Some(&chosen), true, 260.0).unwrap();
        assert_eq!((open.chips.len(), open.more.as_str()), (4, "收起"));
    }

    /// 已选的取值一个文件都对不上了也有芯片，能点掉；字段一个取值都没有时不占一行。
    #[test]
    fn a_selected_value_without_files_can_still_be_removed() {
        let chosen = FacetFilter {
            key: "artist".into(),
            values: vec!["旧名".into()],
        };
        let row = FacetRow::of(&facet(&[]), Some(&chosen), false, 900.0).unwrap();
        assert_eq!(row.chips[0].count, None);
        assert!(FacetRow::of(&facet(&[]), None, false, 900.0).is_none());
    }
}
