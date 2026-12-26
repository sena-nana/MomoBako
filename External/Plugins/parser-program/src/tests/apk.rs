//! 现造的安卓包：二进制清单和资源表。

use serde_json::json;

use super::build::{png, wide, zip};
use super::Library;

fn chunk(kind: u16, head: &[u8], body: &[u8]) -> Vec<u8> {
    let mut bytes = kind.to_le_bytes().to_vec();
    bytes.extend((head.len() as u16 + 8).to_le_bytes());
    bytes.extend((8 + head.len() as u32 + body.len() as u32).to_le_bytes());
    bytes.extend(head);
    bytes.extend(body);
    bytes
}

fn numbers(values: &[u32]) -> Vec<u8> {
    values
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect()
}

fn strings(texts: &[&str], utf8: bool) -> Vec<u8> {
    let (mut offsets, mut data) = (Vec::new(), Vec::new());
    for text in texts {
        offsets.push(data.len() as u32);
        if utf8 {
            data.push(text.chars().count() as u8);
            data.push(text.len() as u8);
            data.extend(text.bytes());
            data.push(0);
        } else {
            data.extend((text.encode_utf16().count() as u16).to_le_bytes());
            data.extend(wide(text));
            data.extend([0, 0]);
        }
    }
    data.resize(data.len().next_multiple_of(4), 0);
    let count = texts.len() as u32;
    let head = numbers(&[count, 0, if utf8 { 0x100 } else { 0 }, 28 + count * 4, 0]);
    chunk(1, &head, &[numbers(&offsets), data].concat())
}

/// 一个开始标签：名字，属性是 `(名字, 类型, 值)`。
fn tag(name: u32, attributes: &[(u32, u8, u32)]) -> Vec<u8> {
    let mut body = numbers(&[u32::MAX, name]);
    for number in [20u16, 20, attributes.len() as u16, 0, 0, 0] {
        body.extend(number.to_le_bytes());
    }
    for (name, kind, value) in attributes {
        body.extend(numbers(&[u32::MAX, *name, u32::MAX]));
        body.extend([8, 0, 0, *kind]);
        body.extend(value.to_le_bytes());
    }
    chunk(0x102, &numbers(&[1, u32::MAX]), &body)
}

const NAME: u32 = 0x7F01_0000;
const ICON: u32 = 0x7F02_0000;

pub fn manifest() -> Vec<u8> {
    // 前四个名字对着编号表里的四个编号，后面的没有编号。
    let texts = [
        "versionName",
        "label",
        "icon",
        "minSdkVersion",
        "package",
        "org.example.pad",
        "2.5.1",
        "manifest",
        "application",
        "uses-sdk",
    ];
    let ids = [0x0101_021C, 0x0101_0001, 0x0101_0002, 0x0101_020C];
    let body = [
        strings(&texts, false),
        chunk(0x180, &[], &numbers(&ids)),
        tag(7, &[(0, 3, 6), (4, 3, 5)]),
        tag(9, &[(3, 0x10, 26)]),
        tag(8, &[(1, 1, NAME), (2, 1, ICON)]),
    ];
    chunk(3, &[], &body.concat())
}

/// 名字有默认和中文两份，图标有两种密度和一份 XML。
fn table() -> Vec<u8> {
    let texts = ["Pad", "记事板", "res/a.png", "res/b.png", "res/icon.xml"];
    let entry = |id: u8, language: &str, density: u16, text: u32| {
        let mut config = numbers(&[32, 0]);
        config.extend(language.bytes().chain([0, 0]).take(2));
        config.resize(14, 0);
        config.extend(density.to_le_bytes());
        config.resize(32, 0);
        let head = [vec![id, 0, 0, 0], numbers(&[1, 20 + 32 + 4]), config].concat();
        let value = [
            vec![8, 0, 0, 0],
            numbers(&[0]),
            vec![8, 0, 0, 3],
            numbers(&[text]),
        ]
        .concat();
        chunk(0x201, &head, &[numbers(&[0]), value].concat())
    };
    let mut head = numbers(&[0x7F]);
    head.resize(4 + 256 + 20, 0);
    let entries = [
        entry(1, "", 0, 0),
        entry(1, "zh", 0, 1),
        entry(2, "", 160, 2),
        entry(2, "", 480, 3),
        entry(2, "", 65534, 4),
    ];
    let package = chunk(0x200, &head, &entries.concat());
    chunk(
        2,
        &numbers(&[1]),
        &[strings(&texts, true), package].concat(),
    )
}

pub fn package() -> Vec<u8> {
    zip(&[
        ("AndroidManifest.xml", manifest()),
        ("resources.arsc", table()),
        ("res/a.png", png(8, [0, 0, 255, 255])),
        ("res/b.png", png(16, [0, 200, 0, 255])),
        ("lib/arm64-v8a/libx.so", vec![0]),
        ("META-INF/CERT.RSA", super::build::signature("安卓作者")),
    ])
}

#[test]
fn an_android_package_is_named_by_its_resources() {
    let library = Library::new("apk");
    library.put("随便.apk", package());
    assert_eq!(
        library.fields("随便.apk"),
        json!({
            "title": "记事板", "version": "2.5.1", "platform": "Android", "architecture": "ARM64",
            "installerType": "APK", "requirement": "Android 8.0 或更高", "releaseDate": "2023-04-05",
        })
    );
    assert_eq!(library.open("随便.apk", None)["signer"], "安卓作者");
    // 画的是最清楚的那张绿的。
    let output = library.0.join("out.png");
    let answer = library.call(
        "work.thumbnail",
        "随便.apk",
        None,
        json!({ "outputPath": output, "maxEdge": 64 }),
    );
    assert_eq!(answer, Ok(json!({ "width": 64, "height": 64 })));
    let image = image::open(&output).expect("png").into_rgba8();
    assert_eq!(image.get_pixel(32, 32).0, [0, 200, 0, 255]);
}
