//! 「来自网络」标记：Windows 靠它在打开下载来的文件时先提醒、让 Office 用受保护的视图。
//!
//! 标记是跟着文件的一个数据流 `文件名:Zone.Identifier`。硬链接进库的文件和原来的是同一个，标记自然还在；
//! 退回复制时要自己带过去。读写都是平常的文件操作，别的系统上冒号只是名字里的一个字，正好拿来测。

use super::*;
use std::sync::atomic::{AtomicBool, Ordering};

const STREAM: &str = ":Zone.Identifier";
/// 只说是从互联网来的，不写网址：网址里可能有登录用的东西。
const FROM_INTERNET: &[u8] = b"[ZoneTransfer]\r\nZoneId=3\r\n";
/// 正常的标记几百字节，再长的不搬。
const LONGEST_MARK: u64 = 64 * 1024;

fn stream_of(file: &Path) -> PathBuf {
    let mut path = OsString::from(file);
    path.push(STREAM);
    path.into()
}

fn write_mark(file: &Path) -> std::io::Result<()> {
    fs::write(stream_of(file), FROM_INTERNET)
}

/// 磁盘格式存不了数据流（FAT、exFAT、有些网络盘）时 Windows 给的编号：不支持、参数不对、名字不对。
fn unsupported(code: Option<i32>) -> bool {
    matches!(code, Some(50 | 87 | 123))
}

/// 读不到标记是不是因为本来就没有：没写过，或者那种磁盘上不会有。
fn has_no_mark(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::NotFound || unsupported(error.raw_os_error())
}

/// 把 `from` 的标记原样带给 `to`，没有标记就不动。
fn copy_mark(from: &Path, to: &Path) -> std::io::Result<()> {
    let mark = match File::open(stream_of(from)) {
        Ok(mark) => mark,
        Err(error) if has_no_mark(&error) => return Ok(()),
        Err(error) => return Err(error),
    };
    let mut bytes = Vec::new();
    mark.take(LONGEST_MARK).read_to_end(&mut bytes)?;
    fs::write(stream_of(to), bytes)
}

/// 给刚下载好的文件写上标记。写不上（多半是磁盘格式不支持）只记日志，不耽误收。
pub(super) fn mark_from_internet(file: &Path) {
    if cfg!(windows) {
        report("webMarkNotWritten", file, write_mark(file));
    }
}

/// 复制文件时把标记一起带上。
pub(super) fn carry_web_mark(from: &Path, to: &Path) {
    if cfg!(windows) {
        report("webMarkNotCarried", from, copy_mark(from, to));
    }
}

fn report(action: &str, file: &Path, result: std::io::Result<()>) {
    // 存不了标记的磁盘每个文件都一样，开着期间只记一次。
    static TOLD: AtomicBool = AtomicBool::new(false);
    if let Err(error) = result {
        if unsupported(error.raw_os_error()) && TOLD.swap(true, Ordering::Relaxed) {
            return;
        }
        crate::app_log!(
            "warn",
            "repository.files",
            action,
            "文件「来自网络」的标记没写上，打开时系统不会提醒。",
            serde_json::json!({ "path": file.to_string_lossy(), "error": error.to_string() })
        );
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn the_mark_says_internet_and_is_carried_along() {
        let root = test_support::unique_temp_dir("web-mark");
        fs::create_dir_all(&root).expect("root");
        let (from, to) = (root.join("0"), root.join("图.png"));
        copy_mark(&from, &to).expect("nothing to carry");
        assert!(!stream_of(&to).exists());
        write_mark(&from).expect("mark");
        copy_mark(&from, &to).expect("carry");
        let mark = fs::read_to_string(root.join("图.png:Zone.Identifier")).expect("mark");
        assert_eq!(mark, "[ZoneTransfer]\r\nZoneId=3\r\n");
        fs::remove_dir_all(root).expect("cleanup");
    }

    #[test]
    fn a_disk_without_marks_is_not_an_error() {
        for code in [50, 87, 123] {
            assert!(has_no_mark(&std::io::Error::from_raw_os_error(code)));
        }
        assert!(!has_no_mark(&std::io::Error::from_raw_os_error(5)));
    }
}
