//! 现造的程序、签名、图片和安装包。

use std::io::{Cursor, Write};

use image::{ImageFormat, Rgba, RgbaImage};

pub fn wide(text: &str) -> Vec<u8> {
    text.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

pub fn png(side: u32, color: [u8; 4]) -> Vec<u8> {
    let mut bytes = Cursor::new(Vec::new());
    let image = RgbaImage::from_pixel(side, side, Rgba(color));
    image.write_to(&mut bytes, ImageFormat::Png).expect("png");
    bytes.into_inner()
}

pub fn ico(side: u32, color: [u8; 4]) -> Vec<u8> {
    let data = png(side, color);
    let mut ico = vec![0, 0, 1, 0, 1, 0, side as u8, side as u8, 0, 0, 1, 0, 32, 0];
    ico.extend((data.len() as u32).to_le_bytes());
    ico.extend(22u32.to_le_bytes());
    ico.extend(data);
    ico
}

fn pad(bytes: &mut Vec<u8>, to: usize) {
    bytes.resize(bytes.len().next_multiple_of(to), 0);
}

/// 版本信息里的一个节点。
fn node(name: &str, value: &[u8], text: bool, children: &[Vec<u8>]) -> Vec<u8> {
    let count = if text { value.len() / 2 } else { value.len() };
    let mut bytes = vec![0, 0];
    bytes.extend((count as u16).to_le_bytes());
    bytes.extend(u16::from(text).to_le_bytes());
    bytes.extend(wide(name));
    bytes.extend([0, 0]);
    pad(&mut bytes, 4);
    bytes.extend(value);
    for child in children {
        pad(&mut bytes, 4);
        bytes.extend(child);
    }
    let len = (bytes.len() as u16).to_le_bytes();
    bytes[..2].copy_from_slice(&len);
    bytes
}

fn version_info(texts: &[(&str, &str)]) -> Vec<u8> {
    let texts: Vec<_> = texts
        .iter()
        .map(|(key, value)| node(key, &wide(&format!("{value}\0")), true, &[]))
        .collect();
    let table = node("080404b0", &[], true, &texts);
    let strings = node("StringFileInfo", &[], true, &[table]);
    let mut fixed = vec![0; 52];
    fixed[..4].copy_from_slice(&0xFEEF_04BDu32.to_le_bytes());
    node("VS_VERSION_INFO", &fixed, false, &[strings])
}

/// 一个最小的 64 位窗口程序：一段资源，里面有版本信息和图标，后面可以接别的东西和签名。
#[derive(Default)]
pub struct Program<'a> {
    pub texts: Vec<(&'a str, &'a str)>,
    pub icon: Option<[u8; 4]>,
    pub overlay: Vec<u8>,
    pub signature: Vec<u8>,
    pub section: Option<&'a str>,
    pub console: bool,
}

const RESOURCES: u32 = 0x1000;

impl Program<'_> {
    pub fn build(&self) -> Vec<u8> {
        let mut leaves: Vec<(u32, u32, Vec<u8>)> = Vec::new();
        if let Some(color) = self.icon {
            let data = png(48, color);
            let mut group = vec![0, 0, 1, 0, 1, 0, 48, 48, 0, 0, 1, 0, 32, 0];
            group.extend((data.len() as u32).to_le_bytes());
            group.extend(7u16.to_le_bytes());
            leaves.push((3, 7, data));
            leaves.push((14, 1, group));
        }
        if !self.texts.is_empty() {
            leaves.push((16, 1, version_info(&self.texts)));
        }
        let resources = resource_section(&leaves);
        let start = 0x400u32;
        let mut bytes = vec![0u8; 0x40];
        bytes[..2].copy_from_slice(b"MZ");
        bytes[60..64].copy_from_slice(&0x40u32.to_le_bytes());
        bytes.extend(b"PE\0\0");
        let sections = 1 + u16::from(self.section.is_some());
        for number in [0x8664u16, sections] {
            bytes.extend(number.to_le_bytes());
        }
        // 2024-01-02
        bytes.extend(1_704_153_600u32.to_le_bytes());
        bytes.extend([0; 8]);
        for number in [240u16, 0x22] {
            bytes.extend(number.to_le_bytes());
        }
        let mut optional = vec![0u8; 240];
        let mut put =
            |at: usize, value: &[u8]| optional[at..at + value.len()].copy_from_slice(value);
        put(0, &0x20Bu16.to_le_bytes());
        put(48, &6u16.to_le_bytes());
        put(50, &1u16.to_le_bytes());
        put(68, &(if self.console { 3u16 } else { 2 }).to_le_bytes());
        put(108, &16u32.to_le_bytes());
        put(112 + 16, &RESOURCES.to_le_bytes());
        put(112 + 20, &(resources.len() as u32).to_le_bytes());
        let overlay = start + resources.len() as u32;
        if !self.signature.is_empty() {
            put(
                112 + 32,
                &(overlay + self.overlay.len() as u32).to_le_bytes(),
            );
            put(112 + 36, &(self.signature.len() as u32 + 8).to_le_bytes());
        }
        bytes.extend(optional);
        let mut row = |name: &str, size: u32, address: u32, raw: u32| {
            let mut section = name.as_bytes().to_vec();
            section.resize(8, 0);
            for number in [size, address, size, raw] {
                section.extend(number.to_le_bytes());
            }
            section.resize(40, 0);
            bytes.extend(section);
        };
        row(".rsrc", resources.len() as u32, RESOURCES, start);
        if let Some(name) = self.section {
            row(name, 0, 0x10_0000, 0);
        }
        bytes.resize(start as usize, 0);
        bytes.extend(resources);
        bytes.extend(&self.overlay);
        if !self.signature.is_empty() {
            bytes.extend((self.signature.len() as u32 + 8).to_le_bytes());
            bytes.extend([0, 2, 2, 0]);
            bytes.extend(&self.signature);
        }
        bytes
    }
}

