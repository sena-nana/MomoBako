//! 打开设计源文件的插件调用：清单 `contributes.designReader`。
//!
//! 插件说里面有哪些画板、图层和字体，再照宿主要的大小画整张、一块画板或单独一层；怎么看是图片页的事。
//! 整张也走 `image_decoder.rs` 的入口，缩略图和看大图和别的图片一样。

use std::collections::hash_map::DefaultHasher;
use std::collections::BTreeMap;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

use serde::Deserialize;

use super::active_host;
use super::asset_reader::drawn;
use super::file_call::{call_for_file, FailedFor, FileFailure, FileFailures};
use super::image_decoder::PluginImage;
use super::work_folder::{path_text, remove_folder, WorkFolder};
use crate::services::image_codec;
use crate::services::repository::{design_reader_of, plugin_data_dir, NativePluginSpec};

/// 画板、字体和链接各最多列这么多。
const MAX_LISTED: usize = 1000;
const MAX_LAYERS: usize = 5000;
/// 打开失败记在这个尺寸下面，画图的都不是 0。
const OPENING: u32 = 0;

/// 一份设计稿里有什么。
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct DesignFile {
    /// 文件格式，比如 `PSD`。
    pub format: String,
    pub tool: Option<String>,
    /// 整张的像素，画板和图层的位置都按它算。
    pub width: u32,
    pub height: u32,
    pub color_mode: Option<String>,
    pub dpi: Option<f32>,
    pub picture: DesignPicture,
    /// 看不到整张时的原因。
    pub reason: Option<String>,
    pub boards: Vec<DesignBoard>,
    /// 从上到下，组在它里面的图层前面。
    pub layers: Vec<DesignLayer>,
    pub fonts: Vec<DesignFont>,
    pub links: Vec<DesignLink>,
}

