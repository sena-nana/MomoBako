//! 混放验收里番剧的那一半：两季、缺一集、一部 OVA 和片头特典，都是 10 位画面，字幕有内封的也有外挂的。
//! 样本用本机的 ffmpeg 现做。

use std::fs;
use std::path::Path;
use std::process::Command;

use super::{FIXTURES, Library, library_kind, names};
use crate::backend::services::external_tools::ffmpeg_path;
use crate::backend::services::repository::{
    EntryScope, FacetRequest, GroupRequest, ProgressRecordRequest, SmartFolderFilter,
};
use crate::dispatch::playback_source::{MediaRequest, Opened, Requester, open_media};
use crate::shell::player::allow_ffmpeg_in_tests;

const FIRST: &str = "[晨光字幕组] 雾港列车 - 01 [1080p][简日双语].mkv";
const SECOND: &str = "[晨光字幕组] 雾港列车 - 02v2 [1080p][简日双语].mkv";
const FOURTH: &str = "[晨光字幕组] 雾港列车 - 04 END [1080p][简日双语].mkv";
const NEXT_SEASON: &str = "【晨光字幕组】★10月新番★[雾港列车 第二季][01][1080P][CHT].mkv";
const OVA: &str = "[晨光字幕组] 雾港列车 [OVA][BDRip].mkv";
const OPENING: &str = "[晨光字幕组] 雾港列车 [NCOP][BDRip].mkv";
/// 没有字幕组，写的是第几话。
const NO_GROUP: &str = "潮位表 第03话 退潮.mkv";
/// 名字也带编号的普通视频。
const TRAVEL: &str = "海边 - 02.avi";

const SEASON: [&str; 3] = [FIRST, SECOND, FOURTH];
const ALL: [&str; 7] = [FIRST, SECOND, FOURTH, NEXT_SEASON, OVA, OPENING, NO_GROUP];

/// 一集做一次，其余的照抄：开头一秒多是黑场，之后是蓝的。
pub(super) fn write_samples(root: &Path) {
    let subtitle = root.join(FIRST.replace(".mkv", ".sc.srt"));
    fs::write(&subtitle, "1\n00:00:01,000 --> 00:00:03,000\n开往雾港\n").expect("写字幕");
    let made = Command::new(ffmpeg_path())
        .current_dir(root)
        .args(["-v", "error", "-nostdin", "-y", "-f", "lavfi", "-i"])
        .arg("color=0x2040A0:s=320x180:r=24000/1001:d=10,drawbox=t=fill:c=black:enable='lt(t,1.2)'")
        .args(["-f", "lavfi", "-i", "sine=440:d=10", "-i"])
        .arg(&subtitle)
        .args(["-map", "0", "-map", "1", "-map", "2", "-c:v", "libx264"])
        .args(["-pix_fmt", "yuv420p10le", "-c:a", "aac", "-c:s", "ass"])
        .args(["-metadata:s:a:0", "language=jpn"])
        .args(["-metadata:s:s:0", "language=chi"])
        .args(["-metadata:s:s:0", "title=简体中文", FIRST])
        .output()
        .expect("要本机有 ffmpeg");
    let said = String::from_utf8_lossy(&made.stderr);
    assert!(made.status.success(), "{said}");
    for name in &ALL[1..] {
        fs::copy(root.join(FIRST), root.join(name)).expect("放番剧");
    }
    fs::copy(format!("{FIXTURES}/clip.avi"), root.join(TRAVEL)).expect("放普通视频");
}

