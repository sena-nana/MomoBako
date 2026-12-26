//! 联网查信息的验收场景：还没查、正在查、查到了和没查成。
//!
//! 状态都由真实消息归约出来：点入口、后端报进度、结果回来、重读素材详情。不联网，曲目是编的。

use std::collections::BTreeMap;

use serde_json::{Value, json};

use super::super::files::{FileRow, FilesMessage};
use super::super::group_list::{GroupMessage, group_message};
use super::super::lookup::LookupMessage;
use super::super::{ShellMessage, ShellViewModel};
use super::base_scene::{Base, NOW, REPO_ID, settle, tagged_file};
use super::files_scenes::asset_detail;
use super::group_scenes::show_group;
use crate::backend::services::mutsuki_runner::PROTOCOL_METADATA_LOOKUP;
use crate::backend::services::repository::{
    AssetDetail, FileBrowserEntry, LookupOutcome, MetadataLookupItem, MetadataLookupResponse,
    TaskProgressSnapshot,
};

const PLUGIN: &str = "momobako.service.provider.musicbrainz";
const SONG: &str = "夜航.flac";

pub(super) fn models() -> Vec<(&'static str, ShellViewModel)> {
    vec![
        ("lookup-idle", song_scene()),
        ("lookup-running", running_scene()),
        ("lookup-waiting", waiting_scene()),
        ("lookup-found", found_scene(false)),
        ("lookup-found-others", found_scene(true)),
        ("lookup-group", grouped_scene(true)),
        ("lookup-group-unread", grouped_scene(false)),
        ("lookup-not-found", settled_scene(LookupOutcome::NotFound)),
        (
            "lookup-network",
            settled_scene(LookupOutcome::NetworkFailed),
        ),
        ("lookup-batch-done", batch_done_scene()),
        ("lookup-anime", anime_scene()),
    ]
}

fn send(model: &mut ShellViewModel, message: LookupMessage) {
    model.reduce(ShellMessage::Lookup(message));
}

fn start(model: &mut ShellViewModel) {
    send(
        model,
        LookupMessage::Start {
            plugin_id: PLUGIN.into(),
            refresh: false,
        },
    );
    model.lookup.take_effects();
}

/// 一个音频文件，主类型和后端判的一样。
fn song(path: &str, size: i64, metadata: BTreeMap<String, Value>) -> FileBrowserEntry {
    let mut entry = tagged_file(path, size, &[], metadata);
    entry.asset_kind = Some("audio".into());
    entry
}

/// 选中「夜航.flac」：填了标题和艺术家，没有专辑。
fn song_scene() -> ShellViewModel {
    let mut base = Base::default();
    base.entries = vec![
        song(
            SONG,
            31_400_000,
            BTreeMap::from([
                ("title".to_string(), "夜航".into()),
                ("artist".to_string(), "林间".into()),
                ("durationMs".to_string(), 316_000.into()),
            ]),
        ),
        song("潮汐.flac", 24_800_000, BTreeMap::new()),
    ];
    let mut model = base.model();
    model.reduce(ShellMessage::Files(FilesMessage::ActivateRow(SONG.into())));
    load_detail(&mut model, &[], ShellMessage::AssetDetailLoaded);
    model
}

/// 选中一集番剧：Bangumi 能按标题查，也能按编号查，两个入口在同一张卡上。
fn anime_scene() -> ShellViewModel {
    const EPISODE: &str = "潮声车站 - 03.mkv";
    let mut entry = tagged_file(
        EPISODE,
        734_003_200,
        &[],
        BTreeMap::from([
            ("title".to_string(), "潮声车站".into()),
            ("seasonTitle".to_string(), "第一季".into()),
            ("episodeNumber".to_string(), 3.into()),
            ("fansubGroup".to_string(), "晨光字幕组".into()),
        ]),
    );
    entry.asset_kind = Some("anime".into());
    let mut base = Base::default();
    base.entries = vec![entry];
    let mut model = base.model();
    model.reduce(ShellMessage::Files(FilesMessage::ActivateRow(
        EPISODE.into(),
    )));
    let row = model.files.rows.first().cloned();
    if let Some(row) = row {
        model.reduce(ShellMessage::AssetDetailLoaded(Ok(asset_detail(&row))));
        settle(&mut model);
    } else {
        eprintln!("Nana 联网查信息场景找不到 {EPISODE}");
    }
    model
}

