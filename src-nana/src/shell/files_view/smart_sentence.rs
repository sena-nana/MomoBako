//! 智能文件夹收什么，写成标题下面的一段话：「收下 5 MB 以上 的 竖图，但不要 标了 已用过 的，再加一条。」
//!
//! 每条条件是一个能点的词，点了在下面改（`conditions/editor_view.rs`），改了马上存。句子怎么切在
//! `conditions/sentence.rs`。沿不沿用上一级的条件也写在这段话里。
//!
//! 词按它在句子里的位置做键，字按信号绑定：改一条条件的值，词和开着的浮层都不重建。

use nana_ui::runtime::view::{
    AnyView, IntoView, Signal, css, each, fields as node_fields, signal, widget,
};
use nana_ui::runtime::{
    ActionMenu, ActionMenuItem, Activate, LengthSpec, PopoverAlignment, RadiusTier,
    SemanticColorRole,
};
use nana_ui_core::SpacingStep;

use super::super::admin::style::key_part;
use super::super::conditions::editor::{self, EditorMessage, Place};
use super::super::conditions::editor_state::{EditorSignals, EditorView};
use super::super::conditions::fields::{self, FieldOption};
use super::super::conditions::sentence::{Piece, pieces};
use super::super::conditions::words::Words;
use super::super::conditions::{Path, editor_view};
use super::super::sidebar::{SidebarMessage, SidebarSmartFolder};
use super::super::workspace::WorkspacePanel;
use super::super::{ShellMessage, ShellViewModel};
use super::style;
use super::words::{self, row, trigger_style};
use crate::theme_map::tiers::{self, Edge};

const LOOK: words::Words = words::Words::PAGE;
/// 最宽这么多，再宽一行太长不好读。
const WIDTH: f32 = 900.0;

/// 沿不沿用上一级条件的一句和点了怎么改。
#[derive(Clone, Debug, Default, PartialEq)]
struct Inherit {
    text: String,
    action: &'static str,
    /// 点了变成沿用还是不沿用。
    next: bool,
}

/// 句子里的一段：哪个智能文件夹的、第几段、写什么。换到别的文件夹时整段换新。
type Slot = (String, usize, Piece);

/// 这段话的常驻信号。
#[derive(Clone, Copy)]
pub(super) struct SmartSignals {
    /// 正在看的智能文件夹，没有时不占位。
    id: Signal<Option<String>>,
    pieces: Signal<Vec<Slot>>,
    inherit: Signal<Option<Inherit>>,
    options: Signal<Vec<FieldOption>>,
    editor: EditorSignals,
}

impl SmartSignals {
    pub(super) fn new(model: &ShellViewModel) -> Self {
        let view = SmartView::of(model);
        Self {
            id: signal(view.id),
            pieces: signal(view.pieces),
            inherit: signal(view.inherit),
            options: signal(view.options),
            editor: EditorSignals::new(EditorView::project(model, in_smart)),
        }
    }

    /// 写入投影，只写变了的。
    pub(super) fn write(&self, model: &ShellViewModel) {
        let view = SmartView::of(model);
        self.editor.write(EditorView::project(model, in_smart));
        self.id.try_set_if_changed(view.id);
        self.pieces.try_set_if_changed(view.pieces);
        self.inherit.try_set_if_changed(view.inherit);
        self.options.try_set_if_changed(view.options);
    }
}

/// 这段话要写的东西。没有打开智能文件夹时全是空的。
#[derive(Default)]
struct SmartView {
    id: Option<String>,
    pieces: Vec<Slot>,
    inherit: Option<Inherit>,
    options: Vec<FieldOption>,
}

impl SmartView {
    fn of(model: &ShellViewModel) -> Self {
        let Some(folder) = shown(model) else {
            return Self::default();
        };
        Self {
            id: Some(folder.id.clone()),
            pieces: slots(model, folder),
            inherit: inherit(model, folder),
            options: fields::options(model),
        }
    }
}

fn in_smart(place: &Place) -> bool {
    matches!(place, Place::Smart(_))
}

/// 正在看的智能文件夹。按条件看的临时结果不算。
pub(super) fn shown(model: &ShellViewModel) -> Option<&SidebarSmartFolder> {
    let id = model.sidebar.active_smart_folder_id.as_deref()?;
    let open = model.workspace.panel == WorkspacePanel::SmartFolder;
    model.sidebar.smart_folder(id).filter(|_| open)
}

fn slots(model: &ShellViewModel, folder: &SidebarSmartFolder) -> Vec<Slot> {
    let items = editor::items(model, &Place::Smart(folder.id.clone()));
    pieces(&items, &Words::of(model))
        .into_iter()
        .enumerate()
        .map(|(index, piece)| (folder.id.clone(), index, piece))
        .collect()
}

/// 有上一级时说沿不沿用它的条件；上一级什么也没限制时不说。
fn inherit(model: &ShellViewModel, folder: &SidebarSmartFolder) -> Option<Inherit> {
    let parent = model.sidebar.smart_folder(folder.parent_id.as_deref()?)?;
    let name = &parent.name;
    if folder.inherits {
        return (!parent.query.condition.is_empty()).then(|| Inherit {
            text: format!("上一级「{name}」的条件也算，"),
            action: "改成不算",
            next: false,
        });
    }
    Some(Inherit {
        text: if folder.detached_by_upgrade {
            format!("升级时为了结果不变，上一级「{name}」的条件已经写进这里，以后各改各的，")
        } else {
            format!("上一级「{name}」的条件不算，")
        },
        action: "改成也算",
        next: true,
    })
}

