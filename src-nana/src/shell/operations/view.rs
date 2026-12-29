//! 「最近做过的事」路由（常驻）：做过的事一行一件，新的在上面，每件能单独撤销。
//!
//! 一行是时间、最多三张叠着的缩略图（没有图的写成图标）、一句话和右边的「撤销」。一句话下面的灰字是补充；
//! 刚撤过、有几项没退回的，逐项列在那一行里。状态和动作在 `operations.rs`。

use nana_ui::icons_tabler::{
    ALERT_CIRCLE, ARROWS_SORT, COPY, COPY_CHECK, DOWNLOAD, FILE_PLUS, FOLDER_SYMLINK, NOTE, PENCIL,
    PUZZLE, RELOAD, RESTORE, STACK_2, TAG, TAGS, TEMPLATE, TRASH,
};
use nana_ui::runtime::view::{
    AnyView, Computed, IntoView, Signal, callout, computed, css, each, fields, signal, widget,
};
use nana_ui::runtime::{
    Activate, AlignSpec, EmptyState, IconGlyph, LengthSpec, RadiusTier, ScrollAxes, ScrollView,
    SemanticColorRole, Spinner, Stack,
};
use nana_ui_core::{Icon, SpacingStep, StatusTone, TextWeight};

use super::super::ShellViewModel;
use super::super::files::local_time;
use super::super::files_view::style::{self, ButtonLook};
use super::super::files_view::{PreviewLook, thumbnail_box};
use super::super::player_view::key_part;
use super::super::route_home::home_page;
use super::{OperationMessage, operation_message};
use crate::backend::services::repository::{OperationKind, OperationSummary};
use crate::theme_map::tiers::{self, Edge};

/// 列表最宽多少，再宽「撤销」离那句话太远。
const WIDTH: f32 = 980.0;
/// 一行最少多高，和各列的宽度。画板给的尺寸，主题没有对应的档。
const ROW: f32 = 68.0;
const TIME: f32 = 52.0;
const PICTURES: f32 = 112.0;
/// 缩略图边长，后一张往左叠进去多少。
const PICTURE: f32 = 44.0;
const OVERLAP: f32 = 14.0;
/// 每张四周的白边是几根发丝边宽。
const RING: f32 = 2.0;
/// 没有图时图标的大小。
const ICON: f32 = 20.0;
/// 标题和文件页一样，26px，行高 34px。
const TITLE: (f32, f32) = (26.0, 34.0);

/// 一行要显示的东西。
#[derive(Clone, Debug, PartialEq)]
struct OperationRow {
    id: String,
    time: String,
    looks: Vec<PreviewLook>,
    icon: Icon,
    summary: String,
    /// 灰字：补充说明，然后是没退回的逐项。
    notes: Vec<String>,
    can_undo: bool,
}

impl OperationRow {
    fn project(model: &ShellViewModel, entry: &OperationSummary, now: i64) -> Self {
        let looks = entry
            .samples
            .iter()
            .filter_map(|sample| sample.thumbnail_path.clone())
            .map(|path| PreviewLook {
                texture: Some(path.clone()).filter(|path| model.files.cover_ready(path)),
                slot: Some(path),
                ..PreviewLook::default()
            })
            .collect();
        let failures = model.operations.failures.iter();
        let failures = failures
            .filter(|(operation_id, _)| *operation_id == entry.operation_id)
            .flat_map(|(_, failures)| failures)
            .map(|failure| format!("{}：{}", failure.path, failure.error));
        Self {
            id: entry.operation_id.clone(),
            time: local_time::format_brief(&entry.created_at, now).unwrap_or_default(),
            looks,
            icon: icon(entry.kind),
            summary: entry.summary.clone(),
            notes: entry.note.iter().cloned().chain(failures).collect(),
            can_undo: entry.can_undo,
        }
    }
}

