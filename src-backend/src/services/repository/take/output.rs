//! 往外写：文件夹或者压缩包。已有的文件绝不动，重名的加数字；写到一半的删掉。

use super::*;
use zip::write::SimpleFileOptions;

/// 一个文件没写成。
pub(super) enum Halt {
    /// 整件事都停下：取消了、压缩包写坏了。
    Stop(String),
    /// 盘满了，后面的也写不下。
    Full,
    /// 只跳过这一个。
    Skip(String),
}

/// 读写一段时要知道的事。
pub(super) struct Copying<'a> {
    pub(super) cancellation: &'a dyn CancellationCheck,
    /// 又写了多少字节。
    pub(super) wrote: &'a dyn Fn(u64),
}

pub(super) enum Output {
    Folder(FolderOutput),
    Archive(ArchiveOutput),
}

impl Output {
    /// 在最上面占一个文件夹，交回它实际的名字。
    pub(super) fn open_folder(&mut self, name: &Name) -> Result<String, Halt> {
        match self {
            Self::Folder(output) => output.open_folder(name),
            Self::Archive(output) => Ok(output.names.settle("", name)),
        }
    }

    /// 写一个文件，`folder` 是在输出里的上级。交回它在输出里的路径。
    pub(super) fn put(
        &mut self,
        folder: &str,
        name: &Name,
        file: &Path,
        copying: &Copying<'_>,
    ) -> Result<String, Halt> {
        match self {
            Self::Folder(output) => output.put(folder, name, file, copying),
            Self::Archive(output) => output.put(folder, name, file, copying),
        }
    }

    /// 全部写完，交回写好的文件夹或压缩包。
    pub(super) fn finish(self) -> Result<PathBuf, Halt> {
        match self {
            Self::Folder(output) => Ok(output.root),
            Self::Archive(output) => output.finish(),
        }
    }

    /// 盘满了怎么说：文件夹里写好的留着，没写完的压缩包打不开，整个删掉。
    pub(super) fn disk_full(&self) -> String {
        match self {
            Self::Folder(_) => "磁盘写满了。已经写好的留着，没写完的删掉了。",
            Self::Archive(_) => "磁盘写满了，压缩包没写完，已经删掉。",
        }
        .to_string()
    }

    /// 文件在磁盘上的完整位置；压缩包里的只有包里的路径。
    pub(super) fn shown(&self, inside: &str) -> String {
        match self {
            Self::Folder(output) => {
                let mut place = output.root.clone();
                place.extend(inside.split('/'));
                place.display().to_string()
            }
            Self::Archive(_) => inside.to_string(),
        }
    }
}

pub(super) struct FolderOutput {
    root: PathBuf,
    /// 最外层中途没了就算写不进去：暂存删掉以后不能又建出来。
    fixed: bool,
}

impl FolderOutput {
    pub(super) fn new(root: PathBuf) -> Self {
        Self { root, fixed: false }
    }

    /// 写进暂存。
    pub(super) fn staged(root: PathBuf) -> Self {
        Self { root, fixed: true }
    }

    /// `create_dir` 遇到已有的会失败，正好用来换下一个名字。
    fn open_folder(&self, name: &Name) -> Result<String, Halt> {
        for number in 1.. {
            let name = name.attempt(number);
            match fs::create_dir(self.root.join(&name)) {
                Ok(()) => return Ok(name),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(write_failure(error)),
            }
        }
        unreachable!("数字用不完")
    }