/// 读到的素材详情：列表行的元数据加上这些。`loaded` 是选中时读的，还是查完重读的。
fn load_detail(
    model: &mut ShellViewModel,
    extra: &[(&str, Value)],
    loaded: fn(Result<AssetDetail, String>) -> ShellMessage,
) {
    let Some(mut row) = song_row(model) else {
        eprintln!("Nana 联网查信息场景找不到 {SONG}");
        return;
    };
    for (key, value) in extra {
        row.metadata.insert(key.to_string(), value.clone());
    }
    model.reduce(loaded(Ok(asset_detail(&row))));
    let _ = model.inspect.take_effects();
    let _ = model.files.take_effects();
}

fn song_row(model: &ShellViewModel) -> Option<FileRow> {
    model
        .files
        .rows
        .iter()
        .find(|row| row.path == SONG)
        .cloned()
}

/// 十二首选在一起。
fn album_scene() -> ShellViewModel {
    let paths = (1..=12)
        .map(|track| format!("{track:02}.flac"))
        .collect::<Vec<_>>();
    let mut base = Base::default();
    base.entries = paths
        .iter()
        .map(|path| song(path, 24_000_000, BTreeMap::new()))
        .collect();
    let mut model = base.model();
    let last = paths.last().cloned();
    model.files.set_drag_selection(paths, last.clone(), last);
    model
}

fn report(model: &mut ShellViewModel, phase: &str, label: &str, percent: Option<f32>) {
    model.reduce(ShellMessage::TaskProgressLoaded(vec![
        TaskProgressSnapshot {
            task_id: "task-lookup".into(),
            protocol_id: PROTOCOL_METADATA_LOOKUP.into(),
            status: "running".into(),
            phase: Some(phase.into()),
            label: Some(label.into()),
            current: None,
            total: None,
            percent,
            error: None,
            updated_at: NOW.into(),
        },
    ]));
    settle(model);
}

fn running_scene() -> ShellViewModel {
    let mut model = album_scene();
    start(&mut model);
    report(
        &mut model,
        "lookup",
        "正在查 MusicBrainz，第 4 个，共 12 个",
        Some(100.0 * 4.0 / 12.0),
    );
    model
}

fn waiting_scene() -> ShellViewModel {
    let mut model = album_scene();
    start(&mut model);
    report(
        &mut model,
        "waiting",
        "查得太频繁，30 秒后自动继续。",
        Some(100.0 * 4.0 / 12.0),
    );
    model
}

/// 后端交回这几个素材的结局。查到的带着修订。
fn finish(model: &mut ShellViewModel, outcomes: &[(&str, LookupOutcome)]) {
    model.reduce(ShellMessage::TaskProgressLoaded(Vec::new()));
    let items = outcomes
        .iter()
        .map(|(asset_id, outcome)| MetadataLookupItem {
            asset_id: asset_id.to_string(),
            outcome: *outcome,
            revision_id: (*outcome == LookupOutcome::Found).then(|| format!("rev-{asset_id}")),
            error: None,
        })
        .collect();
    send(
        model,
        LookupMessage::Finished {
            repo_id: REPO_ID.into(),
            result: Ok(MetadataLookupResponse {
                repo_id: REPO_ID.into(),
                plugin_id: PLUGIN.into(),
                items,
                cancelled: false,
            }),
        },
    );
    let _ = model.workspace.take_effects();
    let _ = model.files.take_effects();
    let _ = model.inspect.take_effects();
}

