//! 在别的软件里也管用的按键：命令表里 `Scope::Global` 的几条，登记给系统。
//!
//! 只有 Windows 做了（`global_keys/windows.rs`）。每次归约以后看一遍这几条现在是哪个键（[`sync`]）：变了就把旧的
//! 还给系统、登记新的，被别的程序占着时把原因写在快捷键页那一行。正在换键时先都还回去，不然按下的键
//! 会被系统截走。

use nana_ui::RuntimeProgramContext;

use crate::MomoBakoApplication;
use crate::shell::{Command, KeyCombo, ShellMessage, global_keys_wanted, note_global_keys};

#[cfg(windows)]
mod windows;

/// 登记着的。
#[derive(Default)]
pub(crate) struct GlobalKeys {
    wanted: Vec<(Command, KeyCombo)>,
    #[cfg(windows)]
    held: Option<windows::Held>,
}

/// 跟上命令表现在的按键。
pub(crate) fn sync(app: &mut MomoBakoApplication, context: &RuntimeProgramContext<ShellMessage>) {
    let wanted = global_keys_wanted(&app.shell);
    if app.global_keys.wanted == wanted {
        return;
    }
    let troubles = register(&mut app.global_keys, &wanted, context);
    app.global_keys.wanted = wanted;
    for (command, trouble) in &troubles {
        eprintln!("Nana 全局按键没登记上 {command:?}：{trouble}");
    }
    note_global_keys(&mut app.shell, troubles);
}

#[cfg(windows)]
fn register(
    keys: &mut GlobalKeys,
    wanted: &[(Command, KeyCombo)],
    context: &RuntimeProgramContext<ShellMessage>,
) -> Vec<(Command, String)> {
    // 先放掉旧的，同一个键换给别的命令时才登记得上。
    keys.held = None;
    if wanted.is_empty() {
        return Vec::new();
    }
    match windows::hold(wanted.to_vec(), context.clone()) {
        Ok((held, troubles)) => {
            keys.held = Some(held);
            troubles
        }
        Err(error) => wanted
            .iter()
            .map(|(command, _)| (*command, error.clone()))
            .collect(),
    }
}

/// 别的平台不登记；这几条命令自己说为什么用不了。
#[cfg(not(windows))]
fn register(
    _keys: &mut GlobalKeys,
    _wanted: &[(Command, KeyCombo)],
    _context: &RuntimeProgramContext<ShellMessage>,
) -> Vec<(Command, String)> {
    Vec::new()
}