    /// `create_new` 保证只写新文件：先看有没有再写，中间别的软件可能放进来一个。
    fn put(
        &self,
        folder: &str,
        name: &Name,
        file: &Path,
        copying: &Copying<'_>,
    ) -> Result<String, Halt> {
        let mut source = File::open(file).map_err(read_failure)?;
        if !self.fixed {
            fs::create_dir_all(&self.root).map_err(write_failure)?;
        }
        // 往下一级一级建，不会顺手把最外层也建出来。
        let mut parent = self.root.clone();
        for part in folder.split('/').filter(|part| !part.is_empty()) {
            parent.push(part);
            match fs::create_dir(&parent) {
                Err(_) if parent.is_dir() => {}
                made => made.map_err(write_failure)?,
            }
        }
        let mut made = None;
        for number in 1.. {
            let name = name.attempt(number);
            let place = parent.join(&name);
            match OpenOptions::new().write(true).create_new(true).open(&place) {
                Ok(target) => {
                    made = Some((target, place, name));
                    break;
                }
                // Windows 上占着这个名字的是文件夹时，报的是没有权限。
                Err(_) if fs::symlink_metadata(&place).is_ok() => {}
                Err(error) => return Err(write_failure(error)),
            }
        }
        let (target, place, name) = made.expect("数字用不完");
        let unfinished = Unfinished(Some(place));
        // 半路退出时先关文件再删。
        let mut target = target;
        copy(&mut source, &mut target, copying)?;
        // 修改时间照旧，按时间排的软件才排得对。设不上不算失败。
        let modified = source.metadata().and_then(|info| info.modified());
        if let Err(error) = modified.and_then(|modified| target.set_modified(modified)) {
            crate::app_log!(
                "warn",
                "take",
                "timeLost",
                "导出的文件改不了修改时间。",
                serde_json::json!({ "file": name, "error": error.to_string() })
            );
        }
        unfinished.done();
        Ok(join_relative_path(folder, &name))
    }
}

/// 写到一半的文件，没说写完就删掉。
struct Unfinished(Option<PathBuf>);

impl Unfinished {
    fn done(mut self) {
        self.0 = None;
    }
}

impl Drop for Unfinished {
    fn drop(&mut self) {
        let Some(path) = self.0.take() else {
            return;
        };
        if let Err(error) = fs::remove_file(&path) {
            crate::app_log!(
                "warn",
                "take",
                "unfinishedLeft",
                "没写完的文件删不掉。",
                serde_json::json!({
                    "path": path.display().to_string(),
                    "error": error.to_string(),
                })
            );
        }
    }
}

pub(super) struct ArchiveOutput {
    // 先关掉文件再删：Windows 上开着的删不掉，字段照写的次序放手。
    writer: zip::ZipWriter<File>,
    place: PathBuf,
    names: TakenNames,
    unfinished: Unfinished,
}

/// 压缩包里已经用掉的路径，不分大小写：Windows 上解出来会撞。
#[derive(Default)]
struct TakenNames(HashSet<String>);

impl TakenNames {
    fn settle(&mut self, folder: &str, name: &Name) -> String {
        let mut names = (1..).map(|number| join_relative_path(folder, &name.attempt(number)));
        names
            .find(|name| self.0.insert(name.to_lowercase()))
            .expect("数字用不完")
    }
}

impl ArchiveOutput {
    /// 建一个新的压缩包；这个名字有了就加数字。
    pub(super) fn create(wanted: &Path) -> Result<Self, String> {
        let name = wanted
            .file_name()
            .ok_or_else(|| "压缩包没有名字".to_string())?
            .to_string_lossy();
        let mut name = Name::file(&name);
        if !name.extension.eq_ignore_ascii_case(".zip") {
            name = Name::folder(&format!("{}{}", name.stem, name.extension)).with_extension("zip");
        }
        for number in 1.. {
            let place = wanted.with_file_name(name.attempt(number));
            match OpenOptions::new().write(true).create_new(true).open(&place) {
                Ok(file) => {
                    return Ok(Self {
                        writer: zip::ZipWriter::new(file),
                        unfinished: Unfinished(Some(place.clone())),
                        place,
                        names: TakenNames::default(),
                    })
                }
                Err(_) if fs::symlink_metadata(&place).is_ok() => {}
                Err(error) => {
                    return Err(match write_failure(error) {
                        Halt::Full => "磁盘写满了，压缩包建不了。".to_string(),
                        halt => halt.reason(),
                    })
                }
            }
        }
        unreachable!("数字用不完")
    }

