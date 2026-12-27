//! 把库内文件拖出窗口。
//!
//! Windows 上用 `drag` crate 的 `DoDragDrop`。NanaUI 没有把文件拖出窗口的命令，所以在窗口线程上借用 HWND
//! 发起复制拖放。
//! 取消拖放不算失败。拿不到句柄或系统调用失败才写错误。

use std::cell::RefCell;

use crate::shell::ShellViewModel;
use crate::shell::status::FailureSource;
use crate::shell::take::lost_files;

/// 最多这么多个时在窗口线程上看它们还在不在；再多的交来以前已经由后端看过。
pub const CHECKED_HERE: usize = 200;

/// 系统拖放怎么结束的。
#[derive(Clone, Debug)]
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
enum Outcome {
    /// 拖完了，带着已经不在、没拖出去的文件。
    Dragged(Vec<String>),
    /// 备文件要一会儿，备好时鼠标已经松开了。这时开始拖放会黏在指针上。
    Released,
}

thread_local! {
    static RESULT: RefCell<Option<Result<Outcome, String>>> = const { RefCell::new(None) };
}

/// 把上一次系统拖放的结果写回壳层。失败写进状态区；拖出开始时状态区已经清掉了上一次失败，成功不用再清。
pub fn apply_result(shell: &mut ShellViewModel) {
    let Some(result) = RESULT.with(|slot| slot.borrow_mut().take()) else {
        return;
    };
    match result {
        Ok(Outcome::Dragged(lost)) => match lost_files(&lost) {
            Some(said) => {
                eprintln!("Nana 拖出时少了文件：{lost:?}");
                shell.status.warn(FailureSource::Host, said);
            }
            None => return,
        },
        Ok(Outcome::Released) => {
            eprintln!("Nana 文件备好以前鼠标已经松开，没有开始拖出");
            shell
                .status
                .warn(FailureSource::Host, "文件备好了，再拖一次就能拖出去");
        }
        Err(error) => {
            eprintln!("Nana 文件拖出失败：{error}");
            shell
                .status
                .fail(FailureSource::Host, format!("拖出失败：{error}"));
        }
    }
    shell.mark_surface_dirty();
}

/// 在窗口线程上发起系统拖放。排队成功只表示请求已交给宿主，结果稍后由 `apply_result` 写回。
pub fn queue(window: &nana_ui::WindowHandle, paths: &[String]) -> Result<(), String> {
    let (files, lost) = file_list(paths)?;
    #[cfg(windows)]
    {
        queue_windows(window, files, lost)
    }
    #[cfg(not(windows))]
    {
        let _ = (window, files, lost);
        eprintln!("Nana 当前平台没有文件拖出接口");
        Err("当前平台没有文件拖出接口".into())
    }
}

/// 要拖的，和已经不在的。只差几个时别的照拖；全都不在时照原样交给系统，由它说失败。
fn file_list(paths: &[String]) -> Result<(Vec<std::path::PathBuf>, Vec<String>), String> {
    if paths.is_empty() || paths.iter().all(|path| path.trim().is_empty()) {
        return Err("没有可拖出的绝对路径".into());
    }
    let (here, lost) = match paths.len() > CHECKED_HERE {
        true => (paths.to_vec(), Vec::new()),
        false => crate::clipboard::present(paths),
    };
    let (files, lost) = match here.is_empty() {
        true => (paths.to_vec(), Vec::new()),
        false => (here, lost),
    };
    Ok((files.iter().map(std::path::PathBuf::from).collect(), lost))
}

/// 鼠标还按着。左右键对调时系统报的是物理按键，两个都看。
#[cfg(windows)]
fn button_held() -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON};
    [VK_LBUTTON, VK_RBUTTON].into_iter().any(|key| {
        // SAFETY: 只读按键状态，没有指针参数。
        let state = unsafe { GetAsyncKeyState(i32::from(key.0)) };
        state < 0
    })
}

