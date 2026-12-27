//! 补全的测试：来源怎么按素材类型找、查到和导入的候选存到哪里、哪些字段写得进去、表单跟着文件走。

use std::collections::BTreeMap;

use serde_json::{Value, json};

use super::candidate::Candidate;
use super::card::CandidateCard;
use super::sources::sources;
use super::{CompletionMessage, CompletionView, completion_message};
use crate::backend::services::repository::PluginManifest;
use crate::shell::admin::AdminEffect;
use crate::shell::preview_fixture::{Meta, REPO, audio, detail, open, row, saved, scene};
use crate::shell::view_harness::ShellHarness;
use crate::shell::{
    BatchChange, BatchMessage, BatchOutcome, FilesEffect, FilesMessage, InspectMessage,
    ShellMessage, ShellPage, ShellViewModel,
};

mod cover;
mod group;

const DLSITE: &str = "momobako.service.provider.dlsite";
const ASMR_ONE: &str = "momobako.service.provider.asmr-one";
const BANGUMI: &str = "momobako.service.provider.bangumi";

fn send(model: &mut ShellViewModel, message: CompletionMessage) {
    model.reduce(completion_message(message));
}

fn view(model: &ShellViewModel) -> CompletionView {
    CompletionView::project(model)
}

fn finished(asset_id: &str, result: Result<Value, String>) -> CompletionMessage {
    CompletionMessage::LookupFinished {
        repo_id: REPO.into(),
        asset_id: asset_id.into(),
        result,
    }
}

/// 发给来源插件的调用：插件、动作、载荷、带的仓库。
fn calls(model: &mut ShellViewModel) -> Vec<(String, String, Value, Option<String>)> {
    model
        .admin
        .take_effects()
        .into_iter()
        .filter_map(|effect| match effect {
            AdminEffect::CallPlugin {
                plugin_id,
                method,
                payload,
                repository_id,
                ..
            } => Some((plugin_id, method, payload, repository_id)),
            _ => None,
        })
        .collect()
}

fn numbered() -> Meta {
    audio(None, &[("rjCode", json!("RJ01234567"))])
}

fn dlsite_candidate() -> Value {
    json!({
        "source": "dlsite",
        "confidence": "external-id",
        "fields": {
            "workId": "RJ01234567", "voiceActors": ["甲", "乙"], "price": 1320,
            "rateAverage": 4.5, "nsfw": false,
            "sourceUrl": "https://www.dlsite.com/maniax/work/=/product_id/RJ01234567.html",
            "comment": "候选不写注释", "listeningStatus": "listened"
        }
    })
}

fn text(label: &str, value: &str) -> (String, String) {
    (label.into(), value.into())
}

/// 直接补上的行：字段名和值。
fn fills(card: &CandidateCard) -> Vec<(String, String)> {
    let rows = card.fills.iter();
    rows.map(|row| (row.label.clone(), row.value.clone()))
        .collect()
}

fn set_enabled(model: &mut ShellViewModel, plugin_id: &str, enabled: bool) {
    let mut plugins = model.admin.plugins.iter_mut();
    plugins
        .find(|plugin| plugin.plugin_id == plugin_id)
        .expect(plugin_id)
        .enabled = enabled;
}

