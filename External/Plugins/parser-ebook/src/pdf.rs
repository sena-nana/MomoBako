//! 打开 PDF：说出有哪几页和目录，把几页照要的大小画出来。画面由 `hayro` 画，纯 Rust。
//!
//! 目录项指着一个页对象或一个名字，换成第几页。没嵌进文件的中日韩字体用系统里的顶上，找不到时才缺字。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use hayro::hayro_interpret::font::{FontData, FontQuery};
use hayro::hayro_interpret::InterpreterSettings;
use hayro::hayro_syntax::object::{Array, Dict, Name, ObjectIdentifier, String as PdfString};
use hayro::hayro_syntax::{DecryptionError, LoadPdfError, Pdf};
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::{render, PixmapSettings, RenderCache, RenderSettings};
use serde_json::{json, Value};

use crate::meta::{isbn, Info};
use crate::pages::{write_picture, Contents, Output};

/// 一页最大画到这么长，放大到两三倍看也清楚。
const LARGEST: f32 = 4096.0;
/// 目录最多读这么多条，最多几层。
const MAX_ENTRIES: usize = 5_000;
const MAX_LEVEL: u8 = 9;

pub fn open(path: &Path) -> Result<Pdf, String> {
    let bytes = crate::read_whole(path)?;
    Pdf::new(bytes).map_err(|error| match error {
        LoadPdfError::Decryption(DecryptionError::PasswordProtected) => {
            "这份 PDF 要密码才能打开".into()
        }
        LoadPdfError::Decryption(_) => "这份 PDF 的加密方式读不了".into(),
        LoadPdfError::Invalid => "不是能识别的 PDF 文件，或者已经损坏".into(),
    })
}

/// 列出每一页最大能画多大，加上目录和翻页方向。
pub fn list(pdf: &Pdf) -> Value {
    let pages = pdf.pages().iter().map(|page| {
        let (width, height) = page.render_dimensions();
        let scale = LARGEST / width.max(height).max(1.0);
        let pixels = |edge: f32| (edge * scale).round().max(1.0) as u32;
        json!({ "name": "page.bmp", "width": pixels(width), "height": pixels(height) })
    });
    let root = root(pdf);
    let leftward = root
        .as_ref()
        .and_then(|root| root.get::<Dict>("ViewerPreferences"))
        .and_then(|preferences| preferences.get::<Name>("Direction"))
        .is_some_and(|direction| direction.as_str() == "R2L");
    let outline = root
        .map(|root| Outline::new(pdf, &root).read())
        .unwrap_or_default();
    json!({
        "pages": pages.collect::<Vec<_>>(),
        "outline": outline.iter().map(Contents::value).collect::<Vec<_>>(),
        "direction": if leftward { "rtl" } else { "ltr" },
    })
}

/// 画几页。一页画不出来只记那一页。
pub fn draw(pdf: &Pdf, outputs: &[Output], edge: u32) -> Vec<Value> {
    let cache = RenderCache::new();
    let settings = InterpreterSettings {
        font_resolver: Arc::new(resolve_font),
        ..InterpreterSettings::default()
    };
    outputs
        .iter()
        .map(|output| {
            output.reply(|| {
                let page = pdf.pages().get(output.index).ok_or("没有这一页")?;
                let (width, height) = page.render_dimensions();
                let longest = width.max(height).max(1.0);
                let scale = (edge as f32).min(LARGEST) / longest;
                let pixmap = PixmapSettings {
                    x_scale: scale,
                    y_scale: scale,
                    bg_color: WHITE,
                };
                let page = render(page, &cache, &settings, &RenderSettings::default(), &pixmap);
                let size = (u32::from(page.width()), u32::from(page.height()));
                write_picture(&output.output_path, size, page.data_as_u8_slice())
            })
        })
        .collect()
}

/// 文件自己写的资料。书号常写在主题或关键词里。
pub fn info(pdf: &Pdf) -> Info {
    let data = pdf.metadata();
    let read = |bytes: &Option<Box<[u8]>>| bytes.as_deref().map(text).unwrap_or_default();
    let notes = [read(&data.subject), read(&data.keywords)];
    let words = notes
        .iter()
        .flat_map(|note| note.split([' ', ',', ';', '，']));
    let root = root(pdf);
    let language = root.and_then(|root| Some(text(root.get::<PdfString>("Lang")?.as_bytes())));
    Info {
        title: read(&data.title),
        author: read(&data.author),
        language: language.unwrap_or_default(),
        isbn: words.into_iter().find_map(isbn).unwrap_or_default(),
        ..Info::default()
    }
}

