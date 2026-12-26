//! 混放验收里影视的那一半：一部电影和同名的重拍、一季缺一集的剧、下一季，剧集分在文件夹里的也算同一季。
//! 样本用本机的 ffmpeg 现做。

use std::fs;
use std::path::Path;
use std::process::Command;

use super::{Library, library_kind, names};
use crate::backend::services::external_tools::ffmpeg_path;
use crate::backend::services::mutsuki_runner::MetadataLookup;
use crate::backend::services::repository::{
    EntryScope, FacetRequest, GroupRequest, LookupOutcome, MetadataLookupRequest,
    PluginConfigSetRequest, ProgressRecordRequest, SmartFolderFilter,
};
use crate::dispatch::playback_source::{MediaRequest, Opened, Requester, open_media};
use crate::shell::player::allow_ffmpeg_in_tests;

const FILM: &str = "静港.The.Quiet.Harbor.2019.1080p.BluRay.x264-GRP.mkv";
const REMAKE: &str = "静港 (2024).mp4";
const FIRST: &str = "灯塔.Lighthouse.S01E01.Low.Tide.2023.1080p.WEB-DL.mkv";
const SECOND: &str = "灯塔.Lighthouse.S01E02.2023.1080p.WEB-DL.mkv";
/// 分季放好的，文件名里只有编号。
const FOURTH: &str = "灯塔 (2023)/第一季/04.mp4";
const NEXT_SEASON: &str = "灯塔第二季第01集.2024.mp4";

const FLAT: [&str; 5] = [FILM, REMAKE, FIRST, SECOND, NEXT_SEASON];

/// 各做一个封装，其余的照抄：开头是黑场，之后是绿的。
pub(super) fn write_samples(root: &Path) {
    let subtitle = root.join("film.srt");
    fs::write(&subtitle, "1\n00:00:01,000 --> 00:00:03,000\n潮水退了\n").expect("写字幕");
    let make = |name: &str, extra: &[&str]| {
        let made = Command::new(ffmpeg_path())
            .current_dir(root)
            .args(["-v", "error", "-nostdin", "-y", "-f", "lavfi", "-i"])
            .arg("color=0x20A040:s=320x134:r=24:d=10,drawbox=t=fill:c=black:enable='lt(t,1.2)'")
            .args(["-f", "lavfi", "-i", "sine=440:d=10", "-i"])
            .arg(&subtitle)
            .args(["-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac"])
            .args(extra)
            .arg(name)
            .output()
            .expect("要本机有 ffmpeg");
        let said = String::from_utf8_lossy(&made.stderr);
        assert!(made.status.success(), "{said}");
    };
    // 两条音轨和一条中文字幕，和多数蓝光片源一样。
    let tracks = "-map 0 -map 1 -map 1 -map 2 -c:s srt -metadata:s:a:0 language=eng \
                  -metadata:s:a:1 language=chi -metadata:s:s:0 language=chi";
    make(FILM, &tracks.split_whitespace().collect::<Vec<_>>());
    make(REMAKE, &["-map", "0", "-map", "1"]);
    fs::remove_file(&subtitle).expect("收掉字幕");
    fs::create_dir_all(root.join(FOURTH).parent().expect("分季文件夹")).expect("建文件夹");
    for (from, to) in [
        (FILM, FIRST),
        (FILM, SECOND),
        (REMAKE, FOURTH),
        (REMAKE, NEXT_SEASON),
    ] {
        fs::copy(root.join(from), root.join(to)).expect("放剧集");
    }
}

