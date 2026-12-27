//! 打开和读磁盘上的文件，记下磁盘自己出的错。
//!
//! 解析器和第三方解码库把「内容不对」和「读到一半断开」都说成同一种错，从原因里分不出来。所以在最底下按错误种类记：
//! 打不开、读的时候系统报错（网络盘断开、没有权限、被占着）算这次没读成；读到头了、位置不对是文件内容的事，不记。
//! 批处理（[`crate::candidates`]）每读一个文件看一次有没有记下的，库把错误吞掉了也认得出来。
//!
//! 要读的文件自己没读成，不管为什么都等下次。旁边的文件分两种：没有权限、被安全软件拦下的过多久都一样，当成没有这个
//! 文件；断开、被占着的才是暂时的（[`breaks`]）。

use std::{
    cell::RefCell,
    fs::{DirEntry, File, Metadata},
    io::{self, ErrorKind, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

thread_local! {
    /// 这个线程上没读成的文件。只由 [`forget`] 清空：批处理在每读一个文件以前，别的调用在开头。
    static LOST: RefCell<Vec<Lost>> = const { RefCell::new(Vec::new()) };
}

/// 一个没读成的文件，和系统报的错误号。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Lost {
    pub(crate) path: PathBuf,
    cause: Cause,
    pub(crate) code: Option<i32>,
}

impl Lost {
    /// 这种错从来没说过会好：总断在这里的不用每次都试，见 [`crate::owed`]。
    pub(crate) fn is_strange(&self) -> bool {
        self.cause == Cause::Strange
    }
}

/// 为什么没读成。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cause {
    /// 没有权限，或者被安全软件拦下。
    Denied,
    /// 断开、被占着，过一会儿就好。
    Passing,
    /// 别的错：可能是断开，也可能是坏盘，先当成过一会儿会好。
    Strange,
}

impl Cause {
    /// 文件不在、内容不对的没有：旁边可有可无的文件常常不在，位置不对是文件里写的数字不对。
    ///
    /// Windows 上先看错误号：标准库把拦下病毒（225）、可能不需要的软件（226）、组策略不许（1260）说成别的错，
    /// 把连不上的网络共享（53、67）说成文件不在；被占着（32、33）、网络断了（59、64、121、1231）也没有单独的说法。
    fn of(kind: ErrorKind, code: Option<i32>, windows: bool) -> Option<Self> {
        match code.filter(|_| windows) {
            Some(225 | 226 | 1260) => return Some(Self::Denied),
            Some(32 | 33 | 53 | 59 | 64 | 67 | 121 | 1231) => return Some(Self::Passing),
            _ => {}
        }
        match kind {
            ErrorKind::NotFound
            | ErrorKind::NotADirectory
            | ErrorKind::Interrupted
            | ErrorKind::UnexpectedEof
            | ErrorKind::InvalidData
            | ErrorKind::InvalidInput => None,
            ErrorKind::PermissionDenied => Some(Self::Denied),
            ErrorKind::TimedOut
            | ErrorKind::WouldBlock
            | ErrorKind::ResourceBusy
            | ErrorKind::ExecutableFileBusy
            | ErrorKind::StaleNetworkFileHandle
            | ErrorKind::NotConnected
            | ErrorKind::ConnectionReset
            | ErrorKind::ConnectionAborted
            | ErrorKind::ConnectionRefused
            | ErrorKind::HostUnreachable
            | ErrorKind::NetworkUnreachable
            | ErrorKind::NetworkDown
            | ErrorKind::BrokenPipe => Some(Self::Passing),
            _ => Some(Self::Strange),
        }
    }
}

/// 打开着的文件，用起来和 [`File`] 一样。
#[derive(Debug)]
pub struct DiskFile {
    file: File,
    path: PathBuf,
}

/// 打开一个文件。
pub fn open(path: impl AsRef<Path>) -> io::Result<DiskFile> {
    let path = path.as_ref();
    let file = noted(path, File::open(path))?;
    let path = path.to_path_buf();
    Ok(DiskFile { file, path })
}

/// 整个读进来。
pub fn read(path: impl AsRef<Path>) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    open(path)?.read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// 看一个文件的大小和时间，不打开它。
pub fn metadata(path: impl AsRef<Path>) -> io::Result<Metadata> {
    let path = path.as_ref();
    noted(path, std::fs::metadata(path))
}

/// 列一个文件夹。列到一半出错的项跳过，照样记下。
pub fn read_dir(path: impl AsRef<Path>) -> io::Result<impl Iterator<Item = DirEntry>> {
    let path = path.as_ref().to_path_buf();
    let entries = noted(&path, std::fs::read_dir(&path))?;
    Ok(entries.filter_map(move |entry| noted(&path, entry).ok()))
}

/// 是不是一个文件，跟着链接走。断开了也说不是，但会记下。
pub fn is_file(path: impl AsRef<Path>) -> bool {
    metadata(path).is_ok_and(|info| info.is_file())
}

/// 是不是一个文件夹，跟着链接走。断开了也说不是，但会记下。
pub fn is_dir(path: impl AsRef<Path>) -> bool {
    metadata(path).is_ok_and(|info| info.is_dir())
}

/// 去掉链接和 `..` 的真实路径。
pub fn canonicalize(path: impl AsRef<Path>) -> io::Result<PathBuf> {
    let path = path.as_ref();
    noted(path, path.canonicalize())
}

