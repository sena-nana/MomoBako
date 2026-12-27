//! 视频解析器的测试：手工拼三种容器的文件头，再把它们截断和改坏，确认不会崩。

use std::io::Cursor;

use momobako_mutsuki_plugin_sdk::candidates::batch_request;
use serde_json::json;

use super::*;

fn mp4_box(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    [&(body.len() as u32 + 8).to_be_bytes()[..], kind, body].concat()
}

fn mp4_track(kind: &[u8; 4], codec: &[u8; 4], language: &str, size: (u16, u16)) -> Vec<u8> {
    let packed = language
        .bytes()
        .fold(0_u16, |packed, byte| packed << 5 | u16::from(byte - 0x60));
    let mdhd = [&[0; 20][..], &packed.to_be_bytes(), &[0; 2]].concat();
    let hdlr = [&[0; 8][..], kind, &[0; 12]].concat();
    let sample = [
        &[0; 24][..],
        &size.0.to_be_bytes(),
        &size.1.to_be_bytes(),
        &[0; 50],
    ]
    .concat();
    let stsd = [&[0, 0, 0, 0, 0, 0, 0, 1][..], &mp4_box(codec, &sample)].concat();
    let minf = mp4_box(b"minf", &mp4_box(b"stbl", &mp4_box(b"stsd", &stsd)));
    let mdia = [mp4_box(b"mdhd", &mdhd), mp4_box(b"hdlr", &hdlr), minf].concat();
    mp4_box(b"trak", &mp4_box(b"mdia", &mdia))
}

/// 描述信息排在画面数据后面的 MP4，90.5 秒。
fn mp4_file() -> Vec<u8> {
    let mvhd = [
        &[0; 12][..],
        &600_u32.to_be_bytes(),
        &54_300_u32.to_be_bytes(),
    ]
    .concat();
    let moov = [
        mp4_box(b"mvhd", &mvhd),
        mp4_track(b"vide", b"hvc1", "und", (1920, 1080)),
        mp4_track(b"soun", b"mp4a", "jpn", (0, 0)),
        mp4_track(b"soun", b"ac-3", "eng", (0, 0)),
        mp4_track(b"sbtl", b"tx3g", "zho", (0, 0)),
    ]
    .concat();
    [
        mp4_box(b"ftyp", b"isom\0\0\0\0"),
        mp4_box(b"mdat", &[7; 100]),
        mp4_box(b"moov", &moov),
    ]
    .concat()
}

fn element(id: &[u8], body: &[u8]) -> Vec<u8> {
    let size = 0x4000 | body.len() as u16;
    [id, &size.to_be_bytes(), body].concat()
}

/// WebM：段的大小没写，`Info` 在前，中间夹一段画面数据。
fn webm_file() -> Vec<u8> {
    let video = [element(&[0xB0], &[5, 0]), element(&[0xBA], &[2, 208])].concat();
    let track = |kind, codec: &[u8], extra: Vec<u8>| {
        let body = [element(&[0x83], &[kind]), element(&[0x86], codec), extra].concat();
        element(&[0xAE], &body)
    };
    let tracks = [
        track(1, b"V_VP9", element(&[0xE0], &video)),
        track(2, b"A_OPUS", element(&[0x22, 0xB5, 0x9C], b"jpn")),
        track(
            17,
            b"S_TEXT/WEBVTT",
            element(&[0x22, 0xB5, 0x9D], b"zh-Hans"),
        ),
    ]
    .concat();
    [
        element(&[0x1A, 0x45, 0xDF, 0xA3], &element(&[0x42, 0x82], b"webm")),
        vec![
            0x18, 0x53, 0x80, 0x67, 0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
        ],
        element(
            &[0x15, 0x49, 0xA9, 0x66],
            &element(&[0x44, 0x89], &12_345_f64.to_be_bytes()),
        ),
        element(&[0x1F, 0x43, 0xB6, 0x75], &[9; 60]),
        element(&[0x16, 0x54, 0xAE, 0x6B], &tracks),
    ]
    .concat()
}

fn riff(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    [&kind[..], &(body.len() as u32).to_le_bytes(), body].concat()
}

/// 25 帧每秒、250 帧的 AVI；总头里只写了第一段的 100 帧，和超过 1 GB 的文件一样。高度是负数，表示从上往下存。
fn avi_file() -> Vec<u8> {
    let mut avih = vec![0; 56];
    avih[..4].copy_from_slice(&40_000_u32.to_le_bytes());
    avih[16..20].copy_from_slice(&100_u32.to_le_bytes());
    let mut video = vec![0; 40];
    video[4..8].copy_from_slice(&640_i32.to_le_bytes());
    video[8..12].copy_from_slice(&(-480_i32).to_le_bytes());
    video[16..20].copy_from_slice(b"xvid");
    let stream = |kind: &[u8], format: &[u8]| {
        let mut head = [kind, &[0; 52]].concat();
        if kind == b"vids" {
            for (at, value) in [(20, 1_u32), (24, 25), (32, 250)] {
                head[at..at + 4].copy_from_slice(&value.to_le_bytes());
            }
        }
        let body = [&b"strl"[..], &riff(b"strh", &head), &riff(b"strf", format)].concat();
        riff(b"LIST", &body)
    };
    let hdrl = [
        b"hdrl".to_vec(),
        riff(b"avih", &avih),
        stream(b"vids", &video),
        stream(b"auds", &[0x55, 0, 2, 0]),
    ]
    .concat();
    riff(b"RIFF", &[b"AVI ".to_vec(), riff(b"LIST", &hdrl)].concat())
}

