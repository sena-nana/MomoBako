//! `RegisterHotKey`：登记和收消息要在同一个线程，所以专门开一个，放掉时叫它退出。

use std::sync::mpsc::channel;
use std::thread::JoinHandle;

use nana_ui::RuntimeProgramContext;
use windows::Win32::Foundation::{ERROR_HOTKEY_ALREADY_REGISTERED, LPARAM, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, RegisterHotKey,
    UnregisterHotKey,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetMessageW, MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, WM_HOTKEY, WM_QUIT, WM_USER,
};

use crate::shell::{Command, KeyCombo, ShellMessage, run_command};

/// 登记着的一组，丢掉就还给系统。
pub(super) struct Held {
    thread: u32,
    join: Option<JoinHandle<()>>,
}

impl Drop for Held {
    fn drop(&mut self) {
        // SAFETY: 线程先建好了消息队列才把编号交出来，见 [`hold`]。
        if let Err(error) =
            unsafe { PostThreadMessageW(self.thread, WM_QUIT, WPARAM(0), LPARAM(0)) }
        {
            eprintln!("Nana 全局按键的线程没收到退出：{error}");
            return;
        }
        if self.join.take().is_some_and(|join| join.join().is_err()) {
            eprintln!("Nana 全局按键的线程出错退出");
        }
    }
}

/// 登记这几个键。交回登记着的一组和没登记上的原因。
pub(super) fn hold(
    keys: Vec<(Command, KeyCombo)>,
    context: RuntimeProgramContext<ShellMessage>,
) -> Result<(Held, Vec<(Command, String)>), String> {
    let (ready, started) = channel();
    let join = std::thread::Builder::new()
        .name("momobako-keys".into())
        .spawn(move || {
            let mut message = MSG::default();
            // SAFETY: 只看一眼，好让系统给这个线程建消息队列。
            let thread = unsafe {
                let _ = PeekMessageW(&mut message, None, WM_USER, WM_USER, PM_NOREMOVE);
                GetCurrentThreadId()
            };
            let (mut held, mut troubles) = (Vec::new(), Vec::new());
            for (index, (command, combo)) in keys.into_iter().enumerate() {
                match register(index as i32, &combo) {
                    Ok(()) => held.push((index as i32, command)),
                    Err(error) => troubles.push((command, error)),
                }
            }
            if ready.send((thread, troubles)).is_err() {
                eprintln!("Nana 全局按键登记好时已经不要了");
                return;
            }
            // SAFETY: 消息结构归这个线程；登记的编号都在 `held` 里，退出前还给系统。
            unsafe {
                while GetMessageW(&mut message, None, 0, 0).0 > 0 {
                    if message.message != WM_HOTKEY {
                        continue;
                    }
                    let id = message.wParam.0 as i32;
                    if let Some((_, command)) = held.iter().find(|(held, _)| *held == id) {
                        context.dispatch(run_command(*command));
                    }
                }
                for (id, _) in held {
                    if let Err(error) = UnregisterHotKey(None, id) {
                        eprintln!("Nana 全局按键没还回去：{error}");
                    }
                }
            }
        })
        .map_err(|error| format!("没能登记：{error}"))?;
    let (thread, troubles) = started.recv().map_err(|_| "没能登记".to_string())?;
    let held = Held {
        thread,
        join: Some(join),
    };
    Ok((held, troubles))
}

fn register(id: i32, combo: &KeyCombo) -> Result<(), String> {
    let (modifiers, key) = combo
        .system_key()
        .ok_or_else(|| format!("系统登记不了 {combo}"))?;
    let mut flags = MOD_NOREPEAT;
    for (held, flag) in [
        (modifiers.ctrl, MOD_CONTROL),
        (modifiers.alt, MOD_ALT),
        (modifiers.shift, MOD_SHIFT),
    ] {
        if held {
            flags = HOT_KEY_MODIFIERS(flags.0 | flag.0);
        }
    }
    // SAFETY: 不带窗口，消息送到这个线程自己的队列。
    unsafe { RegisterHotKey(None, id, flags, key) }.map_err(|error| {
        if error.code() == ERROR_HOTKEY_ALREADY_REGISTERED.to_hresult() {
            format!("{combo} 被别的程序占着，在别的软件里按了没用，换一个")
        } else {
            format!("{combo} 登记不上：{error}")
        }
    })
}
