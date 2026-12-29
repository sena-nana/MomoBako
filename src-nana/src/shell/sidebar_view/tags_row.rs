//! 侧栏上方的「标签」一行：去标签页，后面写有几个标签。

use nana_ui::icons_tabler::TAGS;
use nana_ui::runtime::view::{AnyView, Signal};

use super::super::view_part_sidebar::project::NavView;
use super::super::{ShellMessage, ShellViewModel, WorkspacePanel};
use super::parts::{NavLook, nav_row};

/// 一行的当前态和个数；标签还没读回来时不写个数。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TagsNav {
    active: bool,
    count: Option<usize>,
}

impl TagsNav {
    pub(crate) fn project(model: &ShellViewModel) -> Self {
        Self {
            active: model.workspace.panel == WorkspacePanel::Tags,
            count: model.tags.count(),
        }
    }
}

pub(super) fn tags_row(nav: Signal<NavView>) -> AnyView {
    let look = move || {
        nav.with(|nav| NavLook {
            active: nav.tags.active,
            disabled: nav.locked,
            count: nav.tags.count,
        })
    };
    nav_row("标签", Some(TAGS), look, "shortcut-tags".into(), |cx| {
        cx.dispatch_program_all(ShellMessage::SetWorkspacePanel(WorkspacePanel::Tags));
    })
}