#[test]
fn reads_every_container_and_reports_broken_files() {
    let root = std::env::temp_dir().join(format!("momobako-video-{}", std::process::id()));
    std::fs::create_dir_all(&root).expect("temp dir");
    let files = [
        ("a.mp4", mp4_file()),
        ("b.mkv", webm_file()),
        ("c.avi", avi_file()),
        ("d.mp4", mp4_file()[..150].to_vec()),
        ("e.mkv", b"not a video".to_vec()),
    ];
    let paths = files.each_ref().map(|(name, bytes)| {
        let path = root.join(name);
        std::fs::write(&path, bytes).expect("video file");
        path
    });
    let names = files.iter().map(|(name, _)| *name);
    let request = batch_request(names.zip(paths.iter().map(|path| path.as_path())));
    let answer = handle_call(request).expect("batch");
    let fields = |name: &str| answer["candidatesByPath"][name]["fields"].clone();
    assert_eq!(
        fields("a.mp4"),
        json!({
            "container": "MP4", "durationMs": 90_500, "resolution": "1920x1080",
            "videoCodec": "H.265", "audioCodec": "AAC",
            "audioLanguages": ["ja", "en"], "subtitleLanguages": ["zh"],
        })
    );
    assert_eq!(
        fields("b.mkv"),
        json!({
            "container": "WebM", "durationMs": 12_345, "resolution": "1280x720",
            "videoCodec": "VP9", "audioCodec": "Opus",
            "audioLanguages": ["ja"], "subtitleLanguages": ["zh-Hans"],
        })
    );
    assert_eq!(
        fields("c.avi"),
        json!({
            "container": "AVI", "durationMs": 10_000, "resolution": "640x480",
            "videoCodec": "MPEG-4", "audioCodec": "MP3",
        })
    );
    assert!(answer["errorsByPath"]["d.mp4"].is_string());
    assert!(answer["errorsByPath"]["e.mkv"].is_string());

    // 同步时：没读过的照样填，有容器名的不再打开。
    let entry = |name: &str, metadata| json!({ "path": name, "absolutePath": root.join(name), "extension": "mp4", "metadata": metadata });
    let request = PluginCallEnvelope {
        method: "metadata.defaults.batch".into(),
        payload: json!({ "entries": [
            entry("a.mp4", json!({ "title": "a.mp4" })),
            entry("d.mp4", json!({ "container": "MP4" })),
        ] }),
        runtime: Default::default(),
    };
    let answer = handle_call(request).expect("defaults");
    assert_eq!(
        answer,
        json!({ "defaultsByPath": { "a.mp4": fields("a.mp4") }, "unreadPaths": [] })
    );
    let _ = std::fs::remove_dir_all(root);
}

/// 同一种语言只有一种写法；只写「中文」时从轨道名分简繁。
#[test]
fn languages_have_one_spelling() {
    let read = |code, name| language(code, name);
    let some = |code: &str| Some(code.to_string());
    assert_eq!(read("und", "简体"), None);
    assert_eq!(read(" jpn\0", ""), some("ja"));
    assert_eq!(read("zh-CN", "繁體"), some("zh-Hans"));
    assert_eq!(read("chi", "简体中文&日本語"), some("zh-Hans"));
    assert_eq!(read("zho", "CHT"), some("zh-Hant"));
    assert_eq!(read("chi", "Chinese (Traditional)"), some("zh-Hant"));
    assert_eq!(read("chi", "简繁"), some("zh"));
    assert_eq!(read("ita", ""), some("ita"));
}

/// 截断到任意长度、任意一个字节改成 0 或 255，都只会报错或少读字段，不会崩溃或卡住。
#[test]
fn damaged_headers_never_panic() {
    type Read = fn(&mut Cursor<Vec<u8>>) -> std::io::Result<VideoInfo>;
    let cases: [(Vec<u8>, Read); 3] = [
        (mp4_file(), mp4::read),
        (webm_file(), matroska::read),
        (avi_file(), avi::read),
    ];
    for (file, read) in cases {
        for at in 0..file.len() {
            let _ = read(&mut Cursor::new(file[..at].to_vec()));
            for value in [0, 255] {
                let mut damaged = file.clone();
                damaged[at] = value;
                let _ = read(&mut Cursor::new(damaged));
            }
        }
    }
}
