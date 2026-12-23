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
