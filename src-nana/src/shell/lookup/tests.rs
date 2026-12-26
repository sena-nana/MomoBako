//! 联网查信息的归约：发起、取消、结局、采纳，以及说明文字跟着清单走。

use serde_json::json;

use super::super::ShellMessage;
use super::super::files::{BatchChange, BatchMessage, BatchOutcome, FilesEffect, FilesMessage};
use super::*;
use crate::backend::services::repository::{
    MetadataLookupItem, PluginManifest, TaskProgressSnapshot,
};
use crate::shell::inspect::InspectEffect;

const PLUGIN: &str = "momobako.service.provider.musicbrainz";

fn scene(name: &str) -> ShellViewModel {
    crate::shell::acceptance_gap_models()
        .into_iter()
        .find(|(scene, _)| *scene == name)
        .map(|(_, model)| model)
        .expect("联网查信息场景")
}

fn send(model: &mut ShellViewModel, message: LookupMessage) {
    model.reduce(ShellMessage::Lookup(message));
}

fn start(refresh: bool) -> LookupMessage {
    LookupMessage::Start {
        plugin_id: PLUGIN.into(),
        refresh,
    }
}

fn adopt_message(index: usize, key: Option<&str>) -> LookupMessage {
    LookupMessage::Adopt {
        plugin_id: PLUGIN.into(),
        index,
        key: key.map(str::to_string),
    }
}

fn entry(model: &ShellViewModel) -> EntryView {
    let mut entries = LookupView::project(model).entries;
    assert_eq!(entries.len(), 1, "只有 MusicBrainz 是能用的联网源");
    entries.remove(0)
}

fn musicbrainz(model: &mut ShellViewModel) -> &mut PluginManifest {
    model
        .admin
        .plugins
        .iter_mut()
        .find(|plugin| plugin.plugin_id == PLUGIN)
        .expect("内置的 MusicBrainz 插件")
}

/// 正在看的素材排下的元数据保存：写出去的补丁。
fn saved(model: &mut ShellViewModel) -> BTreeMap<String, Value> {
    model
        .inspect
        .take_effects()
        .into_iter()
        .find_map(|effect| match effect {
            InspectEffect::SaveMetadata { metadata, .. } => Some(metadata),
            _ => None,
        })
        .expect("应当保存元数据")
}

/// 入口的名字、说明和次数都从清单来；没有声明 network 的不给入口。
#[test]
fn the_entry_is_worded_from_the_manifest() {
    let mut model = scene("lookup-idle");
    let shown = entry(&model);
    assert_eq!(shown.button, "在 MusicBrainz 查信息");
    assert_eq!(
        shown.notice,
        "会发送标题、艺术家和专辑，不发送文件名和路径。"
    );
    let provider = &mut musicbrainz(&mut model).contributes["provider"];
    provider["queryFields"] = json!(["title", "year"]);
    provider["label"] = json!("别的服务");
    let shown = entry(&model);
    assert_eq!(shown.button, "在 别的服务 查信息");
    assert_eq!(shown.notice, "会发送标题和年份，不发送文件名和路径。");
    musicbrainz(&mut model).permissions.clear();
    assert!(LookupView::project(&model).entries.is_empty());
    // 不是音频的文件没有入口。
    assert!(
        LookupView::project(&scene("live-files-selected"))
            .entries
            .is_empty()
    );
}

/// 随附的 TMDB 管影视，会发的字段一个不少写在按钮下面；集数只在本机比，不写。
#[test]
fn films_can_be_looked_up_on_tmdb() {
    let manifests = [
        include_str!("../../../../External/Plugins/service-provider-tmdb/manifest.json"),
        include_str!("../../../../External/Plugins/library-video/manifest.json"),
    ]
    .map(|text| serde_json::from_str::<PluginManifest>(text).expect("随附清单"));
    let providers = lookup_providers(&manifests);
    let [provider] = providers.as_slice() else {
        panic!("TMDB 没有注册：{providers:?}");
    };
    assert!(lookup_provider_serves(provider, Some("video")));
    assert!(!lookup_provider_serves(provider, Some("anime")));
    assert_eq!(
        wording::notice(provider),
        "会发送标题、原始标题、年份和季，不发送文件名和路径。"
    );
    assert_eq!(
        wording::not_found(provider),
        "没有找到匹配的影片。改一下标题或原始标题再试。"
    );
}

