//! 「用什么打开」的系统那一半：列出系统登记的程序，把文件交给选中的那个。
//!
//! Windows 用外壳的接口列（`SHAssocEnumHandlers`），也用它给的处理程序打开，商店里的应用和要多个文件一起开的
//! 都照系统的规矩来。Linux 和 macOS 上没有现成的接口可用，只有系统默认的软件和用户自己找的程序。
//! 文件路径一个是一个参数，从不拼成命令行交给 shell。

/// 系统默认的软件的编号。用它打开走系统的默认打开，不经过这里。
pub const SYSTEM_DEFAULT: &str = "default";
/// 系统登记的处理程序，后面跟系统给的名字。
const HANDLER: &str = "handler:";
/// 用户自己找的程序，后面跟绝对路径。
const PROGRAM: &str = "program:";

/// 一个能打开文件的程序。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct AppEntry {
    /// 记住和再打开时用的编号。
    pub id: String,
    pub name: String,
    /// 是不是系统给这种文件的默认程序。
    pub system: bool,
}

impl AppEntry {
    /// 用户在对话框里挑的程序，名字取文件名。
    pub fn program(path: &str) -> Self {
        let name = std::path::Path::new(path)
            .file_stem()
            .map_or_else(|| path.to_string(), |name| name.to_string_lossy().into());
        Self {
            id: format!("{PROGRAM}{path}"),
            name,
            system: false,
        }
    }
}

/// 能打开这种文件的程序，第一个是系统默认的。在任务线程里调。
pub fn apps_for(extension: &str) -> Result<Vec<AppEntry>, String> {
    #[cfg(windows)]
    {
        windows_shell::apps_for(extension)
    }
    #[cfg(not(windows))]
    {
        let _ = extension;
        Ok(vec![AppEntry {
            id: SYSTEM_DEFAULT.into(),
            name: "默认软件".into(),
            system: true,
        }])
    }
}

/// 用编号指的那个程序打开这些文件。系统默认的不归这里管。
pub fn open(app: &str, extension: &str, files: &[String]) -> Result<Vec<String>, String> {
    let (files, lost) = crate::clipboard::present(files);
    if files.is_empty() {
        let lost = lost.first().map_or("", String::as_str);
        return Err(format!("文件不在了：{lost}"));
    }
    open_present(app, extension, &files).map(|()| lost)
}

fn open_present(app: &str, extension: &str, files: &[String]) -> Result<(), String> {
    if let Some(program) = app.strip_prefix(PROGRAM) {
        return run(program, files);
    }
    let Some(handler) = app.strip_prefix(HANDLER) else {
        return Err(format!("不认识这个软件：{app}"));
    };
    #[cfg(windows)]
    {
        windows_shell::open(handler, extension, files)
    }
    #[cfg(not(windows))]
    {
        let _ = extension;
        Err(format!("这个系统上没有登记 {handler}"))
    }
}

/// 启动用户找的程序，文件逐个当参数传。
fn run(program: &str, files: &[String]) -> Result<(), String> {
    let place = std::path::Path::new(program);
    if !place.is_absolute() || !place.exists() {
        return Err(format!("软件不在了：{program}"));
    }
    let child = command(program, files)
        .spawn()
        .map_err(|error| format!("启动不了：{error}"))?;
    crate::host_bridge::reap(child);
    Ok(())
}

/// macOS 的 `.app` 是文件夹，要交给 `open -a`。
fn command(program: &str, files: &[String]) -> std::process::Command {
    let bundle = cfg!(target_os = "macos") && program.trim_end_matches('/').ends_with(".app");
    let mut command = std::process::Command::new(if bundle { "open" } else { program });
    if bundle {
        command.args(["-a", program]);
    }
    command.args(files);
    command
}

