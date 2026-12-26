//! 打开字体和 3D 模型的插件调用：清单 `contributes.fontReader` 和 `contributes.modelReader`。
//!
//! 两种的规矩一样：打开时插件说里面有什么，把宿主能直接用的一份写进临时文件；缩略图由插件画好。排样张、画三角
//! 都是宿主的事。扩展名归谁在加载时算好，打不开的文件记住原因，和文字书插件（`text_reader.rs`）相同。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::de::DeserializeOwned;
use serde::Deserialize;

use super::active_host;
use super::file_call::{call_for_file, FailedFor, FileFailure, FileFailures};
use super::image_decoder::PluginImage;
use super::work_folder::{check_file, path_text, remove_folder, WorkFolder};
use crate::services::image_codec;
use crate::services::repository::{asset_reader_of, plugin_data_dir, NativePluginSpec};

/// 一款字体最多这么多根轴。
const MAX_AXES: usize = 64;
/// 一个集合里最多认这么多款字体。
const MAX_FACES: usize = 256;
/// 一个模型最多列这么多张贴图。
const MAX_TEXTURES: usize = 512;
/// 失败分开记：打不开和画不出缩略图互不相干。
const OPENING: u32 = 0;
const THUMBNAIL: u32 = 1;

/// 替宿主打开的是哪一种文件。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReaderKind {
    Font,
    Model,
}

impl ReaderKind {
    /// 清单里的声明叫什么。
    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::Font => "fontReader",
            Self::Model => "modelReader",
        }
    }

    /// 写给用户看的名字。
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Font => "打开字体",
            Self::Model => "打开 3D 模型",
        }
    }

    fn folder(self) -> &'static str {
        match self {
            Self::Font => "fonts",
            Self::Model => "models",
        }
    }
}

/// 打开一个字体文件得到的：每一款是什么，和宿主排字能直接用的字节。
#[derive(Clone, Debug)]
pub struct FontFile {
    pub faces: Vec<FontFace>,
    pub bytes: Arc<[u8]>,
}

/// 文件里的一款字体。
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct FontFace {
    /// 排字时按它找到这一款。
    pub family: String,
    pub style: String,
    pub weight: u16,
    /// 字宽是普通的百分之几，没说时是 0。
    pub width: f32,
    pub italic: bool,
    /// 收了多少个字。
    pub glyphs: usize,
    pub axes: Vec<FontAxis>,
    pub instances: Vec<FontInstance>,
    /// 这一款写得出来的一小段字。
    pub sample: String,
    pub sets: Vec<GlyphSet>,
}

/// 可变字体的一根轴。
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct FontAxis {
    pub tag: String,
    pub name: String,
    pub min: f32,
    pub default: f32,
    pub max: f32,
}

/// 可变字体里起了名字的一档字重。
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct FontInstance {
    pub name: String,
    pub weight: u16,
}