#[cfg(windows)]
fn queue_windows(
    window: &nana_ui::WindowHandle,
    files: Vec<std::path::PathBuf>,
    lost: Vec<String>,
) -> Result<(), String> {
    use nana_ui::DesktopWindowHandleExt;

    let redraw = window.clone();
    let mut request = window.with_native_handle(move |handle| {
        if !button_held() {
            RESULT.with(|slot| *slot.borrow_mut() = Some(Ok(Outcome::Released)));
            let _ = redraw.request_redraw();
            return;
        }
        let result = drag::start_drag(
            &handle,
            drag::DragItem::Files(files),
            drag::Image::Raw(crate::app_icon::SMALL_PNG.to_vec()),
            |result, cursor| {
                eprintln!("Nana 文件拖出结束：{result:?} @ {},{}", cursor.x, cursor.y);
            },
            drag::Options {
                mode: drag::DragMode::Copy,
                ..drag::Options::default()
            },
        )
        .map(|_| Outcome::Dragged(lost))
        .map_err(|error| error.to_string());
        RESULT.with(|slot| *slot.borrow_mut() = Some(result));
        let _ = redraw.request_redraw();
    });
    match request.try_take() {
        Some(Err(error)) => {
            eprintln!("Nana 文件拖出拿不到窗口句柄：{error}");
            Err(format!("拿不到窗口句柄：{error}"))
        }
        Some(Ok(())) | None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_paths_fail_without_a_system_call() {
        assert_eq!(file_list(&[]).unwrap_err(), "没有可拖出的绝对路径");
        assert_eq!(
            file_list(&[" ".into()]).unwrap_err(),
            "没有可拖出的绝对路径"
        );
        assert_eq!(file_list(&["C:\\a.png".into()]).unwrap().0.len(), 1);
    }

    /// 少的时候在这里看还在不在；多的后端看过了，不在窗口线程上逐个再看。
    #[test]
    fn only_a_few_files_are_checked_on_the_window_thread() {
        let here = std::env::current_exe().unwrap().display().to_string();
        let mut paths = vec!["没有.png".to_string(); CHECKED_HERE];
        paths[0] = here;
        let (files, lost) = file_list(&paths).unwrap();
        assert_eq!((files.len(), lost.len()), (1, CHECKED_HERE - 1));
        paths.push("没有.png".into());
        let (files, lost) = file_list(&paths).unwrap();
        assert_eq!((files.len(), lost.len()), (CHECKED_HERE + 1, 0));
    }

    /// 失败和松手太早写进状态区，拖完了不用说。
    #[test]
    fn apply_result_records_failures_in_the_status_area() {
        RESULT.with(|slot| *slot.borrow_mut() = Some(Err("OLE".into())));
        let mut shell = ShellViewModel::default();
        apply_result(&mut shell);
        let failure = shell.status.failure().expect("拖出失败要进状态区");
        assert_eq!(
            (failure.source, failure.message.as_str()),
            (FailureSource::Host, "拖出失败：OLE")
        );
        shell.status.resolve(FailureSource::Host);
        RESULT.with(|slot| *slot.borrow_mut() = Some(Ok(Outcome::Dragged(Vec::new()))));
        apply_result(&mut shell);
        assert!(shell.status.failure().is_none());
        let lost = vec!["C:\\库\\a.png".to_string()];
        RESULT.with(|slot| *slot.borrow_mut() = Some(Ok(Outcome::Dragged(lost))));
        apply_result(&mut shell);
        let warning = shell.status.failure().expect("少了的要说一声");
        assert!(warning.message.contains("「a.png」不在了"));
        RESULT.with(|slot| *slot.borrow_mut() = Some(Ok(Outcome::Released)));
        apply_result(&mut shell);
        let warning = shell.status.failure().expect("松手太早要说一声");
        assert!(warning.message.contains("再拖一次"));
    }
}
