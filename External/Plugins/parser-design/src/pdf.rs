//! 带 PDF 内容的 AI 和 EPS：一页就是一个画板，由 `hayro` 画，纯 Rust。
//!
//! 每个画板垫白底。几个画板在原稿里怎么摆 PDF 里没有写，照次序排成差不多方的几行。

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use hayro::hayro_interpret::font::{FontData, FontQuery};
use hayro::hayro_interpret::InterpreterSettings;
use hayro::hayro_syntax::object::{Array, Dict, Name, ObjectIdentifier, String as PdfString};
use hayro::hayro_syntax::{DecryptionError, LoadPdfError, Pdf};
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::{render, PixmapSettings, RenderCache, RenderSettings};
use momobako_mutsuki_plugin_sdk::disk;

use crate::canvas::{Canvas, Deadline, Tile};
use crate::document::{Board, Document, Font, Kind, Layer, Picture, Rect, Target};
use crate::{fonts, Drawn};

/// 整个读进内存，最多这么大。
const MAX_BYTES: u64 = 512 * 1024 * 1024;
/// 矢量图放大也清楚，最长边最多画到这么多。
const LARGEST: u32 = 4096;
/// Illustrator 最多一千个画板。
const MAX_BOARDS: usize = 1000;
/// 一页最多这么大，PDF 规定的是 14400。
const MAX_SIDE: f32 = 100_000.0;
/// 没勾「创建 PDF 兼容文件」时 Illustrator 放进去的那句话，去掉空白。
const PLACEHOLDER: &[u8] = b"savedwithoutPDFContent";

/// 开头不远处写着是 PDF。
pub fn is(head: &[u8]) -> bool {
    head.windows(5).take(1024).any(|five| five == b"%PDF-")
}

pub fn load(path: &Path) -> Result<Pdf, String> {
    let size = std::fs::metadata(path).map(|info| info.len());
    if size.is_ok_and(|size| size > MAX_BYTES) {
        return Err("文件太大".into());
    }
    let bytes = disk::read(path).map_err(|error| format!("读不出文件（{error}）"))?;
    Pdf::new(bytes).map_err(|error| match error {
        LoadPdfError::Decryption(DecryptionError::PasswordProtected) => {
            "这份文件要密码才能打开".into()
        }
        LoadPdfError::Decryption(_) => "这份文件的加密方式读不了".into(),
        LoadPdfError::Invalid => "里面的 PDF 内容已经损坏".into(),
    })
}

/// 尺寸、画板、图层和字体，写进说明。没有真内容时画面是 `none`。
pub fn describe(pdf: &Pdf, document: &mut Document) {
    let boards = boards(pdf);
    let whole = Rect::around(boards.iter().copied()).unwrap_or_default();
    document.width = whole.width;
    document.height = whole.height;
    document.board_count = boards.len();
    // 只有一页时画面就是它，不另列；PDF 里没有画板的名字。
    if boards.len() > 1 {
        let named = boards.into_iter().map(|place| Board {
            name: String::new(),
            place,
        });
        document.boards = named.collect();
    }
    document.fonts = used_fonts(pdf);
    document.layers = layers(pdf);
    if whole.is_empty() {
        document.reason = Some("文件里没有画面".into());
    } else if is_placeholder(pdf) {
        document.fonts.clear();
        document.reason =
            Some("保存时没有勾选「创建 PDF 兼容文件」，只有 Illustrator 能打开".into());
    } else {
        document.picture = Picture::Full;
    }
}

/// 整份只有一句「没有 PDF 内容」。那句话可能拆成一段一段写，所以把括号里的字都接起来看。
fn is_placeholder(pdf: &Pdf) -> bool {
    let [page] = &**pdf.pages() else {
        return false;
    };
    let stream = page.page_stream().unwrap_or_default();
    if stream.len() > 256 * 1024 {
        return false;
    }
    let mut inside = false;
    let mut said = Vec::new();
    for byte in stream {
        match byte {
            b'(' => inside = true,
            b')' => inside = false,
            byte if inside && !byte.is_ascii_whitespace() => said.push(*byte),
            _ => {}
        }
    }
    memchr::memmem::find(&said, PLACEHOLDER).is_some()
}

