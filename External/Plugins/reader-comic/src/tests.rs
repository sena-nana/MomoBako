//! 名字怎么认、四种压缩包怎么读、信息文件怎么合。

use std::fs;
use std::io::{Cursor, Write};
use std::path::PathBuf;

use serde_json::json;

use super::*;
use crate::names::Name;

fn name(title: &str, volume: Option<f64>, chapter: Option<f64>) -> Name {
    Name {
        title: title.into(),
        volume,
        chapter,
        marked: true,
        ..Name::default()
    }
}

#[test]
fn volumes_and_chapters_are_read_from_names() {
    for (path, volume, chapter) in [
        ("潮汐邮局 第02卷.cbz", Some(2.0), None),
        ("潮汐邮局 第二卷.cbz", Some(2.0), None),
        ("潮汐邮局 第十二巻.cbz", Some(12.0), None),
        ("漫画/潮汐邮局/Vol.02.cbz", Some(2.0), None),
        ("潮汐邮局/卷02.cbz", Some(2.0), None),
        ("潮汐邮局 v02 (2020) (Digital).cbz", Some(2.0), None),
        ("潮汐邮局 c012.cbz", None, Some(12.0)),
        ("潮汐邮局/Chapter 12.5.cbz", None, Some(12.5)),
        ("潮汐邮局/第02卷/第009话.cbz", Some(2.0), Some(9.0)),
        ("潮汐邮局 12話.cbz", None, Some(12.0)),
        ("潮汐邮局【第１２话】.cbz", None, Some(12.0)),
        ("潮汐邮局 Vol.2 Ch.9.cbz", Some(2.0), Some(9.0)),
    ] {
        assert_eq!(
            names::parse(path),
            name("潮汐邮局", volume, chapter),
            "{path}"
        );
    }
}

#[test]
fn bare_numbers_count_only_at_the_end() {
    for (path, title, volume, chapter) in [
        ("潮汐邮局 03.cbz", "潮汐邮局", Some(3.0), None),
        ("潮汐邮局 - 012.cbz", "潮汐邮局", None, Some(12.0)),
        ("潮汐邮局/03.cbz", "潮汐邮局", Some(3.0), None),
        ("漫画/03.cbz", "03", None, None),
        ("Tidal 2049.cbz", "Tidal 2049", None, None),
        ("Room101.cbz", "Room101", None, None),
        ("100 天.cbz", "100 天", None, None),
    ] {
        let expected = Name {
            marked: false,
            ..name(title, volume, chapter)
        };
        assert_eq!(names::parse(path), expected, "{path}");
    }
}

#[test]
fn brackets_name_the_author_and_the_group() {
    for path in [
        "[林砚][晨光汉化组] 潮汐邮局 第02卷 [DL版].cbz",
        "[潮汐邮局][林砚][晨光汉化组][Vol.02].cbz",
        "漫画/[林砚] 潮汐邮局/[晨光汉化组] 潮汐邮局 第02卷.cbz",
        "(C99) [林砚] 潮汐邮局 第02卷 (晨光汉化组).cbz",
    ] {
        let expected = Name {
            author: Some("林砚".into()),
            group: Some("晨光汉化组".into()),
            ..name("潮汐邮局", Some(2.0), None)
        };
        assert_eq!(names::parse(path), expected, "{path}");
    }
}

#[test]
fn a_chapter_keeps_its_title_and_a_span_says_so() {
    for (path, volume, chapter, title) in [
        ("潮汐邮局/第12话 雨天.cbz", None, Some(12.0), "雨天"),
        ("潮汐邮局/012 雨天.cbz", None, Some(12.0), "雨天"),
        (
            "潮汐邮局 第2卷 第9-16话.cbz",
            Some(2.0),
            None,
            "第 9 话到第 16 话",
        ),
        ("潮汐邮局 第9话-第16话.cbz", None, None, "第 9 话到第 16 话"),
        ("潮汐邮局 第1-3卷.cbz", None, None, "第 1 卷到第 3 卷"),
        ("潮汐邮局 v01-03.cbz", None, None, "第 1 卷到第 3 卷"),
    ] {
        let read = names::parse(path);
        assert_eq!((read.volume, read.chapter), (volume, chapter), "{path}");
        assert_eq!(read.title, "潮汐邮局", "{path}");
        assert_eq!(read.chapter_title.as_deref(), Some(title), "{path}");
    }
}

