//! 数动图有几帧，和同步时最多为它读多少。
//!
//! 数帧不解画面，但 GIF 要从头走到尾。同步一次交来几十个文件，宿主单次调用限 30 秒，所以每个文件、每次调用读
//! 多少字节都有上限，每次调用花多久也有。文件自己太大的记一笔 [`UNCOUNTED`]，以后不再读；
//! 这次份额用完没数完的留空，下次同步再数。
//! 一次数不完的排到下次的最后面（[`unfinished_last`]），不会每次都挡在别的文件前面。
//! 尺寸和 EXIF 另算，不受影响。

use std::cell::Cell;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use momobako_mutsuki_plugin_sdk::disk::{self, DiskFile};
use momobako_mutsuki_plugin_sdk::{candidates::put_number, PluginCallEnvelope};
use serde_json::{Map, Value};

/// 太大、没有数帧的文件写这个字段。用户手动「读取」时照样数。
pub(crate) const UNCOUNTED: &str = "framesUncounted";
/// 同步时一个文件、一次调用最多读这么多，一次调用从头一次数帧算起最多花这么久。只有头几 KB 的静态 PNG、WebP 几乎不占。
const FILE_BYTES: u64 = 64 * 1024 * 1024;
const CALL_BYTES: u64 = 256 * 1024 * 1024;
const CALL_TIME: Duration = Duration::from_secs(8);

/// 最多记住这么多个没数完的文件，多了忘掉最早的。
const UNFINISHED_LIMIT: usize = 1024;

/// 上次数到一半就停了的文件，先没数完的在前。插件重启以后清空。
static UNFINISHED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

fn unfinished() -> MutexGuard<'static, Vec<PathBuf>> {
    UNFINISHED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// 记下这个文件数完了没有。又没数完的重新排到最后。
fn note_counted(path: &Path, finished: bool) {
    let mut files = unfinished();
    files.retain(|known| known != path);
    if !finished {
        if files.len() >= UNFINISHED_LIMIT {
            files.remove(0);
        }
        files.push(path.to_path_buf());
    }
}

/// 上次没数完的挪到这一批的最后，几个之间先没数完的在前：轮着来，一个数不完的大文件不会一直占着份额。
pub(crate) fn unfinished_last(mut request: PluginCallEnvelope) -> PluginCallEnvelope {
    let files = unfinished();
    if files.is_empty() {
        return request;
    }
    if let Some(entries) = request.payload["entries"].as_array_mut() {
        entries.sort_by_cached_key(|entry| {
            let path = Path::new(entry["absolutePath"].as_str().unwrap_or_default());
            files
                .iter()
                .position(|known| known == path)
                .map_or(0, |at| at + 1)
        });
    }
    request
}

/// 一次调用里还能读多少。
pub(crate) struct Counting {
    each: u64,
    left: Cell<u64>,
    time: Option<Duration>,
    /// 数到什么时候为止，头一次数帧时定下。读 EXIF 花的时间不算在里面。
    until: Cell<Option<Instant>>,
    spent: Cell<bool>,
}

impl Counting {
    /// 一个文件最多读 `each` 字节，一共最多 `total` 字节、`time` 这么久。
    pub(crate) fn new(each: u64, total: u64, time: Option<Duration>) -> Self {
        Self {
            each,
            left: Cell::new(total),
            time,
            until: Cell::new(None),
            spent: Cell::new(false),
        }
    }

    pub(crate) fn for_sync() -> Self {
        Self::new(FILE_BYTES, CALL_BYTES, Some(CALL_TIME))
    }

    pub(crate) fn unlimited() -> Self {
        Self::new(u64::MAX, u64::MAX, None)
    }

    /// 这次调用不能再数了。
    pub(crate) fn spent(&self) -> bool {
        self.spent.get()
    }
}

/// 读到一半为什么停下。
#[derive(Clone, Copy)]
enum Stop {
    /// 这个文件太大。
    File,
    /// 这次调用读够了，或者时间到了。
    Call,
}

/// 记着读了多少的文件，到了上限就报错。跳过去的不算。
struct Metered<'a> {
    file: DiskFile,
    counting: &'a Counting,
    read: u64,
    stop: Option<Stop>,
}

impl Metered<'_> {
    fn stopped(&mut self, stop: Stop) -> io::Error {
        self.stop = Some(stop);
        io::Error::other("读到了上限")
    }
}

impl Read for Metered<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let counting = self.counting;
        if self.read >= counting.each {
            return Err(self.stopped(Stop::File));
        }
        let late = counting
            .until
            .get()
            .is_some_and(|until| Instant::now() >= until);
        if late || counting.left.get() == 0 {
            return Err(self.stopped(Stop::Call));
        }
        let room = (counting.each - self.read).min(counting.left.get());
        let room = usize::try_from(room).map_or(buffer.len(), |room| room.min(buffer.len()));
        let count = self.file.read(&mut buffer[..room])?;
        self.read += count as u64;
        counting.left.set(counting.left.get() - count as u64);
        Ok(count)
    }
}

impl Seek for Metered<'_> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.file.seek(to)
    }
}

/// 有几帧，会动的再写放一遍多久。静态的写 1，下次同步就不再读。数不出来的留空，记一行原因。
pub(crate) fn motion_fields(path: &Path, counting: &Counting, fields: &mut Map<String, Value>) {
    if counting.spent() {
        return;
    }
    let file = match disk::open(path) {
        Ok(file) => file,
        Err(error) => return eprintln!("image parser cannot count the frames: {error}"),
    };
    if counting.until.get().is_none() {
        let until = counting.time.map(|time| Instant::now() + time);
        counting.until.set(until);
    }
    let mut file = BufReader::new(Metered {
        file,
        counting,
        read: 0,
        stop: None,
    });
    let motion = momobako_motion::read(&mut file);
    note_counted(path, !matches!(file.get_ref().stop, Some(Stop::Call)));
    match motion {
        Ok(motion) => {
            // 扩展名写成 png 的 JPEG 这类认不出帧，也不会动。
            let frames = motion.as_ref().map_or(1, |motion| motion.frames.len());
            put_number(fields, "frameCount", Some(frames as u64));
            if let Some(motion) = motion.filter(momobako_motion::Motion::animated) {
                put_number(fields, "durationMs", Some(motion.duration_ms()));
            }
        }
        Err(error) => match file.get_ref().stop {
            Some(Stop::File) => {
                eprintln!("image parser leaves the frames of a large picture uncounted");
                fields.insert(UNCOUNTED.into(), true.into());
            }
            Some(Stop::Call) => {
                eprintln!("image parser counts the remaining frames at the next sync");
                counting.spent.set(true);
            }
            None => eprintln!("image parser cannot count the frames: {error}"),
        },
    }
}
