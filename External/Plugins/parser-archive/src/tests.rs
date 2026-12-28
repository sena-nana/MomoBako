//! 压缩包解析器的测试：每种能在测试里造出来的格式读一遍，坏文件和超时只算自己的错误。

use std::fs::File;
use std::io::{Cursor, Write};
use std::path::PathBuf;

use flate2::{write::GzEncoder, Compression};
use momobako_mutsuki_plugin_sdk::candidates::batch_request;
use serde_json::json;

use super::*;
use crate::directory::{self, RawEntry, TarWalk};

/// 读得慢也不会卡住测试。
fn soon() -> Instant {
    Instant::now() + INFLATE_BUDGET
}

/// 用完就删的临时目录。同名的也各有各的，不然并行跑的测试会删掉对方正在写的。
struct Workspace(PathBuf);

impl Workspace {
    fn new(name: &str) -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let next = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let name = format!("momobako-{name}-{}-{next}", std::process::id());
        let root = std::env::temp_dir().join(name);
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
    // 里面是 TAR 的，扩展名没写明也认得出。
    let inner = &answer["candidatesByPath"]["d.gz"]["fields"];
    assert_eq!(inner["archiveFormat"], json!("TAR.GZ"));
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
            let fields = candidate_fields(&path, soon()).expect(name);
            assert_eq!(fields["coverCandidate"], json!(long), "{name}.{extension}");
            assert_eq!(fields["entryCount"], json!(2));
        }
    }
    let huge = raw_entry(tar::EntryType::GNULongName, "x", &vec![b'a'; 1 << 20]);
    let path = workspace.0.join("huge.tgz");
    std::fs::write(&path, gzip(&huge)).expect("archive");
    let error = candidate_fields(&path, soon()).expect_err("名字太长");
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
    let fields = candidate_fields(&path, Instant::now()).expect("listing");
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
    let error = candidate_fields(&path, Instant::now()).expect_err("应该超时");
    assert!(error.contains("太大"), "{error}");
}

/// 名字按别的编码存、另带 UTF-8 名字的 ZIP 用后者；校验对不上的不用。
#[test]
fn unicode_path_field_restores_the_name() {
    let record = |crc_of: &[u8]| {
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
        directory::zip_directory(&mut Cursor::new(bytes), 0, 1).expect("directory")[0]
            .name
            .clone()
    };
    assert_eq!(name(record(b"\xc2\xfe\xbb\xad.jpg")), "漫画.jpg".as_bytes());
    assert_eq!(name(record(b"other")), b"\xc2\xfe\xbb\xad.jpg");
}

/// 带大扩展属性的 TAR 照常读；大得离谱的 PAX 记录只跳过它自己。
#[test]
fn large_pax_records_do_not_break_the_archive() {
    for size in [90_000, 3 * 1024 * 1024] {
        let mut bytes = raw_entry(tar::EntryType::XHeader, "attributes", &vec![b'x'; size]);
        bytes.extend(tar_bytes(&[("a.txt", b"a"), ("b.txt", b"b")]));
        let mut walk = TarWalk::new(Cursor::new(bytes), directory::read_past);
        let mut names = Vec::new();
        while let Some(RawEntry { name, .. }) = walk.next().expect("archive with large attributes")
        {
            names.push(name);
        }
        assert_eq!(names, [b"a.txt", b"b.txt"], "{size}");
    }
}

/// 反复来问，直到任务做完。
fn ask(method: &str, mut payload: Value) -> Result<Value, String> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    payload["jobId"] = json!(format!("job-{id}"));
    loop {
        let answer = handle_call(PluginCallEnvelope {
            method: method.into(),
            payload: payload.clone(),
            runtime: Default::default(),
        })?;
        if answer["pending"] != json!(true) {
            return Ok(answer);
        }
    }
}

