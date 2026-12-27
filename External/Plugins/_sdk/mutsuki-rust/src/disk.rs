//! 打开和读磁盘上的文件，记下磁盘自己出的错。
//!
//! 解析器和第三方解码库把「内容不对」和「读到一半断开」都说成同一种错，从原因里分不出来。所以在最底下按错误种类记：
//! 打不开、读的时候系统报错（网络盘断开、没有权限、被占着）算这次没读成；读到头了、位置不对是文件内容的事，不记。
//! 批处理（[`crate::candidates`]）每读一个文件看一次有没有记下的，库把错误吞掉了也认得出来。
//!
//! 要读的文件自己没读成，不管为什么都等下次。旁边的文件分两种：没有权限、被安全软件拦下的过多久都一样，当成没有这个
//! 文件；断开、被占着的才是暂时的（[`broken_off`]）。

use std::{
    cell::RefCell,
    fs::{DirEntry, File, Metadata},
    io::{self, ErrorKind, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

thread_local! {
    /// 这个线程上没读成的文件。只由 [`forget`] 清空：批处理在每读一个文件以前，别的调用在开头。
    static LOST: RefCell<Vec<(PathBuf, Cause)>> = const { RefCell::new(Vec::new()) };
}

/// 为什么没读成。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Cause {
    /// 没有权限，或者被安全软件拦下。
    Denied,
    /// 断开、被占着，过一会儿可能就好。
    BrokenOff,
}

impl Cause {
    /// 文件不在、内容不对的没有：旁边可有可无的文件常常不在，位置不对是文件里写的数字不对。
    fn of(error: &io::Error) -> Option<Self> {
        // Windows 拦下病毒、可能不需要的软件，和组策略不许的，标准库没有归到没有权限里。
        const BLOCKED: [i32; 3] = [225, 226, 1260];
        match error.kind() {
            ErrorKind::NotFound
            | ErrorKind::NotADirectory
            | ErrorKind::Interrupted
            | ErrorKind::UnexpectedEof
            | ErrorKind::InvalidData
            | ErrorKind::InvalidInput => None,
            ErrorKind::PermissionDenied => Some(Self::Denied),
            _ if cfg!(windows)
                && error
                    .raw_os_error()
                    .is_some_and(|code| BLOCKED.contains(&code)) =>
            {
                Some(Self::Denied)
            }
            _ => Some(Self::BrokenOff),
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

/// 这个文件刚才没读成，或者现在读不动。原因是内容不对的为假。
pub fn is_lost(path: &Path) -> bool {
    failed(path) || unreadable(path)
}

/// 这个文件刚才没读成。
pub(crate) fn failed(path: &Path) -> bool {
    LOST.with_borrow(|lost| lost.iter().any(|(known, _)| known == path))
}

/// 从这次读开始到现在，有没有哪个文件断开了。没有权限的不算。结论要记下来以后接着用的，先看它。
pub fn broken_off() -> bool {
    LOST.with_borrow(|lost| lost.iter().any(|(_, cause)| *cause == Cause::BrokenOff))
}

/// 文件现在打不开或者读不动：被别的程序占着、没有权限、刚被挪走。
pub(crate) fn unreadable(path: &Path) -> bool {
    let read = File::open(path).and_then(|mut file| file.read(&mut [0]));
    read.is_err()
}

/// 忘掉以前记下的。
pub(crate) fn forget() {
    LOST.with_borrow_mut(Vec::clear);
}

fn note(path: &Path, cause: Cause, error: &io::Error) {
    eprintln!("cannot read {}: {error}", path.display());
    LOST.with_borrow_mut(|lost| {
        let known = |(known, why): &(PathBuf, Cause)| known == path && *why == cause;
        if !lost.iter().any(known) {
            lost.push((path.to_path_buf(), cause));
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
        if let Some(cause) = Cause::of(error) {
            note(path, cause, error);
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