/// 一类事的图标。
fn icon(kind: OperationKind) -> Icon {
    match kind {
        OperationKind::Move => FOLDER_SYMLINK,
        OperationKind::Rename => PENCIL,
        OperationKind::Trash => TRASH,
        OperationKind::Restore => RESTORE,
        OperationKind::Create => FILE_PLUS,
        OperationKind::Import => DOWNLOAD,
        OperationKind::Copy => COPY,
        OperationKind::Metadata => TAG,
        OperationKind::Organize => TEMPLATE,
        OperationKind::Plugin => PUZZLE,
        OperationKind::Collection => STACK_2,
        OperationKind::Arrange => ARROWS_SORT,
        OperationKind::FolderInfo => NOTE,
        OperationKind::Tag => TAGS,
        OperationKind::Duplicate => COPY_CHECK,
    }
}

/// 整页的投影。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct OperationsView {
    rows: Vec<OperationRow>,
    /// 读取失败的原因；空时不显示。
    error: String,
    /// 正在读，而且还没有东西可列。
    loading: bool,
    /// 正在撤或正在改文件，先不让点。
    busy: bool,
}

impl OperationsView {
    pub(super) fn project(model: &ShellViewModel) -> Self {
        let state = &model.operations;
        let now = state.now();
        let entries = state.entries.iter();
        Self {
            rows: entries
                .map(|entry| OperationRow::project(model, entry, now))
                .collect(),
            error: state.error.clone(),
            loading: state.loading && state.entries.is_empty(),
            busy: !state.idle() || model.files.mutating || model.files.batch_busy(),
        }
    }

    /// 一行的灰字。
    #[cfg(test)]
    pub(super) fn notes(&self, operation_id: &str) -> &[String] {
        let row = self.rows.iter().find(|row| row.id == operation_id);
        &row.expect("这一行").notes
    }

    fn empty(&self) -> bool {
        self.rows.is_empty() && !self.loading && self.error.is_empty()
    }
}

/// 路由的常驻信号。
#[derive(Clone, Copy)]
pub(crate) struct OperationSignals {
    view: Signal<OperationsView>,
}

impl OperationSignals {
    pub(crate) fn new(model: &ShellViewModel) -> Self {
        Self {
            view: signal(OperationsView::project(model)),
        }
    }

    pub(crate) fn write(&self, model: &ShellViewModel) {
        self.view.try_set_if_changed(OperationsView::project(model));
    }
}

/// 路由的分支：标题不动，列表自己滚。
pub(in crate::shell) fn view(signals: OperationSignals) -> AnyView {
    let view = signals.view;
    let rows = each(
        computed(move || {
            view.with(|view| {
                view.rows
                    .iter()
                    .map(|row| row.id.clone())
                    .collect::<Vec<_>>()
            })
        }),
        String::clone,
        move |id: String| row_view(view, id),
    )
    .css(css! { gap: 0; })
    .key("operation-rows");
    let body = widget(ScrollView::new(ScrollAxes::Vertical).with_layout(|layout| {
        layout.flex_grow = Some(1.0);
        layout.flex_shrink = Some(1.0);
        layout.flex_basis = Some(LengthSpec::Px(0.0));
        layout.min_height = Some(LengthSpec::Px(0.0));
    }))
    .children((widget(style::column(SpacingStep::Xl))
        .children((loading(view), empty(view), rows))
        .key("operation-content"),))
    .key("operation-scroll");
    home_page(
        widget(
            tiers::pad_xy(
                Stack::fill_column(0.0).gap_theme(SpacingStep::Page),
                SpacingStep::Md,
                SpacingStep::Sm,
            )
            .min_height(LengthSpec::Px(0.0)),
        )
        .children((header(), error_line(view), body))
        .key("operation-panel")
        .into_any(),
    )
}