/// 列出来，再把每个文件都取出来：`(路径, 内容)`。
fn contents(path: &Path, password: Option<&str>) -> Vec<(String, Vec<u8>)> {
    let folder = Workspace::new(&format!(
        "archive-out-{}",
        path.file_name().unwrap().to_string_lossy()
    ));
    let asked = json!({ "absolutePath": path, "password": password });
    let listed = ask("archive.list", asked.clone()).expect("listing");
    let entries = listed["entries"].as_array().expect("entries").clone();
    let files = entries
        .iter()
        .filter(|entry| entry["directory"] == json!(false));
    let files = files.collect::<Vec<_>>();
    let outputs = files.iter().map(|entry| {
        let index = &entry["index"];
        json!({ "index": index, "outputPath": folder.0.join(index.to_string()) })
    });
    let mut asked = asked;
    asked["outputs"] = outputs.collect();
    asked["maxBytes"] = json!(1 << 20);
    let taken = ask("archive.extract", asked).expect("extracting");
    for file in taken["files"].as_array().expect("files") {
        assert_eq!(file["error"], Value::Null, "{}", path.display());
    }
    files
        .iter()
        .map(|entry| {
            let output = folder.0.join(entry["index"].to_string());
            let bytes = std::fs::read(output).expect("output");
            assert!(entry["size"].is_null() || entry["size"] == json!(bytes.len()));
            (entry["path"].as_str().expect("path").to_string(), bytes)
        })
        .collect()
}

fn zip_of(files: &[(&str, &[u8])], password: Option<&str>) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let mut options = zip::write::SimpleFileOptions::default();
    if let Some(password) = password {
        options = options.with_aes_encryption(zip::AesMode::Aes256, password);
    }
    for (name, body) in files {
        writer.start_file(*name, options).expect("entry");
        writer.write_all(body).expect("entry body");
    }
    writer.finish().expect("zip").into_inner()
}

/// 整包一起压的 7z。给了密码的连文件名一起加密。
fn seven_of(files: &[(&str, &[u8])], password: Option<&str>) -> Vec<u8> {
    let mut writer = sevenz_rust2::ArchiveWriter::new(Cursor::new(Vec::new())).expect("7z");
    if let Some(password) = password {
        writer.set_content_methods(vec![
            sevenz_rust2::encoder_options::AesEncoderOptions::new(password.into()).into(),
            sevenz_rust2::EncoderMethod::LZMA2.into(),
        ]);
        writer.set_encrypt_header(true);
    }
    let entries = files
        .iter()
        .map(|(name, _)| sevenz_rust2::ArchiveEntry::new_file(name));
    let bodies = files
        .iter()
        .map(|(_, body)| Cursor::new(body.to_vec()).into());
    writer
        .push_archive_entries(entries.collect(), bodies.collect())
        .expect("entries");
    writer.finish().expect("7z").into_inner()
}

const FILES: [(&str, &[u8]); 3] = [
    ("贴图/a.txt", b"first"),
    ("贴图/b.txt", b"second one"),
    ("说明.txt", b"readme"),
];

fn expected() -> Vec<(String, Vec<u8>)> {
    let files = FILES.iter();
    files
        .map(|(name, body)| (name.to_string(), body.to_vec()))
        .collect()
}

