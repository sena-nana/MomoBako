//! 把取用的东西写进系统剪贴板：文件列表、画面和文字一次写好，粘到哪都有能用的。
//!
//! Windows 几种格式同时在剪贴板上，资源管理器取文件，聊天和画图取画面，输入框取文字。Linux 上 NanaUI 一次只能
//! 写一种，按 文字、画面、文件 的先后取第一种，所以有画面时不带文字，有文件又没有画面时只带文件。

use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use nana_ui_core::{DataTransfer, TransferError};

/// 一次能给剪贴板的东西。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClipboardOffer {
    /// 本机文件的绝对路径。
    pub files: Vec<String>,
    /// 单张图另做的 PNG 放在哪。
    pub picture: Option<String>,
    /// 网址或者路径，一行一个。空着时写文件的路径。
    pub text: String,
}

/// 平台能不能几种格式一起写。
const TOGETHER: bool = cfg!(not(all(unix, not(target_os = "macos"))));

/// 复制的先后。准备要一会儿，写之前核对自己还是不是最后一次，和剪贴板这期间有没有被别的软件换过。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Turn {
    number: u64,
    /// 要复制的时候剪贴板换到第几次了，只有 Windows 问得到。
    seen: Option<u32>,
}

static LATEST: AtomicU64 = AtomicU64::new(0);
/// 自己最后一次写完时剪贴板的序号，0 是还没写过。
static OWN: AtomicU32 = AtomicU32::new(0);
/// 系统剪贴板一次只能一个人开着，自己的几个线程先排好队。
static WRITING: Mutex<()> = Mutex::new(());

/// 又要复制一次，前面还没写进去的都不用写了。
pub fn claim() -> Turn {
    Turn {
        number: LATEST.fetch_add(1, Ordering::AcqRel) + 1,
        seen: changes(),
    }
}

/// 剪贴板换过几次了，别的软件写的也算。Linux 和 macOS 上问不到。
fn changes() -> Option<u32> {
    #[cfg(windows)]
    {
        // SAFETY: 不带参数，只读系统的计数。
        let number = unsafe { windows::Win32::System::DataExchange::GetClipboardSequenceNumber() };
        // 0 是没有权限问。
        (number != 0).then_some(number)
    }
    #[cfg(not(windows))]
    None
}

/// 要复制以后剪贴板里换成了别的软件的东西。`own` 是自己最后写的那一次，不算别人。
fn taken_over(seen: Option<u32>, now: Option<u32>, own: u32) -> bool {
    matches!((seen, now), (Some(seen), Some(now)) if now != seen && now != own)
}

/// 写完了，或者有什么没带上。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Written {
    /// 已经不在、没带上的文件。
    pub lost: Vec<String>,
    /// 备好以前剪贴板换成了别的软件的东西，没有写。
    pub overtaken: bool,
}

/// 为什么没有写。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Skipped {
    /// 在这里又复制了别的。
    Later,
    /// 在别的软件里复制了东西。
    Elsewhere,
}

/// 轮到这一次时写。后面又复制了别的（在这里或者在别的软件里）就不写。
pub fn in_turn<T>(turn: Turn, write: impl FnOnce() -> T) -> Result<T, Skipped> {
    let _writing = WRITING
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if LATEST.load(Ordering::Acquire) != turn.number {
        eprintln!("Nana 后面又复制了别的，这一次不写剪贴板了");
        return Err(Skipped::Later);
    }
    if taken_over(turn.seen, changes(), OWN.load(Ordering::Acquire)) {
        eprintln!("Nana 备好以前在别的软件里复制了东西，不盖掉它");
        return Err(Skipped::Elsewhere);
    }
    let written = write();
    OWN.store(changes().unwrap_or(0), Ordering::Release);
    Ok(written)
}

/// 写进剪贴板。画面太大放不下时只给文件，不让整次复制失败。
/// 在任务线程里调，读文件不占界面。
pub fn write(turn: Turn, offer: &ClipboardOffer) -> Result<Written, String> {
    let (transfer, lost) = transfer(offer, TOGETHER)?;
    let written = in_turn(turn, || {
        let clipboard = nana_ui::native_shared_clipboard();
        nana_ui_platform::write_shared_clipboard_transfer(&clipboard, &transfer)
            .map_err(|error| format!("系统剪贴板写不进去：{error:?}"))
    });
    match written {
        Ok(result) => result.map(|()| Written {
            lost,
            overtaken: false,
        }),
        Err(skipped) => Ok(Written {
            lost: Vec::new(),
            overtaken: skipped == Skipped::Elsewhere,
        }),
    }
}

/// 还在的，和已经不在的。
pub fn present(files: &[String]) -> (Vec<String>, Vec<String>) {
    let here = |file: &String| std::path::Path::new(file).exists();
    files.iter().cloned().partition(here)
}