/// 来源照插件声明的库类型找，宿主不认识具体网站：音声用两个音声来源，番剧用 Bangumi，
/// 别的类型没有来源；用户装的插件照样声明就能接进来。停用的不列。
#[test]
fn sources_follow_the_kind_their_plugin_declares() {
    let mut model = scene(&[("a.mp3", numbered())], "a.mp3");
    let ids = |model: &ShellViewModel, kind| {
        sources(&model.admin.plugins, Some(kind))
            .into_iter()
            .map(|source| source.plugin_id)
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(&model, "asmr"), [DLSITE, ASMR_ONE], "先后照库插件列的");
    assert_eq!(ids(&model, "anime"), [BANGUMI]);
    assert!(ids(&model, "font").is_empty());
    assert!(sources(&model.admin.plugins, None).is_empty());

    let mut user: PluginManifest = model.admin.plugins[0].clone();
    user.plugin_id = "user.fonts".into();
    user.name = "字体站".into();
    user.runtime = "process".into();
    user.contributes = json!({ "provider": {
        "domain": "font", "lookup": { "action": "provider.lookupMetadataCandidate" }
    } });
    model.admin.plugins.push(user);
    let found = sources(&model.admin.plugins, Some("font"));
    assert_eq!(found[0].label, "字体站", "没写名字时用插件的");

    let shown = view(&model);
    assert_eq!(shown.example, "RJ123456");
    assert_eq!(shown.id, "RJ01234567", "文件上已有的编号先填好");
    set_enabled(&mut model, DLSITE, false);
    assert_eq!(view(&model).sources, [(ASMR_ONE.into(), "ASMR One".into())]);
}

/// 「查找」调来源插件，载荷只有编号，不带仓库；答复以前不重复发；候选存进当前文件，同一来源再查换掉上一条。
#[test]
fn a_lookup_is_stored_on_the_file_and_replaces_the_same_source() {
    let kept = json!({ "source": "manual", "fields": { "circle": "手填" } });
    let old = json!({ "source": "dlsite", "fields": { "circle": "旧的" } });
    let mut metadata = numbered();
    metadata.insert("providerCandidates".into(), json!([old, kept]));
    let mut model = scene(&[("voice.mp3", metadata)], "voice.mp3");
    send(&mut model, CompletionMessage::Lookup);
    assert_eq!(
        calls(&mut model),
        [(
            DLSITE.to_string(),
            "provider.lookupMetadataCandidate".to_string(),
            json!({ "id": "RJ01234567" }),
            None
        )]
    );
    assert!(view(&model).looking_up);
    send(&mut model, CompletionMessage::Lookup);
    assert!(calls(&mut model).is_empty(), "还在查时不再发");
    send(&mut model, CompletionMessage::Import);
    assert!(saved(&mut model).is_none(), "还在查时不能导入");
    assert!(view(&model).error.contains("查完再导入"));

    let candidate = json!({ "source": "dlsite", "confidence": "external-id", "fields": { "workTitle": "夜曲", "price": 1320 } });
    let payload = json!({ "provider": "dlsite", "id": "RJ01234567", "candidate": candidate });
    send(&mut model, finished("voice.mp3", Ok(payload)));
    let metadata = saved(&mut model).expect("查到的候选写进当前文件");
    assert_eq!(metadata["providerCandidates"], json!([kept, candidate]));
    assert!(!view(&model).looking_up);
}

/// 番剧文件用 Bangumi：编号输入框写它的例子，候选写上来源的名字。
#[test]
fn an_episode_is_completed_from_bangumi() {
    let candidate = json!({ "source": "bangumi", "confidence": "external-id", "fields": {
        "title": "潮声车站", "episodeCount": 12, "airDate": "2026-10-08", "cover": "https://lain.bgm.tv/a.jpg"
    } });
    let metadata = Meta::from([
        ("libraryKind".into(), json!("anime")),
        ("providerCandidates".into(), json!([candidate])),
    ]);
    let model = scene(&[("01.mkv", metadata)], "01.mkv");
    let shown = view(&model);
    assert_eq!(shown.sources, [(BANGUMI.into(), "Bangumi".into())]);
    assert_eq!((shown.example.as_str(), shown.id.as_str()), ("412207", ""));
    let card = &shown.candidates[0];
    assert_eq!(card.title, "潮声车站");
    assert_eq!(
        fills(card),
        [
            text("标题", "潮声车站"),
            text("放送日期", "2026-10-08"),
            text("总集数", "12"),
        ]
    );
    assert_eq!(card.source, "Bangumi");
    assert_eq!(card.cover_url.as_deref(), Some("https://lain.bgm.tv/a.jpg"));
    assert!(card.skipped.is_empty());
}

