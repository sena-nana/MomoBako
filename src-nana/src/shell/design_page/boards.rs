//! 好几块画板铺开时，画在图下面的白纸，和图上面的名字、描边。
//!
//! 插件把所有画板画在一张透明底的图上，位置就是文件里的位置。这一层跟着图一起放大和移动，所以都按整张
//! 宽高的比例放。

use nana_ui::runtime::view::{AnyView, IntoView, dynamic, widget};
use nana_ui::runtime::{LengthSpec, NodeStyle, Stack};
use nana_ui_core::{PaintColor, PositionSpec};

use super::{design, spread_out};
use crate::backend::services::mutsuki_host::{DesignBoard, DesignFile};
use crate::shell::ShellViewModel;
use crate::shell::files_view::style;
use crate::shell::image_view::cover;
use crate::shell::inspect_view::image_stage::{CurrentRing, Picture};
use crate::theme_map::tiers::{self, Edge};

/// 名字离画板多高。
const NAME_GAP: f32 = 4.0;

/// 一块画板按整张宽高的比例放在哪：左、上、宽、高。
pub(super) fn place(design: &DesignFile, board: &DesignBoard) -> [f32; 4] {
    let (width, height) = (design.width.max(1) as f32, design.height.max(1) as f32);
    [
        board.x / width,
        board.y / height,
        board.width / width,
        board.height / height,
    ]
}

/// 要铺开的画板。没有好几块时是空的。
#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::shell) struct BoardsView {
    sheets: Vec<(String, [f32; 4])>,
    chosen: Option<usize>,
    /// 正只看一层：不垫白纸也不写名字，和单张一样。
    plain: bool,
}

impl BoardsView {
    pub(in crate::shell) fn project(model: &ShellViewModel) -> Self {
        let Some(design) = design(model).filter(|_| spread_out(model)) else {
            return Self::default();
        };
        let sheets = design
            .boards
            .iter()
            .map(|board| (board.name.clone(), place(design, board)));
        Self {
            sheets: sheets.collect(),
            chosen: model.designs.board,
            plain: model.designs.kept.is_some(),
        }
    }

    /// 舞台垫灰色。
    pub(in crate::shell) fn is_spread(&self) -> bool {
        !self.sheets.is_empty()
    }
}

/// 给舞台上的图垫上白纸，写上名字。小地图上只垫白纸。
pub(in crate::shell) fn over(
    boards: nana_ui::runtime::view::Signal<BoardsView>,
    picture: Picture,
) -> Picture {
    std::sync::Arc::new(move |key| {
        let names = key == "inspect-image";
        let below = dynamic(boards, |view: &BoardsView| {
            let sheets = view.sheets.iter().filter(|_| !view.plain);
            let sheets =
                sheets.map(|(_, at)| widget(at_place(at)).children((widget(paper()),)).into_any());
            widget(cover())
                .children(sheets.collect::<Vec<_>>())
                .into_any()
        });
        let above = dynamic(boards, move |view: &BoardsView| {
            let marks = view
                .sheets
                .iter()
                .enumerate()
                .filter(|_| names && !view.plain);
            let marks = marks.map(|(index, (name, at))| {
                widget(mark(at, view.chosen == Some(index)))
                    .children((widget(label())
                        .children((widget(style::small_muted(name.clone()).truncating()),)),))
                    .into_any()
            });
            widget(cover())
                .children(marks.collect::<Vec<_>>())
                .into_any()
        });
        widget(Stack::fill_column(0.0).with_layout(|layout| {
            layout.position = PositionSpec::Relative;
            layout.width = Some(LengthSpec::Percent(100.0));
            layout.height = Some(LengthSpec::Percent(100.0));
        }))
        .children((below, picture(key), above))
        .into_any()
    })
}

fn at_place(at: &[f32; 4]) -> Stack {
    let percent = |part: f32| Some(LengthSpec::Percent(part * 100.0));
    Stack::column(0.0).with_layout(|layout| {
        layout.position = PositionSpec::Absolute;
        layout.offset_left = percent(at[0]);
        layout.offset_top = percent(at[1]);
        layout.width = percent(at[2]);
        layout.height = percent(at[3]);
    })
}

/// 设计软件里画板都是白的，深色主题也一样。
///
/// 比画板四边各小一点：画板的边落在半个像素上时，不在深色底上露出一丝白。
fn paper() -> Stack {
    Stack::column(0.0).with_layout(|layout| {
        layout.position = PositionSpec::Absolute;
        for side in [
            &mut layout.offset_left,
            &mut layout.offset_top,
            &mut layout.offset_right,
            &mut layout.offset_bottom,
        ] {
            *side = Some(LengthSpec::Px(1.0));
        }
        layout.paint_colors.background = Some(PaintColor::srgb([1.0; 4]));
    })
}

fn mark(at: &[f32; 4], current: bool) -> Stack {
    let look: NodeStyle = at_place(at).painter(CurrentRing { current }).node_style();
    Stack::column(0.0).style(look)
}

/// 名字写在画板上面，不占画板里的地方。
fn label() -> Stack {
    Stack::column(0.0).with_layout(|layout| {
        layout.position = PositionSpec::Absolute;
        layout.offset_left = Some(LengthSpec::Px(0.0));
        layout.offset_bottom = Some(LengthSpec::Percent(100.0));
        layout.width = Some(LengthSpec::Percent(100.0));
        tiers::pad_edge_px(layout, Edge::Bottom, NAME_GAP);
    })
}
