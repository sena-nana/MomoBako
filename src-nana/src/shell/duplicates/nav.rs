//! 侧栏里「重复的」那一行。不写数字：有几组要比过才知道，写在侧栏里总是旧的。

use nana_ui::icons_tabler::COPY;
use nana_ui::runtime::view::{AnyView, Signal};

use super::super::sidebar_view::parts::{NavLook, nav_row};
use super::super::view_part_sidebar::project::NavView;
use super::super::{ShellMessage, WorkspacePanel};

pub(in crate::shell) fn row(nav: Signal<NavView>) -> AnyView {
    let look = move || {
        nav.with(|nav| NavLook {
            active: nav.duplicates_active,
            disabled: nav.locked,
            count: None,
        })
    };
    nav_row(
        "重复的",
        Some(COPY),
        look,
        "shortcut-duplicates".into(),
        |cx| {
            cx.dispatch_program_all(ShellMessage::SetWorkspacePanel(WorkspacePanel::Duplicates));
        },
    )
}