/// 答复回来时已经换了文件：丢掉，不写到正在看的别的文件上。
#[test]
fn a_lookup_for_a_file_left_behind_is_dropped() {
    let files = [("a.mp3", numbered()), ("b.mp3", audio(None, &[]))];
    let mut model = scene(&files, "a.mp3");
    send(&mut model, CompletionMessage::Lookup);
    open(&mut model, &files, "b.mp3");
    let payload = json!({ "candidate": { "source": "dlsite", "fields": { "workTitle": "夜曲" } } });
    send(&mut model, finished("a.mp3", Ok(payload)));
    assert!(saved(&mut model).is_none(), "不写 b.mp3");
    assert!(view(&model).candidates.is_empty());
    assert!(model.completion.lookups.is_empty(), "a.mp3 的查询已经结束");
}

/// 没填编号、插件报错、结果里没有字段，原因都写在编号下面，不存空候选。
#[test]
fn a_failed_lookup_says_why() {
    let mut blank = scene(&[("voice.mp3", audio(None, &[]))], "voice.mp3");
    send(&mut blank, CompletionMessage::Lookup);
    assert!(calls(&mut blank).is_empty());
    assert_eq!(view(&blank).error, "先填编号，例如 RJ123456");

    let mut model = scene(&[("voice.mp3", numbered())], "voice.mp3");
    for (result, error) in [
        (Err("HTTP 404".to_string()), "没查成：HTTP 404"),
        (
            Ok(json!({ "candidate": { "source": "dlsite", "fields": {} } })),
            "抓取结果没有可读取字段",
        ),
    ] {
        send(&mut model, CompletionMessage::Lookup);
        send(&mut model, finished("voice.mp3", result));
        assert_eq!(view(&model).error, error);
        assert!(!view(&model).looking_up);
    }
    assert!(saved(&mut model).is_none());
}

/// 「写入」按原始 JSON 类型写：声优还是数组，价格和评分还是数字，布尔还是布尔；注释和收听状态受保护，不写。
#[test]
fn applying_a_candidate_keeps_json_types() {
    let stored = [("providerCandidates", json!([dlsite_candidate()]))];
    let mut model = scene(&[("voice.mp3", audio(None, &stored))], "voice.mp3");
    assert_eq!(
        view(&model).candidates[0].skipped,
        ["comment", "listeningStatus"]
    );
    send(&mut model, CompletionMessage::Apply(0));
    let mut expected = dlsite_candidate()["fields"].clone();
    let fields = expected.as_object_mut().expect("对象");
    fields.remove("comment");
    fields.remove("listeningStatus");
    assert_eq!(json!(saved(&mut model).expect("保存")), expected);
}