/// 标题下面的这段话。
pub(super) fn smart_sentence(signals: SmartSignals) -> AnyView {
    let SmartSignals {
        id,
        pieces,
        inherit,
        options,
        ..
    } = signals;
    let key = |(id, index, piece): &Slot| (id.clone(), *index, outline(piece));
    let said = each(pieces, key, move |(id, _, piece): Slot| {
        render(&id, piece, signals)
    })
    .horizontal(0.0)
    .css(css! { flex-wrap: wrap; align-items: center; })
    .key("smart-sentence-pieces");
    let fields = each(options, FieldOption::clone, move |option| {
        let FieldOption { field, label } = option;
        widget(ActionMenuItem::new(label))
            .key(format!("smart-add-{}", key_part(&field)))
            .on_cx(move |_, _: &Activate, cx| {
                if let Some(id) = id.get_untracked() {
                    cx.dispatch_program_all(editor::message(EditorMessage::Add {
                        place: Place::Smart(id),
                        field: field.clone(),
                    }));
                }
            })
            .into_any()
    });
    let mut add = ActionMenu::new()
        .trigger("再加一条条件")
        .bare_trigger(true)
        .width(180.0)
        .trigger_style(trigger_style());
    add.popover.alignment = PopoverAlignment::Start;
    let add = widget(add)
        .trigger(LOOK.word(|| "再加一条".into(), || false))
        .children((fields,))
        .key("smart-add");
    let inherit = widget(row())
        .visible(move || inherit.with(Option::is_some))
        .children((
            widget(LOOK.plain("")).prop::<String, node_fields::text::value>(move || {
                inherit.with(|view| {
                    view.as_ref()
                        .map(|view| view.text.clone())
                        .unwrap_or_default()
                })
            }),
            style::text_action(
                "smart-inherit",
                move || {
                    inherit
                        .with(|view| view.as_ref().map(|view| view.action).unwrap_or_default())
                        .into()
                },
                SemanticColorRole::Accent,
                || Some(true),
                move || {
                    let inherits =
                        inherit.with_untracked(|view| view.as_ref().map(|view| view.next))?;
                    Some(ShellMessage::Sidebar(SidebarMessage::SetSmartInherits {
                        id: id.get_untracked()?,
                        inherits,
                    }))
                },
            ),
            widget(LOOK.plain("。")),
        ))
        .key("smart-inherit-row");
    widget(row().with_layout(|layout| layout.max_width = Some(LengthSpec::Px(WIDTH))))
        .visible(move || id.with(Option::is_some))
        .children((
            said,
            widget(LOOK.plain("，")),
            add,
            widget(LOOK.plain("。")),
            inherit,
        ))
        .key("smart-sentence")
        .into_any()
}

/// 去掉字只留骨架，值变了键不变。
fn outline(piece: &Piece) -> Piece {
    match piece {
        Piece::Text(text) => Piece::Text(text.clone()),
        Piece::Word { path, .. } => Piece::Word {
            path: path.clone(),
            label: String::new(),
        },
        Piece::Group(inner) => Piece::Group(inner.iter().map(outline).collect()),
    }
}

/// 这个位置上的词现在怎么写。
fn label_at<'a>(piece: &'a Piece, at: &Path) -> Option<&'a String> {
    match piece {
        Piece::Word { path, label } => (path == at).then_some(label),
        Piece::Group(inner) => inner.iter().find_map(|piece| label_at(piece, at)),
        Piece::Text(_) => None,
    }
}

fn render(id: &str, piece: Piece, signals: SmartSignals) -> AnyView {
    match piece {
        Piece::Text(text) => widget(LOOK.plain(text)).into_any(),
        Piece::Group(inner) => {
            let inner = inner.into_iter().map(|piece| render(id, piece, signals));
            let ground = row()
                .surface(SemanticColorRole::Subtle)
                .radius(RadiusTier::Md)
                .with_layout(|layout| tiers::padding(layout, &Edge::X, SpacingStep::Xs));
            widget(ground)
                .children(inner.collect::<Vec<_>>())
                .into_any()
        }
        Piece::Word { path, .. } => condition(id, path, signals),
    }
}

/// 一条条件，点了在下面改。
fn condition(id: &str, path: Path, signals: SmartSignals) -> AnyView {
    let SmartSignals { pieces, editor, .. } = signals;
    let place = Place::Smart(id.into());
    let label = {
        let path = path.clone();
        move || {
            pieces.with(|pieces| {
                let mut pieces = pieces.iter();
                let found = pieces.find_map(|(.., piece)| label_at(piece, &path));
                found.cloned().unwrap_or_default()
            })
        }
    };
    let on = {
        let (place, path) = (place.clone(), path.clone());
        move || editor.editing(&place, &path)
    };
    editor_view::anchored(
        format!("smart-condition-{}", key_part(&format!("{path:?}"))),
        label.clone(),
        (place, path),
        editor,
        LOOK.word(label, on),
        trigger_style(),
    )
}

#[cfg(test)]
mod tests;