/// 逐条走一遍。
pub(super) fn check(library: &Library) {
    let query = &library.services.repository_query;
    let repo_id = library.repo_id.clone();
    let mut listed = library.entries("");
    listed.extend(library.entries("灯塔 (2023)/第一季"));

    // 1 识别：都是影视；一季一组，按集数排，缺的那集看得出来；同名的两部电影不成组。
    for path in FLAT.iter().chain([&FOURTH]) {
        assert_eq!(listed[*path].asset_kind.as_deref(), Some("video"), "{path}");
    }
    let id = |path: &str| listed[path].asset_id.clone().expect("素材编号");
    let members = |path: &str| {
        let found = query.list_group_members(repo_id.clone(), id(path));
        found.expect("读一组")
    };
    let season = members(FOURTH).expect("成一组");
    let paths: Vec<_> = season.members.iter().map(|one| one.path.as_str()).collect();
    let numbers: Vec<_> = season.members.iter().filter_map(|one| one.number).collect();
    assert_eq!(
        (paths, numbers),
        (vec![FIRST, SECOND, FOURTH], vec![1, 2, 4])
    );
    assert_eq!(season.group.title, "灯塔");
    assert_eq!(season.group.missing, [3]);
    for path in [FILM, REMAKE, NEXT_SEASON] {
        assert!(members(path).is_none(), "{path} 不该成组");
    }

    // 2 缩略图：跳过开头的黑场。
    for path in FLAT.iter().chain([&FOURTH]) {
        let made = library.thumbnail(path);
        let made = made.unwrap_or_else(|| panic!("{path} 没有缩略图"));
        let picture = image::open(made).expect("读得出").to_rgb8();
        let dot = *picture.get_pixel(picture.width() / 2, picture.height() / 2);
        assert!(dot[1] > 100, "{path} {dot:?}");
    }

    // 3 信息：放进来就有，文件名和文件头各填各的。
    let film = &listed[FILM].metadata;
    assert_eq!(film["title"], "静港");
    assert_eq!(film["originalTitle"], "The Quiet Harbor");
    assert_eq!(film["year"], 2019);
    assert_eq!(film["resolution"], "320x134");
    assert!(film["durationMs"].as_u64().is_some_and(|ms| ms >= 10_000));
    assert_eq!(names(&film["audioLanguages"]), ["en", "zh"]);
    assert_eq!(names(&film["subtitleLanguages"]), ["zh"]);
    assert_eq!(listed[REMAKE].metadata["year"], 2024);
    assert_eq!(listed[FIRST].metadata["episodeTitle"], "Low Tide");
    assert_eq!(listed[FOURTH].metadata["seasonTitle"], "第一季");
    assert_eq!(listed[NEXT_SEASON].metadata["seasonNumber"], 2);

    // 联网补信息：标题是文件名里认出来的，够拿去查；没填密钥时不联网，说清到哪里填。
    // 填了的密钥送得到插件：写错的在本机就认得出，也不联网。
    let plugin_id = || "momobako.service.provider.tmdb".to_string();
    let refused = |expected: &str| {
        let asked = library
            .services
            .tasks
            .run::<MetadataLookup>(MetadataLookupRequest {
                repo_id: repo_id.clone(),
                plugin_id: plugin_id(),
                asset_ids: vec![id(FILM)],
                refresh: false,
            });
        let asked = asked.expect("联网查询").result.items.remove(0);
        assert_eq!(asked.outcome, LookupOutcome::Failed);
        let reason = asked.error.expect("原因");
        assert!(reason.contains(expected), "{reason}");
    };
    refused("还没有填");
    library
        .services
        .plugin
        .set_plugin_config_value(PluginConfigSetRequest {
            plugin_id: plugin_id(),
            key: "apiKey".into(),
            value: "写错 的密钥".into(),
        })
        .expect("填密钥");
    refused("有空格");

    // 4 视图和筛选：用 `library-video` 清单里声明的那些。
    let declared = library_kind("library-video");
    let scope = || EntryScope {
        repo_id: repo_id.clone(),
        filter: SmartFolderFilter {
            asset_kinds: Some(vec!["video".into()]),
            ..Default::default()
        },
        extensions: None,
    };
    let view = &declared["views"][0];
    let found = query
        .load_groups(GroupRequest {
            scope: scope(),
            group_by: names(&view["groupBy"]),
            subtitle: names(&view["subtitle"]),
            ..Default::default()
        })
        .expect("分组视图");
    let mut labels: Vec<_> = found
        .groups
        .iter()
        .filter(|group| ["静港", "灯塔"].contains(&group.label.as_str()))
        .map(|group| (group.label.as_str(), group.count))
        .collect();
    labels.sort();
    assert_eq!(
        labels,
        [("灯塔", 1), ("灯塔", 3), ("静港", 2)],
        "一季一张卡片，同名的电影放在一张里"
    );

    // 5 预览：和点开卡片走同一条路，边读边放，能跳。
    allow_ffmpeg_in_tests();
    for path in FLAT.iter().chain([&FOURTH]) {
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
        assert!(session.can_seek, "{path}");
    }

    // 6 进度：看到一半进「继续」，带着位置；看完就不在了。
    let mut progress = ProgressRecordRequest {
        repo_id: repo_id.clone(),
        asset_id: id(FILM),
        percent: 50.0,
        position_ms: Some(5_000),
        duration_ms: Some(10_000),
        position_label: None,
        finished: false,
    };
    let watching = || {
        let list = query.list_continue_entries(repo_id.clone());
        let list = list.expect("「继续」列表").into_iter();
        let mine = list.filter(|item| item.entry.path == FILM);
        mine.map(|item| item.progress.position_ms)
            .collect::<Vec<_>>()
    };
    query.record_progress(progress.clone()).expect("记进度");
    assert_eq!(watching(), [Some(5_000)]);
    // 筛选项放在这里查：有了进度，「观看状态」才有取值。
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
    progress.finished = true;
    progress.percent = 100.0;
    query.record_progress(progress).expect("记看完");
    assert!(watching().is_empty(), "看完了还在「继续」里");
}
