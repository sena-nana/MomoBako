//! 用常见的发布名验收：认得出的填对，普通视频不碰。

use momobako_mutsuki_plugin_sdk::PluginCallEnvelope;
use serde_json::{json, Value};

use crate::{anime::defaults, handle_call};

fn read(path: &str) -> Value {
    defaults(path).map_or(Value::Null, Value::Object)
}

/// 括号外写标题的。
#[test]
fn names_with_a_plain_title() {
    assert_eq!(
        read("[晨光字幕组] 雾港列车 第二季 - 04 [1080p][简日双语].mkv"),
        json!({
            "title": "雾港列车", "seasonTitle": "第二季", "episodeNumber": 4,
            "fansubGroup": "晨光字幕组", "subtitleLanguages": ["zh-Hans", "ja"],
        })
    );
    assert_eq!(
        read("[SubsPlease] Misty Harbor Train S2 - 04v2 (1080p) [3FA8C21B].mkv"),
        json!({
            "title": "Misty Harbor Train", "seasonTitle": "第二季", "episodeNumber": 4,
            "fansubGroup": "SubsPlease",
        })
    );
    assert_eq!(
        read(
            "[Group] Misty Harbor 2nd Season S02E12.5 - Recap Night [WebRip 1080p HEVC-10bit].mkv"
        ),
        json!({
            "title": "Misty Harbor", "seasonTitle": "第二季", "episodeNumber": 12.5,
            "episodeTitle": "Recap Night", "fansubGroup": "Group",
        })
    );
    // 标题里的数字和连字符不是集数。
    assert_eq!(
        read("[Group] Mob - Blue 100 - 03 END [1080p].mkv")["title"],
        "Mob - Blue 100"
    );
    assert_eq!(read("[Group] 86 - 03 [1080p].mkv")["title"], "86");
    assert_eq!(
        read("[Group] Harbor [BDRip]/04 - 潮位表 [1080p].mkv")["episodeTitle"],
        "潮位表"
    );
    assert_eq!(read("[Group] Harbor 07 [1080p].mkv")["episodeNumber"], 7);
}

/// 评审里找出来的写法。
#[test]
fn tricky_names() {
    let four = |path: &str| {
        let fields = read(path);
        let text = |key: &str| fields[key].as_str().unwrap_or_default().to_string();
        (
            text("title"),
            text("seasonTitle"),
            fields["episodeNumber"].as_u64(),
            text("episodeTitle"),
        )
    };
    let of = |title: &str, season: &str, number: u64, episode: &str| {
        (
            title.to_string(),
            season.to_string(),
            Some(number),
            episode.to_string(),
        )
    };
    for (path, wanted) in [
        (
            "[SubsPlease] Long Voyage - 1122 (1080p) [3FA8C21B].mkv",
            of("Long Voyage", "", 1122, ""),
        ),
        (
            "[组][长途航行][1080][1080P][CHS].mp4",
            of("长途航行", "", 1080, ""),
        ),
        (
            "[组][长途航行][720][CHS].mp4",
            ("长途航行".into(), String::new(), None, String::new()),
        ),
        ("雾港列车（第04话）.mp4", of("雾港列车", "", 4, "")),
        (
            "[组] 雾港列车 (EP04) [1080p].mkv",
            of("雾港列车", "", 4, ""),
        ),
        (
            "[组] 雾港列车 (S02E04) [1080p].mkv",
            of("雾港列车", "第二季", 4, ""),
        ),
        (
            "[组][长途航行][1122][1080P][CHS].mp4",
            of("长途航行", "", 1122, ""),
        ),
        (
            "[Group] Harbor IV [03][1080p].mkv",
            of("Harbor IV", "", 3, ""),
        ),
        (
            "[Group] Harbor - 3 Sisters - 05 [1080p].mkv",
            of("Harbor - 3 Sisters", "", 5, ""),
        ),
        ("[Group][86][03][1080P].mp4", of("86", "", 3, "")),
        ("[雾港列车][04][END][1080P].mp4", of("雾港列车", "", 4, "")),
        (
            "[Group] Harbor - 01-02 [1080p].mkv",
            of("Harbor", "", 1, "01-02"),
        ),
        (
            "[Group] Harbor S2 [BDRip]/[Group] Harbor - 04 [1080p].mkv",
            of("Harbor", "第二季", 4, ""),
        ),
        (
            "[Group] Harbor S2 [BDRip]/Harbor - 04.mkv",
            of("Harbor", "第二季", 4, ""),
        ),
        (
            "[Sakurato.Sub] Harbor - 04 [1080p].mkv",
            of("Harbor", "", 4, ""),
        ),
    ] {
        assert_eq!(four(path), wanted, "{path}");
    }
    assert_eq!(
        read("[Sakurato.Sub] Harbor - 04 [1080p].mkv")["fansubGroup"],
        "Sakurato.Sub"
    );
    assert_eq!(
        read("[雾港列车][04][END][1080P].mp4")["libraryKind"],
        "anime"
    );
}