/// 标题和一句说明。
fn header() -> AnyView {
    widget(style::column(SpacingStep::Xs).shrink(0.0))
        .children((
            widget(style::text(
                "最近做过的事",
                TITLE.0,
                TextWeight::Bold,
                SemanticColorRole::Text,
                TITLE.1,
            ))
            .key("operation-title"),
            widget(style::wrapping(style::text(
                "Ctrl+Z 只撤你自己刚做的。别的程序收进来的在这里撤，后来又改过的会跳过并告诉你。",
                14.0,
                TextWeight::Regular,
                SemanticColorRole::Muted,
                14.0 * style::LINE_BODY,
            )))
            .key("operation-about"),
        ))
        .key("operation-header")
        .into_any()
}

/// 读取失败：写原因，后面给「重试」。已经列着的留着。
fn error_line(view: Signal<OperationsView>) -> AnyView {
    let retry = widget(style::styled_button(
        "重试",
        Some(RELOAD),
        ButtonLook::QUIET,
    ))
    .key("operation-retry")
    .on_cx(|_, _: &Activate, cx| {
        cx.dispatch_program_all(operation_message(OperationMessage::Reload));
    });
    widget(Stack::column(0.0).width(LengthSpec::Fill).shrink(0.0))
        .visible(move || view.with(|view| !view.error.is_empty()))
        .children((callout(ALERT_CIRCLE, StatusTone::Danger, move || {
            view.with(|view| format!("读不出最近做过的事：{}", view.error))
        })
        .trailing(retry),))
        .key("operation-error")
        .into_any()
}

/// 第一次读取当中的提示。
fn loading(view: Signal<OperationsView>) -> AnyView {
    let loading = move || view.with(|view| view.loading);
    widget(style::row(SpacingStep::Md).align(AlignSpec::Center))
        .visible(loading)
        .children((widget(Spinner::new("正在读取").size(16.0)).visible(loading),))
        .key("operation-loading")
        .into_any()
}

fn empty(view: Signal<OperationsView>) -> AnyView {
    widget(EmptyState::new("还没有能撤销的事"))
        .visible(move || view.with(OperationsView::empty))
        .key("operation-empty")
        .into_any()
}

/// 一行。行按编号做键，撤完以后灰字和按钮原地换，不重建。
fn row_view(view: Signal<OperationsView>, id: String) -> AnyView {
    let key = key_part(&id);
    let row =
        computed(move || view.with(|view| view.rows.iter().find(|row| row.id == id).cloned()));
    let read = move |pick: fn(&OperationRow) -> String| {
        move || row.with(|row| row.as_ref().map(pick).unwrap_or_default())
    };
    let time = widget(column_of(TIME)).children((widget(style::text(
        "",
        13.0,
        TextWeight::Regular,
        SemanticColorRole::Muted,
        13.0 * style::LINE_BODY,
    ))
    .prop::<String, fields::text::value>(read(|row| row.time.clone())),));
    let icon = view.with_untracked(|view| {
        let row = view.rows.iter().find(|row| key_part(&row.id) == key);
        row.map(|row| row.icon)
    });
    let pictures = pictures(row, icon, &key);
    let summary = widget(style::wrapping(style::text(
        "",
        15.0,
        TextWeight::Regular,
        SemanticColorRole::Text,
        15.0 * style::LINE_BODY,
    )))
    .prop::<String, fields::text::value>(read(|row| row.summary.clone()))
    .key(format!("operation-summary-{key}"));
    let notes = each(
        computed(move || {
            row.with(|row| {
                let notes = row.iter().flat_map(|row| &row.notes);
                notes.cloned().enumerate().collect::<Vec<_>>()
            })
        }),
        Clone::clone,
        |(_, note): (usize, String)| {
            widget(style::wrapping(style::text(
                &note,
                13.0,
                TextWeight::Regular,
                SemanticColorRole::Muted,
                13.0 * style::LINE_BODY,
            )))
            .into_any()
        },
    )
    .css(css! { gap: 0; })
    .key(format!("operation-notes-{key}"));
    let words = widget(
        Stack::column(0.0)
            .min_width(LengthSpec::Px(0.0))
            .grow(1.0)
            .shrink(1.0),
    )
    .children((summary, notes));
    let undo = style::text_action(
        format!("operation-undo-{key}"),
        || "撤销".to_string(),
        SemanticColorRole::Accent,
        move || {
            let can_undo = row.with(|row| row.as_ref().is_some_and(|row| row.can_undo));
            can_undo.then(|| view.with(|view| !view.busy))
        },
        move || {
            row.with(|row| {
                let row = row.as_ref()?;
                Some(operation_message(OperationMessage::UndoOne(row.id.clone())))
            })
        },
    );
    let line = Stack::row(0.0)
        .gap_theme(SpacingStep::PageTight)
        .align(AlignSpec::Center)
        .width(LengthSpec::Fill)
        .min_height(LengthSpec::Px(ROW))
        .shrink(0.0)
        .with_layout(|layout| layout.max_width = Some(LengthSpec::Px(WIDTH)));
    widget(style::bottom_rule(tiers::pad(
        line,
        &Edge::Y,
        SpacingStep::Xl,
    )))
    .children((time, pictures, words, undo))
    .key(format!("operation-row-{key}"))
    .into_any()
}

