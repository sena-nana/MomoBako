//! 把取用的东西写进系统剪贴板：文件列表、画面和文字一次写好，粘到哪都有能用的。
//!
//! Windows 几种格式同时在剪贴板上，资源管理器取文件，聊天和画图取画面，输入框取文字。Linux 上 NanaUI 一次只能
//! 写一种，按 文字、画面、文件 的先后取第一种，所以有画面时不带文字，有文件又没有画面时只带文件。

use std::path::PathBuf;

use nana_ui_core::{DataTransfer, TransferError};

/// 一次能给剪贴板的东西。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClipboardOffer {
    /// 本机文件的绝对路径。
    pub files: Vec<String>,
    /// 单张图另做的 PNG 放在哪。
    pub picture: Option<String>,
    /// 网址或者路径，一行一个。
    pub text: String,
}

/// 平台能不能几种格式一起写。
const TOGETHER: bool = cfg!(not(all(unix, not(target_os = "macos"))));

/// 写进剪贴板。画面太大放不下时只给文件，不让整次复制失败。在任务线程里调，读文件不占界面。
pub fn write(offer: &ClipboardOffer) -> Result<(), String> {
    let transfer = transfer(offer, TOGETHER)?;
    let clipboard = nana_ui::native_shared_clipboard();
    nana_ui_platform::write_shared_clipboard_transfer(&clipboard, &transfer)
        .map_err(|error| format!("系统剪贴板写不进去：{error:?}"))
}

fn transfer(offer: &ClipboardOffer, together: bool) -> Result<DataTransfer, String> {
    let mut transfer = DataTransfer::external();
    let mut others = false;
    if !offer.files.is_empty() {
        let files = offer.files.iter().map(PathBuf::from).collect::<Vec<_>>();
        if let Some(lost) = files.iter().find(|file| !file.exists()) {
            return Err(format!("文件不在了：{}", lost.display()));
        }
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
    if !offer.text.is_empty() && (together || !others) {
        match transfer.set_text(offer.text.clone()) {
            Ok(()) => others = true,
            Err(error) if others => eprintln!("Nana 文字放不进剪贴板，只给文件：{error}"),
            Err(error) => return Err(reason(error)),
        }
    }
    if others {
        Ok(transfer)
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
        let all = transfer(&offer, true).unwrap();
        assert_eq!(all.read_file_paths().unwrap().unwrap(), [picture]);
        assert_eq!(all.read_png().unwrap().unwrap().as_ref(), b"png");
        assert_eq!(
            all.read_text().unwrap().as_deref(),
            Some("https://example.com/a")
        );
        assert_eq!(transfer(&offer, false).unwrap().eager_text(), None);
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
            transfer(&text, false).unwrap().eager_text(),
            Some("C:\\a.png")
        );
    }
}