/// 每种格式列出来的和取出来的都一样，加了密码的给对密码也一样。
#[test]
fn every_format_hands_out_its_files() {
    let workspace = Workspace::new("archive-extract");
    let tar = tar_bytes(&FILES);
    let mut xz = lzma_rust2::XzWriter::new(Vec::new(), Default::default()).expect("xz");
    xz.write_all(&tar).expect("xz");
    let mut bz2 = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::fast());
    bz2.write_all(&tar).expect("bz2");
    for (name, bytes, password) in [
        ("a.zip", zip_of(&FILES, None), None),
        ("b.zip", zip_of(&FILES, Some("海雾")), Some("海雾")),
        ("c.7z", seven_of(&FILES, None), None),
        ("d.7z", seven_of(&FILES, Some("mist")), Some("mist")),
        ("e.tar", tar.clone(), None),
        ("f.tar.gz", gzip(&tar), None),
        ("g.tar.xz", xz.finish().expect("xz"), None),
        ("h.tar.bz2", bz2.finish().expect("bz2"), None),
        (
            "i.tar.zst",
            zstd::encode_all(&tar[..], 1).expect("zstd"),
            None,
        ),
    ] {
        let path = workspace.0.join(name);
        std::fs::write(&path, bytes).expect("archive");
        assert_eq!(contents(&path, password), expected(), "{name}");
    }
    let path = workspace.0.join("说明.txt.gz");
    std::fs::write(&path, gzip(b"readme")).expect("gz");
    let single = vec![("说明.txt".to_string(), b"readme".to_vec())];
    assert_eq!(contents(&path, None), single);
}

/// 停下来的任务不碰同一个位置上别的任务取好的文件，也不留下自己写了一半的。
#[test]
fn a_stopped_job_leaves_the_finished_file_alone() {
    let workspace = Workspace::new("archive-stopped");
    let tar = tar_bytes(&FILES);
    for (name, bytes) in [
        ("a.zip", zip_of(&FILES, None)),
        ("b.7z", seven_of(&FILES, None)),
        ("c.tar.gz", gzip(&tar)),
    ] {
        let path = workspace.0.join(name);
        std::fs::write(&path, bytes).expect("archive");
        let container = Container::open(&path, None, &Ticket::until(soon()));
        let container = container.unwrap_or_else(|_| panic!("{name}"));
        let folder = Workspace::new("archive-stopped-out");
        let output = folder.0.join("0");
        let index = container
            .entries
            .iter()
            .position(|entry| !entry.directory && entry.size != Some(0))
            .expect("file");
        let outputs = BTreeMap::from([(index, output.clone())]);
        let done = container.extract(&outputs, 1 << 20, &Ticket::until(soon()));
        assert_eq!(done[&index], Ok(()), "{name}");
        let taken = std::fs::read(&output).expect("output");
        assert!(!taken.is_empty());

        let stopped = container.extract(&outputs, 1 << 20, &Ticket::until(Instant::now()));
        assert_ne!(stopped.get(&index), Some(&Ok(())), "{name}");
        assert_eq!(std::fs::read(&output).ok(), Some(taken), "{name}");
        assert_eq!(std::fs::read_dir(&folder.0).expect("folder").count(), 1);
    }
}

/// 没给密码、给错密码都说得清楚，文件名看不看得到也说。
#[test]
fn a_password_is_asked_for_and_checked() {
    let workspace = Workspace::new("archive-password");
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures");
    let (zip, seven) = (workspace.0.join("a.zip"), workspace.0.join("b.7z"));
    std::fs::write(&zip, zip_of(&FILES, Some("mist"))).expect("zip");
    std::fs::write(&seven, seven_of(&FILES, Some("mist"))).expect("7z");
    for (path, right, hidden) in [
        (zip.clone(), "mist", false),
        (seven.clone(), "mist", true),
        (fixtures.join("crypted.rar"), "unrar", false),
        (fixtures.join("hidden-names.rar"), "password", true),
        (fixtures.join("chinese-password.rar"), "潮位2026", false),
    ] {
        let list = |password: Option<&str>| {
            let asked = json!({ "absolutePath": path, "password": password });
            ask("archive.list", asked).unwrap_or_else(|error| panic!("{path:?} {error}"))
        };
        for (password, wrong) in [(None, false), (Some("nope"), true)] {
            let asked = list(password);
            assert_eq!(asked["needPassword"], json!(true), "{path:?} {password:?}");
            assert_eq!(asked["wrongPassword"], json!(wrong), "{path:?}");
            assert_eq!(asked["namesHidden"], json!(hidden), "{path:?}");
        }
        assert!(list(Some(right))["entries"][0].is_object(), "{path:?}");
        assert!(!contents(&path, Some(right)).is_empty());
    }
    let fields = |path| default_fields(path, soon()).expect("fields");
    assert_eq!(fields(&zip)["hasPassword"], json!(true));
    assert_eq!(fields(&zip)["entryCount"], json!(3));
    assert_eq!(
        json!(fields(&seven)),
        json!({ "archiveFormat": "7z", "hasPassword": true })
    );
}