/// 每个画板的大小（一点当一个像素）和摆在哪里。
fn boards(pdf: &Pdf) -> Vec<Rect> {
    let pages = pdf.pages().iter().take(MAX_BOARDS);
    let sizes = pages.map(|page| {
        let (width, height) = page.render_dimensions();
        [width, height].map(|side| side.round().clamp(1.0, MAX_SIDE) as u32)
    });
    let sizes = sizes.collect::<Vec<_>>();
    let columns = (sizes.len() as f64).sqrt().ceil() as usize;
    let largest = sizes.iter().flatten().max().copied().unwrap_or(0);
    let gap = i64::from(largest / 20).max(10);
    let mut places = Vec::new();
    let mut y = 0;
    for row in sizes.chunks(columns.max(1)) {
        let mut x = 0;
        for [width, height] in row {
            places.push(Rect::new(x, y, *width, *height));
            x += i64::from(*width) + gap;
        }
        let tallest = row.iter().map(|size| size[1]).max().unwrap_or(0);
        y += i64::from(tallest) + gap;
    }
    places
}

/// 画整份或一个画板。
pub fn draw(pdf: &Pdf, target: &Target, edge: u32, deadline: Deadline) -> Result<Drawn, String> {
    if is_placeholder(pdf) {
        return Err("保存时没有勾选「创建 PDF 兼容文件」，画不出来".into());
    }
    let boards = boards(pdf);
    let shown = match target {
        Target::Whole => 0..boards.len(),
        Target::Board(index) if *index < boards.len() => *index..*index + 1,
        Target::Board(_) => return Err("没有这个画板".into()),
        Target::Layer(_) => return Err("这种文件里的图层不能单独画".into()),
    };
    let place = Rect::around(boards[shown.clone()].iter().copied()).ok_or("文件里没有画面")?;
    let scale = f64::from(edge.min(LARGEST)) / f64::from(place.width.max(place.height));
    let pixels = |length: f64| (length * scale).round().max(0.0) as u32;
    let mut canvas = Canvas::new(
        pixels(place.width.into()).max(1),
        pixels(place.height.into()).max(1),
    );
    let cache = RenderCache::new();
    let settings = InterpreterSettings {
        font_resolver: Arc::new(resolve_font),
        ..InterpreterSettings::default()
    };
    for index in shown {
        let board = boards[index];
        let (x, y) = (
            pixels((board.x - place.x) as f64),
            pixels((board.y - place.y) as f64),
        );
        let width = pixels(board.width.into()).clamp(1, (canvas.width - x).max(1));
        let height = pixels(board.height.into()).clamp(1, (canvas.height - y).max(1));
        if x >= canvas.width || y >= canvas.height {
            continue;
        }
        let rgba = if deadline.over() {
            // 画板太多来不及时，剩下的留白。
            eprintln!("design board {index} not drawn: out of time");
            vec![255; width as usize * height as usize * 4]
        } else {
            let page = &pdf.pages()[index];
            let (wide, tall) = page.render_dimensions();
            // 库里会舍掉小数，加一点免得少一个像素。
            let pixmap = PixmapSettings {
                x_scale: (width as f32 + 0.01) / wide.max(1e-3),
                y_scale: (height as f32 + 0.01) / tall.max(1e-3),
                bg_color: WHITE,
            };
            let drawn = render(page, &cache, &settings, &RenderSettings::default(), &pixmap);
            if (u32::from(drawn.width()), u32::from(drawn.height())) != (width, height) {
                return Err("画出来的画面不完整".into());
            }
            drawn.data_as_u8_slice().to_vec()
        };
        canvas.place(Tile {
            x,
            y,
            width,
            height,
            rgba,
        });
    }
    Ok(Drawn {
        canvas,
        width: place.width,
        height: place.height,
    })
}

/// 嵌着或提到的字体，去掉子集前面的六个字母。
fn used_fonts(pdf: &Pdf) -> Vec<Font> {
    let mut seen = HashSet::new();
    let mut found = Vec::new();
    for object in pdf.objects() {
        let Some(font) = object.into_dict() else {
            continue;
        };
        let word = |key: &str| font.get::<Name>(key).map(|name| name.as_str().to_string());
        // 复合字体的名字后面带着编码，它下面那个才是真名字。
        if word("Type").as_deref() != Some("Font") || word("Subtype").as_deref() == Some("Type0") {
            continue;
        }
        let Some(name) = word("BaseFont") else {
            continue;
        };
        let name = match name.split_once('+') {
            Some((tag, rest)) if tag.len() == 6 => rest.to_string(),
            _ => name,
        };
        if !seen.insert(name.clone()) || found.len() >= 1000 {
            continue;
        }
        let family = font
            .get::<Dict>("FontDescriptor")
            .and_then(|about| about.get::<PdfString>("FontFamily"))
            .map(|family| text(family.as_bytes()));
        found.extend(fonts::with_family(&name, &family.unwrap_or_default(), ""));
    }
    found
}

