//! 混放验收里音频的那一半：六条都走，每种能放的格式各一个文件。

use std::fs;
use std::path::Path;
use std::sync::atomic::AtomicBool;

use super::{FIXTURES, Library, library_kind, names};
use crate::backend::services::repository::{
    EntryScope, FacetRequest, FileReadRequest, GroupRequest, PlaylistItemsByPathsAddRequest,
    PlaylistMutationRequest, ProgressRecordRequest, SmartFolderFilter,
};
use crate::dispatch::inspect::read_lyrics;
use crate::dispatch::playback_source::{MediaRequest, Opened, Requester, open_media};
use crate::shell::inspect_lyrics::LyricHint;
use crate::shell::player::{MediaSource, read_peaks};

/// 同一张专辑的六首，曲号和文件名的次序相反：放进来的名字、样本、标题、自带封面和歌词。
const SONGS: [(&str, &str, &str, bool); 6] = [
    ("6 甲.mp3", "cover.mp3", "启程", true),
    ("5 乙.flac", "cover.flac", "云上", true),
    ("4 丙.m4a", "cover.m4a", "夜航", true),
    ("3 丁.opus", "cover.opus", "降落", true),
    ("2 戊.ogg", "plain.ogg", "余音", false),
    ("1 己.aiff", "plain.aiff", "回声", false),
];

/// 没有标签的。`mka` 能放，但标签库不认它的容器，编码和采样率都读不出来。
const BARE: [&str; 6] = [
    "tone.wav",
    "tone.flac",
    "tone-alac.m4a",
    "tone.aac",
    "tone.mka",
    "tone.mp3",
];

/// 放进六首歌、几条没有标签的录音、一张文件夹封面和两个放不了的。
pub(super) fn write_samples(root: &Path) {
    let fixtures = Path::new(FIXTURES);
    for (name, from, ..) in SONGS {
        fs::copy(fixtures.join("songs").join(from), root.join(name)).expect("放歌");
    }
    for name in BARE {
        fs::copy(fixtures.join(name), root.join(name)).expect("放录音");
    }
    image::RgbImage::from_pixel(64, 64, image::Rgb([40, 40, 220]))
        .save(root.join("cover.png"))
        .expect("写文件夹封面");
    fs::write(root.join("坏歌.mp3"), b"ID3\x04\0\0\0\0\0\x7fbroken").expect("写坏歌");
    fs::write(root.join("无损.ape"), b"MAC \x96\x0f\0\0").expect("写放不了的");
}

