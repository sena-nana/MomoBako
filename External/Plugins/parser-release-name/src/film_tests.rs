//! 影视用常见的发布名验收：认得出的填对，普通视频不碰。

use serde_json::{json, Value};

use crate::{anime, film::defaults, handle_call};

fn read(path: &str) -> Value {
    assert_eq!(anime::defaults(path), None, "{path} 不是番剧");
    defaults(path).map_or(Value::Null, Value::Object)
}

/// 电影：片名、原名和年份。
#[test]
fn films() {
    let film = |title: &str, original: &str, year: u32| (title.into(), original.into(), year);
    let cases: &[(&str, (String, String, u32))] = &[
        (
            "The.Quiet.Harbor.2019.1080p.BluRay.x264-GRP.mkv",
            film("The Quiet Harbor", "", 2019),
        ),
        (
            "The Quiet Harbor (2019) [1080p].mp4",
            film("The Quiet Harbor", "", 2019),
        ),
        (
            "The Quiet Harbor (2019) {tmdb-123}.mkv",
            film("The Quiet Harbor", "", 2019),
        ),
        (
            "静港.The.Quiet.Harbor.2019.2160p.WEB-DL.H.265.mkv",
            film("静港", "The Quiet Harbor", 2019),
        ),
        (
            "静港 2 The Quiet Harbor II 2021 1080p.mkv",
            film("静港 2", "The Quiet Harbor II", 2021),
        ),
        (
            "静港3.The.Quiet.Harbor.3.2023.1080p.WEBRip.mkv",
            film("静港3", "The Quiet Harbor 3", 2023),
        ),
        (
            "[静港]The.Quiet.Harbor.2019.BD1080p.x264.mkv",
            film("静港", "The Quiet Harbor", 2019),
        ),
        (
            "【电影天堂www.example.com】静港.2019.BD.1080p.国语中字.mkv",
            film("静港 ", "", 2019),
        ),
        ("2012.2009.1080p.BluRay.mkv", film("2012", "", 2009)),
        ("1917.2019.1080p.mkv", film("1917", "", 2019)),
        (
            "Wonder Harbor 1984 (2020).mkv",
            film("Wonder Harbor 1984", "", 2020),
        ),
        (
            "Blade.Harbor.2049.2017.1080p.mkv",
            film("Blade Harbor 2049", "", 2017),
        ),
        ("S.W.A.T.2003.1080p.BluRay.mkv", film("S.W.A.T", "", 2003)),
        ("Mr. Harbor (2019).mkv", film("Mr. Harbor", "", 2019)),
        (
            "Charlottes.Web.2006.720p.mkv",
            film("Charlottes Web", "", 2006),
        ),
        ("静港（2019）.mkv", film("静港", "", 2019)),
        (
            "静港 (导演剪辑版) (2019).mkv",
            film("静港 (导演剪辑版)", "", 2019),
        ),
        ("静港 (2019)/静港.mkv", film("静港", "", 2019)),
        ("300 (2006)/300.mkv", film("300", "", 2006)),
    ];
    for (path, (title, original, year)) in cases {
        let fields = read(path);
        assert_eq!(fields["title"], title.trim(), "{path}");
        assert_eq!(
            fields["originalTitle"].as_str().unwrap_or_default(),
            original,
            "{path}"
        );
        assert_eq!(fields["year"], *year, "{path}");
        assert_eq!(fields["seasonNumber"], Value::Null, "{path}");
        assert_eq!(fields["episodeNumber"], Value::Null, "{path}");
    }
    // 没有年份，写了片源。
    assert_eq!(
        read("静港BD国语中字.mp4"),
        json!({ "title": "静港", "audioLanguages": ["zh"], "subtitleLanguages": ["zh"] })
    );
    assert_eq!(read("1917.1080p.BluRay.mkv"), json!({ "title": "1917" }));
}

