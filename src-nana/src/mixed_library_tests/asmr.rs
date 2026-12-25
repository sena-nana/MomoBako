//! 混放验收里 ASMR 的那一半：一部音轨分在子文件夹里的作品、一个单独的文件，旁边还有一个带 RJ 号的游戏。

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use super::{FIXTURES, Library, library_kind, names};
use crate::backend::services::repository::{
    EntryScope, FacetRequest, FileBrowserEntry, GroupRequest, ProgressRecordRequest,
    SmartFolderFilter,
};
use crate::dispatch::inspect::read_lyrics;
use crate::dispatch::playback_source::{MediaRequest, Opened, Requester, open_media};
use crate::shell::inspect_lyrics::{LyricHint, parse_lyrics};

const WORK: &str = "[檐角工房] 雨夜书店 (CV.林屿、沈禾) [RJ01234567]";
/// 作品里的音轨，按该有的次序：在作品里的路径、样本。
const TRACKS: [(&str, &str); 4] = [
    ("本篇/2 雨声.mp3", "tone.mp3"),
    ("本篇/10 打烊.wav", "tone.wav"),
    ("特典/1 晚安.flac", "tone.flac"),
    ("特典/2 热茶.m4a", "tone.m4a"),
];
const SINGLE: &str = "RJ07654321 海边来信.mp3";
const GAME: &str = "RJ02222222 游戏";

fn track(name: &str) -> String {
    format!("{WORK}/{name}")
}

/// 作品的封面是绿的，放在最外面，用商店下载的名字；两轨有歌词，一种是 WebVTT，一种是 LRC。
pub(super) fn write_samples(root: &Path) {
    let fixtures = Path::new(FIXTURES);
    let work = root.join(WORK);
    for folder in [work.join("本篇"), work.join("特典"), root.join(GAME)] {
        fs::create_dir_all(folder).expect("建文件夹");
    }
    for (name, from) in TRACKS {
        fs::copy(fixtures.join(from), work.join(name)).expect("放音轨");
    }
    fs::copy(fixtures.join("tone.mp3"), root.join(SINGLE)).expect("放单个文件");
    image::RgbImage::from_pixel(64, 64, image::Rgb([40, 220, 40]))
        .save(work.join("RJ01234567_img_main.png"))
        .expect("写封面");
    let vtt = "WEBVTT\n\n00:00.500 --> 00:01.000\n雨落下来\n";
    fs::write(work.join("本篇/2 雨声.mp3.vtt"), vtt).expect("写歌词");
    fs::write(work.join("特典/1 晚安.lrc"), "[00:00.50]晚安").expect("写歌词");
    fs::write(work.join("说明.txt"), "戴上耳机").expect("写说明");
    fs::write(root.join(GAME).join("Game.exe"), b"MZ").expect("放游戏");
    fs::write(root.join(GAME).join("说明.txt"), "双击运行").expect("放游戏说明");
}