/// 逐条走一遍。
pub(super) fn check(library: &Library) {
    let query = &library.services.repository_query;
    let repo_id = library.repo_id.clone();
    let listed = library.entries("");
    let playable: Vec<&str> = SONGS.iter().map(|song| song.0).chain(BARE).collect();

    // 1 识别。
    for path in playable.iter().chain(&["坏歌.mp3", "无损.ape"]) {
        assert_eq!(listed[*path].asset_kind.as_deref(), Some("audio"), "{path}");
    }

    // 2 缩略图：自带封面的是红的，其余用同一个文件夹里的蓝封面。
    for path in &playable {
        let made = library.thumbnail(path);
        let made = made.unwrap_or_else(|| panic!("{path} 没有缩略图"));
        let dot = *image::open(made).expect("读得出").to_rgb8().get_pixel(8, 8);
        let own = SONGS.iter().any(|song| song.0 == *path && song.3);
        assert_eq!(dot[0] > dot[2], own, "{path} {dot:?}");
    }

    // 3 信息：放进来就有，没有经过「读取」；没有标签的有时长和编码，坏的不影响别的。
    for (path, _, title, _) in SONGS {
        let metadata = &listed[path].metadata;
        assert_eq!(metadata["title"], title, "{path}");
        assert_eq!(metadata["artist"], "林间", "{path}");
        assert_eq!(metadata["album"], "夜航集", "{path}");
        assert_eq!(metadata["albumArtist"], "林间乐队", "{path}");
    }
    for path in playable.iter().filter(|path| !path.ends_with(".mka")) {
        let metadata = &listed[*path].metadata;
        for key in ["codec", "sampleRate"] {
            assert!(metadata.contains_key(key), "{path} 没有 {key}");
        }
    }

    // 4 视图和筛选：用 `library-audio` 清单里声明的那些。
    let declared = library_kind("library-audio");
    let scope = || EntryScope {
        repo_id: repo_id.clone(),
        filter: SmartFolderFilter {
            asset_kinds: Some(vec!["audio".into()]),
            ..Default::default()
        },
        extensions: None,
    };
    let mut grouped = 0;
    for view in declared["views"].as_array().expect("声明的视图") {
        let group_by = names(&view["groupBy"]);
        if group_by.is_empty() {
            continue;
        }
        let found = query
            .load_groups(GroupRequest {
                scope: scope(),
                group_by: group_by.clone(),
                ..Default::default()
            })
            .expect("分组视图");
        assert!(!found.groups.is_empty(), "{group_by:?} 没有组");
        if !library.sampled {
            assert_eq!(found.groups.len(), 1, "{group_by:?}");
            assert_eq!(found.groups[0].count, SONGS.len());
            assert_eq!(found.missing, BARE.len() + 2);
        }
        grouped += 1;
    }
    assert_eq!(grouped, 3, "专辑、艺术家和缺信息");
    let facets = query
        .load_facets(FacetRequest {
            scope: scope(),
            fields: names(&declared["facets"]),
            limit: None,
        })
        .expect("筛选项");
    assert_eq!(facets.facets.len(), 5);
    for facet in &facets.facets {
        assert!(!facet.values.is_empty(), "{} 没有取值", facet.key);
    }
    // 一张专辑在网格里合成一组，按曲号排，和文件名的次序无关。
    let first = listed["6 甲.mp3"].asset_id.clone().expect("素材编号");
    let album = query
        .list_group_members(repo_id.clone(), first.clone())
        .expect("读专辑")
        .expect("在专辑里");
    if !library.sampled {
        let titles: Vec<_> = album
            .members
            .iter()
            .map(|song| song.title.as_str())
            .collect();
        assert_eq!(titles, SONGS.map(|song| song.2));
    }

    // 5 预览：打开、算波形、读歌词，和点开卡片走同一条路。
    for (path, entry) in &listed {
        if entry.asset_kind.as_deref() != Some("audio") {
            continue;
        }
        let extension = path.rsplit_once('.').expect("扩展名").1;
        let (opened, ..) = open_media(
            query,
            &library.services.tasks,
            MediaRequest {
                requester: Requester::Preview,
                repo_id: &repo_id,
                path,
                extension,
                virtual_entry: false,
            },
        );
        let opened = opened.map(|opened| match opened {
            Opened::Stream(parts) => parts.session,
            Opened::Memory(_) => panic!("{path} 没有边读边放"),
        });
        let lyrics = read_lyrics(query, &repo_id, path, LyricHint::Absent);
        if library.sampled {
            println!(
                "{path:<16} {:?} 歌词 {} 字 {:?}",
                opened.as_ref().map(|session| session.duration_ms),
                lyrics.chars().count(),
                entry.metadata.get("codec"),
            );
        }
        if !playable.contains(&path.as_str()) {
            assert!(library.sampled || opened.is_err(), "{path}");
            continue;
        }
        let session = opened.unwrap_or_else(|error| panic!("{path} 放不了：{error}"));
        assert!(session.can_seek, "{path}");
        let own = SONGS.iter().any(|song| song.0 == *path && song.3);
        assert_eq!(lyrics.contains("第一句"), own, "{path} {lyrics:?}");
        let local = query
            .resolve_file_path(FileReadRequest {
                repo_id: repo_id.clone(),
                path: path.clone(),
            })
            .expect("本地路径");
        let source = MediaSource {
            path: local,
            extension: extension.into(),
        };
        let peaks = read_peaks(&source, 8, &AtomicBool::new(false)).expect("波形");
        let peaks = peaks.expect("没有取消");
        assert!(
            peaks[1..7].iter().all(|peak| *peak > 100),
            "{path} {peaks:?}"
        );
    }

    // 播放集也收得下每一个能放的。
    let interaction = &library.services.repository_interaction;
    let made = interaction
        .create_playlist(PlaylistMutationRequest {
            repo_id: repo_id.clone(),
            playlist_id: None,
            name: "都能放".into(),
            player_type_id: "momobako.playlist.audio-sequence".into(),
        })
        .expect("建播放集");
    let detail = interaction
        .add_playlist_items_by_paths(PlaylistItemsByPathsAddRequest {
            repo_id: repo_id.clone(),
            playlist_id: made.playlist.expect("播放集").playlist_id,
            paths: playable.iter().map(|path| path.to_string()).collect(),
        })
        .expect("加进播放集");
    assert_eq!(detail.items.len(), playable.len());

    // 6 进度：听到一半进「继续」，带着位置；听完就不在了。
    let mut progress = ProgressRecordRequest {
        repo_id: repo_id.clone(),
        asset_id: first.clone(),
        percent: 50.0,
        position_ms: Some(500),
        duration_ms: Some(1000),
        position_label: None,
        finished: false,
    };
    let listening = || {
        let list = query.list_continue_entries(repo_id.clone());
        let mut list = list.expect("「继续」列表").into_iter();
        list.find(|item| item.entry.asset_id.as_deref() == Some(first.as_str()))
    };
    query.record_progress(progress.clone()).expect("记进度");
    let resumed = listening().expect("在「继续」里");
    assert_eq!(resumed.progress.position_ms, Some(500));
    progress.finished = true;
    progress.percent = 100.0;
    query.record_progress(progress).expect("记听完");
    assert!(listening().is_none(), "听完了还在「继续」里");
}