/// 三层目录：类型、编号、语言。每种类型只放一个编号。
fn resource_section(leaves: &[(u32, u32, Vec<u8>)]) -> Vec<u8> {
    const DEEPER: u32 = 0x8000_0000;
    let folder = |id: u32, to: u32| {
        let mut bytes = vec![0; 14];
        bytes.extend(1u16.to_le_bytes());
        bytes.extend(id.to_le_bytes());
        bytes.extend(to.to_le_bytes());
        bytes
    };
    let count = leaves.len() as u32;
    let top = 16 + count * 8;
    // 每项：编号一层、语言一层、说明数据在哪的 16 字节。
    let each = 24 + 24 + 16;
    let mut bytes = vec![0; 14];
    bytes.extend((count as u16).to_le_bytes());
    for (index, (kind, ..)) in leaves.iter().enumerate() {
        bytes.extend(kind.to_le_bytes());
        bytes.extend(((top + index as u32 * each) | DEEPER).to_le_bytes());
    }
    let mut data = Vec::new();
    for (index, (_, id, content)) in leaves.iter().enumerate() {
        let at = top + index as u32 * each;
        bytes.extend(folder(*id, (at + 24) | DEEPER));
        bytes.extend(folder(1033, at + 48));
        let place = top + count * each + data.len() as u32;
        for number in [RESOURCES + place, content.len() as u32, 0, 0] {
            bytes.extend(number.to_le_bytes());
        }
        data.extend(content);
        pad(&mut data, 4);
    }
    bytes.extend(data);
    bytes
}

/// 只写了产品名和公司的程序。
pub fn program(product: &str, vendor: &str, version: &str) -> Vec<u8> {
    let texts = [
        ("ProductName", product),
        ("CompanyName", vendor),
        ("ProductVersion", version),
    ];
    Program {
        texts: texts
            .into_iter()
            .filter(|(_, value)| !value.is_empty())
            .collect(),
        icon: Some([200, 30, 30, 255]),
        ..Program::default()
    }
    .build()
}

pub fn der(tag: u8, parts: &[Vec<u8>]) -> Vec<u8> {
    let content = parts.concat();
    let mut bytes = vec![tag];
    match content.len() {
        len @ 0..=0x7F => bytes.push(len as u8),
        len => {
            bytes.push(0x82);
            bytes.extend((len as u16).to_be_bytes());
        }
    }
    bytes.extend(content);
    bytes
}

/// 一份 PKCS#7：两张证书，签名用的是后一张。
pub fn signature(name: &str) -> Vec<u8> {
    let named = |text: &str| {
        let pair = der(
            0x30,
            &[
                vec![6, 3, 0x55, 4, 3],
                der(0x0C, &[text.as_bytes().to_vec()]),
            ],
        );
        der(0x30, &[der(0x31, &[pair])])
    };
    let algorithm = der(0x30, &[vec![6, 1, 1]]);
    let certificate = |serial: u8, subject: &str| {
        let body = der(
            0x30,
            &[
                der(0xA0, &[vec![2, 1, 2]]),
                vec![2, 1, serial],
                algorithm.clone(),
                named("Some CA"),
                der(0x30, &[]),
                named(subject),
            ],
        );
        der(0x30, &[body])
    };
    let time = vec![6, 9, 0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 1, 9, 5];
    let time = der(
        0x30,
        &[time, der(0x31, &[der(0x17, &[b"230405060708Z".to_vec()])])],
    );
    let used = der(0x30, &[named("Some CA"), vec![2, 1, 9]]);
    let record = der(
        0x30,
        &[vec![2, 1, 1], used, algorithm.clone(), der(0xA0, &[time])],
    );
    let signed = der(
        0x30,
        &[
            vec![2, 1, 1],
            der(0x31, &[algorithm.clone()]),
            der(0x30, &[vec![6, 1, 2]]),
            der(0xA0, &[certificate(3, "Some CA"), certificate(9, name)]),
            der(0x31, &[record]),
        ],
    );
    der(0x30, &[vec![6, 1, 3], der(0xA0, &[signed])])
}