/// 外壳接口。都在自己的 STA 线程里做：任务线程可能已经被视频解码设成别的模式。
#[cfg(windows)]
mod windows_shell {
    use windows::Win32::Foundation::S_OK;
    use windows::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize, IDataObject,
    };
    use windows::Win32::UI::Shell::Common::ITEMIDLIST;
    use windows::Win32::UI::Shell::{
        ASSOC_FILTER_RECOMMENDED, ASSOCF_NONE, ASSOCSTR_FRIENDLYAPPNAME, AssocQueryStringW,
        BHID_DataObject, IAssocHandler, ILFree, SHAssocEnumHandlers,
        SHCreateShellItemArrayFromIDLists, SHParseDisplayName,
    };
    use windows::core::{HSTRING, PCWSTR, PWSTR};

    use super::{AppEntry, HANDLER, SYSTEM_DEFAULT};

    /// 在新开的 STA 线程里跑。
    fn on_shell_thread<T: Send + 'static>(
        work: impl FnOnce() -> Result<T, String> + Send + 'static,
    ) -> Result<T, String> {
        let thread = std::thread::Builder::new()
            .name("open-with".into())
            .spawn(move || {
                // SAFETY: 这个线程是新开的，成对地初始化和释放；COM 对象都在 `work` 里放掉。
                unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }
                    .ok()
                    .map_err(|error| format!("外壳接口用不了：{error}"))?;
                let done = work();
                unsafe { CoUninitialize() };
                done
            })
            .map_err(|error| format!("外壳接口用不了：{error}"))?;
        thread
            .join()
            .unwrap_or_else(|_| Err("外壳接口出错了".into()))
    }

    pub(super) fn apps_for(extension: &str) -> Result<Vec<AppEntry>, String> {
        let dotted = format!(".{extension}");
        on_shell_thread(move || {
            let usual = default_name(&dotted);
            let mut apps = vec![AppEntry {
                id: SYSTEM_DEFAULT.into(),
                name: usual.clone().unwrap_or_else(|| "默认软件".into()),
                system: true,
            }];
            for handler in handlers(&dotted)? {
                let Some((id, name)) = names(&handler) else {
                    continue;
                };
                // 默认的那个也在登记的程序里，已经排在最前面了。
                if Some(&name) != usual.as_ref() {
                    apps.push(AppEntry {
                        id: format!("{HANDLER}{id}"),
                        name,
                        system: false,
                    });
                }
            }
            Ok(apps)
        })
    }

    pub(super) fn open(handler: &str, extension: &str, files: &[String]) -> Result<(), String> {
        let (wanted, dotted) = (handler.to_string(), format!(".{extension}"));
        let files = files.to_vec();
        on_shell_thread(move || {
            let found = handlers(&dotted)?
                .into_iter()
                .find(|handler| names(handler).is_some_and(|(id, _)| id == wanted))
                .ok_or("这个软件已经卸掉了，另选一个")?;
            let data = data_object(&files)?;
            // SAFETY: 两个 COM 对象都活着，调用线程是 STA。
            unsafe { found.Invoke(&data) }.map_err(|error| format!("打不开：{error}"))
        })
    }

    fn handlers(dotted: &str) -> Result<Vec<IAssocHandler>, String> {
        let extension = HSTRING::from(dotted);
        // SAFETY: 扩展名是有效的宽字符串；枚举器每次只写进我们给的一格。
        unsafe {
            let list = SHAssocEnumHandlers(&extension, ASSOC_FILTER_RECOMMENDED)
                .map_err(|error| format!("读不到登记的软件：{error}"))?;
            let mut found = Vec::new();
            loop {
                let mut slot = [None];
                let mut count = 0;
                if list.Next(&mut slot, Some(&mut count)).is_err() || count == 0 {
                    break;
                }
                found.extend(slot[0].take());
            }
            Ok(found)
        }
    }

    /// 处理程序的编号和给人看的名字。
    fn names(handler: &IAssocHandler) -> Option<(String, String)> {
        // SAFETY: 处理程序活着；返回的字符串由 `owned` 释放。
        unsafe {
            let id = owned(handler.GetName().ok()?)?;
            let name = owned(handler.GetUIName().ok()?)?;
            Some((id, name))
        }
    }

    /// 读出外壳分配的字符串并释放它。
    unsafe fn owned(text: PWSTR) -> Option<String> {
        if text.is_null() {
            return None;
        }
        let value = unsafe { text.to_string() }.ok();
        unsafe { CoTaskMemFree(Some(text.0 as *const _)) };
        value.filter(|value| !value.is_empty())
    }

    fn default_name(dotted: &str) -> Option<String> {
        let extension = HSTRING::from(dotted);
        let mut buffer = [0u16; 512];
        let mut length = buffer.len() as u32;
        // SAFETY: 缓冲区长度照实传，结果以零结尾。
        let done = unsafe {
            AssocQueryStringW(
                ASSOCF_NONE,
                ASSOCSTR_FRIENDLYAPPNAME,
                &extension,
                PCWSTR::null(),
                Some(PWSTR(buffer.as_mut_ptr())),
                &mut length,
            )
        };
        if done != S_OK {
            eprintln!("Nana 读不到 {dotted} 的默认软件：{done:?}");
            return None;
        }
        let end = buffer.iter().position(|unit| *unit == 0).unwrap_or(0);
        Some(String::from_utf16_lossy(&buffer[..end])).filter(|name| !name.is_empty())
    }

    /// 释放外壳给的项目编号。
    struct Places(Vec<*const ITEMIDLIST>);

    impl Drop for Places {
        fn drop(&mut self) {
            for place in &self.0 {
                // SAFETY: 每个都是 `SHParseDisplayName` 分配的，只在这里释放一次。
                unsafe { ILFree(Some(*place)) };
            }
        }
    }

    /// 把一批文件包成外壳的数据对象，文件可以不在同一个文件夹。
    fn data_object(files: &[String]) -> Result<IDataObject, String> {
        let mut places = Places(Vec::new());
        for file in files {
            // 外壳只认反斜杠。
            let name = HSTRING::from(file.replace('/', "\\"));
            let mut place = std::ptr::null_mut();
            // SAFETY: 路径是有效的宽字符串，结果写进 `place`，由 `Places` 释放。
            unsafe { SHParseDisplayName(&name, None, &mut place, 0, None) }
                .map_err(|error| format!("找不到 {file}：{error}"))?;
            places.0.push(place);
        }
        // SAFETY: 这些编号在 `places` 放掉以前都有效。
        unsafe {
            SHCreateShellItemArrayFromIDLists(&places.0)
                .and_then(|items| items.BindToHandler(None, &BHID_DataObject))
                .map_err(|error| format!("文件交不出去：{error}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 参数逐个传：带空格、引号和 `&` 的文件名都原样是一个参数。
    #[test]
    fn files_are_passed_as_separate_arguments() {
        let files = ["/图 库/a & b.png".to_string(), "/图/\"c\";rm.png".into()];
        let command = command("/opt/看图", &files);
        assert_eq!(command.get_program(), "/opt/看图");
        assert!(
            command
                .get_args()
                .eq(files.iter().map(std::ffi::OsStr::new))
        );
    }

    #[test]
    fn unknown_apps_and_lost_files_are_refused() {
        let here = std::env::current_exe().unwrap().display().to_string();
        let files = [here];
        assert!(open("别的", "png", &files).is_err());
        assert!(
            open("program:相对路径", "png", &files)
                .unwrap_err()
                .starts_with("软件不在了")
        );
        assert!(
            open("program:/x", "png", &["/没有/这个.png".into()])
                .unwrap_err()
                .starts_with("文件不在了")
        );
        let app = AppEntry::program("/Applications/Preview.app");
        assert_eq!(
            (app.id.as_str(), app.name.as_str()),
            ("program:/Applications/Preview.app", "Preview")
        );
    }

    #[test]
    fn the_system_default_comes_first() {
        let apps = apps_for("png").unwrap();
        assert!(apps[0].system);
        assert_eq!(apps[0].id, SYSTEM_DEFAULT);
    }
}