/// 原样切开的和带卷号的 ZIP 都能接起来读；缺卷说得出缺哪一卷。
#[test]
fn volumes_are_joined_and_missing_ones_are_named() {
    let workspace = Workspace::new("archive-volumes");
    let big = (0..40_000_u32)
        .flat_map(u32::to_le_bytes)
        .collect::<Vec<_>>();
    let files: [(&str, &[u8]); 2] = [("a.bin", &big), ("b.txt", b"tail")];
    let expected = files.map(|(name, body)| (name.to_string(), body.to_vec()));
    let seven = seven_of(&files, None);
    for (index, part) in seven.chunks(seven.len() / 3 + 1).enumerate() {
        let name = format!("包.7z.00{}", index + 1);
        std::fs::write(workspace.0.join(name), part).expect("part");
    }
    let first = workspace.0.join("包.7z.001");
    assert_eq!(contents(&first, None), expected);
    let fields = default_fields(&first, soon()).expect("fields");
    assert_eq!(fields["splitSet"], json!("包.7z"));
    assert_eq!(
        (&fields["splitNumber"], &fields["entryCount"]),
        (&json!(1), &json!(2))
    );
    let second = default_fields(&workspace.0.join("包.7z.002"), soon()).expect("fields");
    assert_eq!(
        json!(second),
        json!({ "splitSet": "包.7z", "splitNumber": 2 })
    );

    std::fs::remove_file(workspace.0.join("包.7z.002")).expect("remove");
    let asked = json!({ "absolutePath": first });
    let error = ask("archive.list", asked).expect_err("少一卷");
    assert!(error.contains("少第 2 卷"), "{error}");
    let fields = default_fields(&first, soon()).expect("fields");
    assert_eq!(
        json!(fields),
        json!({ "splitSet": "包.7z", "splitNumber": 1 })
    );

    // `包.z01`、`包.zip`：目录里写的是「第几卷的哪里」。
    for (index, part) in split_zip_of(&files).into_iter().enumerate() {
        let name = ["分.z01", "分.z02", "分.zip"][index];
        std::fs::write(workspace.0.join(name), part).expect("part");
    }
    assert_eq!(contents(&workspace.0.join("分.zip"), None), expected);
    let fields = default_fields(&workspace.0.join("分.zip"), soon()).expect("fields");
    assert_eq!(fields["splitNumber"], json!(3));
}

/// 分卷的最后一个先放进来：当时读不出，别的卷补齐以后宿主再问，照样认得出，不被当成坏包记住。
#[test]
fn a_volume_that_came_first_is_read_once_the_others_arrive() {
    let workspace = Workspace::new("archive-volume-first");
    let parts = split_zip_of(&[("a.bin", &[7; 9_000]), ("b.txt", b"tail")]);
    let last = workspace.0.join("分.zip");
    std::fs::write(&last, &parts[2]).expect("last part");
    let entries = json!([{ "path": "分.zip", "extension": "zip", "absolutePath": last }]);
    let defaults = || {
        let asked = json!({ "entries": entries });
        ask("metadata.defaults.batch", asked).expect("batch")
    };
    let nothing = json!({ "defaultsByPath": {}, "unreadPaths": [] });
    assert_eq!(defaults(), nothing);
    for (name, part) in [("分.z01", &parts[0]), ("分.z02", &parts[1])] {
        std::fs::write(workspace.0.join(name), part).expect("part");
    }
    let read = defaults();
    assert_eq!(
        read["defaultsByPath"]["分.zip"],
        json!({ "splitSet": "分.zip", "splitNumber": 3 })
    );
}