#[test]
fn a_lookup_runs_once_shows_progress_and_can_be_cancelled() {
    let mut model = scene("lookup-idle");
    send(&mut model, start(false));
    send(&mut model, start(false));
    let effects = model.lookup.take_effects();
    let [LookupEffect::Run(request)] = effects.as_slice() else {
        panic!("应当只查一次：{effects:?}");
    };
    assert_eq!(request.plugin_id, PLUGIN);
    assert_eq!(request.asset_ids, ["夜航.flac"]);
    let repo_id = request.repo_id.clone();

    let run = LookupView::project(&model).run.expect("正在查");
    assert_eq!(run.text, "正在查 MusicBrainz");
    assert_eq!(
        run.note,
        "MusicBrainz 每秒只让查一次。取消后，已经查到的会留着。"
    );
    model.reduce(ShellMessage::TaskProgressLoaded(vec![
        TaskProgressSnapshot {
            task_id: "t".into(),
            protocol_id: "momobako.metadata.lookup".into(),
            status: "running".into(),
            phase: Some("waiting".into()),
            label: Some("查得太频繁，30 秒后自动继续。".into()),
            current: Some(1),
            total: Some(4),
            percent: Some(25.0),
            error: None,
            updated_at: String::new(),
        },
    ]));
    let run = LookupView::project(&model).run.expect("正在查");
    assert_eq!(run.text, "查得太频繁，30 秒后自动继续。");
    assert_eq!(run.percent, Some(25.0));

    send(&mut model, LookupMessage::Cancel);
    send(&mut model, LookupMessage::Cancel);
    assert_eq!(model.lookup.take_effects(), [LookupEffect::Cancel]);
    assert!(
        LookupView::project(&model)
            .run
            .expect("还在收尾")
            .cancelling
    );
    // 取消时没问到的不在结果里，回到还没查的样子。
    send(
        &mut model,
        LookupMessage::Finished {
            repo_id: repo_id.clone(),
            result: Ok(MetadataLookupResponse {
                repo_id,
                plugin_id: PLUGIN.into(),
                items: Vec::new(),
                cancelled: true,
            }),
        },
    );
    let shown = entry(&model);
    assert!(shown.message.is_empty() && !shown.refresh);
}

#[test]
fn every_failure_says_what_to_do_and_retries_without_the_cache() {
    let outcome = |outcome, error: Option<&str>| {
        let mut model = scene("lookup-idle");
        send(&mut model, start(false));
        model.lookup.take_effects();
        let repo_id = model.workspace.active_repo_id.clone().expect("资源库");
        let item = MetadataLookupItem {
            asset_id: "夜航.flac".into(),
            outcome,
            revision_id: None,
            error: error.map(str::to_string),
        };
        send(
            &mut model,
            LookupMessage::Finished {
                repo_id: repo_id.clone(),
                result: Ok(MetadataLookupResponse {
                    repo_id,
                    plugin_id: PLUGIN.into(),
                    items: vec![item],
                    cancelled: false,
                }),
            },
        );
        let shown = entry(&model);
        assert!(shown.refresh);
        (shown.message, shown.button)
    };
    let cases = [
        (
            LookupOutcome::NotFound,
            "没有找到匹配的录音。改一下标题或艺术家再试。",
            "再查一次",
        ),
        (
            LookupOutcome::NetworkFailed,
            "连不上 MusicBrainz。检查网络后重试。",
            "重试",
        ),
        (
            LookupOutcome::Throttled,
            "MusicBrainz 暂时不让查。过一会儿再重试。",
            "重试",
        ),
        (
            LookupOutcome::MissingFields,
            "还没有填标题，不能查。文件名不会发出去。",
            "再查一次",
        ),
        (LookupOutcome::Failed, "没有查成：插件崩了", "重试"),
        (LookupOutcome::Found, "查到的信息和现在的一样。", "再查一次"),
    ];
    for (kind, message, button) in cases {
        let shown = outcome(kind, Some("插件崩了"));
        assert_eq!(shown, (message.to_string(), button.to_string()));
    }

    // 整次没跑成也落到素材上；重试不用缓存。
    let mut model = scene("lookup-idle");
    send(&mut model, start(false));
    let repo_id = model.workspace.active_repo_id.clone().expect("资源库");
    send(
        &mut model,
        LookupMessage::Finished {
            repo_id,
            result: Err("领域服务未启动".into()),
        },
    );
    assert_eq!(entry(&model).message, "没有查成：领域服务未启动");
    model.lookup.take_effects();
    send(&mut model, start(true));
    let effects = model.lookup.take_effects();
    assert!(matches!(effects.as_slice(), [LookupEffect::Run(request)] if request.refresh));
}