/// 字表里的一大类，比如汉字，由几个 Unicode 区块组成。
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct GlyphSet {
    pub title: String,
    pub blocks: Vec<GlyphBlock>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct GlyphBlock {
    pub title: String,
    /// 收了的码位，头尾都算。
    pub ranges: Vec<(u32, u32)>,
}

/// 打开一个 3D 模型得到的：有多大多细、用了哪些贴图，和宿主画它用的 GLB。
#[derive(Clone, Debug)]
pub struct ModelFile {
    pub info: ModelInfo,
    pub glb: Arc<[u8]>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct ModelInfo {
    pub triangles: u64,
    pub vertices: u64,
    pub materials: usize,
    /// 文件自己的单位和轴。
    pub size: [f32; 3],
    pub up: UpAxis,
    /// 一个单位是多少米；文件没说时没有。
    pub metres: Option<f64>,
    /// 正面朝哪边，`-z` 是背对着通常的方向（老 VRM）；没写时朝 +Z。
    pub front: Option<String>,
    pub textures: Vec<ModelTexture>,
    /// 装在文件里的贴图有几张。
    pub embedded_textures: usize,
    /// 太细了，画的是简化过的。
    pub simplified: bool,
}

/// 朝上的是哪根轴。
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum UpAxis {
    Z,
    #[default]
    #[serde(other)]
    Y,
}

/// 模型引用的一张旁边的贴图。
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct ModelTexture {
    pub name: String,
    /// 插件交回的是绝对路径，[`RepositoryQueryService::open_model`](crate::app::repository::RepositoryQueryService::open_model) 交出去的是资源库里的路径。
    pub path: Option<String>,
    pub missing: bool,
    /// 资源库里的哪个素材，由宿主填；还没同步进来的没有。
    #[serde(skip)]
    pub asset_id: Option<String>,
}

#[derive(Deserialize)]
struct FontReply {
    faces: Vec<FontFace>,
}

#[derive(Clone)]
struct Reader {
    plugin_id: String,
    open_action: String,
    thumbnail_action: String,
    /// 临时文件放在哪。
    folder: PathBuf,
}

/// 一代插件里能打开一种文件的插件。
#[derive(Default)]
pub(super) struct AssetReaderTable {
    readers: BTreeMap<String, Reader>,
    failed: FileFailures,
}

impl AssetReaderTable {
    /// 按清单排出扩展名归谁。随附插件优先，其余按插件 ID。
    pub(super) fn new(kind: ReaderKind, service_root: &Path, specs: &[NativePluginSpec]) -> Self {
        let mut manifests = specs.iter().map(|spec| &spec.manifest).collect::<Vec<_>>();
        manifests.sort_by_key(|manifest| (manifest.source != "builtin", &manifest.plugin_id));
        let mut table = Self::default();
        for manifest in manifests {
            let declared = match asset_reader_of(manifest, kind) {
                None => continue,
                Some(Ok(declared)) => declared,
                Some(Err(reason)) => {
                    crate::app_log!(
                        "warn",
                        "plugin",
                        "assetReaderIgnored",
                        "打开文件的插件声明不合规则，没有用它。",
                        serde_json::json!({
                            "pluginId": manifest.plugin_id,
                            "declared": kind.key(),
                            "reason": reason,
                        })
                    );
                    continue;
                }
            };
            let reader = Reader {
                plugin_id: manifest.plugin_id.clone(),
                open_action: declared.open_action,
                thumbnail_action: declared.thumbnail_action,
                folder: plugin_data_dir(service_root, &manifest.plugin_id).join(kind.folder()),
            };
            for extension in declared.extensions {
                table
                    .readers
                    .entry(extension)
                    .or_insert_with(|| reader.clone());
            }
        }
        table
    }

    fn reader(&self, extension: &str) -> Result<&Reader, String> {
        self.readers
            .get(&extension.to_ascii_lowercase())
            .ok_or_else(|| format!("没有能打开 .{extension} 的插件"))
    }

    /// 打开一个文件，照 `take` 把插件说的和写出来的合成结果。没写时 `take` 拿到的文件不存在。
    fn open<R: DeserializeOwned, T>(
        &self,
        path: &Path,
        extension: &str,
        take: impl FnOnce(R, &Path) -> Result<T, String>,
    ) -> Result<T, String> {
        let reader = self.reader(extension)?;
        self.failed.remembering(path, OPENING, || {
            let folder = WorkFolder::create(&reader.folder).map_err(FileFailure::Host)?;
            let output = folder.file("file");
            let payload = serde_json::json!({
                "absolutePath": path_text(path)?,
                "outputPath": path_text(&output)?,
            });
            let reply = call_for_file(&reader.plugin_id, &reader.open_action, payload, OPENING)?;
            serde_json::from_value::<R>(reply)
                .map_err(|error| format!("插件的结果看不懂：{error}"))
                .and_then(|reply| take(reply, &output))
                .map_err(|reason| FileFailure::File(reason, FailedFor::Size(OPENING)))
        })
    }

    fn thumbnail(&self, path: &Path, extension: &str, edge: u32) -> Result<PluginImage, String> {
        let reader = self.reader(extension)?;
        self.failed.remembering(path, THUMBNAIL, || {
            let folder = WorkFolder::create(&reader.folder).map_err(FileFailure::Host)?;
            let output = folder.file("file");
            let payload = serde_json::json!({
                "absolutePath": path_text(path)?,
                "maxEdge": edge,
                "outputPath": path_text(&output)?,
            });
            let action = &reader.thumbnail_action;
            call_for_file(&reader.plugin_id, action, payload, THUMBNAIL)?;
            drawn(&output, edge)
                .map_err(|reason| FileFailure::File(reason, FailedFor::Size(THUMBNAIL)))
        })
    }

    /// 清掉上次运行留下的临时文件。只在启动、还没有调用时做。
    pub(super) fn clear_leftovers(&self) {
        for reader in self.readers.values() {
            remove_folder(&reader.folder);
        }
    }
}

/// 读出插件画在临时文件里的图。
pub(super) fn drawn(output: &Path, edge: u32) -> Result<PluginImage, String> {
    check_file(output, "图")?;
    let image = image_codec::decode_file(output, edge)
        .map_err(|error| format!("插件画的图读不出来：{error}"))?;
    Ok(PluginImage {
        width: image.width(),
        height: image.height(),
        image,
    })
}

fn read_bytes(file: &Path, what: &str) -> Result<Arc<[u8]>, String> {
    check_file(file, what)?;
    std::fs::read(file)
        .map(Arc::from)
        .map_err(|error| format!("{what}读不出来：{error}"))
}

/// 这个扩展名能不能当字体或模型打开，大小写都行。
pub fn plugin_opens(kind: ReaderKind, extension: &str) -> bool {
    active_host().is_ok_and(|host| host.readers().assets(kind).reader(extension).is_ok())
}

pub fn open_font(path: &Path, extension: &str) -> Result<FontFile, String> {
    let table = active_host()?.readers().assets(ReaderKind::Font);
    table.open(path, extension, |reply: FontReply, output| {
        let mut faces = reply.faces;
        faces.truncate(MAX_FACES);
        if faces.is_empty() {
            return Err("里面没有字体".into());
        }
        for face in &mut faces {
            face.axes.truncate(MAX_AXES);
            face.axes.retain(|axis| {
                axis.min.is_finite() && axis.max.is_finite() && axis.default.is_finite()
            });
        }
        let source = if output.exists() { output } else { path };
        let bytes = read_bytes(source, "字体")?;
        Ok(FontFile { faces, bytes })
    })
}

pub fn open_model(path: &Path, extension: &str) -> Result<ModelFile, String> {
    let table = active_host()?.readers().assets(ReaderKind::Model);
    table.open(path, extension, |mut info: ModelInfo, output| {
        if !info.size.iter().all(|edge| edge.is_finite()) {
            return Err("模型的尺寸不对".into());
        }
        info.textures.truncate(MAX_TEXTURES);
        // 一个单位是零米、负的或无穷大时，写出来的尺寸是错的，当成没说。
        info.metres = info
            .metres
            .filter(|metres| metres.is_finite() && *metres > 0.0);
        let glb = read_bytes(output, "模型")?;
        Ok(ModelFile { info, glb })
    })
}

/// 插件画的缩略图。
pub(crate) fn reader_thumbnail(
    kind: ReaderKind,
    path: &Path,
    extension: &str,
    edge: u32,
) -> Result<PluginImage, String> {
    active_host()?
        .readers()
        .assets(kind)
        .thumbnail(path, extension, edge)
}

/// 用户要求重试这个文件：忘掉以前的失败。
pub fn retry_open(kind: ReaderKind, path: &Path) {
    if let Ok(host) = active_host() {
        host.readers().assets(kind).failed.forget(path);
    }
}