fn root(pdf: &Pdf) -> Option<Dict<'_>> {
    pdf.xref().get(pdf.xref().root_id())
}

/// PDF 里的字：开头有标记的是 UTF-16 或 UTF-8，别的按拉丁字母的编码。
fn text(bytes: &[u8]) -> String {
    if let Some(rest) = bytes.strip_prefix(&[0xfe, 0xff]) {
        return encoding_rs::UTF_16BE
            .decode_without_bom_handling(rest)
            .0
            .into_owned();
    }
    if let Some(rest) = bytes.strip_prefix(&[0xff, 0xfe]) {
        return encoding_rs::UTF_16LE
            .decode_without_bom_handling(rest)
            .0
            .into_owned();
    }
    let rest = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes);
    match std::str::from_utf8(rest) {
        Ok(text) => text.to_string(),
        // 国内的旧软件常直接写 GBK。
        Err(_) => match encoding_rs::GBK.decode_without_bom_handling(rest) {
            (text, false) => text.into_owned(),
            _ => encoding_rs::WINDOWS_1252.decode(rest).0.into_owned(),
        },
    }
}

struct Outline<'a> {
    pages: HashMap<ObjectIdentifier, usize>,
    /// 有名字的位置。
    names: HashMap<Vec<u8>, Array<'a>>,
    top: Option<Dict<'a>>,
}

impl<'a> Outline<'a> {
    fn new(pdf: &'a Pdf, root: &Dict<'a>) -> Self {
        let pages = pdf.pages().iter().enumerate();
        let pages = pages.filter_map(|(index, page)| Some((page.raw().obj_id()?, index)));
        let mut names = HashMap::new();
        if let Some(old) = root.get::<Dict>("Dests") {
            for key in old.keys() {
                if let Some(place) = target(&old, key.as_ref()) {
                    names.insert(key.as_ref().to_vec(), place);
                }
            }
        }
        let tree = root
            .get::<Dict>("Names")
            .and_then(|names| names.get::<Dict>("Dests"));
        let mut left = tree.into_iter().collect::<Vec<_>>();
        let mut seen = HashSet::new();
        while let Some(node) = left.pop() {
            if node.obj_id().is_some_and(|id| !seen.insert(id)) || names.len() > 200_000 {
                continue;
            }
            if let Some(kids) = node.get::<Array>("Kids") {
                left.extend(kids.filter_iter::<Dict>());
            }
            if let Some(pairs) = node.get::<Array>("Names") {
                let mut pairs = pairs.flex_iter();
                while let Some(name) = pairs.next::<PdfString>() {
                    let place = pairs.next::<hayro::hayro_syntax::object::Object>();
                    let place = place.and_then(|place| match place.clone().into_array() {
                        Some(array) => Some(array),
                        None => place.into_dict()?.get::<Array>("D"),
                    });
                    if let Some(place) = place {
                        names.insert(name.as_bytes().to_vec(), place);
                    }
                }
            }
        }
        Self {
            pages: pages.collect(),
            names,
            top: root.get("Outlines"),
        }
    }

    /// 照阅读次序走一遍：先自己，再下一层，再后面的。坏文件会绕圈，走过的不再走。
    fn read(&self) -> Vec<Contents> {
        let mut all = Vec::new();
        let first = self.top.as_ref().and_then(|top| top.get::<Dict>("First"));
        let mut left = first
            .map(|first| (first, 1))
            .into_iter()
            .collect::<Vec<_>>();
        let mut seen = HashSet::new();
        while let Some((item, level)) = left.pop() {
            if item.obj_id().is_some_and(|id| !seen.insert(id)) || all.len() >= MAX_ENTRIES {
                continue;
            }
            if let Some(next) = item.get::<Dict>("Next") {
                left.push((next, level));
            }
            if let Some(child) = item.get::<Dict>("First").filter(|_| level < MAX_LEVEL) {
                left.push((child, level + 1));
            }
            let title = item
                .get::<PdfString>("Title")
                .map(|title| text(title.as_bytes()));
            let title = title.unwrap_or_default();
            let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
            if let Some(page) = self.page_of(&item).filter(|_| !title.is_empty()) {
                all.push(Contents { title, level, page });
            }
        }
        all
    }