/// 定宽的一列。
fn column_of(width: f32) -> Stack {
    Stack::row(0.0)
        .align(AlignSpec::Center)
        .width(LengthSpec::Px(width))
        .min_width(LengthSpec::Px(width))
        .grow(0.0)
        .shrink(0.0)
}

/// 缩略图那一列：叠着的几张，没有图时写一个图标。图换了才重建那一张，纹理到了只换画面。
fn pictures(row: Computed<Option<OperationRow>>, icon: Option<Icon>, key: &str) -> AnyView {
    let slots = computed(move || {
        row.with(|row| {
            let looks = row.iter().flat_map(|row| &row.looks);
            looks
                .enumerate()
                .filter_map(|(index, look)| Some((index, look.slot.clone()?)))
                .collect::<Vec<_>>()
        })
    });
    let icon = icon.map(|icon| {
        widget(
            IconGlyph::new(icon)
                .size(ICON)
                .role(SemanticColorRole::Muted),
        )
        .visible(move || slots.with(Vec::is_empty))
    });
    let key = key.to_string();
    let stack = each(
        slots,
        Clone::clone,
        move |(index, slot): (usize, String)| {
            let look = move || {
                row.with(|row| {
                    let looks = row.as_ref().map(|row| &row.looks);
                    looks.and_then(|looks| looks.get(index).cloned())
                })
                .unwrap_or_default()
            };
            stacked_picture(look, index, &format!("operation-{key}-{index}-{slot}"))
        },
    )
    .container(widget(Stack::row(0.0)));
    widget(column_of(PICTURES))
        .children((icon, stack))
        .into_any()
}

/// 叠着的一张：四周一圈页面底色，压在前一张上面时分得开。
pub(in crate::shell) fn stacked_picture(
    look: impl Fn() -> PreviewLook + Clone + Send + 'static,
    index: usize,
    key: &str,
) -> AnyView {
    let edge = PICTURE + tiers::hairline_px() * RING * 2.0;
    let frame = style::fixed(Stack::column(0.0), edge, edge)
        .surface(SemanticColorRole::Background)
        .radius(RadiusTier::Md)
        .with_layout(|layout| {
            tiers::padding_by(layout, &Edge::ALL, tiers::hairline_expr(RING));
            // 白边往外让，图的左边还对齐那一列；后一张再叠进去一截。
            let back = match index {
                0 => tiers::hairline_expr(-RING),
                _ => tiers::hairline_expr(-2.0 * RING).offset(-OVERLAP),
            };
            tiers::margin_by(layout, &[Edge::Left], back);
        });
    widget(frame)
        .children((thumbnail_box(look, PICTURE, PICTURE, RadiusTier::Sm, key),))
        .into_any()
}
