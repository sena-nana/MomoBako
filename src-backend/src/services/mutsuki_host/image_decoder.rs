//! 图片解码插件的调用：宿主自己解不开的扩展名，交给声明了 `contributes.imageDecoder` 的进程插件。
//!
//! 哪个扩展名归哪个插件在加载一代插件时算好（[`DecoderTable`]），重载时整张换掉。一次解码的往返：宿主在插件的
//! 数据目录里定一个临时文件名，把源文件路径、要多大和这个名字交给插件；插件把解好、摆正的图写进去；宿主按自己的图片
//! 解码读出来再删掉。像素不走 JSON 管道。
//!
//! 解一个文件时让插件进程退出或超时的，记住这个文件，内容没变以前不再送：不然滚动一次列表就会让插件反复重启，
//! 失败次数用完以后别的图也解不了。

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

use image::DynamicImage;
use serde::Deserialize;

use super::{active_host, call_plugin};
use crate::services::image_codec;
use crate::services::plugin_error::{ends_process, was_not_sent};
use crate::services::repository::{image_decoder_of, plugin_data_dir, NativePluginSpec};

/// 插件刚重启过或排队时被打断的，调用没有发出去；最多等这么久再报失败。
const RETRY_FOR: Duration = Duration::from_secs(3);
const RETRY_EVERY: Duration = Duration::from_millis(200);
/// 插件写的结果最多这么大，够放一张 8192×8192 的不压缩图。
const MAX_OUTPUT: u64 = 512 * 1024 * 1024;

static NEXT_OUTPUT: AtomicU64 = AtomicU64::new(1);

/// 插件解出的图，已经摆正。
pub struct PluginImage {
    pub image: DynamicImage,
    /// 缩小以前的宽高。
    pub width: u32,
    pub height: u32,
}

/// 插件交回的结果；图在临时文件里。
#[derive(Deserialize)]
struct DecodeReply {
    width: Option<u32>,
    height: Option<u32>,
}

#[derive(Clone)]
struct Decoder {
    plugin_id: String,
    action: String,
    /// 临时文件放在哪。
    folder: PathBuf,
}

/// 认一份文件用的：路径、大小、修改时间。
type FileMark = (PathBuf, u64, Option<SystemTime>);

/// 一代插件里的图片解码插件。
#[derive(Default)]
pub(super) struct DecoderTable {
    by_extension: BTreeMap<String, Decoder>,
    /// 让插件进程退出或超时的文件。重载插件后重新算。
    fatal: Mutex<HashSet<FileMark>>,
}

impl DecoderTable {
    /// 按清单排出扩展名归谁。随附插件优先，其余按插件 ID；宿主自己会解的不交出去。
    pub(super) fn new(service_root: &Path, specs: &[NativePluginSpec]) -> Self {
        let mut manifests = specs.iter().map(|spec| &spec.manifest).collect::<Vec<_>>();
        manifests.sort_by_key(|manifest| (manifest.source != "builtin", &manifest.plugin_id));
        let mut by_extension = BTreeMap::new();
        for manifest in manifests {
            let declared = match image_decoder_of(manifest) {
                None => continue,
                Some(Ok(declared)) => declared,
                Some(Err(reason)) => {
                    crate::app_log!(
                        "warn",
                        "plugin",
                        "imageDecoderIgnored",
                        "图片解码插件的声明不合规则，没有用它。",
                        serde_json::json!({ "pluginId": manifest.plugin_id, "reason": reason })
                    );
                    continue;
                }
            };
            let decoder = Decoder {
                plugin_id: manifest.plugin_id.clone(),
                action: declared.action,
                folder: plugin_data_dir(service_root, &manifest.plugin_id).join("decoded"),
            };
            for extension in declared.extensions {
                if !image_codec::is_image_extension(&extension) {
                    by_extension
                        .entry(extension)
                        .or_insert_with(|| decoder.clone());
                }
            }
        }
        Self {
            by_extension,
            fatal: Mutex::default(),
        }
    }

    fn supports(&self, extension: &str) -> bool {
        self.by_extension
            .contains_key(&extension.to_ascii_lowercase())
    }