pub fn zip(files: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in files {
        zip.start_file(*name, zip::write::SimpleFileOptions::default())
            .expect("entry");
        zip.write_all(bytes).expect("entry");
    }
    zip.finish().expect("zip").into_inner()
}

fn tar(files: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut tar = tar::Builder::new(Vec::new());
    for (name, bytes) in files {
        let mut head = tar::Header::new_gnu();
        head.set_size(bytes.len() as u64);
        head.set_mode(0o644);
        head.set_cksum();
        tar.append_data(&mut head, name, &bytes[..]).expect("entry");
    }
    tar.into_inner().expect("tar")
}

pub fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut packed = flate2::write::GzEncoder::new(Vec::new(), Default::default());
    packed.write_all(bytes).expect("gzip");
    packed.finish().expect("gzip")
}

pub fn zlib(bytes: &[u8]) -> Vec<u8> {
    let mut packed = flate2::write::ZlibEncoder::new(Vec::new(), Default::default());
    packed.write_all(bytes).expect("zlib");
    packed.finish().expect("zlib")
}

pub fn deb(control: &str, icon: Vec<u8>) -> Vec<u8> {
    let control = gzip(&tar(&[("./control", control.as_bytes().to_vec())]));
    let data = tar(&[("./usr/share/icons/hicolor/128x128/apps/foo.png", icon)]);
    let data = zstd::encode_all(&data[..], 3).expect("zstd");
    let mut bytes = b"!<arch>\n".to_vec();
    let version = b"2.0\n".to_vec();
    for (name, part) in [
        ("debian-binary", version),
        ("control.tar.gz", control),
        ("data.tar.zst", data),
    ] {
        bytes.extend(
            format!(
                "{name:<16}{:<12}{:<6}{:<6}{:<8}{:<10}`\n",
                0,
                0,
                0,
                100644,
                part.len()
            )
            .bytes(),
        );
        bytes.extend(part);
        pad(&mut bytes, 2);
    }
    bytes
}

/// 只有两段索引，后面的内容不要。
pub fn rpm(texts: &[(u32, &str)], built: u32) -> Vec<u8> {
    let header = |rows: &[(u32, u32, u32)], data: &[u8]| {
        let mut bytes = vec![0x8E, 0xAD, 0xE8, 1, 0, 0, 0, 0];
        bytes.extend((rows.len() as u32).to_be_bytes());
        bytes.extend((data.len() as u32).to_be_bytes());
        for (tag, kind, at) in rows {
            for number in [*tag, *kind, *at, 1] {
                bytes.extend(number.to_be_bytes());
            }
        }
        bytes.extend(data);
        bytes
    };
    let mut bytes = vec![0xED, 0xAB, 0xEE, 0xDB];
    bytes.resize(96, 0);
    // 校验那一段故意不是八的倍数。
    bytes.extend(header(&[(1000, 6, 0)], b"abc\0\0"));
    pad(&mut bytes, 8);
    let mut data = built.to_be_bytes().to_vec();
    let mut rows = vec![(1006, 4, 0)];
    for (tag, text) in texts {
        rows.push((*tag, 6, data.len() as u32));
        data.extend(text.bytes());
        data.push(0);
    }
    bytes.extend(header(&rows, &data));
    bytes
}

/// xar：头、压缩的目录、内容。
pub fn pkg(distribution: &str) -> Vec<u8> {
    let content = zlib(distribution.as_bytes());
    let table = format!(
        r#"<?xml version="1.0"?><xar><toc><file id="1"><data><length>{}</length><offset>0</offset>
        <encoding style="application/x-gzip"/></data><name>Distribution</name></file></toc></xar>"#,
        content.len()
    );
    let packed = zlib(table.as_bytes());
    let mut bytes = b"xar!".to_vec();
    bytes.extend([0, 28, 0, 1]);
    bytes.extend((packed.len() as u64).to_be_bytes());
    bytes.extend((table.len() as u64).to_be_bytes());
    bytes.extend([0; 4]);
    bytes.extend(packed);
    bytes.extend(content);
    bytes
}

