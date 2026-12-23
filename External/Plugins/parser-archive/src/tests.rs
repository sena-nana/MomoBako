//! 压缩包解析器的测试：每种能在测试里造出来的格式读一遍，坏文件和超时只算自己的错误。

use std::io::Write;
use std::path::PathBuf;

use flate2::{write::GzEncoder, Compression};
use momobako_mutsuki_plugin_sdk::candidates::batch_request;
use serde_json::json;

use super::*;

/// 用完就删的临时目录。
struct Workspace(PathBuf);

impl Workspace {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("momobako-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("temp dir");
        Self(root)
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn tar_bytes(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut builder = tar::Builder::new(Vec::new());
    for (name, body) in files {
        let mut header = tar::Header::new_gnu();
        header.set_size(body.len() as u64);
        header.set_mode(0o644);
        builder
            .append_data(&mut header, name, *body)
            .expect("tar entry");
    }
    builder.into_inner().expect("tar")
}

/// ZIP、TAR 和 TAR.GZ 内容一样，除了格式名读出来也一样；坏文件只记自己的错误。
#[test]
fn lists_every_format_alike() {
    let workspace = Workspace::new("archive");
    let root = &workspace.0;
    let files: [(&str, &[u8]); 5] = [
        ("book/page10.jpg", b"10"),
        ("book/page2.JPG", b"2"),
        ("book/readme.txt", b"hello"),
        ("__MACOSX/book/page2.JPG", b"junk"),
        ("book/LICENSE", b"mit"),
    ];
    let mut writer = zip::ZipWriter::new(File::create(root.join("a.cbz")).expect("zip"));
    let options =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    writer.add_directory("book/", options).expect("directory");
    for (name, body) in files {
        writer.start_file(name, options).expect("entry");
        writer.write_all(body).expect("entry body");
    }
    writer.finish().expect("zip");
    let tar = tar_bytes(&files);
    std::fs::write(root.join("b.tar"), &tar).expect("tar");
    let mut gzip = GzEncoder::new(Vec::new(), Compression::fast());
    gzip.write_all(&tar).expect("gzip");
    let gzip = gzip.finish().expect("gzip");
    std::fs::write(root.join("c.tar.gz"), &gzip).expect("tar.gz");
    std::fs::write(root.join("d.gz"), &gzip).expect("gz");
    std::fs::write(root.join("e.zip"), b"PK broken").expect("bad zip");
    std::fs::write(root.join("f.rar"), b"Rar!\x1A\x07\x01\x00broken").expect("bad rar");
    std::fs::write(root.join("g.7z"), b"7z\xBC\xAF\x27\x1Cbroken").expect("bad 7z");
    std::fs::write(root.join("h.zip"), b"text").expect("not an archive");

    let names = [
        "a.cbz", "b.tar", "c.tar.gz", "d.gz", "e.zip", "f.rar", "g.7z", "h.zip",
    ];
    let paths = names.map(|name| root.join(name));
    let request = batch_request(names.into_iter().zip(paths.iter().map(PathBuf::as_path)));
    let answer = handle_call(request).expect("batch");
    for (name, format) in [("a.cbz", "ZIP"), ("b.tar", "TAR"), ("c.tar.gz", "TAR.GZ")] {
        assert_eq!(
            answer["candidatesByPath"][name]["fields"],
            json!({
                "archiveFormat": format, "entryCount": 4, "totalExpandedSize": 11,
                "mainEntry": "book/readme.txt", "coverCandidate": "book/page2.JPG",
                "containsExtensions": ["jpg", "txt"],
            }),
            "{name}：{}",
            answer["errorsByPath"]
        );
    }
    let single = &answer["candidatesByPath"]["d.gz"]["fields"];
    assert_eq!(*single, json!({ "archiveFormat": "GZIP" }));
    for name in &names[4..] {
        assert!(answer["errorsByPath"][name].is_string(), "{name} 应该报错");
    }
}

fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut gzip = GzEncoder::new(Vec::new(), Compression::fast());
    gzip.write_all(bytes).expect("gzip");
    gzip.finish().expect("gzip")
}

/// 一个 TAR 条目：头、内容和补齐。
fn raw_entry(kind: tar::EntryType, name: &str, body: &[u8]) -> Vec<u8> {
    let mut header = tar::Header::new_ustar();
    header.set_path(name).expect("name");
    header.set_entry_type(kind);
    header.set_size(body.len() as u64);
    header.set_cksum();
    let mut bytes = [header.as_bytes(), body].concat();
    bytes.resize(bytes.len().next_multiple_of(512), 0);
    bytes
}

/// 长文件名有两种写法，都要用在紧跟着的文件上；假的超长名字报错，不读进内存。
#[test]
fn long_tar_names_are_read_but_bounded() {
    let workspace = Workspace::new("archive-names");
    let long = format!("漫画　第1巻/{}/cover  a.jpg", "很长".repeat(40));
    let gnu = tar_bytes(&[(&long, b"1"), ("b.txt", b"2")]);
    let record = format!(" path={long}\n");
    let length = record.len() + 3;
    let pax = [
        raw_entry(
            tar::EntryType::XHeader,
            "pax",
            format!("{length}{record}").as_bytes(),
        ),
        raw_entry(tar::EntryType::Regular, "short", b"1"),
        raw_entry(tar::EntryType::Regular, "b.txt", b"2"),
        vec![0; 1024],
    ]
    .concat();
    for (name, bytes) in [("gnu", gnu), ("pax", pax)] {
        for (extension, bytes) in [("tar", bytes.clone()), ("tgz", gzip(&bytes))] {
            let path = workspace.0.join(format!("{name}.{extension}"));
            std::fs::write(&path, bytes).expect("archive");
            let fields = read_fields(&path, Instant::now() + INFLATE_BUDGET).expect(name);
            assert_eq!(fields["coverCandidate"], json!(long), "{name}.{extension}");
            assert_eq!(fields["entryCount"], json!(2));
        }
    }
    let huge = raw_entry(tar::EntryType::GNULongName, "x", &vec![b'a'; 1 << 20]);
    let path = workspace.0.join("huge.tgz");
    std::fs::write(&path, gzip(&huge)).expect("archive");
    let error = read_fields(&path, Instant::now() + INFLATE_BUDGET).expect_err("名字太长");
    assert!(error.contains("太长"), "{error}");
}

/// ZIP 只看目录：条目自己的头坏了也读得出；很多种扩展名不会越读越慢，也不会全写进字段。
#[test]
fn zip_listing_only_needs_the_directory() {
    let workspace = Workspace::new("archive-directory");
    let path = workspace.0.join("a.zip");
    let mut writer = zip::ZipWriter::new(File::create(&path).expect("zip"));
    let options =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for index in 0..30_000 {
        writer
            .start_file(format!("seq.{index:06}"), options)
            .expect("entry");
    }
    writer.finish().expect("zip");
    let mut bytes = std::fs::read(&path).expect("zip");
    bytes[..4].copy_from_slice(b"PK??");
    std::fs::write(&path, bytes).expect("zip");
    let fields = read_fields(&path, Instant::now()).expect("listing");
    assert_eq!(fields["entryCount"], json!(30_000));
    let extensions = fields["containsExtensions"].as_array().map(Vec::len);
    assert_eq!(extensions, Some(64));
}

/// 解压到点就停，报「太大」。
#[test]
fn a_slow_archive_stops_at_the_deadline() {
    let mut gzip = GzEncoder::new(Vec::new(), Compression::fast());
    gzip.write_all(&tar_bytes(&[("a.txt", b"a")]))
        .expect("gzip");
    let workspace = Workspace::new("archive-deadline");
    let path = workspace.0.join("a.tgz");
    std::fs::write(&path, gzip.finish().expect("gzip")).expect("tgz");
    let error = read_fields(&path, Instant::now()).expect_err("应该超时");
    assert!(error.contains("太大"), "{error}");
}

/// 名字按别的编码存、另带 UTF-8 名字的 ZIP 用后者；校验对不上的不用。
#[test]
fn unicode_path_field_restores_the_name() {
    let directory = |crc_of: &[u8]| {
        let (name, unicode) = (&b"\xc2\xfe\xbb\xad.jpg"[..], "漫画.jpg".as_bytes());
        let mut crc = flate2::Crc::new();
        crc.update(crc_of);
        let mut body = vec![1];
        body.extend(crc.sum().to_le_bytes());
        body.extend(unicode);
        let mut head = vec![0; 46];
        head[..4].copy_from_slice(b"PK\x01\x02");
        head[28] = name.len() as u8;
        head[30] = body.len() as u8 + 4;
        [
            &head[..],
            name,
            &[0x75, 0x70, body.len() as u8, 0],
            &body,
            &[0; 4],
        ]
        .concat()
    };
    let name = |bytes: Vec<u8>| {
        listing::zip_directory(&mut io::Cursor::new(bytes), 0, 1).expect("directory")[0]
            .name
            .clone()
    };
    assert_eq!(name(directory(b"\xc2\xfe\xbb\xad.jpg")), "漫画.jpg");
    assert!(name(directory(b"other")).contains(char::REPLACEMENT_CHARACTER));
}

/// 带大扩展属性的 TAR 照常读；大得离谱的 PAX 记录只跳过它自己。
#[test]
fn large_pax_records_do_not_break_the_archive() {
    for size in [90_000, 3 * 1024 * 1024] {
        let mut bytes = raw_entry(tar::EntryType::XHeader, "attributes", &vec![b'x'; size]);
        bytes.extend(tar_bytes(&[("a.txt", b"a"), ("b.txt", b"b")]));
        let items = listing::tar_entries(&mut io::Cursor::new(bytes), listing::read_past)
            .expect("archive with large attributes");
        assert_eq!(items.len(), 2, "{size}");
    }
}