/// 逐条走一遍。
pub(super) fn check(library: &Library) {
    let query = &library.services.repository_query;
    let repo_id = library.repo_id.clone();
    let mut listed: BTreeMap<String, FileBrowserEntry> = library.entries("");
    for folder in [WORK, &track("本篇"), &track("特典"), GAME] {
        listed.extend(library.entries(folder));
    }
    let tracks = TRACKS.map(|(name, _)| track(name));
    let playable: Vec<&str> = tracks.iter().map(String::as_str).chain([SINGLE]).collect();

    // 1 识别：作品里的都算 ASMR，封面和说明跟着作品走；带 RJ 号的游戏不算，别的音频也不受影响。
    let kind = |path: &str| listed[path].asset_kind.as_deref();
    for path in &playable {
        assert_eq!(kind(path), Some("asmr"), "{path}");
    }
    assert_eq!(kind(&track("RJ01234567_img_main.png")), Some("asmr"));
    assert_ne!(kind(&format!("{GAME}/说明.txt")), Some("asmr"));
    assert_eq!(kind("tone.mp3"), Some("audio"));
    let id = |path: &str| listed[path].asset_id.clone().expect("素材编号");
    let members = |path: &str| {
        let found = query.list_group_members(repo_id.clone(), id(path));
        found.expect("读一组")
    };
    let work = members(&tracks[3]).expect("成一部作品");
    assert_eq!(work.group.label, "作品");
    assert_eq!(work.group.title, "雨夜书店");
    assert_eq!(work.group.subtitle.as_deref(), Some("檐角工房"));
    let ordered: Vec<_> = work
        .members
        .iter()
        .filter(|one| tracks.contains(&one.path))
        .map(|one| (one.path.as_str(), one.title.as_str()))
        .collect();
    let titles = ["2 雨声", "10 打烊", "1 晚安", "2 热茶"];
    let wanted: Vec<_> = tracks.iter().map(String::as_str).zip(titles).collect();
    assert_eq!(ordered, wanted);
    assert!(members(SINGLE).is_none());

    // 2 缩略图：子文件夹里的音轨用作品最外面的封面，不用资源库最外面那张蓝的。
    for path in &tracks {
        let made = library.thumbnail(path);
        let made = made.unwrap_or_else(|| panic!("{path} 没有缩略图"));
        let dot = *image::open(made).expect("读得出").to_rgb8().get_pixel(8, 8);
        assert!(dot[1] > 150 && dot[2] < 100, "{path} {dot:?}");
    }

    // 3 信息：放进来就有，文件夹名和文件头各填各的；有歌词的音轨才标歌词。
    for (at, path) in tracks.iter().enumerate() {
        let metadata = &listed[path].metadata;
        assert_eq!(metadata["rjCode"], "RJ01234567", "{path}");
        assert_eq!(metadata["workTitle"], "雨夜书店", "{path}");
        assert_eq!(metadata["circle"], "檐角工房", "{path}");
        assert_eq!(names(&metadata["voiceActors"]), ["林屿", "沈禾"], "{path}");
        assert!(metadata["durationMs"].as_u64().is_some(), "{path}");
        assert_eq!(metadata.contains_key("lyricStatus"), at % 2 == 0, "{path}");
    }
    assert_eq!(listed[SINGLE].metadata["workTitle"], "海边来信");

    // 4 视图和筛选：用 `library-asmr` 清单里声明的那些。
    let declared = library_kind("library-asmr");
    let scope = || EntryScope {
        repo_id: repo_id.clone(),
        filter: SmartFolderFilter {
            asset_kinds: Some(vec!["asmr".into()]),
            ..Default::default()
        },
        extensions: None,
    };
    let view = |id: &str| {
        let views = declared["views"].as_array().expect("声明的视图");
        let view = views.iter().find(|view| view["id"] == id).expect("视图");
        let found = query.load_groups(GroupRequest {
            scope: scope(),
            group_by: names(&view["groupBy"]),
            title: view["title"].as_str().map(str::to_string),
            subtitle: names(&view["subtitle"]),
            ..Default::default()
        });
        let groups = found.expect("分组视图").groups.into_iter();
        let mut labels: Vec<_> = groups.map(|group| group.label).collect();
        labels.sort();
        labels
    };
    assert_eq!(view("works"), ["海边来信", "雨夜书店"]);
    assert_eq!(view("circles"), ["檐角工房"]);
    assert_eq!(view("voiceActors"), ["林屿", "沈禾"]);

    // 5 预览：和点开卡片走同一条路，每一轨都能放、能跳，歌词按时间展开。
    for path in &playable {
        let extension = path.rsplit_once('.').expect("扩展名").1;
        let request = MediaRequest {
            requester: Requester::Preview,
            repo_id: &repo_id,
            path,
            extension,
            virtual_entry: false,
        };
        let session = match open_media(query, &library.services.tasks, request).0 {
            Ok(Opened::Stream(parts)) => parts.session,
            Ok(Opened::Memory(parts)) => parts.session,
            Err(error) => panic!("{path} 放不了：{error}"),
        };
        assert!(session.can_seek, "{path}");
    }
    for (path, said) in [(&tracks[0], "雨落下来"), (&tracks[2], "晚安")] {
        let lines = parse_lyrics(&read_lyrics(query, &repo_id, path, LyricHint::Absent));
        assert_eq!(lines.len(), 1, "{path}");
        assert_eq!(
            (lines[0].text.as_str(), lines[0].time_ms),
            (said, Some(500))
        );
    }

    // 6 进度：听到一半进「继续」，带着位置；听完就不在了。
    let mut progress = ProgressRecordRequest {
        repo_id: repo_id.clone(),
        asset_id: id(&tracks[1]),
        percent: 50.0,
        position_ms: Some(500),
        duration_ms: Some(1000),
        position_label: None,
        finished: false,
    };
    let listening = || {
        let list = query.list_continue_entries(repo_id.clone());
        let list = list.expect("「继续」列表").into_iter();
        let mine = list.filter(|item| item.entry.path == tracks[1]);
        mine.map(|item| item.progress.position_ms)
            .collect::<Vec<_>>()
    };
    query.record_progress(progress.clone()).expect("记进度");
    assert_eq!(listening(), [Some(500)]);
    // 筛选项放在这里查：有了进度，「进度」才有取值。放进来就该有取值的是这四个，其余要补全以后才有。
    let facets = query
        .load_facets(FacetRequest {
            scope: scope(),
            fields: names(&declared["facets"]),
            limit: None,
        })
        .expect("筛选项");
    let filled: Vec<_> = facets
        .facets
        .iter()
        .filter(|facet| !facet.values.is_empty())
        .map(|facet| facet.key.as_str())
        .collect();
    assert_eq!(
        filled,
        ["circle", "voiceActors", "lyricStatus", "progressStatus"]
    );
    progress.finished = true;
    progress.percent = 100.0;
    query.record_progress(progress).expect("记听完");
    assert!(listening().is_empty(), "听完了还在「继续」里");
}