#[test]
fn found_results_reload_the_file_and_list_only_what_is_new() {
    let mut model = scene("lookup-idle");
    send(&mut model, start(false));
    let repo_id = model.workspace.active_repo_id.clone().expect("资源库");
    model.workspace.take_effects();
    send(
        &mut model,
        LookupMessage::Finished {
            repo_id: repo_id.clone(),
            result: Ok(MetadataLookupResponse {
                repo_id: repo_id.clone(),
                plugin_id: PLUGIN.into(),
                items: vec![MetadataLookupItem {
                    asset_id: "夜航.flac".into(),
                    outcome: LookupOutcome::Found,
                    revision_id: Some("rev".into()),
                    error: None,
                }],
                cancelled: false,
            }),
        },
    );
    assert!(
        model
            .workspace
            .take_effects()
            .iter()
            .any(|effect| matches!(effect, WorkspaceEffect::LoadSnapshotSilent { .. }))
    );
    assert!(!model.files.take_effects().is_empty(), "重读目录");

    let model = scene("lookup-found");
    let shown = entry(&model);
    assert_eq!(shown.results.len(), 3);
    assert_eq!(shown.results[0].title, "MusicBrainz · 匹配 96%");
    let rows = shown.results[0]
        .rows
        .iter()
        .map(|row| (row.label.as_str(), row.value.as_str(), row.current.as_str()))
        .collect::<Vec<_>>();
    assert_eq!(
        rows,
        [
            ("专辑", "夜航", ""),
            ("专辑艺术家", "林间", ""),
            ("音轨号", "2", ""),
            ("年份", "2024", ""),
        ]
    );
    let artist = &shown.results[1].rows[0];
    assert_eq!(
        (artist.value.as_str(), artist.current.as_str()),
        ("林间 & 北纬", "林间"),
        "会换掉现有值时写出来"
    );
    // 详情卡里只列一遍。
    assert!(shows_source(&model, "MusicBrainz"));
    assert!(!shows_source(&model, "音频标签"));
}

/// 采纳一个字段只写它；全部采纳写列着的，并拿掉同一来源的其余候选，别的来源的留着。
#[test]
fn adopting_writes_the_listed_fields_and_drops_the_alternatives() {
    let mut model = scene("lookup-found");
    model.inspect.take_effects();
    send(&mut model, adopt_message(0, Some("album")));
    let patch = saved(&mut model);
    assert_eq!(patch.get("album"), Some(&json!("夜航")));
    assert!(!patch.contains_key("year"));
    send(&mut model, adopt_message(0, None));
    assert!(
        model.inspect.take_effects().is_empty(),
        "正在保存时不能采纳"
    );

    let mut model = scene("lookup-found");
    model.inspect.take_effects();
    send(&mut model, adopt_message(0, None));
    let patch = saved(&mut model);
    assert_eq!(patch.get("albumArtist"), Some(&json!("林间")));
    assert_eq!(patch.get("year"), Some(&json!(2024)));
    assert_eq!(patch.get("trackNumber"), Some(&json!(2)));
    assert_eq!(patch.get("providerCandidates"), Some(&json!([])));

    let mut model = scene("lookup-found");
    model.inspect.take_effects();
    send(&mut model, adopt_message(7, None));
    send(&mut model, adopt_message(0, Some("comment")));
    assert!(model.inspect.take_effects().is_empty());
}

mod group;

#[test]
fn a_batch_sums_up_until_the_selection_changes() {
    let mut model = scene("lookup-batch-done");
    let shown = entry(&model);
    assert!(
        shown
            .message
            .starts_with("查到 9 个，没找到 2 个，缺信息不能查 1 个。"),
        "{}",
        shown.message
    );
    assert_eq!(shown.button, "在 MusicBrainz 查信息");
    model.files.selected.pop();
    assert!(entry(&model).message.is_empty());
}

#[test]
fn a_result_for_another_repository_is_dropped() {
    let mut model = scene("lookup-idle");
    send(&mut model, start(false));
    send(
        &mut model,
        LookupMessage::Finished {
            repo_id: "别的资源库".into(),
            result: Err("不要紧".into()),
        },
    );
    assert!(entry(&model).message.is_empty());
}
