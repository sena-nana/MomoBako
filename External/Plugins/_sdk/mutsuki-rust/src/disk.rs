//! 打开和读磁盘上的文件，记下磁盘自己出的错。
//!
//! 解析器和第三方解码库把「内容不对」和「读到一半断开」都说成同一种错，从原因里分不出来。所以在最底下按错误种类记：
//! 打不开、读的时候系统报错（网络盘断开、没有权限、被占着）算这次没读成；读到头了、位置不对是文件内容的事，不记。
//! 批处理（[`crate::candidates`]）每读一个文件看一次有没有记下的，库把错误吞掉了也认得出来。

use std::{
    cell::RefCell,
    fs::{File, Metadata},
    io::{self, ErrorKind, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

thread_local! {
    /// 这个线程上没读成的文件。批处理每读一个文件以前清空，重新打开一个文件时去掉它的。
    static LOST: RefCell<Vec<PathBuf>> = const { RefCell::new(Vec::new()) };
}

/// 打开着的文件，用起来和 [`File`] 一样。
#[derive(Debug)]
pub struct DiskFile {
    file: File,
    path: PathBuf,
}

/// 打开一个文件。文件不在时不记：旁边可有可无的文件常常没有。
pub fn open(path: impl AsRef<Path>) -> io::Result<DiskFile> {
    let path = path.as_ref();
    LOST.with_borrow_mut(|lost| lost.retain(|known| known != path));
    let file = File::open(path).inspect_err(|error| {
        if error.kind() != ErrorKind::NotFound {
            note(path, error);
        }
    })?;
    let path = path.to_path_buf();
    Ok(DiskFile { file, path })
}

/// 整个读进来。
pub fn read(path: impl AsRef<Path>) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    open(path)?.read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// 这个文件刚才没读成，或者现在读不动。原因是内容不对的为假。
pub fn is_lost(path: &Path) -> bool {
    LOST.with_borrow(|lost| lost.iter().any(|known| known == path)) || unreadable(path)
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

/// 从上次 [`forget`] 起有没有哪个文件没读成。
pub(crate) fn any_lost() -> bool {
    LOST.with_borrow(|lost| !lost.is_empty())
}

fn note(path: &Path, error: &io::Error) {
    eprintln!("cannot read {}: {error}", path.display());
    LOST.with_borrow_mut(|lost| {
        if !lost.iter().any(|known| known == path) {
            lost.push(path.to_path_buf());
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

/// 位置不对时系统也报错，那是文件里写的数字不对，所以只有读的时候记，跳转不记。
fn noted<T>(path: &Path, read: io::Result<T>) -> io::Result<T> {
    let content = |kind| {
        matches!(
            kind,
            ErrorKind::Interrupted
                | ErrorKind::UnexpectedEof
                | ErrorKind::InvalidData
                | ErrorKind::InvalidInput
        )
    };
    read.inspect_err(|error| {
        if !content(error.kind()) {
            note(path, error);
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
