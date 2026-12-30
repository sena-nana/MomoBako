//! 拖着列表里的东西停在哪、松手会怎样：放进侧栏的合集、移到文件夹，或者在列表里排先后。
//!
//! 三样各有一句话写在指针旁边。文件夹的目标沿用 `InputState::hover_folder`；停在合集和列表里的卡片上时由
//! 指针那边报来一个 [`Spot`]，在这里换成 [`Placing`]：能不能放、放在哪一张前面都由它说，画面和松手用同一份。

use crate::shell::archive_page;
use crate::shell::collections::{self, order};
use crate::shell::drag_look::{DragPile, DropTip, folder_name};
use crate::shell::{ShellViewModel, WorkspacePanel};

use super::support::{normalize_move_paths, resolve_drop_target};

/// 指针停在哪，只说碰到了什么。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Spot {
    /// 侧栏的一个合集。
    Collection(String),
    /// 列表里：`target` 是底下的那张卡片，空着是停在所有卡片的下面；`after` 是停在它的下半边。
    List { target: Option<String>, after: bool },
}

/// 松手会放到哪。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Placing {
    Collection { id: String, name: String },
    Order(order::Slot),
}

/// 照指针停的地方重算松手会怎样，拖着的图和那句话跟着换。`folder` 是底下的文件夹。
pub(super) fn update(model: &mut ShellViewModel, spot: Option<Spot>, folder: Option<&str>) {
    let next = spot.filter(|_| folder.is_none());
    let next = next.and_then(|spot| resolve(model, spot));
    if model.input.placing != next {
        model.input.placing = next;
        model.mark_surface_dirty();
    }
}

fn resolve(model: &mut ShellViewModel, spot: Spot) -> Option<Placing> {
    let session = model.input.session.as_ref()?;
    match spot {
        Spot::Collection(id) => {
            // 本来就在看着它，放进去什么也不变。
            let inside = collections::shown(model) == Some(id.as_str());
            if session.assets.is_empty() || inside {
                return None;
            }
            let name = model.collections.get(&id)?.name.clone();
            Some(Placing::Collection { id, name })
        }
        Spot::List { target, after } => {
            let (paths, mut cards) = (session.paths.clone(), session.cards.clone());
            let slot = cards.slot(model, &paths, target.as_deref(), after);
            if let Some(session) = &mut model.input.session {
                session.cards = cards;
            }
            slot.map(Placing::Order)
        }
    }
}

/// 停在文件夹上，或者停在列表空白处（就是看着的文件夹）时会移到哪。按条件看的列表没有「这里」。
pub(super) fn folder_under(
    model: &ShellViewModel,
    hover_folder: Option<&str>,
    over_browser: bool,
) -> Option<String> {
    if model.input.placing.is_some() {
        return None;
    }
    let here = over_browser && model.workspace.panel == WorkspacePanel::Files;
    resolve_drop_target(hover_folder, here, &model.files.current_path)
}

/// 那一摞图和旁边的字放到指针所在的地方。
pub(super) fn look(model: &mut ShellViewModel, at: (f32, f32)) {
    let text = words(model).unwrap_or_default();
    model.input.drop_tip = DropTip { text, at };
    if !model.input.drag_pile.made {
        model.input.drag_pile = DragPile::of(model, &model.input.dragged_paths, at);
    }
    model.input.drag_pile.at = at;
}

/// 松手会怎样，写成一句话。放下也不会变的地方不写。
fn words(model: &ShellViewModel) -> Option<String> {
    match &model.input.placing {
        Some(Placing::Collection { name, .. }) => {
            return Some(format!("放进「{name}」，文件还在原来的文件夹"));
        }
        Some(Placing::Order(slot)) => return Some(order::words(model, slot)),
        None => {}
    }
    let target = model.input.hover_folder.as_deref()?;
    let paths = &model.input.dragged_paths;
    if normalize_move_paths(paths, target).is_empty() || archive_page::is_inside(target) {
        return None;
    }
    let taking = paths.iter().any(|path| archive_page::is_inside(path));
    let verb = if taking { "取一份到" } else { "移到" };
    Some(format!("{verb}「{}」", folder_name(target)))
}

/// 松手：放进合集，或者排到那里。不是这两样时返回假，由移动接着做。
pub(super) fn finish(model: &mut ShellViewModel) -> bool {
    let Some(placing) = model.input.placing.take() else {
        return false;
    };
    let Some(session) = model.input.session.clone() else {
        return false;
    };
    match placing {
        Placing::Collection { id, .. } => {
            collections::members::put(model, &id, session.assets.to_vec());
        }
        Placing::Order(slot) => order::arrange(model, &session.paths, &slot),
    }
    true
}
