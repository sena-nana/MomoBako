//! 成组素材预览页的对照场景：音声和番剧各一。
//!
//! 右列的信息由内置库插件的模板画，补全的来源照内置插件的清单，同组成员经读取结果进来。

use serde_json::{Value, json};

use super::super::admin::AdminMessage;
use super::super::completion::{CompletionMessage, completion_message};
use super::super::group_list::{GroupMessage, group_message};
use super::super::image_view::{ImageViewMessage, image_message};
use super::super::inspect_lyrics::parse_lyrics;
use super::super::player::{TrackName, Tracks};
use super::super::plugin_ui::PluginUis;
use super::super::waveform::{BUCKETS, WaveMessage};
use super::super::{ShellMessage, ShellViewModel};
use super::base_scene::NOW;
use super::player_scenes::{COVER_PNG, TONE_MP3, answer_media, answer_video, preview_scene_with};
use super::plugin_fixtures::ui_bundles;
use crate::backend::services::repository::{
    AssetGroup, AssetGroupMember, AssetGroupMembers, AssetProgress,
};

pub(super) fn models() -> Vec<(&'static str, ShellViewModel)> {
    vec![
        ("live-asmr", asmr()),
        ("live-anime", anime()),
        ("live-anime-cards", anime_cards()),
        ("live-anime-tracks", anime_tracks()),
    ]
}

/// 一部音声作品的第二轨：听完一轨，这一轨听到一半，有一条来源候选。
fn asmr() -> ShellViewModel {
    let candidate = json!({ "source": "dlsite", "confidence": "external-id", "fields": {
        "workTitle": "雨夜书店", "scenarioTags": ["环境音", "睡前"], "rateAverage": 4.8,
        "coverUrl": "https://img.example/cover.jpg"
    } });
    let mut model = preview_scene_with(
        "02 屋檐下的雨.mp3",
        TONE_MP3.len() as i64,
        &[
            ("libraryKind", json!("asmr")),
            ("asmrEntryKind", json!("audio")),
            ("rjCode", json!("RJ01234567")),
            ("workTitle", json!("雨夜书店")),
            ("circle", json!("檐角工房")),
            ("voiceActors", json!(["林屿", "沈禾"])),
            ("releaseDate", json!("2026-10-03")),
            ("lyricStatus", json!("local")),
            ("providerCandidates", json!([candidate])),
        ],
    );
    answer_media(&mut model);
    let members = [
        ("01 推门进来.mp3", 492, Some(("finished", 100.0))),
        ("02 屋檐下的雨.mp3", 1300, Some(("inProgress", 38.0))),
        ("03 翻书声.mp3", 1085, None),
        ("04 热茶.mp3", 750, None),
        ("05 打烊以后.mp3", 1456, None),
        ("06 特典 晚安.mp3", 408, None),
    ];
    show_group(&mut model, "作品", "雨夜书店", None, &[], &members);
    play_part_way(&mut model);
    model
}

/// 夹具媒体只有一瞬间，换成这么长、停在这一刻。
fn set_clock(model: &mut ShellViewModel, duration_ms: u64, position_ms: u64) {
    let Some(mut session) = model.inspect.media_session().cloned() else {
        eprintln!("Nana 成组场景没有播放会话");
        return;
    };
    session.duration_ms = Some(duration_ms);
    session.current_time_ms = position_ms;
    model.player.session = session.clone();
    model.inspect.replace_shared_media(session);
}

/// 夹具音频只有一瞬间，换成一轨二十来分钟、停在八分多钟的样子，配上歌词和波形。
fn play_part_way(model: &mut ShellViewModel) {
    set_clock(model, 1_300_000, 494_000);
    model.inspect.lyrics = parse_lyrics(
        "[07:52.00]门口的风铃响了一声\n[08:03.00]雨点落在屋檐上\n[08:12.00]灯还亮着，再坐一会儿吧\n\
         [08:21.00]远处的钟声响了一下\n[08:30.00]书页被风翻过去\n[08:44.00]你听，雨小一点了",
    );
    if let Some(request) = model.waveform.take_request() {
        let peaks = (0..BUCKETS as u32)
            .map(|index| 40 + (index * index * 37 % 11 * 19) as u8)
            .collect();
        model.reduce(ShellMessage::Waveform(WaveMessage::Loaded {
            target: request.target,
            result: Ok(Some(peaks)),
        }));
    }
}

/// 两条候选分不清写的是哪一条，列成卡片；第一条勾了替换标题，下面出现「标题写进整个系列」。
fn anime_cards() -> ShellViewModel {
    let second = json!({ "source": "bangumi", "confidence": "title", "fields": {
        "title": "潮声车站 第二季", "episodeCount": 10, "airDate": "2027-01-07"
    } });
    let mut model = anime_with(&[second]);
    model.reduce(completion_message(CompletionMessage::SetReplace {
        index: 0,
        key: "title".into(),
        on: true,
    }));
    model
}

/// 一季番剧的第三集：缺两集，有一条来源候选，标题和放送日期跟文件上的不一样。
fn anime() -> ShellViewModel {
    anime_with(&[])
}

/// 字幕和音轨的单子开着。
fn anime_tracks() -> ShellViewModel {
    let mut model = anime();
    model.reduce(image_message(ImageViewMessage::MenuToggled(true)));
    model
}