/// 查到三个结果。`others` 展开另外两个。
fn found_scene(others: bool) -> ShellViewModel {
    let mut model = song_scene();
    start(&mut model);
    finish(&mut model, &[(SONG, LookupOutcome::Found)]);
    load_detail(
        &mut model,
        &[("providerCandidates", candidates())],
        ShellMessage::RefreshAssetLoaded,
    );
    if others {
        send(&mut model, LookupMessage::ToggleOthers);
    }
    model
}

/// 专辑里的一首，查到的专辑名和专辑艺术家跟现在的不一样。`read` 是读到了同一专辑的十二个文件。
fn grouped_scene(read: bool) -> ShellViewModel {
    let mut model = song_scene();
    for row in &mut model.files.rows {
        row.metadata.insert("album".into(), "夜航集".into());
        row.metadata.insert("albumArtist".into(), "林间".into());
    }
    start(&mut model);
    finish(&mut model, &[(SONG, LookupOutcome::Found)]);
    let found = json!([
        { "source": "音频标签", "fields": { "genre": "民谣" } },
        { "source": "MusicBrainz", "confidence": 0.96, "fields": {
            "title": "夜航", "album": "夜航集（十周年版）", "albumArtist": "林间乐队",
            "year": 2019, "trackNumber": 3
        } },
        { "source": "MusicBrainz", "confidence": 0.7, "fields": { "year": 2018 } }
    ]);
    load_detail(
        &mut model,
        &[("providerCandidates", found)],
        ShellMessage::RefreshAssetLoaded,
    );
    if read {
        let others = (1..=11).map(|track| format!("{track:02}.flac"));
        let paths = std::iter::once(SONG.to_string())
            .chain(others)
            .collect::<Vec<_>>();
        let members = paths
            .iter()
            .map(|path| (path.as_str(), 240, None))
            .collect::<Vec<_>>();
        show_group(&mut model, "专辑", "夜航集", None, &[], &members);
        return model;
    }
    let Some((seq, target)) = model.group_list.take_requests().pop() else {
        eprintln!("Nana 联网查信息场景没有读同组的文件");
        return model;
    };
    model.reduce(group_message(GroupMessage::Loaded {
        seq,
        target,
        result: Err("库正忙".into()),
    }));
    model
}

/// 设计稿里的一条，加上两条差一些的。
fn candidates() -> Value {
    json!([
        { "source": "MusicBrainz", "confidence": 0.96, "fields": {
            "title": "夜航", "artist": "林间", "album": "夜航", "albumArtist": "林间",
            "year": 2024, "trackNumber": 2
        } },
        { "source": "MusicBrainz", "confidence": 0.81, "fields": {
            "title": "夜航", "artist": "林间 & 北纬", "album": "港口现场", "year": 2025
        } },
        { "source": "MusicBrainz", "confidence": 0.64, "fields": {
            "title": "夜航(纯音乐)", "artist": "林间", "album": "夜航"
        } }
    ])
}

fn settled_scene(outcome: LookupOutcome) -> ShellViewModel {
    let mut model = song_scene();
    start(&mut model);
    finish(&mut model, &[(SONG, outcome)]);
    model
}

fn batch_done_scene() -> ShellViewModel {
    let mut model = album_scene();
    start(&mut model);
    let ids = (1..=12)
        .map(|track| format!("{track:02}.flac"))
        .collect::<Vec<_>>();
    let outcomes = ids
        .iter()
        .enumerate()
        .map(|(index, id)| {
            let outcome = match index {
                0..=8 => LookupOutcome::Found,
                9..=10 => LookupOutcome::NotFound,
                _ => LookupOutcome::MissingFields,
            };
            (id.as_str(), outcome)
        })
        .collect::<Vec<_>>();
    finish(&mut model, &outcomes);
    model
}