    fn page_of(&self, item: &Dict<'a>) -> Option<usize> {
        let action = item.get::<Dict>("A");
        let place = self.place(item, "Dest");
        let place = place.or_else(|| {
            let action = action?;
            let goes = action.get::<Name>("S")?.as_str() == "GoTo";
            self.place(&action, "D").filter(|_| goes)
        })?;
        let page = place.raw_iter().next()?.as_obj_ref()?;
        let page = ObjectIdentifier::new(page.obj_number, page.gen_number);
        self.pages.get(&page).copied()
    }

    /// 位置直接写着，或者写的是名字。
    fn place(&self, dict: &Dict<'a>, key: &str) -> Option<Array<'a>> {
        if let Some(place) = dict.get::<Array>(key) {
            return Some(place);
        }
        if let Some(name) = dict.get::<PdfString>(key) {
            return self.names.get(name.as_bytes()).cloned();
        }
        let name = dict.get::<Name>(key)?;
        self.names.get(name.as_ref()).cloned()
    }
}

fn target<'a>(dict: &Dict<'a>, key: &[u8]) -> Option<Array<'a>> {
    let array = dict.get::<Array>(key);
    array.or_else(|| dict.get::<Dict>(key)?.get::<Array>("D"))
}

/// 没嵌进文件的字体：中日韩的用系统里的，别的用库里自带的十四种。
fn resolve_font(query: &FontQuery) -> Option<(FontData, u32)> {
    use hayro::hayro_interpret::hayro_cmap::CidFamily;
    let wanted = match query {
        FontQuery::Standard(font) => return Some(font.get_font_data()),
        FontQuery::Fallback(wanted) => wanted,
    };
    let family = wanted.character_collection.as_ref().map(|all| &all.family);
    let language = match family {
        Some(CidFamily::AdobeGB1) => 0,
        Some(CidFamily::AdobeCNS1) => 1,
        Some(CidFamily::AdobeJapan1) => 2,
        Some(CidFamily::AdobeKorea1) => 3,
        _ => return Some(wanted.pick_standard_font().get_font_data()),
    };
    system_font(language, wanted.is_serif)
        .or_else(|| Some(wanted.pick_standard_font().get_font_data()))
}

/// 简体、繁体、日文、韩文各两种：衬线的和无衬线的。读过的留着。
fn system_font(language: usize, serif: bool) -> Option<(FontData, u32)> {
    static FONTS: [OnceLock<Option<(FontData, u32)>>; 8] = [const { OnceLock::new() }; 8];
    // Windows 字体文件夹里的名字，再是 Noto 合集里的第几个。
    const WINDOWS: [[&str; 2]; 4] = [
        ["simsun.ttc", "msyh.ttc"],
        ["mingliu.ttc", "msjh.ttc"],
        ["msmincho.ttc", "msgothic.ttc"],
        ["batang.ttc", "malgun.ttf"],
    ];
    const NOTO: [u32; 4] = [2, 3, 0, 1];
    let slot = &FONTS[language * 2 + usize::from(serif)];
    slot.get_or_init(|| {
        let windows = std::env::var_os("WINDIR").map(PathBuf::from);
        let folder = windows
            .unwrap_or_else(|| "C:\\Windows".into())
            .join("Fonts");
        let [with, without] = WINDOWS[language].map(|name| (folder.join(name), 0));
        let noto = |style: &str| {
            let name = format!("NotoS{style}CJK-Regular.ttc");
            (
                Path::new("/usr/share/fonts/opentype/noto").join(name),
                NOTO[language],
            )
        };
        let (fonts, noto) = match serif {
            true => ([with, without], [noto("erif"), noto("ans")]),
            false => ([without, with], [noto("ans"), noto("erif")]),
        };
        let found = fonts.into_iter().chain(noto).find_map(|(path, index)| {
            let bytes = std::fs::read(path).ok()?;
            Some((Arc::new(bytes) as FontData, index))
        });
        if found.is_none() {
            eprintln!("no system font for this CJK text");
        }
        found
    })
    .clone()
}