/// Illustrator 的顶层图层存成 PDF 的可选内容。只能列出来，不能单独画。
fn layers(pdf: &Pdf) -> Vec<Layer> {
    let root = pdf.xref().get::<Dict>(pdf.xref().root_id());
    let all = root.and_then(|root| root.get::<Dict>("OCProperties"));
    let default = all.as_ref().and_then(|all| all.get::<Dict>("D"));
    let Some(default) = default else {
        return Vec::new();
    };
    let off = default.get::<Array>("OFF").into_iter();
    let off = off.flat_map(|off| off.raw_iter().collect::<Vec<_>>());
    let off = off.filter_map(|item| item.as_obj_ref());
    let off = off
        .map(|id| ObjectIdentifier::new(id.obj_number, id.gen_number))
        .collect::<HashSet<_>>();
    let order = default
        .get::<Array>("Order")
        .or_else(|| all?.get::<Array>("OCGs"));
    let mut found = Vec::new();
    if let Some(order) = order {
        list_layers(&order, 0, &off, &mut found);
    }
    found
}

/// 数组里是图层，紧跟在后面的数组是它下一层的。
fn list_layers(
    order: &Array,
    level: usize,
    off: &HashSet<ObjectIdentifier>,
    found: &mut Vec<Layer>,
) {
    for item in order.flex_iter_objects() {
        if found.len() >= 5000 || level > 20 {
            return;
        }
        if let Some(below) = item.clone().into_array() {
            list_layers(&below, level + 1, off, found);
        } else if let Some(group) = item.into_dict() {
            let name = group.get::<PdfString>("Name");
            let name = name.map(|name| text(name.as_bytes())).unwrap_or_default();
            let mut layer = Layer::new(found.len(), name, level, Kind::Other);
            layer.visible = group.obj_id().is_none_or(|id| !off.contains(&id));
            found.push(layer);
        }
    }
}

trait Objects<'a> {
    fn flex_iter_objects(&self) -> Vec<hayro::hayro_syntax::object::Object<'a>>;
}

impl<'a> Objects<'a> for Array<'a> {
    fn flex_iter_objects(&self) -> Vec<hayro::hayro_syntax::object::Object<'a>> {
        self.iter::<hayro::hayro_syntax::object::Object>().collect()
    }
}

/// PDF 里的字：开头有标记的是 UTF-16，别的先试 UTF-8 和 GBK。
fn text(bytes: &[u8]) -> String {
    if let Some(rest) = bytes.strip_prefix(&[0xfe, 0xff]) {
        let text = encoding_rs::UTF_16BE.decode_without_bom_handling(rest).0;
        return text.into_owned();
    }
    let bytes = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes);
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_string(),
        Err(_) => match encoding_rs::GBK.decode_without_bom_handling(bytes) {
            (text, false) => text.into_owned(),
            _ => encoding_rs::WINDOWS_1252.decode(bytes).0.into_owned(),
        },
    }
}

/// 没嵌进文件的字体：中日韩的用系统里的，别的用库里自带的十四种。
fn resolve_font(query: &FontQuery) -> Option<(FontData, u32)> {
    let wanted = match query {
        FontQuery::Standard(font) => return Some(font.get_font_data()),
        FontQuery::Fallback(wanted) => wanted,
    };
    let system = wanted
        .character_collection
        .as_ref()
        .and_then(|_| cjk_font());
    system.or_else(|| Some(wanted.pick_standard_font().get_font_data()))
}

/// 系统里的一种中文字体，读过的留着。设计稿几乎都嵌着字体，这里只是顶一下。
fn cjk_font() -> Option<(FontData, u32)> {
    static FONT: OnceLock<Option<(FontData, u32)>> = OnceLock::new();
    FONT.get_or_init(|| {
        let windows = std::env::var_os("WINDIR").map(PathBuf::from);
        let folder = windows
            .unwrap_or_else(|| "C:\\Windows".into())
            .join("Fonts");
        let noto = "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc";
        let places = [
            (folder.join("msyh.ttc"), 0),
            (folder.join("simsun.ttc"), 0),
            (noto.into(), 2),
        ];
        let found = places.into_iter().find_map(|(path, index)| {
            let bytes = disk::read(path).ok()?;
            Some((Arc::new(bytes) as FontData, index))
        });
        if found.is_none() {
            eprintln!("no system font for this CJK text");
        }
        found
    })
    .clone()
}