/// 这个文件刚才没读成，或者现在读不动。原因是内容不对的为假。
pub fn is_lost(path: &Path) -> bool {
    failed(path) || unreadable(path)
}

/// 这个文件刚才没读成。
pub(crate) fn failed(path: &Path) -> bool {
    LOST.with_borrow(|lost| lost.iter().any(|known| known.path == path))
}

/// 断开的几个文件，没有权限的不算。结论要记下来以后接着用的，把它一起记着。
#[derive(Clone, Debug, Default)]
pub struct Breaks(pub(crate) Vec<Lost>);

impl Breaks {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// 接着用以前的结论时，把当时断开的重新记下，和刚刚又看过一遍一样。
    pub fn note_again(&self) {
        self.0.iter().cloned().for_each(note);
    }
}

/// 从这次读开始到现在断开的。
pub fn breaks() -> Breaks {
    let broken = |lost: &&Lost| lost.cause != Cause::Denied;
    LOST.with_borrow(|lost| Breaks(lost.iter().filter(broken).cloned().collect()))
}

/// 文件现在打不开或者读不动：被别的程序占着、没有权限、刚被挪走。
pub(crate) fn unreadable(path: &Path) -> bool {
    let read = File::open(path).and_then(|mut file| file.read(&mut [0]));
    read.is_err()
}

/// 忘掉以前记下的。每次插件调用、批处理里每个文件开头 SDK 都会做，插件不用自己做。
pub fn forget() {
    LOST.with_borrow_mut(Vec::clear);
}

fn note(new: Lost) {
    LOST.with_borrow_mut(|lost| {
        if !lost.contains(&new) {
            lost.push(new);
        }
    });
}

impl DiskFile {
    pub fn metadata(&self) -> io::Result<Metadata> {
        self.file.metadata()
    }

    /// 要系统句柄的（内存映射）用它，从这里读的不记。
    pub fn as_file(&self) -> &File {
        &self.file
    }
}

/// 系统报的错记下来。跳转不经过这里：位置不对是文件里写的数字不对。
fn noted<T>(path: &Path, read: io::Result<T>) -> io::Result<T> {
    read.inspect_err(|error| {
        let code = error.raw_os_error();
        if let Some(cause) = Cause::of(error.kind(), code, cfg!(windows)) {
            eprintln!("cannot read {}: {error}", path.display());
            let path = path.to_path_buf();
            note(Lost { path, cause, code });
        }
    })
}

impl Read for DiskFile {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        noted(&self.path, self.file.read(buffer))
    }

    fn read_to_end(&mut self, bytes: &mut Vec<u8>) -> io::Result<usize> {
        noted(&self.path, self.file.read_to_end(bytes))
    }
}

/// 只有共享引用时也能读，和 [`File`] 一样。
impl Read for &DiskFile {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        noted(&self.path, (&self.file).read(buffer))
    }
}

impl Seek for DiskFile {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.file.seek(to)
    }
}

impl Seek for &DiskFile {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        (&self.file).seek(to)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 每种错算哪一类；Windows 的错误号只在 Windows 上认。
    #[test]
    fn errors_are_sorted_by_whether_they_pass() {
        use Cause::{Denied, Passing, Strange};
        for (kind, code, windows, expected) in [
            (ErrorKind::PermissionDenied, Some(13), false, Some(Denied)),
            (ErrorKind::PermissionDenied, Some(5), true, Some(Denied)),
            (ErrorKind::Other, Some(225), true, Some(Denied)),
            (ErrorKind::Other, Some(226), true, Some(Denied)),
            (ErrorKind::Other, Some(1260), true, Some(Denied)),
            (ErrorKind::Other, Some(225), false, Some(Strange)),
            (ErrorKind::NotFound, Some(2), true, None),
            (ErrorKind::NotFound, Some(2), false, None),
            (ErrorKind::NotFound, Some(53), true, Some(Passing)),
            (ErrorKind::Other, Some(32), true, Some(Passing)),
            (ErrorKind::NotADirectory, Some(20), false, None),
            (ErrorKind::UnexpectedEof, None, false, None),
            (ErrorKind::InvalidInput, Some(22), false, None),
            (ErrorKind::TimedOut, Some(110), false, Some(Passing)),
            (
                ErrorKind::StaleNetworkFileHandle,
                Some(116),
                false,
                Some(Passing),
            ),
            (ErrorKind::Other, Some(5), false, Some(Strange)),
        ] {
            let found = Cause::of(kind, code, windows);
            assert_eq!(found, expected, "{kind:?} {code:?} windows={windows}");
        }
    }

    /// 记着的结论带着断开的，换一个文件接着用时照样算断开。
    #[test]
    fn breaks_can_be_noted_again() {
        forget();
        let lost = Lost {
            path: "a".into(),
            cause: Cause::Strange,
            code: Some(5),
        };
        note(lost.clone());
        note(Lost {
            cause: Cause::Denied,
            ..lost
        });
        let kept = breaks();
        assert_eq!(kept.0.len(), 1);
        forget();
        assert!(breaks().is_empty());
        kept.note_again();
        assert!(!breaks().is_empty() && failed(Path::new("a")));
        forget();
    }
}