    /// 没写成的这一个从包里撤掉，前面装好的不受连累。
    fn put(
        &mut self,
        folder: &str,
        name: &Name,
        file: &Path,
        copying: &Copying<'_>,
    ) -> Result<String, Halt> {
        let mut source = File::open(file).map_err(read_failure)?;
        let info = source.metadata().map_err(read_failure)?;
        let packed = name.extension.trim_start_matches('.').to_ascii_lowercase();
        // 本来就压过的再压一遍只费时间。
        let method = match PACKED.contains(&packed.as_str()) {
            true => zip::CompressionMethod::Stored,
            false => zip::CompressionMethod::Deflated,
        };
        let mut options = SimpleFileOptions::default()
            .compression_method(method)
            .large_file(info.len() >= u64::from(u32::MAX));
        if let Some(time) = info.modified().ok().and_then(zip_time) {
            options = options.last_modified_time(time);
        }
        let inside = self.names.settle(folder, name);
        let broken = |error: zip::result::ZipError| match error {
            zip::result::ZipError::Io(error) => write_failure(error).stop(),
            error => Halt::Stop(format!("压缩包写不出来：{error}")),
        };
        self.writer
            .start_file(inside.as_str(), options)
            .map_err(broken)?;
        match copy(&mut source, &mut self.writer, copying) {
            Err(halt) => {
                self.writer.abort_file().map_err(broken)?;
                Err(halt)
            }
            Ok(()) => Ok(inside),
        }
    }

    fn finish(self) -> Result<PathBuf, Halt> {
        let Self {
            writer,
            place,
            unfinished,
            ..
        } = self;
        writer
            .finish()
            .and_then(|file| Ok(file.sync_all()?))
            .map_err(|error| match error {
                zip::result::ZipError::Io(error) => write_failure(error),
                error => Halt::Stop(format!("压缩包写不出来：{error}")),
            })?;
        unfinished.done();
        Ok(place)
    }
}

/// 自己就是压缩过的格式。
const PACKED: &[&str] = &[
    "jpg", "jpeg", "png", "webp", "gif", "heic", "heif", "avif", "mp4", "mov", "mkv", "webm",
    "m4v", "mp3", "m4a", "aac", "ogg", "opus", "flac", "zip", "cbz", "7z", "cb7", "rar", "cbr",
    "gz", "bz2", "xz", "zst", "epub", "docx", "xlsx", "pptx", "woff2",
];

/// ZIP 里的时间不带时区，按 UTC 写。
fn zip_time(time: SystemTime) -> Option<zip::DateTime> {
    let time = OffsetDateTime::from(time);
    zip::DateTime::from_date_and_time(
        u16::try_from(time.year()).ok()?,
        time.month().into(),
        time.day(),
        time.hour(),
        time.minute(),
        time.second(),
    )
    .ok()
}

/// 一段一段抄，每段之间看一次取消。
fn copy(source: &mut File, target: &mut dyn Write, copying: &Copying<'_>) -> Result<(), Halt> {
    let mut buffer = vec![0_u8; 1024 * 1024];
    loop {
        copying.cancellation.checkpoint().map_err(Halt::Stop)?;
        let read = source.read(&mut buffer).map_err(read_failure)?;
        if read == 0 {
            return target.flush().map_err(write_failure);
        }
        target.write_all(&buffer[..read]).map_err(write_failure)?;
        (copying.wrote)(read as u64);
    }
}

impl Halt {
    /// 没法只跳过这一个，整件事停下。
    fn stop(self) -> Self {
        match self {
            Self::Skip(reason) => Self::Stop(reason),
            halt => halt,
        }
    }

    pub(super) fn reason(self) -> String {
        match self {
            Self::Stop(reason) | Self::Skip(reason) => reason,
            Self::Full => "磁盘写满了".to_string(),
        }
    }
}

fn read_failure(error: std::io::Error) -> Halt {
    Halt::Skip(format!("文件读不出来：{error}"))
}

/// 盘满了后面的也写不下，整件事停下；别的只算这一个。
fn write_failure(error: std::io::Error) -> Halt {
    use std::io::ErrorKind::{QuotaExceeded, StorageFull};
    match error.kind() {
        StorageFull | QuotaExceeded => Halt::Full,
        _ => Halt::Skip(format!("写不进去：{error}")),
    }
}