/// 末卷是第几卷看它自己的结尾，不是旁边有几卷：第 2 卷后到，写下的一直是 3。看得出缺卷的、结尾读不到的
/// 先不写，补齐再写。
#[test]
fn the_last_volume_never_gets_a_wrong_number() {
    let workspace = Workspace::new("archive-volume-number");
    let files: [(&str, &[u8]); 2] = [("a.bin", &[7; 9_000]), ("b.txt", b"tail")];
    let parts = split_zip_of(&files);
    let put = |name: &str, bytes: &[u8]| {
        let path = workspace.0.join(name);
        std::fs::write(&path, bytes).expect("part");
        path
    };
    let fields = |path: &Path| json!(default_fields(path, soon()).expect("fields"));
    let third = json!({ "splitSet": "分.zip", "splitNumber": 3 });
    let unsure = json!({ "splitSet": "分.zip" });

    let first = put("分.z01", &parts[0]);
    let last = put("分.zip", &parts[2]);
    assert_eq!(fields(&last), third);
    let error = ask("archive.list", json!({ "absolutePath": first })).expect_err("少一卷");
    assert!(error.contains("少第 2 卷"), "{error}");
    let second = put("分.z02", &parts[1]);
    assert_eq!(fields(&last), third);
    assert_eq!(fields(&first)["entryCount"], json!(2));

    std::fs::remove_file(&first).expect("remove");
    assert_eq!(fields(&last), unsure, "名字上看得出缺第 1 卷");
    put("分.z01", &parts[0]);
    assert_eq!(fields(&last), third);

    // 还没拷完，结尾不在；拷完再问就有了。
    std::fs::remove_file(second).expect("remove");
    put("分.zip", &parts[2][..parts[2].len() / 2]);
    assert_eq!(fields(&last), unsure);
    put("分.zip", &parts[2]);
    assert_eq!(fields(&last), third);
}

/// 把 ZIP 切成三卷，照分卷的写法改目录：头两卷放内容，最后一卷是剩下的内容和目录。
fn split_zip_of(files: &[(&str, &[u8])]) -> [Vec<u8>; 3] {
    let mut bytes = zip_of(files, None);
    let end = bytes.len() - 22;
    let long = |bytes: &[u8], at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
    let start = long(&bytes, end + 16) as usize;
    let cuts = [start / 3, start / 3 * 2];
    let place = |offset: usize| match offset {
        offset if offset < cuts[0] => (0_u16, offset),
        offset if offset < cuts[1] => (1, offset - cuts[0]),
        offset => (2, offset - cuts[1]),
    };
    let mut at = start;
    while bytes[at..].starts_with(b"PK\x01\x02") {
        let short = |field: usize| {
            usize::from(u16::from_le_bytes([
                bytes[at + field],
                bytes[at + field + 1],
            ]))
        };
        let next = at + 46 + short(28) + short(30) + short(32);
        let (part, offset) = place(long(&bytes, at + 42) as usize);
        bytes[at + 34..at + 36].copy_from_slice(&part.to_le_bytes());
        bytes[at + 42..at + 46].copy_from_slice(&(offset as u32).to_le_bytes());
        at = next;
    }
    bytes[end + 4..end + 8].copy_from_slice(&[2, 0, 2, 0]);
    let offset = (start - cuts[1]) as u32;
    bytes[end + 16..end + 20].copy_from_slice(&offset.to_le_bytes());
    [
        bytes[..cuts[0]].to_vec(),
        bytes[cuts[0]..cuts[1]].to_vec(),
        bytes[cuts[1]..].to_vec(),
    ]
}

