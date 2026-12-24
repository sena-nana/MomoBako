//! 一次性的解码工作进程，和起它、等它的那一头。
//!
//! 插件用自己的可执行文件带 [`WORKER_ARGUMENT`] 起一个子进程，从标准输入给一条请求，从标准输出收一条结果。
//! 崩溃、超时和内存超过上限（`limits.rs`）都只结束这个子进程。时限比宿主等一次调用的 30 秒短，插件来得及把原因交回去。

use std::fs::File;
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::DynamicImage;
use serde::{Deserialize, Serialize};

use crate::{formats, limits};

pub const WORKER_ARGUMENT: &str = "--decode-one";
/// 解一张图最多这么久。
pub const TIME_LIMIT: Duration = Duration::from_secs(20);
/// 整个文件要读进内存再解，最多这么大。相机 RAW 很少超过 150 MiB。
const MAX_FILE: u64 = 512 * 1024 * 1024;

/// 宿主 `image.decode` 的载荷。
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DecodeRequest {
    pub absolute_path: PathBuf,
    /// 最长边要到多少像素；交回的图不超过它。
    pub max_edge: u32,
    /// 结果写到这里，宿主读完就删。
    pub output_path: PathBuf,
}

/// 交给宿主的结果：摆正以后、缩小以前的宽高。相机 RAW 是所用预览图的，不是传感器的。
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Decoded {
    pub width: u32,
    pub height: u32,
}

/// 起一个工作进程解这张图，等到有结果、超时或它自己退出。
pub fn decode_in_worker(
    executable: &Path,
    request: &DecodeRequest,
    limit: Duration,
) -> Result<Decoded, String> {
    let input = serde_json::to_vec(request).map_err(|error| error.to_string())?;
    let mut child = worker_command(executable)
        .spawn()
        .map_err(|error| format!("解码进程起不来：{error}"))?;
    // 子进程要等到请求才开始干活，这时套上限制来得及。
    let answer = limits::confine(&child).and_then(|()| exchange(&mut child, &input, limit));
    // 有没有结果都收走子进程：正常时它已经退出，超时的在这里结束。
    let _ = child.kill();
    let status = child.wait().map_err(|error| error.to_string())?;
    let answer = answer?;
    if answer.is_empty() {
        return Err(format!("文件内容异常，解码中断（{status}）"));
    }
    serde_json::from_slice::<Result<Decoded, String>>(&answer)
        .map_err(|error| format!("解码进程的结果看不懂：{error}"))?
}

/// 送进请求，读到标准输出关闭为止。
fn exchange(child: &mut Child, input: &[u8], limit: Duration) -> Result<Vec<u8>, String> {
    let (Some(mut stdin), Some(mut stdout)) = (child.stdin.take(), child.stdout.take()) else {
        return Err("解码进程的管道没有接上".into());
    };
    // 写不进去说明它已经退出，原因由下面读到的空结果给出。
    let _ = stdin.write_all(input);
    drop(stdin);
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let mut answer = Vec::new();
        let read = stdout.read_to_end(&mut answer).map(|_| answer);
        let _ = sender.send(read);
    });
    match receiver.recv_timeout(limit) {
        Ok(answer) => answer.map_err(|error| format!("解码进程的结果读不出来：{error}")),
        Err(RecvTimeoutError::Timeout) => Err(format!("超过 {} 秒还没解完", limit.as_secs())),
        Err(RecvTimeoutError::Disconnected) => Err("解码进程的结果读不出来".into()),
    }
}

fn worker_command(executable: &Path) -> Command {
    let mut command = Command::new(executable);
    command
        .arg(WORKER_ARGUMENT)
        // HEIC 解码默认占满所有核；每个线程还要预留地址空间，核多的机器上会碰到内存上限。
        .env("RAYON_NUM_THREADS", "4")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        // 崩溃时的 panic 说明会进标准错误；宿主读的是插件的标准错误，不让它混进去。
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // 宿主没有控制台时，不加这个标志每解一张图都会闪一个黑窗口。
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

/// 工作进程的全部工作：读一条请求、解一张图、写一条结果。
pub fn run_worker() {
    limits::limit_own_memory();
    let mut input = Vec::new();
    let result = std::io::stdin()
        .read_to_end(&mut input)
        .map_err(|error| error.to_string())
        .and_then(|_| {
            serde_json::from_slice::<DecodeRequest>(&input).map_err(|error| error.to_string())
        })
        .and_then(|request| {
            std::panic::catch_unwind(|| decode_one(&request))
                .unwrap_or_else(|_| Err("文件内容异常，解码中断".into()))
        });
    // 写不出去说明插件已经不等了。
    let _ = serde_json::to_writer(std::io::stdout(), &result);
}

/// 读文件、解码、缩到要的大小、写成 PNG。
pub(crate) fn decode_one(request: &DecodeRequest) -> Result<Decoded, String> {
    if request.max_edge == 0 {
        return Err("要的图边长不能是 0".into());
    }
    let size = std::fs::metadata(&request.absolute_path)
        .map_err(|error| format!("文件读不出来：{error}"))?
        .len();
    if size > MAX_FILE {
        return Err(format!("文件太大：{size} 字节"));
    }
    let bytes =
        std::fs::read(&request.absolute_path).map_err(|error| format!("文件读不出来：{error}"))?;
    let image = formats::decode(&bytes, request.max_edge)?;
    drop(bytes);
    let decoded = Decoded {
        width: image.width(),
        height: image.height(),
    };
    if decoded.width == 0 || decoded.height == 0 {
        return Err("图片没有画面".into());
    }
    let fits = decoded.width.max(decoded.height) <= request.max_edge;
    let image = if fits {
        image
    } else {
        image.thumbnail(request.max_edge, request.max_edge)
    };
    write_png(image, &request.output_path)?;
    Ok(decoded)
}

/// 写成 8 位 PNG。文件只用一次，用最快的压缩。
fn write_png(image: DynamicImage, path: &Path) -> Result<(), String> {
    let image = if image.color().has_alpha() {
        DynamicImage::ImageRgba8(image.into_rgba8())
    } else {
        DynamicImage::ImageRgb8(image.into_rgb8())
    };
    let file = File::create(path).map_err(|error| format!("结果写不出来：{error}"))?;
    let mut writer = BufWriter::new(file);
    image
        .write_with_encoder(PngEncoder::new_with_quality(
            &mut writer,
            CompressionType::Fast,
            FilterType::Sub,
        ))
        .map_err(|error| format!("结果写不出来：{error}"))?;
    writer
        .flush()
        .map_err(|error| format!("结果写不出来：{error}"))
}