/// `others` 接在那条候选后面。
fn anime_with(others: &[Value]) -> ShellViewModel {
    let candidate = json!({ "source": "bangumi", "confidence": "external-id", "fields": {
        "title": "潮声车站", "episodeCount": 12, "airDate": "2026-10-08",
        "cover": "https://lain.bgm.tv/cover.jpg"
    } });
    let candidates = [&[candidate], others].concat();
    let mut model = preview_scene_with(
        "潮声车站 - 03.mkv",
        734_003_200,
        &[
            ("libraryKind", json!("anime")),
            ("title", json!("Tidal Station")),
            ("seasonTitle", json!("第一季")),
            ("episodeNumber", json!(3)),
            ("airDate", json!("2026-10-22")),
            ("fansubGroup", json!("晨光字幕组")),
            ("resolution", json!("1080p")),
            ("bangumiId", json!("412207")),
            ("providerCandidates", json!(candidates)),
        ],
    );
    answer_video(&mut model);
    set_clock(&mut model, 1_420_000, 881_000);
    model.player.show_tracks(tracks());
    // 视频夹具只有纯色，换一张有内容的，看得出控制带压在画面上。
    match super::super::decode_preview_pixels(COVER_PNG) {
        Ok(pixels) => model.inspect.preview_pixels = Some(pixels),
        Err(error) => eprintln!("Nana 番剧场景的画面解不开：{error}"),
    }
    let members = [
        ("潮声车站 - 01.mkv", 1420, Some(("finished", 100.0))),
        ("潮声车站 - 02.mkv", 1420, Some(("finished", 100.0))),
        ("潮声车站 - 03.mkv", 1420, Some(("inProgress", 62.0))),
        ("潮声车站 - 06.mkv", 1420, None),
    ];
    show_group(
        &mut model,
        "系列",
        "Tidal Station",
        Some("集"),
        &[4, 5],
        &members,
    );
    model
}

/// 四条字幕、三条音轨，其中一条字幕是旁边的文件。
fn tracks() -> Tracks {
    let names = |rows: &[(&str, &str)]| {
        rows.iter()
            .map(|(name, note)| TrackName {
                name: name.to_string(),
                note: note.to_string(),
            })
            .collect()
    };
    Tracks {
        subtitles: names(&[
            ("简体中文", ""),
            ("繁体中文", ""),
            ("简体和日语", ""),
            ("英语", "外挂文件"),
        ]),
        sounds: names(&[("日语", ""), ("国语", ""), ("日语", "评论音轨")]),
        subtitle: Some(0),
        sound: 0,
    }
}

/// 装上内置插件的界面，再答复同组成员的读取。成员的次序号取文件名里的数字。
pub(super) fn show_group(
    model: &mut ShellViewModel,
    label: &str,
    title: &str,
    unit: Option<&str>,
    missing: &[i64],
    members: &[(&str, u64, Option<(&str, f64)>)],
) {
    load_plugin_uis(model);
    let members = members
        .iter()
        .map(|(path, seconds, progress)| member(path, *seconds, *progress, unit))
        .collect::<Vec<_>>();
    let group = AssetGroup {
        noun: None,
        key: title.into(),
        label: label.into(),
        title: title.into(),
        // 作品的副标题按音声插件的规则是社团。
        subtitle: (label == "作品").then(|| "檐角工房".into()),
        count: members.len(),
        position: 1,
        unit: unit.map(str::to_string),
        missing: missing.to_vec(),
    };
    let (seq, target) = model
        .group_list
        .take_requests()
        .pop()
        .expect("打开预览就读成员");
    model.reduce(group_message(GroupMessage::Loaded {
        seq,
        target,
        result: Ok(Some(AssetGroupMembers { group, members })),
    }));
}

/// 装上插件自带的界面。
pub(super) fn load_plugin_uis(model: &mut ShellViewModel) {
    let plugins = &model.admin.plugins;
    let uis = PluginUis::load(&ui_bundles(plugins), plugins, &PluginUis::default());
    model.reduce(ShellMessage::Admin(AdminMessage::PluginUisLoaded {
        request: model.admin.plugin_uis_request,
        result: Ok(uis),
    }));
}

fn member(
    path: &str,
    seconds: u64,
    progress: Option<(&str, f64)>,
    unit: Option<&str>,
) -> AssetGroupMember {
    let (title, extension) = path.rsplit_once('.').unwrap_or((path, ""));
    let number = title
        .rsplit(' ')
        .next()
        .filter(|_| unit.is_some())
        .and_then(|number| number.trim_start_matches('v').parse().ok());
    let duration_ms = seconds * 1_000;
    AssetGroupMember {
        note: Vec::new(),
        modified_at: String::new(),
        asset_id: path.into(),
        path: path.into(),
        extension: extension.into(),
        is_virtual: false,
        size_bytes: 0,
        thumbnail_path: None,
        title: title.into(),
        number,
        unit: number.and(unit).map(str::to_string),
        duration_ms: Some(duration_ms),
        progress: progress.map(|(status, percent)| AssetProgress {
            status: status.into(),
            percent,
            position_ms: Some((duration_ms as f64 * percent / 100.0) as u64),
            duration_ms: Some(duration_ms),
            position_label: None,
            last_opened_at: NOW.into(),
        }),
    }
}