/// 卷号的几种写法；年份、版本号不当成卷号。
#[test]
fn volume_names_are_told_apart() {
    use volumes::{volume_name, Style};
    for (name, expected) in [
        ("包.7z.002", Some((Style::Numbered, "包.7z", 2))),
        ("包.tar.gz.010", Some((Style::Numbered, "包.tar.gz", 10))),
        ("包.part03.rar", Some((Style::RarPart, "包.rar", 3))),
        ("包.r00", Some((Style::RarOld, "包.rar", 2))),
        ("包.z01", Some((Style::ZipSplit, "包.zip", 1))),
        ("合同.2024", None),
        ("包.7z.000", None),
        ("包.v2.rar", None),
        ("包.zip", None),
        ("a.r1", None),
    ] {
        let expected = expected.map(|(style, set, number)| volumes::VolumeName {
            style,
            set: set.into(),
            number,
        });
        assert_eq!(volume_name(name), expected, "{name}");
    }
}

/// 旧 ZIP 的名字按当地编码存，中文和日文各猜各的。
#[test]
fn old_names_are_decoded() {
    let gbk = |text: &str| encoding_rs::GB18030.encode(text).0.into_owned();
    let sjis = |text: &str| encoding_rs::SHIFT_JIS.encode(text).0.into_owned();
    for (names, encode) in [
        (
            ["贴图/滨草.png", "模型/灯塔.fbx"],
            &gbk as &dyn Fn(&str) -> Vec<u8>,
        ),
        (["テクスチャ/さくら.png", "モデル/灯台.fbx"], &sjis),
    ] {
        let raw = names.map(encode);
        assert_eq!(names::decode(&raw), names);
    }
}