/// 剧集：剧名、季、集和分集标题，写法不同的都归到一起。
#[test]
fn episodes() {
    let cases: &[(&str, (&str, u32, u32, &str))] = &[
        (
            "Harbor.Lights.S02E04.Low.Tide.1080p.WEB-DL.x264-GRP.mkv",
            ("Harbor Lights", 2, 4, "Low Tide"),
        ),
        (
            "Harbor Lights (2019)/Season 02/Harbor Lights - S02E04 - Low Tide.mkv",
            ("Harbor Lights", 2, 4, "Low Tide"),
        ),
        (
            "Harbor.Lights.S01.1080p.BluRay/Harbor.Lights.S01E01E02.1080p.mkv",
            ("Harbor Lights", 1, 1, "01-02"),
        ),
        (
            "Harbor.Lights.2019.S01E03.720p.HDTV.mkv",
            ("Harbor Lights", 1, 3, ""),
        ),
        (
            "Harbor Lights/Season 1/Harbor Lights 1x05 High Water.avi",
            ("Harbor Lights", 1, 5, "High Water"),
        ),
        ("Harbor Lights/S1/E06.mkv", ("Harbor Lights", 1, 6, "")),
        (
            "Harbor Lights/Season 1/07 - Drift.mkv",
            ("Harbor Lights", 1, 7, "Drift"),
        ),
        (
            "Harbor Lights/Specials/S00E01 Reunion.mkv",
            ("Harbor Lights", 0, 1, "Reunion"),
        ),
        (
            "灯塔.Lighthouse.S01E08.2023.1080p.WEB-DL.mkv",
            ("灯塔", 1, 8, ""),
        ),
        ("灯塔第二季第09集.mp4", ("灯塔", 2, 9, "")),
        ("灯塔 第十二集 退潮.mp4", ("灯塔", 1, 12, "退潮")),
        ("灯塔.EP10.1080p.WEB-DL.mp4", ("灯塔", 1, 10, "")),
        ("电视剧/灯塔/第二季/11.mp4", ("灯塔", 2, 11, "")),
        ("灯塔.2023.1080p.WEB-DL/12.mp4", ("灯塔", 1, 12, "")),
        ("灯塔/第一季/灯塔13.mp4", ("灯塔", 1, 13, "")),
        ("[灯塔]Lighthouse.S01E14.mkv", ("灯塔", 1, 14, "")),
    ];
    for (path, (title, season, episode, name)) in cases {
        let fields = read(path);
        assert_eq!(fields["title"], *title, "{path}");
        assert_eq!(fields["seasonNumber"], *season, "{path}");
        assert_eq!(fields["episodeNumber"], *episode, "{path}");
        assert_eq!(
            fields["episodeTitle"].as_str().unwrap_or_default(),
            *name,
            "{path}"
        );
    }
    let late = read("Harbor.Lights.S01E03.Low.Tide.2023.1080p.WEB-DL.mkv");
    assert_eq!(
        (&late["episodeTitle"], &late["year"]),
        (&json!("Low Tide"), &json!(2023))
    );
    assert_eq!(read(cases[1].0)["year"], 2019, "年份写在文件夹上");
    assert_eq!(read(cases[8].0)["originalTitle"], "Lighthouse");
    assert_eq!(read(cases[9].0)["seasonTitle"], "第二季");
    assert_eq!(read(cases[7].0)["seasonTitle"], "特别篇");
}

/// 预告和花絮跟着片子叫，不占集数。
#[test]
fn bonus_material_has_no_number() {
    for (path, title, name) in [
        (
            "The Quiet Harbor (2019)/The Quiet Harbor (2019)-trailer.mp4",
            "The Quiet Harbor",
            "trailer",
        ),
        (
            "The Quiet Harbor (2019)/Featurettes/Making Of.mkv",
            "The Quiet Harbor",
            "Making Of",
        ),
        (
            "Harbor.Lights.S01E01.1080p.WEB-DL/Sample/harbor.lights.s01e01.sample.mkv",
            "Harbor Lights",
            "sample",
        ),
    ] {
        let fields = read(path);
        assert_eq!(fields["title"], title, "{path}");
        assert_eq!(fields["episodeTitle"], name, "{path}");
        assert_eq!(fields["episodeNumber"], Value::Null, "{path}");
    }
}

