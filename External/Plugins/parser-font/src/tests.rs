//! 整个插件从方法名进、从回复出的测试。
//!
//! `samples/` 里：`variable.*` 是从 Noto Sans SC 切出来的二十来个字（字重 400 到 700 可变，许可见 `OFL.txt`），
//! `two.ttc` 和 `color.ttf` 是只画了方块的自制字体，前者两款，后者是 `COLR` 第 1 版的彩色字体。

use std::path::{Path, PathBuf};

use momobako_mutsuki_plugin_sdk::{candidates::batch_request, PluginCallEnvelope};
use serde_json::{json, Value};
use tiny_skia::Pixmap;
use ttf_parser::name_id;

use super::handle_call;

const VARIABLE: &[u8] = include_bytes!("samples/variable.ttf");
const WOFF: &[u8] = include_bytes!("samples/variable.woff");
const WOFF2: &[u8] = include_bytes!("samples/variable.woff2");
const COLLECTION: &[u8] = include_bytes!("samples/two.ttc");
const COLOR: &[u8] = include_bytes!("samples/color.ttf");

/// 一个测试自己的临时文件夹，用完删掉。
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let root = format!("momobako-font-{name}-{}", std::process::id());
        let root = std::env::temp_dir().join(root);
        std::fs::create_dir_all(&root).expect("temp dir");
        Self(root)
    }

    fn put(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.0.join(name);
        std::fs::write(&path, bytes).expect("font file");
        path
    }

    fn call(&self, method: &str, path: &Path) -> Result<Value, String> {
        let output = self.0.join("output");
        let _ = std::fs::remove_file(&output);
        call(
            method,
            json!({ "absolutePath": path, "outputPath": output, "maxEdge": 120 }),
        )
    }

    fn output(&self) -> Option<Vec<u8>> {
        std::fs::read(self.0.join("output")).ok()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn call(method: &str, payload: Value) -> Result<Value, String> {
    handle_call(PluginCallEnvelope {
        method: method.into(),
        payload,
        runtime: Default::default(),
    })
}

/// 宿主字体库给每一款起的第一个族名。
fn host_families(font: &[u8]) -> Vec<String> {
    let mut library = fontdb::Database::new();
    library.load_font_data(font.to_vec());
    let faces = library.faces();
    faces.map(|face| face.families[0].0.clone()).collect()
}

/// 名字条目写成哪种编码。
const WINDOWS: u16 = 3;
const MAC: u16 = 1;

/// 按 `(平台, 语言号, 名字号, 文字)` 拼一款最小的字体：没有字形映射，只有必要的表。
fn font(names: &[(u16, u16, u16, &str)], embedding: u16) -> Vec<u8> {
    let mut head = vec![0_u8; 54];
    head[18..20].copy_from_slice(&1000_u16.to_be_bytes());
    let mut hhea = vec![0_u8; 36];
    hhea[35] = 1;
    let maxp = [&0x0000_5000_u32.to_be_bytes()[..], &7_u16.to_be_bytes()].concat();
    let mut os2 = vec![0_u8; 78];
    os2[4..6].copy_from_slice(&700_u16.to_be_bytes());
    os2[8..10].copy_from_slice(&embedding.to_be_bytes());
    let (mut records, mut strings) = (Vec::new(), Vec::new());
    for (platform, language, id, text) in names {
        let bytes = match *platform {
            MAC => encoding_rs::MACINTOSH.encode(text).0.into_owned(),
            _ => text.encode_utf16().flat_map(u16::to_be_bytes).collect(),
        };
        let encoding = u16::from(*platform == WINDOWS);
        let place = [bytes.len() as u16, strings.len() as u16];
        for value in [*platform, encoding, *language, *id]
            .into_iter()
            .chain(place)
        {
            records.extend(value.to_be_bytes());
        }
        strings.extend(bytes);
    }
    let start = 6 + records.len() as u16;
    let mut name = [0, names.len() as u16, start]
        .map(u16::to_be_bytes)
        .concat();
    name.extend(records);
    name.extend(strings);
    let tables = [
        (b"OS/2", os2),
        (b"head", head),
        (b"hhea", hhea),
        (b"maxp", maxp),
        (b"name", name),
    ];
    sfnt(&tables.map(|(tag, table)| (*tag, table)))
}

fn sfnt(tables: &[([u8; 4], Vec<u8>)]) -> Vec<u8> {
    let mut font = 0x0001_0000_u32.to_be_bytes().to_vec();
    for value in [tables.len() as u16, 0, 0, 0] {
        font.extend(value.to_be_bytes());
    }
    let mut offset = font.len() + tables.len() * 16;
    for (tag, table) in tables {
        font.extend(tag);
        for value in [0, offset as u32, table.len() as u32] {
            font.extend(value.to_be_bytes());
        }
        offset += table.len().next_multiple_of(4);
    }
    for (_, table) in tables {
        font.extend(table);
        font.resize(font.len().next_multiple_of(4), 0);
    }
    font
}

/// 把普通字体包成表没有压缩的 WOFF，`without` 那张表不要。
fn woff(font: &[u8], without: &[u8; 4]) -> Vec<u8> {
    let face = ttf_parser::RawFace::parse(font, 0).expect("font");
    let tables = face.table_records.into_iter();
    let tables = tables.filter(|record| record.tag.to_bytes() != *without);
    let tables = tables.collect::<Vec<_>>();
    let mut offset = 44 + tables.len() * 20;
    let (mut directory, mut data) = (Vec::new(), Vec::new());
    for record in &tables {
        directory.extend(record.tag.to_bytes());
        for value in [offset as u32, record.length, record.length, 0] {
            directory.extend(value.to_be_bytes());
        }
        let mut table = face.table(record.tag).expect("table").to_vec();
        table.resize(table.len().next_multiple_of(4), 0);
        offset += table.len();
        data.extend(table);
    }
    let mut file = b"wOFF\0\x01\0\0".to_vec();
    file.extend((offset as u32).to_be_bytes());
    file.extend((tables.len() as u16).to_be_bytes());
    file.resize(44, 0);
    file.extend(directory);
    file.extend(data);
    file
}

/// 候选：名字先取中文，排版字族优先于旧字族；坏文件只记自己的错误。
#[test]
fn candidates_read_names_and_weight() {
    let folder = Folder::new("candidates");
    let names = [
        (WINDOWS, 0x409, name_id::FAMILY, "Old Family"),
        (WINDOWS, 0x409, name_id::TYPOGRAPHIC_FAMILY, "Test Sans"),
        (WINDOWS, 0x404, name_id::TYPOGRAPHIC_FAMILY, "測試黑體"),
        (WINDOWS, 0x804, name_id::TYPOGRAPHIC_FAMILY, "测试黑体"),
        (WINDOWS, 0x409, name_id::SUBFAMILY, "Bold"),
        (
            WINDOWS,
            0x409,
            name_id::VERSION,
            "Version 2.004;hotconv 1.0",
        ),
        (WINDOWS, 0x409, name_id::LICENSE, "仅供个人使用"),
    ];
    let good = folder.put("a.ttf", &font(&names, 0x0002));
    let bad = folder.put("b.otf", b"not a font, only text");
    let request = batch_request([("a.ttf", good.as_path()), ("b.otf", bad.as_path())]);
    let answer = handle_call(request).expect("batch");
    assert_eq!(
        answer["candidatesByPath"]["a.ttf"]["fields"],
        json!({
            "family": "测试黑体", "style": "Bold", "weight": 700,
            "glyphCoverage": 7, "version": "2.004", "license": "仅供个人使用，限制嵌入",
        })
    );
    assert!(answer["errorsByPath"]["b.otf"].is_string());
}

/// 同步：读过的不再打开，坏文件跳过，每种格式都读得出来；没有名字的用资源库里的文件名。
#[test]
fn defaults_fill_the_fields() {
    let folder = Folder::new("defaults");
    let old = [(MAC, 0, name_id::FAMILY, "Café Old")];
    let entries = [
        ("a.ttf", folder.put("1", VARIABLE), json!({})),
        ("b.woff2", folder.put("2", WOFF2), json!({})),
        ("c.ttc", folder.put("3", COLLECTION), json!({})),
        ("d.ttf", folder.put("4", &font(&old, 0)), json!({})),
        (
            "dir/没有名字.ttf",
            folder.put("5", &font(&[], 0)),
            json!({}),
        ),
        ("bad.otf", folder.put("6", &VARIABLE[..90]), json!({})),
        (
            "read.ttf",
            folder.0.join("missing"),
            json!({ "glyphCoverage": 1 }),
        ),
    ];
    let entries = entries.map(|(path, file, metadata)| {
        let extension = path.rsplit('.').next();
        json!({ "path": path, "absolutePath": file, "extension": extension, "metadata": metadata })
    });
    let answer = call("metadata.defaults.batch", json!({ "entries": entries })).expect("batch");
    let read = &answer["defaultsByPath"];
    assert_eq!(read.as_object().map(serde_json::Map::len), Some(5));
    let noto = json!({
        "family": "Noto Sans SC", "style": "Regular", "weight": 400, "version": "2.004-H2",
        "scripts": ["简体中文", "拉丁文"], "glyphCoverage": 22, "license": "OFL",
        "foundry": "Adobe", "variable": true,
    });
    assert_eq!(read["a.ttf"], noto);
    assert_eq!(read["b.woff2"], noto);
    assert_eq!(read["c.ttc"]["family"], "Boxes One");
    assert_eq!(read["d.ttf"]["family"], "Café Old");
    assert_eq!(read["dir/没有名字.ttf"]["family"], "没有名字");
}

/// 可变字体：轴、起了名字的字重、收字和样张；普通字体不另写一份。
#[test]
fn a_variable_font_opens() {
    let folder = Folder::new("variable");
    let answer = folder.call("font.open", &folder.put("a.ttf", VARIABLE));
    let faces = &answer.expect("opens")["faces"];
    assert_eq!(folder.output(), None);
    let face = &faces[0];
    assert_eq!(face["family"], host_families(VARIABLE)[0]);
    assert_eq!(face["style"], "Regular");
    assert_eq!(
        (&face["weight"], &face["italic"]),
        (&json!(400), &json!(false))
    );
    assert_eq!(face["glyphs"], 22);
    assert_eq!(
        face["axes"],
        json!([{ "tag": "wght", "name": "字重", "min": 400.0, "default": 400.0, "max": 700.0 }])
    );
    assert_eq!(
        face["instances"],
        json!([
            { "name": "Regular", "weight": 400 }, { "name": "Medium", "weight": 500 },
            { "name": "SemiBold", "weight": 600 }, { "name": "Bold", "weight": 700 },
        ])
    );
    assert_eq!(face["sample"], "海边的灯塔又亮了");
    let sets = face["sets"].as_array().expect("sets");
    assert_eq!((sets.len(), &sets[0]["title"]), (2, &json!("汉字")));
    assert_eq!(sets[0]["blocks"][0]["title"], "中日韩统一表意文字");
    assert_eq!(
        sets[1]["blocks"],
        json!([{
            "title": "基本拉丁字母",
            "ranges": [[32, 32], [48, 51], [65, 65], [90, 90], [97, 97], [122, 122]],
        }])
    );
}

/// 网页字体解成宿主认得的普通字体，内容和原来的一样；名字被删掉的用文件名补上。
#[test]
fn web_fonts_are_unpacked() {
    let folder = Folder::new("web");
    let plain = folder.call("font.open", &folder.put("a.ttf", VARIABLE));
    for (name, bytes) in [("a.woff", WOFF), ("a.woff2", WOFF2)] {
        let answer = folder.call("font.open", &folder.put(name, bytes));
        assert_eq!(answer, plain, "{name}");
        let written = folder.output().expect("written");
        assert_eq!(host_families(&written), ["Noto Sans SC"], "{name}");
        assert_eq!(&written[..4], &VARIABLE[..4]);
    }

    let nameless = folder.put("潮汐 Web.woff", &woff(VARIABLE, b"name"));
    let answer = folder.call("font.open", &nameless).expect("opens");
    let written = folder.output().expect("written");
    assert_eq!(answer["faces"][0]["family"], "潮汐 Web");
    assert_eq!(host_families(&written), ["潮汐 Web"]);
    assert_eq!(answer["faces"][0]["glyphs"], 22);
}

/// 集合里每款一份，顺序照文件；只有自定义区字符的图标字体也给得出能画的样张。
#[test]
fn a_collection_lists_every_face() {
    let folder = Folder::new("collection");
    let path = folder.put("two.ttc", COLLECTION);
    let answer = folder.call("font.open", &path).expect("opens");
    let faces = answer["faces"].as_array().expect("faces");
    let families = faces.iter().map(|face| face["family"].as_str());
    let families = families.map(Option::unwrap).collect::<Vec<_>>();
    assert_eq!(families, ["Boxes One", "Boxes Two"]);
    assert_eq!(families, host_families(COLLECTION));
    assert_eq!(faces[0]["width"], 100.0);
    assert_eq!(faces[0]["sample"], "ABab");
    assert_eq!(faces[1]["sample"], "\u{e001}\u{e002}\u{e003}");
    assert_eq!(
        (&faces[1]["weight"], &faces[1]["italic"], &faces[1]["style"]),
        (&json!(700), &json!(true), &json!("BoldItalic"))
    );
}

fn count(picture: &Pixmap, test: impl Fn(&[u8]) -> bool) -> usize {
    let pixels = picture.data().chunks_exact(4);
    pixels.filter(|pixel| test(pixel)).count()
}

/// 缩略图是方的，四角是底色，上半有墨；彩色字体画出颜色。
#[test]
fn thumbnails_are_drawn() {
    let folder = Folder::new("thumbnail");
    let draw = |name: &str, bytes: &[u8]| {
        let answer = folder.call("font.thumbnail", &folder.put(name, bytes));
        assert_eq!(answer, Ok(json!({ "width": 120, "height": 120 })), "{name}");
        let picture = Pixmap::decode_png(&folder.output().expect("written")).expect("png");
        assert_eq!((picture.width(), picture.height()), (120, 120));
        for corner in [0, 119, 119 * 120, 120 * 120 - 1] {
            let at = corner * 4;
            assert_eq!(picture.data()[at..at + 4], [0xF4, 0xF4, 0xF1, 0xFF]);
        }
        picture
    };
    let ink = |pixel: &[u8]| pixel[..3] == [0x1A, 0x1A, 0x1F];
    let colored = |pixel: &[u8]| pixel[0].abs_diff(pixel[2]) > 60;
    for (name, bytes) in [
        ("a.ttf", VARIABLE),
        ("a.woff2", WOFF2),
        ("a.ttc", COLLECTION),
    ] {
        let picture = draw(name, bytes);
        assert!(count(&picture, ink) > 300, "{name}");
        assert_eq!(count(&picture, colored), 0, "{name}");
    }
    assert!(count(&draw("color.ttf", COLOR), colored) > 300);
}

/// 什么都画不出来的、不是字体的、写着假大小的，都给看得懂的理由。
/// 没有名字的普通字体补上名字另写一份，用文件名。
#[test]
fn a_font_without_a_name_is_given_one() {
    let folder = Folder::new("nameless");
    let path = folder.put("拆出来的.ttf", &font(&[], 0));
    let answer = folder.call("font.open", &path).expect("opens");
    assert_eq!(answer["faces"][0]["family"], "拆出来的");
    assert!(folder.output().is_some());
}

#[test]
fn unusable_files_say_why() {
    let folder = Folder::new("unusable");
    let names = [
        (WINDOWS, 0x409, name_id::FAMILY, "Empty"),
        (WINDOWS, 0x409, name_id::POST_SCRIPT_NAME, "Empty"),
    ];
    let mut huge = woff(VARIABLE, b"none");
    huge[44 + 12..44 + 16].copy_from_slice(&u32::MAX.to_be_bytes());
    for (method, bytes, reason) in [
        (
            "font.thumbnail",
            font(&names, 0),
            "这款字体里没有能画出来的字",
        ),
        (
            "font.open",
            b"<!doctype html>".to_vec(),
            "不是能识别的字体文件",
        ),
        ("font.open", Vec::new(), "不是能识别的字体文件"),
        ("font.open", huge, "字体解压以后太大"),
    ] {
        let answer = folder.call(method, &folder.put("bad.ttf", &bytes));
        assert_eq!(answer, Err(reason.to_string()));
    }
    assert_eq!(folder.output(), None);
    assert!(call("font.unknown", json!({})).is_err());
}

/// 截断和改坏的文件都很快有回复，不崩也不停在里面。
#[test]
fn damaged_files_always_get_an_answer() {
    let folder = Folder::new("damaged");
    let started = std::time::Instant::now();
    let mut seed = 7_u32;
    let mut random = |below: usize| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 8) as usize % below
    };
    for original in [VARIABLE, WOFF, WOFF2, COLLECTION, COLOR] {
        for round in 0..30 {
            let mut bytes = original.to_vec();
            if round % 4 == 0 {
                bytes.truncate(random(original.len()));
            }
            for _ in 0..random(12) {
                if let Some(byte) = bytes.len().checked_sub(1).map(|_| random(bytes.len())) {
                    bytes[byte] = [0, 0xFF, 0x7F, random(256) as u8][random(4)];
                }
            }
            let path = folder.put("bad.ttf", &bytes);
            for method in ["font.open", "font.thumbnail"] {
                let _ = folder.call(method, &path);
            }
            let request = batch_request([("bad.ttf", path.as_path())]);
            assert!(handle_call(request).is_ok());
        }
    }
    assert!(started.elapsed().as_secs() < 60, "{:?}", started.elapsed());
}