/// 能看到什么样的画面。
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum DesignPicture {
    Full,
    /// 只有文件里自带的小预览图。
    Preview,
    #[default]
    #[serde(other)]
    None,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct DesignBoard {
    pub name: String,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct DesignLayer {
    pub id: String,
    pub name: String,
    /// 套了几层组。
    pub level: usize,
    /// `group`、`pixel`、`text`、`shape`、`adjustment` 或 `other`。
    pub kind: String,
    /// 混合模式的中文名；正常时没有。
    pub blend: Option<String>,
    /// 0 到 100。
    pub opacity: f32,
    pub visible: bool,
    /// 能不能单独画出来。
    pub drawable: bool,
    pub text: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct DesignFont {
    /// 文件里写的名字，多半是 PostScript 名。
    pub name: String,
    pub family: String,
    pub style: Option<String>,
    /// 资源库里的这个字体，由宿主填；库里没有时为空。
    #[serde(skip)]
    pub found: Option<FoundFont>,
}

/// 资源库里的一个字体文件。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FoundFont {
    pub asset_id: String,
    pub path: String,
}

/// 引用的一个旁边的文件。
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct DesignLink {
    pub name: String,
    /// 插件交回的是绝对路径，应用服务交出去的是资源库里的路径。
    pub path: Option<String>,
    pub missing: bool,
    /// 资源库里的哪个素材，由宿主填。
    #[serde(skip)]
    pub asset_id: Option<String>,
}

/// 要画哪一部分。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum DesignPart {
    Whole,
    /// 第几块画板，从 0 数。
    Board(usize),
    /// 哪一层，别的层都不画。
    Layer(String),
}

impl DesignPart {
    /// 失败分开记：一层画不出来不影响整张。
    fn failure_key(&self, edge: u32) -> u32 {
        let mut hasher = DefaultHasher::new();
        (self, edge).hash(&mut hasher);
        (hasher.finish() as u32).max(OPENING + 1)
    }
}

#[derive(Clone)]
struct Reader {
    plugin_id: String,
    open_action: String,
    draw_action: String,
    /// 临时文件放在哪。
    folder: PathBuf,
}

/// 一代插件里能打开设计稿的插件。
#[derive(Default)]
pub(super) struct DesignReaderTable {
    readers: BTreeMap<String, Reader>,
    failed: FileFailures,
}

impl DesignReaderTable {
    /// 按清单排出扩展名归谁。随附插件优先，其余按插件 ID；宿主自己会解的不交出去。
    pub(super) fn new(service_root: &Path, specs: &[NativePluginSpec]) -> Self {
        let mut manifests = specs.iter().map(|spec| &spec.manifest).collect::<Vec<_>>();
        manifests.sort_by_key(|manifest| (manifest.source != "builtin", &manifest.plugin_id));
        let mut table = Self::default();
        for manifest in manifests {
            let declared = match design_reader_of(manifest) {
                None => continue,
                Some(Ok(declared)) => declared,
                Some(Err(reason)) => {
                    crate::app_log!(
                        "warn",
                        "plugin",
                        "designReaderIgnored",
                        "打开设计稿的插件声明不合规则，没有用它。",
                        serde_json::json!({ "pluginId": manifest.plugin_id, "reason": reason })
                    );
                    continue;
                }
            };
            let reader = Reader {
                plugin_id: manifest.plugin_id.clone(),
                open_action: declared.open_action,
                draw_action: declared.draw_action,
                folder: plugin_data_dir(service_root, &manifest.plugin_id).join("designs"),
            };
            for extension in declared.extensions {
                if !image_codec::is_image_extension(&extension) {
                    let readers = table.readers.entry(extension);
                    readers.or_insert_with(|| reader.clone());
                }
            }
        }
        table
    }

    fn reader(&self, extension: &str) -> Result<&Reader, String> {
        self.readers
            .get(&extension.to_ascii_lowercase())
            .ok_or_else(|| format!("没有能打开 .{extension} 的插件"))
    }

    fn open(&self, path: &Path, extension: &str) -> Result<DesignFile, String> {
        let reader = self.reader(extension)?;
        self.failed.remembering(path, OPENING, || {
            let payload = serde_json::json!({ "absolutePath": path_text(path)? });
            let reply = call_for_file(&reader.plugin_id, &reader.open_action, payload, OPENING)?;
            serde_json::from_value::<DesignFile>(reply)
                .map(checked)
                .map_err(|error| {
                    let reason = format!("插件的结果看不懂：{error}");
                    FileFailure::File(reason, FailedFor::Size(OPENING))
                })
        })
    }

    fn draw(
        &self,
        path: &Path,
        extension: &str,
        part: &DesignPart,
        edge: u32,
    ) -> Result<PluginImage, String> {
        let reader = self.reader(extension)?;
        let key = part.failure_key(edge);
        self.failed.remembering(path, key, || {
            let folder = WorkFolder::create(&reader.folder).map_err(FileFailure::Host)?;
            let output = folder.file("file");
            let mut payload = serde_json::json!({
                "absolutePath": path_text(path)?,
                "maxEdge": edge,
                "outputPath": path_text(&output)?,
            });
            match part {
                DesignPart::Whole => {}
                DesignPart::Board(index) => payload["board"] = (*index).into(),
                DesignPart::Layer(id) => payload["layer"] = id.as_str().into(),
            }
            let reply = call_for_file(&reader.plugin_id, &reader.draw_action, payload, key)?;
            let mut image = drawn(&output, edge)
                .map_err(|reason| FileFailure::File(reason, FailedFor::Size(key)))?;
            // 缩小以前的宽高；没写或者比交回的图还小时用图自己的。
            let stated = |name: &str, own: u32| {
                let stated = reply.get(name).and_then(serde_json::Value::as_u64);
                let stated = stated.and_then(|edge| u32::try_from(edge).ok());
                stated.filter(|edge| *edge >= own)
            };
            if let (Some(width), Some(height)) =
                (stated("width", image.width), stated("height", image.height))
            {
                (image.width, image.height) = (width, height);
            }
            Ok(image)
        })
    }

    pub(super) fn clear_leftovers(&self) {
        for reader in self.readers.values() {
            remove_folder(&reader.folder);
        }
    }
}

/// 数量收在上限里，去掉写坏的位置。
fn checked(mut file: DesignFile) -> DesignFile {
    file.boards.truncate(MAX_LISTED);
    file.boards.retain(|board| {
        let edges = [board.x, board.y, board.width, board.height];
        edges.iter().all(|edge| edge.is_finite()) && board.width > 0.0 && board.height > 0.0
    });
    file.layers.truncate(MAX_LAYERS);
    file.fonts.truncate(MAX_LISTED);
    file.links.truncate(MAX_LISTED);
    file.dpi = file.dpi.filter(|dpi| dpi.is_finite() && *dpi > 0.0);
    file
}

/// 有没有插件能打开这个扩展名的设计稿，大小写都行。
pub fn plugin_opens_design(extension: &str) -> bool {
    active_host().is_ok_and(|host| host.readers().designs().reader(extension).is_ok())
}

pub fn open_design(path: &Path, extension: &str) -> Result<DesignFile, String> {
    active_host()?.readers().designs().open(path, extension)
}

/// 画设计稿的一部分，最长边不超过 `edge`。
pub fn draw_design(
    path: &Path,
    extension: &str,
    part: &DesignPart,
    edge: u32,
) -> Result<PluginImage, String> {
    let designs = active_host()?.readers().designs();
    designs.draw(path, extension, part, edge)
}

/// 用户要求重试这个文件：忘掉以前的失败。
pub fn retry_design(path: &Path) {
    if let Ok(host) = active_host() {
        host.readers().designs().failed.forget(path);
    }
}