/// 一个空的 Linux 程序，后面接一份不压缩的 SquashFS。`files` 都在最外层，内容以 `->` 开头的是链接。
pub fn appimage(files: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut bytes = b"\x7FELF\x02\x01\x01".to_vec();
    bytes.resize(64, 0);
    bytes[18..20].copy_from_slice(&183u16.to_le_bytes());
    bytes[40..48].copy_from_slice(&64u64.to_le_bytes());
    let mut sorted = files.to_vec();
    sorted.sort();
    let mut data = vec![0u8; 96];
    let mut inodes = Vec::new();
    let mut entries = Vec::new();
    let head = |kind: u16| {
        let mut head = kind.to_le_bytes().to_vec();
        head.resize(16, 0);
        head
    };
    for (name, content) in &sorted {
        let at = inodes.len() as u16;
        let link = content.strip_prefix(b"->");
        let kind: u16 = if link.is_some() { 3 } else { 2 };
        inodes.extend(head(kind));
        if let Some(to) = link {
            inodes.extend(1u32.to_le_bytes());
            inodes.extend((to.len() as u32).to_le_bytes());
            inodes.extend(to);
        } else {
            // 一整块，不压缩，不用碎块。
            for number in [data.len() as u32, u32::MAX, 0, content.len() as u32] {
                inodes.extend(number.to_le_bytes());
            }
            inodes.extend((content.len() as u32 | 0x100_0000).to_le_bytes());
            data.extend(content);
        }
        for number in [at, 0, kind, name.len() as u16 - 1] {
            entries.extend(number.to_le_bytes());
        }
        entries.extend(name.bytes());
    }
    let mut folder = (sorted.len() as u32 - 1).to_le_bytes().to_vec();
    folder.extend([0; 8]);
    folder.extend(entries);
    let root = inodes.len() as u64;
    inodes.extend(head(1));
    inodes.extend([0; 8]);
    inodes.extend((folder.len() as u16 + 3).to_le_bytes());
    inodes.extend([0; 6]);
    let meta = |bytes: &[u8]| {
        let mut block = (bytes.len() as u16 | 0x8000).to_le_bytes().to_vec();
        block.extend(bytes);
        block
    };
    let first = data.len() as u64;
    data.extend(meta(&inodes));
    let second = data.len() as u64;
    data.extend(meta(&folder));
    let mut put = |at: usize, value: &[u8]| data[at..at + value.len()].copy_from_slice(value);
    put(0, b"hsqs");
    put(12, &(128u32 * 1024).to_le_bytes());
    put(20, &1u16.to_le_bytes());
    put(28, &4u16.to_le_bytes());
    put(32, &root.to_le_bytes());
    put(64, &first.to_le_bytes());
    put(72, &second.to_le_bytes());
    put(80, &u64::MAX.to_le_bytes());
    bytes.extend(data);
    bytes
}

/// 用正经的库造，换一个人写的来核对我们的读法。
pub fn msi(properties: &[(&str, &str)], template: &str, icon: Vec<u8>) -> Vec<u8> {
    use msi::{Column, Insert, Package, PackageType, Value};
    let mut package =
        Package::create(PackageType::Installer, Cursor::new(Vec::new())).expect("msi");
    package.set_database_codepage(msi::CodePage::Utf8);
    let columns = || {
        vec![
            Column::build("Property").primary_key().id_string(72),
            Column::build("Value").text_string(0),
        ]
    };
    package.create_table("Property", columns()).expect("table");
    let rows = properties
        .iter()
        .map(|(key, value)| vec![Value::from(*key), Value::from(*value)]);
    package
        .insert_rows(Insert::into("Property").rows(rows.collect()))
        .expect("rows");
    let columns = vec![
        Column::build("Condition").primary_key().text_string(255),
        Column::build("Description").text_string(255),
    ];
    package
        .create_table("LaunchCondition", columns)
        .expect("table");
    let condition = vec![
        Value::from("Installed OR VersionNT >= 603"),
        Value::from("太旧"),
    ];
    package
        .insert_rows(Insert::into("LaunchCondition").row(condition))
        .expect("rows");
    let summary = package.summary_info_mut();
    summary.set_arch(template);
    summary
        .set_creation_time(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000));
    package
        .write_stream("Icon.app.ico")
        .expect("stream")
        .write_all(&icon)
        .expect("icon");
    package.into_inner().expect("msi").into_inner()
}
