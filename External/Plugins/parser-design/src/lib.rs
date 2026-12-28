//! 设计稿插件：打开设计软件的源文件，说出里面有什么，画出整张、一个画板或一个图层，同步时填资料。
//!
//! 各种格式各自读成同一份说明（`document.rs`）。PSD（`psd/`）和 XCF（`xcf.rs`）的像素自己解，边解边缩
//! （`canvas.rs`），要拼图层时用 `compose.rs`；AI 里的 PDF 由 `pdf.rs` 画；别的画文件自带的图（`images.rs`）。

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};

use momobako_mutsuki_plugin_sdk::{
    candidates::defaults_batch_with_entry, export_mutsuki_momobako_plugin, PluginCallEnvelope,
};
use serde::Deserialize;
use serde_json::{json, Value};

mod blend;
mod bplist;
mod bytes;
mod canvas;
mod clip;
mod closed;
mod compose;
mod document;
mod drafts;
mod eps;
mod fonts;
mod images;
mod krita;
mod links;
mod meta;
mod package;
mod pdf;
mod psd;
mod reader;
mod scan;
#[cfg(test)]
mod tests;
mod xcf;
mod xmp;
mod zipped;

use canvas::{Canvas, Deadline};
use document::{Document, Target};

export_mutsuki_momobako_plugin!(
    "momobako.parser.design",
    "0.1.0",
    protocols = ["metadata.defaults.batch", "design.open", "design.draw"],
    requires = [],
    permissions = ["readRepository", "readMetadata", "writeCandidates"],
    handle_call
);

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OpenRequest {
    absolute_path: PathBuf,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DrawRequest {
    absolute_path: PathBuf,
    board: Option<usize>,
    layer: Option<String>,
    max_edge: Option<u32>,
    output_path: PathBuf,
}

/// 画好的一张，和它缩小以前有多大。
#[derive(Debug)]
struct Drawn {
    canvas: Canvas,
    width: u32,
    height: u32,
}

/// 哪种格式，按扩展名分。
#[derive(Clone, Copy, Debug, PartialEq)]
enum Format {
    Psd,
    Ai,
    Eps,
    Sketch,
    Xd,
    Figma,
    AffinityDesigner,
    AffinityPhoto,
    AffinityPublisher,
    Clip,
    Procreate,
    Krita,
    OpenRaster,
    Xcf,
    Indesign,
    AfterEffects,
    Premiere,
}

impl Format {
    fn of(extension: &str) -> Option<Self> {
        Some(match extension.to_ascii_lowercase().as_str() {
            "psd" | "psb" => Self::Psd,
            "ai" => Self::Ai,
            "eps" => Self::Eps,
            "sketch" => Self::Sketch,
            "xd" => Self::Xd,
            "fig" => Self::Figma,
            "afdesign" => Self::AffinityDesigner,
            "afphoto" => Self::AffinityPhoto,
            "afpub" => Self::AffinityPublisher,
            "clip" => Self::Clip,
            "procreate" => Self::Procreate,
            "kra" => Self::Krita,
            "ora" => Self::OpenRaster,
            "xcf" => Self::Xcf,
            "indd" => Self::Indesign,
            "aep" => Self::AfterEffects,
            "prproj" => Self::Premiere,
            _ => return None,
        })
    }

    fn of_path(path: &Path) -> Option<Self> {
        Self::of(path.extension()?.to_str()?)
    }

    /// 格式的叫法和做它的软件。
    fn names(self) -> (&'static str, Option<&'static str>) {
        let (format, tool) = match self {
            Self::Psd => ("PSD", "Photoshop"),
            Self::Ai => ("AI", "Illustrator"),
            Self::Sketch => ("Sketch", "Sketch"),
            Self::Xd => ("XD", "Adobe XD"),
            Self::Figma => ("FIG", "Figma"),
            Self::AffinityDesigner => ("AFDESIGN", "Affinity Designer"),
            Self::AffinityPhoto => ("AFPHOTO", "Affinity Photo"),
            Self::AffinityPublisher => ("AFPUB", "Affinity Publisher"),
            Self::Clip => ("CLIP", "Clip Studio Paint"),
            Self::Procreate => ("Procreate", "Procreate"),
            Self::Krita => ("KRA", "Krita"),
            Self::Xcf => ("XCF", "GIMP"),
            Self::Indesign => ("INDD", "InDesign"),
            Self::AfterEffects => ("AEP", "After Effects"),
            Self::Premiere => ("PRPROJ", "Premiere Pro"),
            // 好几种软件都写，文件里看不出是哪个。
            Self::Eps => return ("EPS", None),
            Self::OpenRaster => return ("ORA", None),
        };
        (format, Some(tool))
    }

    /// 一份只写了格式和软件的说明，别的等着填。
    fn document(self) -> Document {
        let (format, tool) = self.names();
        Document {
            format,
            tool,
            ..Document::default()
        }
    }

    fn open(self, path: &Path) -> Result<Document, String> {
        match self {
            Self::Psd => psd::open(path),
            Self::Ai | Self::Eps => {
                let mut document = self.document();
                if pdf::is(&scan::read(path, 0, 2048)?) {
                    pdf::describe(&pdf::load(path)?, &mut document);
                    self.fall_back(path, &mut document);
                } else {
                    eps::describe(path, &mut document)?;
                }
                Ok(document)
            }
            Self::Sketch | Self::Xd | Self::Figma | Self::Procreate => zipped::open(self, path),
            Self::AffinityDesigner | Self::AffinityPhoto | Self::AffinityPublisher => {
                closed::open_affinity(self, path)
            }
            Self::Clip => clip::open(path),
            Self::Krita => krita::open(path, true),
            Self::OpenRaster => krita::open(path, false),
            Self::Xcf => xcf::open(path),
            Self::Indesign => closed::open_indesign(path),
            Self::AfterEffects => closed::open_after_effects(path),
            Self::Premiere => closed::open_premiere(path),
        }
    }

    /// 没有 PDF 内容的 AI，里面的 XMP 说明可能带着一张小图。
    fn fall_back(self, path: &Path, document: &mut Document) {
        if document.picture != document::Picture::None {
            return;
        }
        if let Some(picture) = xmp_picture(path) {
            document.picture = document::Picture::Preview;
            let reason = document.reason.take().unwrap_or_default();
            document.reason = Some(format!("{reason}；画的是文件自带的小图"));
            if let Ok((width, height)) = images::size(&picture) {
                (document.width, document.height) = (width, height);
            }
        }
    }

    fn draw(self, path: &Path, target: &Target, edge: u32) -> Result<Drawn, String> {
        let deadline = Deadline::new();
        match self {
            Self::Psd => psd::draw(path, target, edge, deadline),
            Self::Ai | Self::Eps if pdf::is(&scan::read(path, 0, 2048)?) => {
                let drawn = pdf::draw(&pdf::load(path)?, target, edge, deadline);
                match drawn {
                    Err(error) if *target == Target::Whole => match xmp_picture(path) {
                        Some(picture) => images::draw(&picture, None, edge, deadline),
                        None => Err(error),
                    },
                    drawn => drawn,
                }
            }
            Self::Ai | Self::Eps => eps::draw(path, target, edge, deadline),
            Self::Sketch | Self::Xd | Self::Figma | Self::Procreate => {
                zipped::draw(self, path, target, edge, deadline)
            }
            Self::AffinityDesigner | Self::AffinityPhoto | Self::AffinityPublisher => {
                closed::draw_affinity(path, target, edge, deadline)
            }
            Self::Clip => clip::draw(path, target, edge, deadline),
            Self::Krita => krita::draw(path, true, target, edge, deadline),
            Self::OpenRaster => krita::draw(path, false, target, edge, deadline),
            Self::Xcf => xcf::draw(path, target, edge, deadline),
            Self::Indesign => closed::draw_indesign(path, target, edge, deadline),
            Self::AfterEffects => Err("After Effects 工程里没有存画面".into()),
            Self::Premiere => Err("Premiere 工程里没有存画面".into()),
        }
    }
}

/// XMP 说明里读得出尺寸的小图。
fn xmp_picture(path: &Path) -> Option<Vec<u8>> {
    let found = xmp::find(path);
    let mut pictures = found
        .map_err(|error| eprintln!("design XMP not read: {error}"))
        .ok()?
        .pictures;
    pictures.retain(|picture| images::size(picture).is_ok());
    pictures.pop()
}

/// 坏文件让解析中断时只算这一次没成，插件接着答下一个。
fn guarded<T>(path: &Path, work: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    catch_unwind(AssertUnwindSafe(work)).unwrap_or_else(|_| {
        eprintln!("design parser panicked on {}", path.display());
        Err("文件内容异常，解析中断".into())
    })
}

/// 处理宿主的一次调用。
pub fn handle_call(request: PluginCallEnvelope) -> Result<Value, String> {
    let broken = |error: serde_json::Error| error.to_string();
    let (path, answer) = match request.method.as_str() {
        "metadata.defaults.batch" => {
            let around = meta::Around::default();
            return defaults_batch_with_entry(request, meta::wanted, |entry, path| {
                meta::read(entry, path, &around)
            });
        }
        "design.open" => {
            let request: OpenRequest = serde_json::from_value(request.payload).map_err(broken)?;
            let path = request.absolute_path;
            let answer = guarded(&path, || {
                let format = Format::of_path(&path).ok_or("不认得这种文件")?;
                Ok(format.open(&path)?.value())
            });
            (path, answer)
        }
        "design.draw" => {
            let request: DrawRequest = serde_json::from_value(request.payload).map_err(broken)?;
            let answer = guarded(&request.absolute_path, || draw(&request));
            (request.absolute_path, answer)
        }
        method => return Err(format!("设计稿插件没有这个方法：{method}")),
    };
    answer.inspect_err(|error| eprintln!("design file failed {}: {error}", path.display()))
}

fn draw(request: &DrawRequest) -> Result<Value, String> {
    let path = &request.absolute_path;
    let format = Format::of_path(path).ok_or("不认得这种文件")?;
    let target = match (&request.layer, request.board) {
        (Some(layer), _) => Target::Layer(layer.clone()),
        (None, Some(board)) => Target::Board(board),
        (None, None) => Target::Whole,
    };
    let edge = request.max_edge.unwrap_or(canvas::MAX_EDGE);
    let drawn = format.draw(path, &target, edge)?;
    drawn.canvas.save(&request.output_path)?;
    Ok(json!({ "width": drawn.width, "height": drawn.height }))
}