/// 导入的候选加在已有的后面，存好以后收起导入框；换到别的文件它不出现。
#[test]
fn an_import_is_added_to_its_own_file() {
    let stored = [("providerCandidates", json!([dlsite_candidate()]))];
    let files = [("a.mp3", audio(None, &stored)), ("b.mp3", audio(None, &[]))];
    let mut model = scene(&files, "a.mp3");
    send(&mut model, CompletionMessage::ToggleImport);
    for (draft, error) in [
        ("", "候选 JSON 为空"),
        ("{", "候选 JSON 格式不正确"),
        ("[1]", "候选 JSON 必须是对象"),
        (r#"{"source":"x"}"#, "候选 JSON 没有可读取字段"),
    ] {
        send(&mut model, CompletionMessage::SetImportDraft(draft.into()));
        send(&mut model, CompletionMessage::Import);
        assert_eq!(view(&model).error, error, "{draft}");
        assert!(view(&model).import_open && saved(&mut model).is_none());
    }
    let draft = r#"{"circle":"手填的社团"}"#;
    send(&mut model, CompletionMessage::SetImportDraft(draft.into()));
    send(&mut model, CompletionMessage::Import);
    assert_eq!(
        saved(&mut model).expect("保存")["providerCandidates"],
        json!([dlsite_candidate(), { "source": "manual", "confidence": "manual", "fields": { "circle": "手填的社团" } }])
    );
    let shown = view(&model);
    assert!(!shown.import_open && shown.import_draft.is_empty() && shown.error.is_empty());
    open(&mut model, &files, "b.mp3");
    assert!(view(&model).shown && view(&model).candidates.is_empty());
}

/// 卡片列能写的字段和跳过的键；没有内容的值（null、空白、空数组）既不写也不列，免得清掉文件上已有的值。
#[test]
fn cards_skip_empty_values_and_list_skipped_keys() {
    let candidate = json!({ "source": " ", "fields": { "circle": "社团", "series": null, "workTitle": "  ", "voiceActors": [], "rating": 5, "unknown": 1 } });
    let stored = [("providerCandidates", json!([candidate]))];
    let mut model = scene(&[("voice.mp3", audio(None, &stored))], "voice.mp3");
    let shown = view(&model);
    assert_eq!(shown.candidates.len(), 1);
    let card = &shown.candidates[0];
    assert_eq!(card.title, "候选");
    assert_eq!(card.source, "provider");
    assert_eq!(fills(card), [text("社团", "社团")]);
    assert_eq!(card.skipped, ["rating", "unknown"]);
    send(&mut model, CompletionMessage::Apply(0));
    assert_eq!(
        json!(saved(&mut model).expect("写入")),
        json!({ "circle": "社团" })
    );
}

/// 有没处理的版本冲突时候选锁住，不写入（写进去也会被「采用服务器版本」冲掉）。
#[test]
fn candidates_are_locked_while_a_conflict_waits() {
    let stored = [("providerCandidates", json!([dlsite_candidate()]))];
    let files = [("voice.mp3", audio(None, &stored))];
    let mut model = scene(&files, "voice.mp3");
    let comment = InspectMessage::SetComment("本地".into());
    model.reduce(ShellMessage::Inspect(comment));
    model.reduce(ShellMessage::Inspect(InspectMessage::SaveMetadata));
    model.inspect.take_effects();
    let elsewhere = [stored[0].clone(), ("comment", json!("别处写的"))];
    let server = detail("voice.mp3", &audio(None, &elsewhere), 3);
    model.reduce(ShellMessage::Inspect(InspectMessage::MetadataSaved(Ok((
        "conflict".into(),
        server,
    )))));
    assert!(view(&model).locked);
    send(&mut model, CompletionMessage::Apply(0));
    assert!(saved(&mut model).is_none());
}

/// 导入框和手填的编号属于当时的文件，不会拿去查别的文件；选的来源留着。
#[test]
fn the_form_belongs_to_the_file() {
    let other = audio(None, &[("rjCode", json!("RJ07654321"))]);
    let files = [("a.mp3", numbered()), ("b.mp3", other)];
    let mut model = scene(&files, "a.mp3");
    for message in [
        CompletionMessage::ToggleImport,
        CompletionMessage::SetId("RJ99999999".into()),
        CompletionMessage::SetSource(ASMR_ONE.into()),
        CompletionMessage::SetImportDraft("{".into()),
        CompletionMessage::Import,
    ] {
        send(&mut model, message);
    }
    open(&mut model, &files, "b.mp3");
    let shown = view(&model);
    assert!(!shown.import_open && shown.error.is_empty() && shown.import_draft.is_empty());
    assert_eq!(shown.source, ASMR_ONE);
    send(&mut model, CompletionMessage::Lookup);
    let sent = calls(&mut model);
    assert_eq!(sent[0].0, ASMR_ONE);
    assert_eq!(sent[0].2, json!({ "id": "RJ07654321" }));

    // 换到另一个资源库里路径一样的文件，也从头填。
    send(&mut model, CompletionMessage::SetId("RJ1".into()));
    assert_eq!(view(&model).id, "RJ1");
    model.workspace.active_repo_id = Some("另一个".into());
    assert_eq!(view(&model).id, "RJ07654321");
}

/// 候选对象的三种写法（`fields`、`metadata`、平铺）都读得出；插件结果没有 `candidate` 时整个结果就是候选。
#[test]
fn candidate_shapes_follow_the_protocol() {
    for raw in [
        json!({ "fields": { "circle": "社团" } }),
        json!({ "metadata": { "circle": "社团" } }),
        json!({ "circle": "社团", "confidence": "高" }),
    ] {
        let candidate = Candidate::read(&raw).expect("读得出");
        assert_eq!(candidate.fields["circle"], json!("社团"), "{raw}");
        assert!(!candidate.fields.contains_key("confidence"));
    }
    assert!(Candidate::read(&json!("文字")).is_none());
    assert!(Candidate::read(&json!({ "source": "x" })).is_none());
    let flat = Candidate::looked_up(&json!({ "provider": "asmr-one", "workTitle": "夜曲" }))
        .expect("平铺的结果");
    assert_eq!((flat.source.as_str(), flat.confidence), ("asmr-one", None));
}

/// 单击选中，详情还没回来。
fn click_card(path: &str, metadata: &Meta) -> ShellViewModel {
    let mut model = ShellViewModel::for_page(ShellPage::FileList);
    model.files.rows = vec![row(path, metadata)].into();
    model.reduce(ShellMessage::Files(FilesMessage::ActivateRow(path.into())));
    model
}

/// 候选读列表条目盖上对得上编号的素材详情，详情卡和预览页一样；没保存的补丁不进卡片，正在输入时详情到达不冲掉表单。
/// 详情没带的键留着列表上的，两边都没有的不编造。
#[test]
fn candidates_follow_the_detail_overlay_not_the_draft() {
    let path = "voice.mp3";
    let with = |id: &str, candidates: Value| {
        audio(
            None,
            &[("rjCode", json!(id)), ("providerCandidates", candidates)],
        )
    };
    let one = |source: &str| json!([{ "source": source, "fields": { "circle": "社团" } }]);
    let shown = |model: &ShellViewModel| {
        let view = view(model);
        let source = |card: &CandidateCard| card.source.clone();
        (
            view.id,
            view.candidates.iter().map(source).collect::<Vec<_>>(),
        )
    };
    let arrive = |model: &mut ShellViewModel, metadata: &Meta| {
        model.reduce(ShellMessage::AssetDetailLoaded(Ok(detail(
            path, metadata, 2,
        ))));
    };
    let list = with("RJ11111111", one("list"));
    let typed = r#"{"circle":"手填"}"#;
    let mut model = click_card(path, &list);
    send(&mut model, CompletionMessage::SetId("正在输入".into()));
    send(&mut model, CompletionMessage::SetImportDraft(typed.into()));
    arrive(&mut model, &with("RJ22222222", one("detail")));
    assert_eq!(shown(&model), ("正在输入".into(), vec!["detail".into()]));
    assert_eq!(view(&model).import_draft, typed);
    let patch = BTreeMap::from([("providerCandidates".into(), one("draft"))]);
    let patched = model.inspect.apply_metadata_patch(path, patch);
    assert!(patched.is_ok(), "补丁应写进草稿：{patched:?}");
    assert_eq!(shown(&model), ("正在输入".into(), vec!["detail".into()]));

    let mut kept = click_card(path, &list);
    arrive(&mut kept, &audio(None, &[("rjCode", json!("RJ22222222"))]));
    assert_eq!(shown(&kept), ("RJ22222222".into(), vec!["list".into()]));

    let mut cleared = click_card(path, &list);
    arrive(&mut cleared, &with("RJ11111111", json!([])));
    assert!(shown(&cleared).1.is_empty(), "详情给了空数组就不留列表上的");

    let mut mismatched = click_card(path, &list);
    let mut wrong = detail(path, &with("RJ22222222", one("detail")), 2);
    wrong.summary.asset_id = "other-asset".into();
    mismatched.reduce(ShellMessage::AssetDetailLoaded(Ok(wrong)));
    assert_eq!(
        shown(&mismatched),
        ("RJ11111111".into(), vec!["list".into()])
    );

    let mut preview = scene(&[(path, list)], path);
    arrive(&mut preview, &with("RJ22222222", one("detail")));
    assert_eq!(
        shown(&preview),
        ("RJ22222222".into(), vec!["detail".into()])
    );
}

/// 普通文件：有启用的解析器认得扩展名才给「读取文件信息」，存着的候选能写入；字段都写上以后写「已写入」。
/// 没有可补的文件从组里拿出来以后，说明和撤销也看得见，「补全信息」照旧不出现。
#[test]
fn a_plain_file_shows_that_it_left_its_group() {
    let group = json!({ "id": "g1", "title": "夏日" });
    let metadata = Meta::from([("manualGroup".to_string(), group)]);
    let mut model = scene(&[("notes.txt", metadata)], "notes.txt");
    model.files.selected = vec!["notes.txt".into()];
    assert!(!view(&model).shown && view(&model).read_note.is_empty());
    let send = |model: &mut ShellViewModel, message| {
        model.reduce(ShellMessage::Files(FilesMessage::Batch(message)));
    };
    send(&mut model, BatchMessage::ToggleGroup);
    let asset_id = model.inspect.current_asset_id().expect("素材").to_string();
    send(
        &mut model,
        BatchMessage::Finished {
            repo_id: REPO.into(),
            result: Ok(BatchOutcome {
                operation_id: Some("op-1".into()),
                changed: vec![asset_id],
                failures: Vec::new(),
            }),
        },
    );
    let shown = view(&model);
    assert_eq!(shown.read_note, "1 个文件离开了这一组");
    assert!(shown.can_undo && !shown.shown);
    // 页面放得下，「撤销这次修改」真的能点到。
    let mut harness = ShellHarness::mount_at(model, 1440.0, 1300.0);
    harness.click_label("撤销这次修改");
}

#[test]
fn plain_files_read_and_apply_parser_candidates() {
    let parser = "momobako.parser.audio";
    let mut model = scene(&[("song.mp3", Meta::new())], "song.mp3");
    set_enabled(&mut model, parser, false);
    assert!(!view(&model).shown, "没有解析器也没有候选，整块不出现");
    set_enabled(&mut model, parser, true);
    let shown = view(&model);
    assert!(shown.shown && shown.can_read && shown.sources.is_empty());

    let read = FilesMessage::Batch(BatchMessage::ReadCurrent);
    model.reduce(ShellMessage::Files(read));
    let effects = model.files.take_effects();
    assert!(
        matches!(
            effects.as_slice(),
            [FilesEffect::BatchMetadata { asset_ids, change: BatchChange::ReadCandidates, .. }]
                if asset_ids.len() == 1
        ),
        "{effects:?}"
    );
    assert_eq!(view(&model).read_note, "正在读取 1 个文件");

    let candidate = json!({ "source": "音频标签", "fields": { "album": "专辑", "year": 2020 } });
    let mut metadata = Meta::from([("providerCandidates".into(), json!([candidate]))]);
    let applied = |metadata: &Meta| {
        view(&scene(&[("song.mp3", metadata.clone())], "song.mp3")).candidates[0].applied()
    };
    assert!(!applied(&metadata));
    metadata.insert("album".into(), json!("专辑"));
    metadata.insert("year".into(), json!(2020));
    assert!(applied(&metadata));
}