/// 逐条走一遍。
pub(super) fn check(library: &Library) {
    let query = &library.services.repository_query;
    let repo_id = library.repo_id.clone();
    let listed = library.entries("");
    let kind = |path: &str| listed[path].asset_kind.as_deref();

    // 1 识别：名字里带编号的普通视频不算番剧；一季一组，按集数排，缺的那集看得出来。
    for path in ALL {
        assert_eq!(kind(path), Some("anime"), "{path}");
    }
    assert_eq!(kind(TRAVEL), Some("video"));
    let id = |path: &str| listed[path].asset_id.clone().expect("素材编号");
    let members = |path: &str| {
        let found = query.list_group_members(repo_id.clone(), id(path));
        found.expect("读一组")
    };
    let season = members(FIRST).expect("成一组");
    let paths: Vec<_> = season.members.iter().map(|one| one.path.as_str()).collect();
    let numbers: Vec<_> = season.members.iter().filter_map(|one| one.number).collect();
    assert_eq!((paths, numbers), (SEASON.to_vec(), vec![1, 2, 4]));
    assert_eq!(season.group.title, "雾港列车");
    for path in [NEXT_SEASON, OVA, OPENING] {
        // 单独一个的不成组，也没有混进第一季。
        let alone = members(path).is_none_or(|group| group.members.len() == 1);
        assert!(alone, "{path}");
    }

    // 2 缩略图：跳过开头的黑场。
    for path in ALL {
        let made = library.thumbnail(path);
        let made = made.unwrap_or_else(|| panic!("{path} 没有缩略图"));
        let dot = *image::open(made).expect("读得出").to_rgb8().get_pixel(8, 8);
        assert!(dot[2] > 100, "{path} {dot:?}");
    }

    // 3 信息：放进来就有，文件名和文件头各填各的。
    let first = &listed[FIRST].metadata;
    assert_eq!(first["title"], "雾港列车");
    assert_eq!(first["episodeNumber"], 1);
    assert_eq!(first["fansubGroup"], "晨光字幕组");
    assert_eq!(first["resolution"], "320x180");
    assert!(first["durationMs"].as_u64().is_some_and(|ms| ms >= 10_000));
    assert_eq!(first["audioLanguages"], serde_json::json!(["ja"]));
    let languages = names(&first["subtitleLanguages"]);
    assert!(languages.contains(&"zh-Hans".into()), "{languages:?}");
    assert_eq!(listed[NEXT_SEASON].metadata["seasonTitle"], "第二季");
    assert_eq!(listed[OPENING].metadata["episodeTitle"], "NCOP");
    assert_eq!(listed[NO_GROUP].metadata["title"], "潮位表");
    assert_eq!(listed[NO_GROUP].metadata["episodeTitle"], "退潮");

    // 4 视图和筛选：用 `library-anime` 清单里声明的那些。
    let declared = library_kind("library-anime");
    let scope = || EntryScope {
        repo_id: repo_id.clone(),
        filter: SmartFolderFilter {
            asset_kinds: Some(vec!["anime".into()]),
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
        if !library.sampled {
            let labels: Vec<_> = found
                .groups
                .iter()
                .map(|group| (group.label.as_str(), group.count))
                .collect();
            assert_eq!(labels.len(), 2, "{labels:?}");
            assert!(labels.contains(&("雾港列车", 6)), "{labels:?}");
            assert_eq!(found.missing, 0);
        }
        grouped += 1;
    }
    assert_eq!(grouped, 2, "系列和缺信息");

    // 5 预览：和点开卡片走同一条路，10 位画面也能边读边放。字幕画得对不对在播放器自己的测试里查。
    allow_ffmpeg_in_tests();
    for (path, entry) in &listed {
        if entry.asset_kind.as_deref() != Some("anime") {
            continue;
        }
        let (opened, ..) = open_media(
            query,
            &library.services.tasks,
            MediaRequest {
                requester: Requester::Preview,
                repo_id: &repo_id,
                path,
                extension: path.rsplit_once('.').expect("扩展名").1,
                virtual_entry: false,
            },
        );
        let session = match opened {
            Ok(Opened::Stream(parts)) => parts.session,
            Ok(Opened::Memory(_)) => panic!("{path} 没有边读边放"),
            Err(error) => panic!("{path} 放不了：{error}"),
        };
        if library.sampled {
            println!("{path} {:?} {:?}", session.duration_ms, entry.metadata);
        }
        assert!(session.can_seek, "{path}");
    }

    // 6 进度：看到一半进「继续」，带着位置；看完就不在了。
    let mut progress = ProgressRecordRequest {
        repo_id: repo_id.clone(),
        asset_id: id(FIRST),
        percent: 50.0,
        position_ms: Some(5_000),
        duration_ms: Some(10_000),
        position_label: None,
        finished: false,
    };
    let watching = || {
        let list = query.list_continue_entries(repo_id.clone());
        let list = list.expect("「继续」列表").into_iter();
        let mine = list.filter(|item| ALL.contains(&item.entry.path.as_str()));
        mine.map(|item| (item.entry.path.clone(), item.progress.position_ms))
            .collect::<Vec<_>>()
    };
    query.record_progress(progress.clone()).expect("记进度");
    assert_eq!(watching(), [(FIRST.to_string(), Some(5_000))]);
    // 筛选项放在这里查：有了进度，「观看状态」才有取值。样本的名字里没有年份。
    let fields: Vec<_> = names(&declared["facets"])
        .into_iter()
        .filter(|field| field != "year")
        .collect();
    let facets = query
        .load_facets(FacetRequest {
            scope: scope(),
            fields,
            limit: None,
        })
        .expect("筛选项");
    assert_eq!(facets.facets.len(), 3);
    for facet in &facets.facets {
        assert!(!facet.values.is_empty(), "{} 没有取值", facet.key);
    }
    progress.finished = true;
    progress.percent = 100.0;
    query.record_progress(progress).expect("记看完");
    assert!(watching().is_empty(), "看完了还在「继续」里");
}