/// 全用括号写的。
#[test]
fn names_all_in_brackets() {
    assert_eq!(
        read("【晨光字幕组】★10月新番★[雾港列车][Misty Harbor Train][04][1080P][GB_JP].mp4"),
        json!({
            "title": "雾港列车", "episodeNumber": 4,
            "fansubGroup": "晨光字幕组", "subtitleLanguages": ["zh-Hans", "ja"],
        })
    );
    // 没有字幕组，要写明是番剧。
    assert_eq!(
        read("[雾港列车][04][1080P].mp4"),
        json!({ "title": "雾港列车", "episodeNumber": 4, "libraryKind": "anime" })
    );
}

/// 名字不全时看上层文件夹，分季和特典的文件夹不当片名。
#[test]
fn folders_fill_what_the_name_lacks() {
    let release = "[VCB-Studio] Misty Harbor [Ma10p_1080p]";
    assert_eq!(
        read(&format!("番/{release}/Season 2/04.mkv")),
        json!({
            "title": "Misty Harbor", "seasonTitle": "第二季", "episodeNumber": 4,
            "fansubGroup": "VCB-Studio",
        })
    );
    assert_eq!(
        read(&format!(
            "{release}/SPs/[VCB-Studio] Misty Harbor [NCOP1][Ma10p_1080p].mkv"
        )),
        json!({
            "title": "Misty Harbor", "seasonTitle": "特典", "episodeTitle": "NCOP1",
            "fansubGroup": "VCB-Studio",
        })
    );
    assert_eq!(
        read("番剧/雾港列车/第04话 潮位表.mkv"),
        json!({
            "title": "雾港列车", "episodeNumber": 4, "episodeTitle": "潮位表",
            "libraryKind": "anime",
        })
    );
    assert_eq!(read("番剧/第04话.mkv"), Value::Null);
}

/// 特典、OVA 和电影。
#[test]
fn extras_and_films_stay_out_of_the_season() {
    let ova = read("[Group] Harbor [OVA2][BDRip].mkv");
    assert_eq!(
        (&ova["seasonTitle"], &ova["episodeNumber"]),
        (&json!("OVA"), &json!(2))
    );
    assert_eq!(
        read("[Group] Harbor the Movie (2024) [BDRip 1080p FLAC].mkv"),
        json!({ "title": "Harbor the Movie", "year": 2024, "fansubGroup": "Group" })
    );
    // 一整季的范围不是集数。
    let whole = read("[Group][Harbor][01-12][BDRip].mkv");
    assert_eq!(
        (&whole["title"], &whole["episodeNumber"]),
        (&json!("Harbor"), &Value::Null)
    );
}

/// 片头片尾和菜单也归到番剧。
#[test]
fn creditless_openings_belong_to_the_show() {
    let opening = "[Group] Harbor [NCOP1][BD 1080p HEVC FLAC].mkv";
    assert_eq!(read(opening)["fansubGroup"], "Group");
    assert_eq!(read(opening)["seasonTitle"], "特典");
}

/// 普通视频不碰。
#[test]
fn ordinary_videos_are_left_alone() {
    for path in [
        "旅行/海边 - 02.mp4",
        "[客户] 成片 - 02.mp4",
        "[客户] 成片 [1080p].mp4",
        "课程/第04集.mp4",
        "[客户] 成片 [web].mp4",
        "[客户] 宣传片 [JP].mp4",
        "[客户] 素材 [4K]/02.mp4",
        "【电影天堂】某片[BD-1080p][国语中字].mp4",
        "标题 (1) [1080p].mp4",
        "家庭录像 [0501][1080p].mp4",
        "[歌手] 歌名 MV [1080p].mp4",
        "[歌手] 歌名 PV [1080p].mp4",
        "The.Show.S01E02.1080p.WEB-DL.x264-GRP.mkv",
        "2024-05-01 12.30.10.mp4",
        "clip.avi",
        "[].mkv",
        "[",
    ] {
        assert_eq!(read(path), Value::Null, "{path}");
    }
}

/// 解析过的、不是视频的和文件夹不再填。
#[test]
fn batches_skip_what_was_parsed() {
    let name = |extension: &str| format!("[组] 某番 - 01 [1080p].{extension}");
    let entry = |extension: &str, kind: &str, metadata: Value| json!({ "path": name(extension), "extension": extension, "kind": kind, "metadata": metadata });
    let request = PluginCallEnvelope {
        method: "metadata.defaults.batch".into(),
        payload: json!({ "entries": [
            entry("mkv", "file", Value::Null),
            entry("mp4", "file", json!({ "episodeNumber": 9 })),
            entry("ass", "file", Value::Null),
            entry("avi", "directory", Value::Null),
        ] }),
        runtime: Default::default(),
    };
    let answer = handle_call(request).expect("整批有结果");
    let paths: Vec<_> = answer["defaultsByPath"]
        .as_object()
        .expect("按路径")
        .keys()
        .cloned()
        .collect();
    assert_eq!(paths, [name("mkv")]);
}