fn transfer(offer: &ClipboardOffer, together: bool) -> Result<(DataTransfer, Vec<String>), String> {
    let mut transfer = DataTransfer::external();
    let mut others = false;
    let (files, lost) = present(&offer.files);
    if files.is_empty() && offer.picture.is_none() && !lost.is_empty() {
        return Err(format!("文件不在了：{}", lost[0]));
    }
    if !files.is_empty() {
        let files = files.iter().map(PathBuf::from).collect::<Vec<_>>();
        transfer.set_file_paths(&files).map_err(reason)?;
        others = true;
    }
    if let Some(picture) = &offer.picture {
        let bytes = std::fs::read(picture).map_err(|error| format!("读不到画面：{error}"))?;
        match transfer.set_png(bytes) {
            Ok(()) => others = true,
            Err(error) if others => eprintln!("Nana 画面放不进剪贴板，只给文件：{error}"),
            Err(error) => return Err(reason(error)),
        }
    }
    let text = match offer.text.is_empty() {
        true => files.join("\n"),
        false => offer.text.clone(),
    };
    if !text.is_empty() && (together || !others) {
        match transfer.set_text(text) {
            Ok(()) => others = true,
            Err(error) if others => eprintln!("Nana 文字放不进剪贴板，只给文件：{error}"),
            Err(error) => return Err(reason(error)),
        }
    }
    if others {
        Ok((transfer, lost))
    } else {
        Err("没有可以复制的东西".into())
    }
}

fn reason(error: TransferError) -> String {
    match error {
        TransferError::PayloadTooLarge { .. } => "太大了，剪贴板放不下".into(),
        error => format!("剪贴板不收：{error}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("momobako-clip-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        folder.join(name)
    }

    /// 单张图同时给文件、画面和文字；一次只能写一种的平台不带文字，否则文字会把别的挤掉。
    #[test]
    fn one_copy_carries_files_picture_and_text() {
        let picture = place("a.png");
        std::fs::write(&picture, b"png").unwrap();
        let offer = ClipboardOffer {
            files: vec![picture.display().to_string()],
            picture: Some(picture.display().to_string()),
            text: "https://example.com/a".into(),
        };
        let (all, lost) = transfer(&offer, true).unwrap();
        assert!(lost.is_empty());
        assert_eq!(all.read_file_paths().unwrap().unwrap(), [picture]);
        assert_eq!(all.read_png().unwrap().unwrap().as_ref(), b"png");
        assert_eq!(
            all.read_text().unwrap().as_deref(),
            Some("https://example.com/a")
        );
        assert_eq!(transfer(&offer, false).unwrap().0.eager_text(), None);
    }

    /// 有几个已经不在时，剩下的照样复制，说得出少了哪个。
    #[test]
    fn files_that_are_gone_do_not_stop_the_rest() {
        let here = place("还在.txt");
        std::fs::write(&here, b"a").unwrap();
        let gone = place("不在.txt").display().to_string();
        let offer = ClipboardOffer {
            files: vec![gone.clone(), here.display().to_string()],
            ..Default::default()
        };
        let (transfer, lost) = transfer(&offer, true).unwrap();
        assert_eq!(lost, [gone]);
        assert_eq!(transfer.read_file_paths().unwrap().unwrap(), [here.clone()]);
        let text = transfer.read_text().unwrap();
        assert_eq!(text, Some(here.display().to_string()), "路径也只写还在的");
    }

    /// 先复制的准备得慢，轮到它时已经有后一次了，不写。
    #[test]
    fn only_the_latest_copy_is_written() {
        let slow = claim();
        let quick = claim();
        assert_eq!(in_turn(quick, || "后一次"), Ok("后一次"));
        assert_eq!(in_turn(slow, || "前一次"), Err(Skipped::Later));
    }

    /// 等的时候在别的软件里复制过就不写；自己前一次写的不算，问不到序号的平台照写。
    #[test]
    fn another_program_is_not_overwritten() {
        assert!(!taken_over(Some(7), Some(7), 0));
        assert!(taken_over(Some(7), Some(8), 0));
        assert!(!taken_over(Some(7), Some(8), 8));
        assert!(taken_over(Some(7), Some(9), 8));
        assert!(!taken_over(None, None, 0));
    }

    #[test]
    fn missing_files_and_empty_offers_are_refused() {
        let lost = ClipboardOffer {
            files: vec![place("没有.png").display().to_string()],
            ..Default::default()
        };
        assert!(transfer(&lost, true).unwrap_err().starts_with("文件不在了"));
        assert!(transfer(&ClipboardOffer::default(), true).is_err());
        let text = ClipboardOffer {
            text: "C:\\a.png".into(),
            ..Default::default()
        };
        assert_eq!(
            transfer(&text, false).unwrap().0.eager_text(),
            Some("C:\\a.png")
        );
    }
}