    fn decode(&self, path: &Path, extension: &str, max_edge: u32) -> Result<PluginImage, String> {
        let decoder = self
            .by_extension
            .get(&extension.to_ascii_lowercase())
            .ok_or_else(|| format!("没有能打开 .{extension} 的解码插件"))?;
        let mark = file_mark(path)?;
        if self.is_fatal(&mark) {
            return Err("上次解这个文件时解码插件出错退出了，文件没变就不再试".to_string());
        }
        decoder.run(path, max_edge).inspect_err(|error| {
            if ends_process(error) {
                if let Ok(mut fatal) = self.fatal.lock() {
                    fatal.insert(mark);
                }
            }
        })
    }

    fn is_fatal(&self, mark: &FileMark) -> bool {
        self.fatal.lock().is_ok_and(|fatal| fatal.contains(mark))
    }
}

impl Decoder {
    /// 让插件解一张图，读出它写的结果。
    fn run(&self, path: &Path, max_edge: u32) -> Result<PluginImage, String> {
        let source = path
            .to_str()
            .ok_or_else(|| "文件路径里有不能交给插件的字符".to_string())?;
        fs::create_dir_all(&self.folder).map_err(|error| format!("临时目录建不了：{error}"))?;
        let output = OutputFile(self.folder.join(format!(
            "{}-{}",
            std::process::id(),
            NEXT_OUTPUT.fetch_add(1, Ordering::Relaxed)
        )));
        let reply = self.call(serde_json::json!({
            "absolutePath": source,
            "maxEdge": max_edge,
            "outputPath": output.0,
        }))?;
        let reply = serde_json::from_value::<DecodeReply>(reply)
            .map_err(|error| format!("解码插件的结果看不懂：{error}"))?;
        let size = fs::metadata(&output.0)
            .map_err(|_| "解码插件没有写出图片".to_string())?
            .len();
        if size > MAX_OUTPUT {
            return Err(format!("解码插件写的图片太大：{size} 字节"));
        }
        let image = image_codec::decode_file(&output.0, max_edge)
            .map_err(|error| format!("解码插件写的图片读不出来：{error}"))?;
        // 没写宽高，或者写得比交回的图还小，就用图自己的。
        let (width, height) = match (reply.width, reply.height) {
            (Some(width), Some(height)) if width >= image.width() && height >= image.height() => {
                (width, height)
            }
            _ => (image.width(), image.height()),
        };
        Ok(PluginImage {
            image,
            width,
            height,
        })
    }

    /// 发出调用。前一个文件刚让插件重启时，这次调用会在发出以前被退回，等一会儿再发。
    fn call(&self, payload: serde_json::Value) -> Result<serde_json::Value, String> {
        let deadline = Instant::now() + RETRY_FOR;
        loop {
            match call_plugin(&self.plugin_id, &self.action, payload.clone()) {
                Err(error) if was_not_sent(&error) && Instant::now() < deadline => {
                    std::thread::sleep(RETRY_EVERY);
                }
                result => return result,
            }
        }
    }
}

/// 插件写结果的临时文件，不管成没成都删掉。
struct OutputFile(PathBuf);

impl Drop for OutputFile {
    fn drop(&mut self) {
        match fs::remove_file(&self.0) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => crate::app_log!(
                "warn",
                "plugin",
                "decodedFileLeft",
                "解码用的临时文件删不掉。",
                serde_json::json!({
                    "path": self.0.display().to_string(),
                    "error": error.to_string(),
                })
            ),
            _ => {}
        }
    }
}

fn file_mark(path: &Path) -> Result<FileMark, String> {
    let info = fs::metadata(path).map_err(|error| format!("文件读不出来：{error}"))?;
    Ok((path.to_path_buf(), info.len(), info.modified().ok()))
}

/// 有没有插件能解这个扩展名（大小写都行）。宿主自己会解的不算。
pub fn plugin_decodes(extension: &str) -> bool {
    active_host().is_ok_and(|host| host.decoders().supports(extension))
}

/// 让插件解一个本机文件，最长边不超过 `max_edge`。
pub fn decode_image_with_plugin(
    path: &Path,
    extension: &str,
    max_edge: u32,
) -> Result<PluginImage, String> {
    active_host()?.decoders().decode(path, extension, max_edge)
}