/// 评审里找出来的写法。
#[test]
fn tricky_names() {
    let five = |path: &str| {
        let fields = read(path);
        let text = |key: &str| fields[key].as_str().unwrap_or_default().to_string();
        let count = |key: &str| fields[key].as_u64().unwrap_or(99);
        (
            text("title"),
            count("seasonNumber"),
            count("episodeNumber"),
            text("episodeTitle"),
        )
    };
    for (path, title, season, episode, name) in [
        ("灯塔 (2023)/第一季/01.1080p.WEB-DL.mp4", "灯塔", 1, 1, ""),
        ("灯塔 (2023)/第一季/02.国语中字.mp4", "灯塔", 1, 2, ""),
        (
            "Harbor (2019)/Season 1/01.Pilot.1080p.WEB-DL.mkv",
            "Harbor",
            1,
            1,
            "Pilot",
        ),
        (
            "灯塔.2023.1080p.WEB-DL/03.1080p.WEB-DL.mp4",
            "灯塔",
            1,
            3,
            "",
        ),
        ("Harbor Season 2 (2020)/04.mkv", "Harbor", 2, 4, ""),
        ("Harbor Season 2 Episode 5.mkv", "Harbor", 2, 5, ""),
        (
            "Harbor.S01E02.PROPER.720p.HDTV.x264-GRP.mkv",
            "Harbor",
            1,
            2,
            "",
        ),
        (
            "Harbor.S01E02.Low.Tide.REPACK.NF.WEB-DL.1080p.mkv",
            "Harbor",
            1,
            2,
            "Low Tide",
        ),
        ("Harbor.S01E01E02.1080p.mkv", "Harbor", 1, 1, "01-02"),
        ("Harbor.S01E01-E03.1080p.mkv", "Harbor", 1, 1, "01-03"),
        ("Harbor/Season 1/Episode 5 (2020).mkv", "Harbor", 1, 5, ""),
        (
            "Harbor/Season 1/Harbor Episode 6 2020 1080p.mkv",
            "Harbor",
            1,
            6,
            "",
        ),
        ("Harbor.S01E02.REPACK.WEB.H264-GRP.mkv", "Harbor", 1, 2, ""),
        (
            "Harbor.S01E02.iNTERNAL.1080p.WEB.H264-GRP.mkv",
            "Harbor",
            1,
            2,
            "",
        ),
        ("灯塔/第一季/07.2023.1080p.WEB-DL.mp4", "灯塔", 1, 7, ""),
        ("灯塔 第二十集.mp4", "灯塔", 1, 20, ""),
        ("灯塔 第二十三集.mp4", "灯塔", 1, 23, ""),
        // 电影，99 是没有季和集。
        ("Open Season 2 (2008).mkv", "Open Season 2", 99, 99, ""),
        (
            "Harbor.Episode.1.The.Storm.1999.1080p.BluRay.mkv",
            "Harbor Episode 1 The Storm",
            99,
            99,
            "",
        ),
        (
            "合集 1080p BluRay/01.Harbor.2001.1080p.mkv",
            "01 Harbor",
            99,
            99,
            "",
        ),
    ] {
        let wanted = (title.to_string(), season, episode, name.to_string());
        assert_eq!(five(path), wanted, "{path}");
    }
    let extra = read("The Quiet Harbor (2019)/Featurettes/Making.Of.1080p.BluRay.x264.mkv");
    assert_eq!(extra["title"], "The Quiet Harbor");
    let extra = read("The Quiet Harbor (2019)/海边 花絮.mp4");
    assert_eq!(
        (&extra["episodeTitle"], &extra["year"]),
        (&json!("海边 花絮"), &json!(2019))
    );
}

/// 普通视频不碰。
#[test]
fn ordinary_videos_are_left_alone() {
    for path in [
        "旅行/海边 - 02.mp4",
        "旅行 (2019)/01.mp4",
        "[客户] 成片 [1080p].mp4",
        "[客户] 宣传片 [JP].mp4",
        "课程/第04集.mp4",
        "宣传片 9x16.mp4",
        "校运会 4x100 接力.mp4",
        "海报 10x15.mp4",
        "广告 1x30.mp4",
        "航拍 UHD.mp4",
        "采访 国语.mp4",
        "小学国语.mp4",
        "家庭录像 [0501][1080p].mp4",
        "录屏 1080p.mp4",
        "海边 2019.mp4",
        "相机 E04.mp4",
        "2024-05-01 12.30.10.mp4",
        "VID_20240501_123010.mp4",
        "20240501.mp4",
        "2024.mp4",
        "国语老师.mp4",
        "Season 1/01.mp4",
        "clip.avi",
        "[].mkv",
        "[",
        "第",
        "第集.mp4",
        ".mkv",
    ] {
        assert_eq!(read(path), Value::Null, "{path}");
    }
}

/// 填过或改过标题的电影不再填；TypeScript 源码不碰。
#[test]
fn films_are_filled_once() {
    let ask = |name: &str, extension: &str, metadata: Value| {
        let answer = handle_call(momobako_mutsuki_plugin_sdk::PluginCallEnvelope {
            method: "metadata.defaults.batch".into(),
            payload: json!({ "entries": [{
                "path": name, "name": name, "extension": extension, "kind": "file", "metadata": metadata,
            }] }),
            runtime: Default::default(),
        });
        answer.expect("整批有结果")["defaultsByPath"][name].clone()
    };
    let film = "静港.2019.1080p.mkv";
    assert_eq!(ask(film, "mkv", json!({ "rating": 0 }))["title"], "静港");
    for title in ["静港", film, ""] {
        assert_eq!(ask(film, "mkv", json!({ "title": title })), Value::Null);
    }
    let code = "app.S01E01.1080p.WEB-DL.ts";
    assert_eq!(ask(code, "ts", Value::Null), Value::Null);
}