/// 临时目录，用完删掉。
struct Folder(PathBuf);

impl Folder {
    fn new(label: &str) -> Self {
        let folder =
            std::env::temp_dir().join(format!("momobako-comic-{}-{label}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        Self(folder)
    }

    fn file(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.0.join(name);
        fs::write(&path, bytes).unwrap();
        path
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// 只有文件头的 PNG，够量宽高；`mark` 用来认出是哪一张。
fn png(width: u32, height: u32, mark: u8) -> Vec<u8> {
    let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
    bytes.extend(width.to_be_bytes());
    bytes.extend(height.to_be_bytes());
    bytes.extend([8, 6, 0, 0, 0, 0, 0, 0, 0, mark]);
    bytes
}

fn pages() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        ("第2卷/p10.png", png(100, 200, 10)),
        ("第2卷/p2.png", png(300, 200, 2)),
        ("第2卷/Cover.png", png(100, 200, 0)),
        ("__MACOSX/第2卷/._p2.png", png(1, 1, 99)),
        ("第2卷/Thumbs.db", vec![1, 2, 3]),
        ("第2卷/p11.png", b"broken".to_vec()),
    ]
}

fn zip_of(files: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    writer.add_directory("第2卷", options).unwrap();
    for (name, bytes) in files {
        writer.start_file(*name, options).unwrap();
        writer.write_all(bytes).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

fn tar_of(files: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut builder = tar::Builder::new(Vec::new());
    for (name, bytes) in files {
        let mut header = tar::Header::new_gnu();
        header.set_size(bytes.len() as u64);
        header.set_mode(0o644);
        builder.append_data(&mut header, name, &bytes[..]).unwrap();
    }
    builder.into_inner().unwrap()
}

/// 整包压成一块。
fn seven_of(files: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut writer = sevenz_rust2::ArchiveWriter::new(Cursor::new(Vec::new())).unwrap();
    writer
        .push_archive_entry::<&[u8]>(sevenz_rust2::ArchiveEntry::new_directory("第2卷"), None)
        .unwrap();
    let entries = files
        .iter()
        .map(|(name, _)| sevenz_rust2::ArchiveEntry::new_file(name))
        .collect();
    let readers = files
        .iter()
        .map(|(_, bytes)| sevenz_rust2::SourceReader::new(&bytes[..]))
        .collect();
    writer.push_archive_entries(entries, readers).unwrap();
    writer.finish().unwrap().into_inner()
}

/// 不压缩的 RAR5：没有能造 RAR 的库，照格式一段一段拼。每段头是校验、长度、内容。
fn rar_of(files: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let block = |body: &[u8]| {
        let mut head = vint(body.len());
        head.extend(body);
        [&crc(&head).to_le_bytes()[..], &head].concat()
    };
    let mut bytes = b"Rar!\x1A\x07\x01\x00".to_vec();
    bytes.extend(block(&[1, 0, 0]));
    for (name, data) in files {
        // 类型 2，后面跟着数据；文件标记 4 是带校验。
        let mut body = vec![2, 2];
        body.extend(vint(data.len()));
        body.push(4);
        body.extend(vint(data.len()));
        body.push(0);
        body.extend(crc(data).to_le_bytes());
        body.extend([0, 1]);
        body.extend(vint(name.len()));
        body.extend(name.bytes());
        bytes.extend(block(&body));
        bytes.extend(data);
    }
    bytes.extend(block(&[5, 0, 0]));
    bytes
}

/// RAR5 的变长整数，每字节七位。
fn vint(mut value: usize) -> Vec<u8> {
    let mut bytes = Vec::new();
    loop {
        let low = (value & 0x7F) as u8;
        value >>= 7;
        bytes.push(low | if value > 0 { 0x80 } else { 0 });
        if value == 0 {
            return bytes;
        }
    }
}

fn crc(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(!0_u32, |crc, byte| {
        (0..8).fold(crc ^ u32::from(*byte), |crc, _| {
            (crc >> 1) ^ (0xEDB8_8320 * (crc & 1))
        })
    })
}

fn call(method: &str, payload: Value) -> Result<Value, String> {
    handle_call(PluginCallEnvelope {
        method: method.into(),
        payload,
        runtime: Default::default(),
    })
}

/// ZIP、整包一起压的 7z、RAR、TAR 列出来的页和取出来的内容一样；次序是封面、2、10、11。
#[test]
fn every_container_gives_the_same_pages() {
    let folder = Folder::new("containers");
    let files = pages();
    for (name, bytes) in [
        // 扩展名写错的照样打得开。
        ("a.cbr", zip_of(&files)),
        ("b.cbt", tar_of(&files)),
        ("c.cb7", seven_of(&files)),
        ("d.cbz", rar_of(&files)),
    ] {
        let path = folder.file(name, &bytes);
        let listed = call("book.list", json!({ "absolutePath": path })).unwrap();
        assert_eq!(
            listed["pages"],
            json!([
                { "name": "第2卷/Cover.png", "width": 100, "height": 200 },
                { "name": "第2卷/p2.png", "width": 300, "height": 200 },
                { "name": "第2卷/p10.png", "width": 100, "height": 200 },
                { "name": "第2卷/p11.png" },
            ]),
            "{name}"
        );
        let outputs = [2, 1, 9].map(|index| {
            json!({ "index": index, "outputPath": folder.0.join(format!("{name}-{index}")) })
        });
        let reply = call(
            "book.extract",
            json!({ "absolutePath": path, "outputs": outputs }),
        )
        .unwrap();
        let replies = reply["pages"].as_array().unwrap();
        assert_eq!(replies.len(), 3, "{name}");
        let missing = replies.iter().find(|page| page["index"] == 9).unwrap();
        assert_eq!(missing["error"], "没有这一页");
        for (index, mark) in [(1, 2), (2, 10)] {
            let bytes = fs::read(folder.0.join(format!("{name}-{index}"))).unwrap();
            assert_eq!(bytes.last(), Some(&mark), "{name} 第 {index} 页");
        }
    }
}

#[test]
fn a_file_that_is_no_archive_says_so() {
    let folder = Folder::new("broken");
    for bytes in [b"hello".to_vec(), b"PK\x03\x04broken".to_vec(), Vec::new()] {
        let path = folder.file("a.cbz", &bytes);
        assert!(call("book.list", json!({ "absolutePath": path })).is_err());
    }
}

fn defaults(folder: &Folder, entries: &[(&str, Vec<u8>, Value)]) -> Value {
    let entries = entries
        .iter()
        .enumerate()
        .map(|(index, (path, bytes, metadata))| {
            json!({
                "path": path,
                "absolutePath": folder.file(&index.to_string(), bytes),
                "extension": path.rsplit('.').next(),
                "metadata": metadata,
            })
        })
        .collect::<Vec<_>>();
    call("metadata.defaults.batch", json!({ "entries": entries })).unwrap()["defaultsByPath"].take()
}

#[test]
fn defaults_come_from_the_name_and_the_info_file() {
    let folder = Folder::new("defaults");
    let mut with_info = pages();
    with_info.push((
        "ComicInfo.xml",
        "<ComicInfo><Series>潮汐邮局</Series><LocalizedSeries>Tidal Post</LocalizedSeries>\
         <Number>2</Number><Volume>2019</Volume><Writer>林砚</Writer><Publisher>灯塔社</Publisher>\
         <Year>2024</Year><Month>3</Month><Manga>YesAndRightToLeft</Manga></ComicInfo>"
            .as_bytes()
            .to_vec(),
    ));
    let mut mixed = pages();
    mixed.push(("setup.exe", vec![1]));
    let none = || json!({});
    let answer = defaults(
        &folder,
        &[
            ("潮汐 v02.cbz", zip_of(&with_info), none()),
            ("潮汐邮局/第3话.zip", zip_of(&pages()), none()),
            ("潮汐邮局/照片.zip", zip_of(&pages()), none()),
            ("潮汐邮局/第4话.zip", zip_of(&mixed), none()),
            ("读过 v01.cbz", zip_of(&pages()), json!({ "pageCount": 4 })),
            ("坏的 v01.cbz", b"PK".to_vec(), none()),
        ],
    );
    assert_eq!(
        answer,
        json!({
            "潮汐 v02.cbz": {
                "title": "潮汐邮局", "originalTitle": "Tidal Post", "volumeNumber": 2,
                "author": "林砚", "publisher": "灯塔社", "releaseDate": "2024-03",
                "readingDirection": "rtl", "pageCount": 4,
            },
            "潮汐邮局/第3话.zip": { "title": "潮汐邮局", "chapterNumber": 3, "pageCount": 4 },
            // 读过，不是漫画。
            "潮汐邮局/第4话.zip": {},
        })
    );
}