/// 会写到别处去的名字不列、不取；解开后比上限大的不取，也不留半个文件。
#[test]
fn hostile_archives_stay_inside() {
    let workspace = Workspace::new("archive-hostile");
    let path = workspace.0.join("a.zip");
    let files: [(&str, &[u8]); 3] = [
        ("../../escape.txt", b"x"),
        ("C:\\dir\\ok.txt", b"ok"),
        ("big.bin", &[0; 4096]),
    ];
    std::fs::write(&path, zip_of(&files, None)).expect("zip");
    let listed = ask("archive.list", json!({ "absolutePath": path })).expect("listing");
    let names = listed["entries"].as_array().expect("entries").iter();
    let names = names
        .map(|entry| entry["path"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(names, ["dir/ok.txt", "big.bin"]);
    let output = |index: usize| workspace.0.join(format!("out-{index}"));
    let outputs = [0, 1, 2].map(|index| json!({ "index": index, "outputPath": output(index) }));
    let asked = json!({ "absolutePath": path, "outputs": outputs, "maxBytes": 100 });
    let taken = ask("archive.extract", asked).expect("extracting");
    let errors = [0, 1, 2].map(|at| taken["files"][at]["error"].is_string());
    assert_eq!(errors, [true, false, true]);
    assert_eq!(
        [0, 1, 2].map(|index| output(index).exists()),
        [false, true, false]
    );
}

/// 同步时填的字段：各有几个什么，拼图用哪几张，装箱单跳过只有一个的外层文件夹。
#[test]
fn defaults_describe_what_is_inside() {
    let workspace = Workspace::new("archive-defaults");
    let path = workspace.0.join("海雾.zip");
    let mut files = vec![
        ("海雾/模型/灯塔.fbx", &b"model"[..]),
        ("海雾/说明.txt", &[0; 2048][..]),
        ("海雾/贴图/cover.png", b"0"),
    ];
    let names = (0..12)
        .map(|index| format!("海雾/贴图/{index}.png"))
        .collect::<Vec<_>>();
    files.extend(names.iter().map(|name| (name.as_str(), &b"1"[..])));
    std::fs::write(&path, zip_of(&files, None)).expect("zip");
    let fields = default_fields(&path, soon()).expect("fields");
    assert_eq!(
        fields["contents"],
        json!(["13 张图", "1 个模型", "1 份文档"])
    );
    assert_eq!(
        fields["contentKinds"],
        json!(["图片", "3D 模型", "书和文档"])
    );
    assert_eq!(fields["hasPassword"], json!(false));
    let preview = ["cover", "0", "3", "6"].map(|name| format!("海雾/贴图/{name}.png"));
    assert_eq!(fields["previewEntries"], json!(preview));
    assert_eq!(fields["packingNames"], json!(["模型", "贴图", "说明.txt"]));
    assert_eq!(fields["packingDetails"], json!(["1 个", "13 个", "2.0 KB"]));
}

/// 光盘镜像：优先用 Joliet 目录里的长名字。
#[test]
fn iso_images_use_the_long_names() {
    const SECTOR: usize = 2048;
    let record = |name: &[u8], sector: u32, size: u32, folder: bool| {
        let mut bytes = vec![0; 33];
        bytes[2..6].copy_from_slice(&sector.to_le_bytes());
        bytes[10..14].copy_from_slice(&size.to_le_bytes());
        bytes[18..25].copy_from_slice(&[126, 3, 1, 8, 30, 0, 32]);
        bytes[25] = if folder { 2 } else { 0 };
        bytes[32] = name.len() as u8;
        bytes.extend(name);
        bytes.resize(bytes.len().next_multiple_of(2), 0);
        bytes[0] = bytes.len() as u8;
        bytes
    };
    let wide = |name: &str| {
        name.encode_utf16()
            .flat_map(u16::to_be_bytes)
            .collect::<Vec<_>>()
    };
    let mut image = vec![0; 23 * SECTOR];
    let mut put = |sector: usize, bytes: &[u8]| {
        image[sector * SECTOR..sector * SECTOR + bytes.len()].copy_from_slice(bytes);
    };
    for (sector, kind, root) in [(16, 1, 19), (17, 2, 20)] {
        let mut block = vec![0; SECTOR];
        block[0] = kind;
        block[1..6].copy_from_slice(b"CD001");
        if kind == 2 {
            block[88..91].copy_from_slice(b"%/E");
        }
        let root = record(&[0], root, SECTOR as u32, true);
        block[156..156 + root.len()].copy_from_slice(&root);
        put(sector, &block);
    }
    put(18, b"\xFFCD001");
    put(19, &record(b"README.TXT;1", 22, 5, false));
    let folder = [
        record(&[0], 20, SECTOR as u32, true),
        record(&[1], 20, SECTOR as u32, true),
        record(&wide("海图"), 21, SECTOR as u32, true),
    ];
    put(20, &folder.concat());
    put(21, &record(&wide("潮汐表.txt;1"), 22, 5, false));
    put(22, b"tides");
    let workspace = Workspace::new("archive-iso");
    let path = workspace.0.join("a.iso");
    std::fs::write(&path, &image).expect("iso");
    let expected = vec![("海图/潮汐表.txt".to_string(), b"tides".to_vec())];
    assert_eq!(contents(&path, None), expected);
    let listed = ask("archive.list", json!({ "absolutePath": path })).expect("listing");
    assert_eq!(
        listed["entries"][1]["modifiedAt"],
        json!("2026-03-01T00:30:00Z")
    );
}

/// 做得久的任务先交回进度，取消以后不再占着。
#[test]
fn long_jobs_report_and_stop() {
    let running = |ticket: &Ticket| {
        ticket.add(5);
        while ticket.check().is_ok() {
            std::thread::sleep(Duration::from_millis(5));
        }
        Err("停了".to_string())
    };
    let pending = Ok(json!({ "pending": true, "bytes": 5 }));
    assert_eq!(job::run("long", running), pending);
    assert_eq!(job::run("long", |_| unreachable!("已经在做了")), pending);
    job::cancel("long");
    assert_eq!(job::run("long", |_| Ok(json!(1))), Ok(json!(1)));
    let broken = job::run("broken", |_| panic!("解码库崩了"));
    assert!(broken.is_err());
}

#[path = "rar_tests.rs"]
mod rar_tests;
