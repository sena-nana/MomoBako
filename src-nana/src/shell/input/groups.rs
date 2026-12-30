//! 封面视图里拖组卡片：只能拖出去，拖的是选着的全部组。

use super::InternalSession;
use crate::shell::ShellViewModel;

/// 从这张组卡片开始拖。还没选着的先换成只选它。
pub(super) fn begin_drag(model: &mut ShellViewModel, group_id: &str, x: f32, y: f32) {
    let views = &mut model.library_views;
    if !views.is_chosen(group_id) {
        views.choose_boxed(&[group_id.to_string()], false);
    }
    let Some(groups) = views.chosen_groups().cloned() else {
        eprintln!("Nana 拖动时没有选着的组：{group_id}");
        return;
    };
    let paths = groups.group_ids.clone();
    model.input.dragged_paths = paths.clone();
    model.input.internal_active = true;
    model.input.session = Some(InternalSession {
        start_x: x,
        start_y: y,
        last_x: x,
        last_y: y,
        paths: paths.into(),
        assets: Default::default(),
        cards: Default::default(),
        delegated: false,
        movable: false,
        groups: Some(groups),
    });
}
