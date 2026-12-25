//! 选字幕、转编码、拼滤镜的单元测试；真的解码要本机有 ffmpeg，平时跳过：
//!
//! ```text
//! cargo test -p momobako-nana --lib ffmpeg::tests -- --ignored
//! ```

use std::fs;
use std::path::{Path, PathBuf};

use super::process::Workspace;
use super::subtitles::{Burn, Place, choose, decode, dubbed, list};
use super::*;
use crate::backend::services::media_probe::MediaTrack;
use crate::shell::player::TrackName;

fn track(index: usize, language: &str, title: &str) -> MediaTrack {
    MediaTrack {
        index,
        codec: "ass".into(),
        language: language.into(),
        title: title.into(),
        ..Default::default()
    }
}

fn picture() -> MediaPicture {
    MediaPicture {
        width: 1920,
        height: 1080,
        aspect: (1, 1),
        ..Default::default()
    }
}

/// 临时文件夹，放掉时删除。
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("momobako-ffmpeg-{name}-{}", std::process::id()));
        fs::create_dir_all(&dir).expect("临时文件夹");
        Self(dir)
    }

    fn write(&self, name: &str, bytes: impl AsRef<[u8]>) -> PathBuf {
        let path = self.0.join(name);
        fs::write(&path, bytes).expect("写文件");
        path
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn simplified_chinese_comes_first() {
    let nowhere = Path::new("/没有这个文件夹/a.mkv");
    let picked = |subtitles: Vec<MediaTrack>, audio: &str| {
        let probe = MediaProbe {
            audio: vec![track(0, audio, "")],
            subtitles,
            ..Default::default()
        };
        let mut found = list(nowhere, &probe);
        choose(&found, dubbed(&probe)).map(|index| found.swap_remove(index).place)
    };
    let text = |index| Some(Place::Text(index));
    let mut default = track(0, "eng", "");
    default.default = true;
    let mut forced = track(1, "chi", "简体 招牌");
    forced.forced = true;

    let tracks = vec![
        default.clone(),
        track(1, "chi", "繁體"),
        track(2, "chi", "CHS"),
    ];
    assert_eq!(picked(tracks, "jpn"), text(2));
    assert_eq!(picked(vec![default.clone(), forced], "jpn"), text(0));
    assert_eq!(
        picked(vec![track(0, "eng", ""), track(1, "fre", "")], "jpn"),
        text(0)
    );
    // 「GB」在英语轨道上是英国。
    let british = vec![track(0, "en-GB", "English (GB)"), track(1, "chi", "繁體")];
    assert_eq!(picked(british, "en-GB"), text(1));
    assert_eq!(
        picked(
            vec![track(0, "eng", "简体中文"), track(1, "chi", "")],
            "jpn"
        ),
        text(0)
    );
    // 没写语言的 MKV 会报成英语，看名字。
    assert_eq!(
        picked(vec![track(0, "eng", "CHT"), track(1, "eng", "CHS")], "jpn"),
        text(1)
    );
    let english = [
        track(0, "chi", "Chinese (Traditional)"),
        track(1, "chi", "Chinese (Simplified)"),
    ];
    assert_eq!(picked(english.to_vec(), "jpn"), text(1));
    // 中文配音只显示文件标成默认的。
    assert_eq!(picked(vec![track(0, "chi", "")], "chi"), None);
    assert_eq!(picked(vec![default], "chi"), text(0));
    // 认不出的格式不算。
    let mut unknown = track(0, "chi", "");
    unknown.codec = "eia_608".into();
    assert_eq!(picked(vec![unknown], "jpn"), None);
}

/// 旁边同名的才算，同一种语言时先用它。
#[test]
fn files_beside_the_video_count() {
    let folder = Folder::new("beside");
    let video = folder.write("某番 01.mkv", "");
    for name in [
        "某番 01.tc.ass",
        "某番 01.SC.ASS",
        "某番 010.ass",
        "某番 02.ass",
        "某番 01.txt",
    ] {
        folder.write(name, "");
    }
    let probe = MediaProbe {
        subtitles: vec![track(0, "zh-Hans", "")],
        ..Default::default()
    };
    let found = list(&video, &probe);
    assert_eq!(found.len(), 3);
    let first = choose(&found, false).map(|index| &found[index].place);
    assert_eq!(first, Some(&Place::File(folder.0.join("某番 01.SC.ASS"))));
}

/// 菜单里叫什么：语言、双语、外挂、评论，认不出和重名的也分得开。
#[test]
fn tracks_are_named_by_language() {
    let folder = Folder::new("names");
    let video = folder.write("某番 01.mkv", "");
    folder.write("某番 01.en.srt", "");
    let mut signs = track(5, "chi", "简体");
    signs.forced = true;
    let probe = MediaProbe {
        subtitles: vec![
            track(0, "chi", "CHS"),
            track(1, "chi", "繁體中文"),
            track(2, "chi", "简日双语"),
            track(3, "eng", ""),
            track(4, "", "晨光字幕组"),
            signs,
            track(6, "zho", "CHT&JPN"),
        ],
        ..Default::default()
    };
    let words = |tracks: Vec<TrackName>| -> Vec<String> {
        let line = |track: TrackName| format!("{} {}", track.name, track.note);
        let lines = tracks.into_iter().map(line);
        lines.map(|line| line.trim().to_string()).collect()
    };
    assert_eq!(
        words(names::subtitles(&list(&video, &probe))),
        [
            "简体中文",
            "繁体中文",
            "简体和日语",
            "英语",
            "晨光字幕组",
            "简体中文 只有招牌",
            "繁体和日语",
            "英语 外挂文件",
        ]
    );
    let sounds = [
        track(0, "jpn", ""),
        track(1, "chi", "国语"),
        track(2, "jpn", "Staff Commentary"),
        track(3, "yue", ""),
        track(4, "", ""),
        track(5, "jpn", "5.1ch"),
        track(6, "jpn", ""),
        track(7, "spa", "Audio en Español"),
        track(8, "eng", "Japanese"),
    ];
    assert_eq!(
        words(names::sounds(&sounds)),
        [
            "日语",
            "国语",
            "日语 评论音轨",
            "粤语",
            "音轨 5",
            "日语 5.1ch",
            "日语 第 7 条",
            "西班牙语",
            "日语 Japanese",
        ]
    );
}

#[test]
fn old_encodings_become_utf8() {
    assert_eq!(decode("潮位".as_bytes(), false), "潮位");
    assert_eq!(
        decode(&encoding_rs::GBK.encode("潮位表").0, false),
        "潮位表"
    );
    assert_eq!(
        decode(&encoding_rs::BIG5.encode("潮位錶").0, true),
        "潮位錶"
    );
    assert_eq!(decode(b"\xFF\xFE\x6E\x6F", false), "潮");
    assert_eq!(decode(b"\xEF\xBB\xBFok", false), "ok");
}

#[test]
fn the_filter_says_size_color_and_time() {
    assert_eq!(rational(Some(23.98)), (24_000, 1001));
    assert_eq!(rational(Some(25.0)), (25_000, 1000));
    assert_eq!(rational(Some(120.0)), (60_000, 1000));
    assert_eq!(rational(None), (30_000, 1000));
    let plain = video_graph(&picture(), (24_000, 1001), (640, 360), 0, None);
    assert_eq!(
        plain,
        "[0:v:0]fps=24000/1001:start_time=0,scale=640:360:in_color_matrix=bt709,setsar=1,\
         format=rgb0[out]"
    );
    let burn = Burn::Text {
        file: "inside.ass".into(),
        fonts: true,
    };
    let words = video_graph(&picture(), (25, 1), (640, 360), 1_500_000, Some(&burn));
    assert!(words.ends_with(
        "setpts=PTS+1.500000/TB,subtitles=f=inside.ass:original_size=1920x1080:fontsdir=fonts,\
         setpts=PTS-1.500000/TB[out]"
    ));
    let mut turned = picture();
    turned.sideways = true;
    assert_eq!(frame_size(&turned, (1000, 640)), (360, 640));
    assert!(worth_resizing((640, 360), (641, 360)));
    assert!(!worth_resizing((640, 360), (600, 338)));
    assert!(worth_resizing((1920, 1080), (640, 360)));
}

/// 从两秒到四秒在画面正中画一个色块的字幕。
fn ass(color: &str) -> String {
    format!(
        "[Script Info]\nPlayResX: 640\nPlayResY: 360\n[V4+ Styles]\n\
         Format: Name, Fontname, Fontsize, PrimaryColour, Outline, Shadow, Alignment\n\
         Style: Default,Sans,40,{color},0,0,5\n[Events]\n\
         Format: Layer, Start, End, Style, Text\n\
         Dialogue: 0,0:00:02.00,0:00:04.00,Default,{{\\p1}}m 0 0 l 200 0 200 100 0 100\n"
    )
}
const RED: &str = "&H000000FF";
const GREEN: &str = "&H0000FF00";

/// 一张 640×360 的图形字幕，正中一个绿块，从两秒到四秒。
fn pgs() -> Vec<u8> {
    let mut file = Vec::new();
    let mut segment = |seconds: u32, kind: u8, body: &[u8]| {
        file.extend(b"PG");
        file.extend((seconds * 90_000).to_be_bytes());
        file.extend([0; 4]);
        file.push(kind);
        file.extend((body.len() as u16).to_be_bytes());
        file.extend(body);
    };
    // 640×360；位置 (220, 130)，大小 200×100。
    let screen = [2, 128, 1, 104, 0x10];
    let window = [1, 0, 0, 220, 0, 130, 0, 200, 0, 100];
    let shown = [
        &screen[..],
        &[0, 0, 0x80, 0, 0, 1, 0, 0, 0, 0, 0, 220, 0, 130],
    ]
    .concat();
    let line = [0, 0xC0, 200, 1, 0, 0];
    let rows = line.repeat(100);
    let length = rows.len() as u32 + 4;
    let size = &length.to_be_bytes()[1..];
    let object = [&[0, 0, 0, 0xC0][..], size, &[0, 200, 0, 100], &rows].concat();
    segment(2, 0x16, &shown);
    segment(2, 0x17, &window);
    segment(2, 0x14, &[0, 0, 1, 145, 34, 54, 255]);
    segment(2, 0x15, &object);
    segment(2, 0x80, &[]);
    segment(4, 0x16, &[&screen[..], &[0, 1, 0, 0, 0, 0]].concat());
    segment(4, 0x17, &window);
    segment(4, 0x80, &[]);
    file
}

fn run(folder: &Folder, args: &[&str]) {
    let output = std::process::Command::new(external_tools::ffmpeg_path())
        .current_dir(&folder.0)
        .args(["-v", "error", "-nostdin", "-y"])
        .args(args)
        .output()
        .expect("ffmpeg");
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{said}");
}

/// 六秒的蓝画面，10 位 H.264；声音前三秒没有，后三秒有。
const PICTURE: [&str; 8] = [
    "-f",
    "lavfi",
    "-i",
    "color=0x2040A0:s=640x360:r=24000/1001:d=6",
    "-f",
    "lavfi",
    "-i",
    "aevalsrc='gte(t,3)*0.5*sin(2764*t)':d=6",
];
const ENCODE: [&str; 6] = ["-c:v", "libx264", "-pix_fmt", "yuv420p10le", "-c:a", "aac"];

/// 从 `from_us` 起的全部画面。
fn frames(stream: &mut FfmpegStream, from_us: u64, fit: (u32, u32)) -> Vec<StreamFrame> {
    let mut frames = Vec::new();
    loop {
        match stream
            .read_video(FrameWanted { from_us, fit })
            .expect("读画面")
        {
            VideoRead::Frame(frame) => frames.push(frame),
            VideoRead::Skipped | VideoRead::Nothing => {}
            VideoRead::End => return frames,
        }
    }
}

/// 每一帧正中的颜色：红、绿还是底色的蓝，和这一帧的时刻。
fn middle(frame: &StreamFrame) -> (u64, char) {
    let at = (frame.height as usize / 2 * frame.width as usize + frame.width as usize / 2) * 4;
    let dot = &frame.rgba[at..at + 4];
    assert_eq!(dot[3], 255);
    let most = (0..3)
        .max_by_key(|channel| dot[*channel])
        .expect("三个通道");
    (frame.start_us, ['红', '绿', '蓝'][most])
}

/// 字幕正好在两秒到四秒出现，差不过两帧。
fn assert_shown_on_time(frames: &[StreamFrame], color: char) {
    for frame in frames {
        let (at, seen) = middle(frame);
        if (2_085_000..3_915_000).contains(&at) {
            assert_eq!(seen, color, "{at}");
        } else if !(1_915_000..4_085_000).contains(&at) {
            assert_eq!(seen, '蓝', "{at}");
        }
    }
}

#[test]
#[ignore = "要本机有 ffmpeg"]
fn a_real_episode_plays_with_its_subtitles() {
    let folder = Folder::new("episode");
    folder.write("a.ass", ass(RED));
    folder.write("b.ass", ass(GREEN));
    folder.write("c.sup", pgs());
    let inside = [
        "-i", "a.ass", "-i", "b.ass", "-map", "0", "-map", "1", "-map", "2", "-map", "3",
    ];
    let titles = [
        "-c:s",
        "copy",
        "-metadata:s:s:0",
        "title=繁體",
        "-metadata:s:s:1",
        "title=简体",
        "-metadata:s:s:0",
        "language=chi",
        "-metadata:s:s:1",
        "language=chi",
    ];
    // 名字里有滤镜语法里的特殊字符。
    let name = "[组] 雾港's 列车, 01;.mkv";
    run(
        &folder,
        &[&PICTURE[..], &inside, &ENCODE, &titles, &[name]].concat(),
    );

    let path = folder.0.join(name);
    let mut stream = FfmpegStream::open(&path).expect("打开");
    assert!(stream.info().video && stream.info().audio == Some(AUDIO));
    assert!(better_than_system(&path));
    let whole = frames(&mut stream, 0, (320, 320));
    assert_eq!((whole[0].width, whole[0].height), (320, 180));
    assert!((143..=145).contains(&whole.len()), "{}", whole.len());
    assert_shown_on_time(&whole, '绿');
    // 色彩没有偏：#2040A0。
    for (seen, wanted) in whole[0].rgba.iter().zip([0x20_i32, 0x40, 0xA0, 255]) {
        assert!(
            (i32::from(*seen) - wanted).abs() <= 6,
            "{:?}",
            &whole[0].rgba[..4]
        );
    }

    // 跳到字幕中间，马上就有，时间也对。
    stream.seek(3_000_000).expect("跳转");
    let rest = frames(&mut stream, 3_000_000, (320, 320));
    assert_eq!(rest[0].start_us, 3_000_000);
    assert_shown_on_time(&rest, '绿');
    let mut sound = Vec::new();
    while let AudioRead::Chunk(chunk) = stream.read_audio().expect("读声音") {
        sound.push(chunk);
    }
    assert_eq!(sound[0].start_us, 3_000_000);
    let loud = |chunk: &AudioChunk| chunk.samples.iter().any(|sample| sample.abs() > 8_000);
    assert!(loud(&sound[2]));
    // 从头听，前三秒是静音。
    stream.seek(0).expect("跳回开头");
    let first = std::iter::from_fn(|| match stream.read_audio() {
        Ok(AudioRead::Chunk(chunk)) => Some(chunk),
        _ => None,
    });
    let start = first.into_iter().find(loud).expect("有声音").start_us;
    assert!((2_800_000..3_100_000).contains(&start), "{start}");
    // 跳到结尾不算出错。
    stream.seek(5_999_000).expect("跳到结尾");
    assert!(frames(&mut stream, 5_999_000, (320, 320)).len() <= 1);

    // 换成繁体要现取，取好以前照旧；换回来不用再取；关掉就什么都没有。
    let mut tracks = stream.info().tracks.clone();
    let named: Vec<&str> = tracks.subtitles.iter().map(|it| it.name.as_str()).collect();
    assert_eq!(named, ["繁体中文", "简体中文"]);
    assert_eq!(tracks.subtitle, Some(1));
    let mut change = |to: Option<usize>, color: char, kept: bool| {
        tracks.subtitle = to;
        stream.select(&tracks);
        let mut state = stream.subtitle();
        assert!(!kept || state == SubtitleState::Ready, "{state:?}");
        while state == SubtitleState::Preparing {
            std::thread::sleep(Duration::from_millis(5));
            state = stream.subtitle();
        }
        assert_eq!(state, SubtitleState::Ready);
        assert_eq!(stream.subtitle(), SubtitleState::Settled);
        stream.restart_picture(1_000_000);
        let rest = frames(&mut stream, 1_000_000, (320, 320));
        assert_eq!(rest[0].start_us, 1_000_000);
        assert_shown_on_time(&rest, color);
    };
    change(Some(0), '红', false);
    change(Some(1), '绿', true);
    change(None, '蓝', true);
    drop(stream);

    // 旁边放一个 GBK 编码的同名字幕，用它。
    let side = ass(RED).replace("[Events]", "; 潮位表\n[Events]");
    folder.write(
        "[组] 雾港's 列车, 01;.sc.ass",
        encoding_rs::GBK.encode(&side).0,
    );
    let mut stream = FfmpegStream::open(&path).expect("打开");
    assert_shown_on_time(&frames(&mut stream, 0, (320, 320)), '红');

    // 图形字幕。单独的字幕文件里第一条算在零秒，混进来时挪回两秒。
    let graphic = [
        &PICTURE[..],
        &[
            "-itsoffset",
            "2",
            "-i",
            "c.sup",
            "-map",
            "0",
            "-map",
            "1",
            "-map",
            "2",
        ],
        &ENCODE,
    ]
    .concat();
    run(
        &folder,
        &[&graphic[..], &["-c:s", "copy", "pgs.mkv"]].concat(),
    );
    // 两条音轨，第二条从头就有声音。
    let two = [
        &PICTURE[..],
        &[
            "-f",
            "lavfi",
            "-i",
            "sine=1000:d=6",
            "-map",
            "0",
            "-map",
            "1",
        ],
        &["-map", "2", "-metadata:s:a:1", "title=评论", "two.mkv"],
    ];
    run(&folder, &two.concat());
    let two = folder.0.join("two.mkv");
    assert!(better_than_system(&two));
    let mut stream = FfmpegStream::open(&two).expect("打开");
    let mut tracks = stream.info().tracks.clone();
    assert_eq!((tracks.sounds.len(), tracks.sound), (2, 0));
    let mut noisy = |stream: &mut FfmpegStream| {
        stream.seek(1_000_000).expect("重新定位");
        match stream.read_audio().expect("读声音") {
            AudioRead::Chunk(chunk) => chunk.samples.iter().any(|sample| sample.abs() > 1_000),
            _ => false,
        }
    };
    assert!(!noisy(&mut stream));
    tracks.sound = 1;
    stream.select(&tracks);
    assert!(noisy(&mut stream));
    assert_eq!(stream.subtitle(), SubtitleState::Settled);
    drop(stream);

    let pgs = folder.0.join("pgs.mkv");
    let whole = fs::read(&pgs).expect("读样本");
    let mut stream = FfmpegStream::open(&pgs).expect("打开");
    assert_shown_on_time(&frames(&mut stream, 0, (320, 320)), '绿');

    // 没下完的照样能放有的那部分。
    let cut = folder.write("cut.mkv", &whole[..whole.len() / 2]);
    let mut half = FfmpegStream::open(&cut).expect("打开");
    assert!(frames(&mut half, 0, (320, 320)).len() > 10);

    // 放掉以后进程都结束了，文件能改名，临时文件夹也没了。
    let dir = stream.workspace.file("");
    drop(stream);
    assert!(!dir.exists());
}

#[test]
#[ignore = "要本机有 ffmpeg"]
fn broken_videos_say_why() {
    let folder = Folder::new("broken");
    let path = folder.write("坏.mkv", "不是视频");
    let error = FfmpegStream::open(&path).err().expect("打不开");
    assert!(error.contains("Invalid data"), "{error}");
    assert!(Workspace::create().is_ok());
}
