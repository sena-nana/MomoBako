//! 候选卡片的勾选：空着的直接补，已有的勾了才换；动到分组字段时写进整组，能一起撤销。

use std::collections::BTreeMap;

use serde_json::json;

use super::super::CardPick;
use super::*;
use crate::backend::services::repository::{AssetGroup, AssetGroupMember, AssetGroupMembers};
use crate::shell::group_list::{GroupMessage, GroupTarget, group_message};
use crate::shell::preview_fixture::asset_id;
use crate::shell::view_harness::ShellHarness;
use crate::shell::{BatchOutcome, InspectEffect};

const FILE: &str = "雾港列车 - 04.mkv";

/// 第四集：系列标题是英文名，候选给中文名、另一个放送日期和总集数。
fn episode() -> Meta {
    let candidate = json!({ "source": "bangumi", "fields": {
        "title": "雾港列车", "airDate": "2026-10-08", "episodeCount": 12
    } });
    Meta::from([
        ("libraryKind".into(), json!("anime")),
        ("title".into(), json!("Mist Harbor Express")),
        ("airDate".into(), json!("2026-10-29")),
        ("providerCandidates".into(), json!([candidate])),
    ])
}

fn pick(model: &ShellViewModel) -> CardPick {
    view(model).picks[&0].clone()
}

fn tick(model: &mut ShellViewModel, key: &str, on: bool) {
    let key = key.into();
    send(model, CompletionMessage::SetReplace { index: 0, key, on });
}

/// 答复同组成员的读取：`others` 是别的成员的素材编号，最后一个是在线条目。
fn answer(model: &mut ShellViewModel, others: &[&str]) {
    let (seq, target) = model.group_list.take_requests().pop().expect("读过同组");
    let count = others.len() + 1;
    let ids = std::iter::once(target.asset_id.as_str()).chain(others.iter().copied());
    let members = ids
        .map(|id| AssetGroupMember {
            note: Vec::new(),
            modified_at: String::new(),
            asset_id: id.into(),
            path: id.into(),
            title: id.into(),
            extension: id.rsplit_once('.').map_or("mkv", |(_, end)| end).into(),
            number: None,
            unit: None,
            duration_ms: None,
            thumbnail_path: None,
            is_virtual: id == "online",
            size_bytes: 0,
            progress: None,
        })
        .collect();
    let group = AssetGroup {
        noun: None,
        key: "k".into(),
        label: "系列".into(),
        title: "Mist Harbor Express".into(),
        subtitle: None,
        count,
        position: 1,
        unit: Some("集".into()),
        missing: Vec::new(),
    };
    model.reduce(group_message(GroupMessage::Loaded {
        seq,
        target: GroupTarget { ..target },
        result: Ok((count > 1).then_some(AssetGroupMembers { group, members })),
    }));
}

/// 发出去的整组写入。
fn written(model: &mut ShellViewModel) -> Option<BTreeMap<String, Meta>> {
    let effects = model.files.take_effects().into_iter();
    effects
        .filter_map(|effect| match effect {
            FilesEffect::BatchMetadata {
                change: BatchChange::Fields(patches),
                ..
            } => Some(patches),
            _ => None,
        })
        .next()
}

/// 批量写入或撤销的结果：改成了的素材和失败的原因。
fn finish(undo: bool, ids: &[&str], failures: &[&str]) -> ShellMessage {
    ShellMessage::Files(FilesMessage::Batch(BatchMessage::Finished {
        repo_id: REPO.into(),
        undo,
        result: Ok(BatchOutcome {
            changes: ids.iter().map(|id| (id.to_string(), "r".into())).collect(),
            failures: failures.iter().map(|text| text.to_string()).collect(),
        }),
    }))
}

/// 当前文件重读回来，带着新的版本号。
fn reloaded(model: &mut ShellViewModel, version: i64) {
    let detail = detail(FILE, &episode(), version);
    model.reduce(ShellMessage::RefreshAssetLoaded(Ok(detail)));
}

/// 编辑器发出去的保存：带的版本号和元数据。
fn sent(model: &mut ShellViewModel) -> Option<(i64, Meta)> {
    let effects = model.inspect.take_effects().into_iter();
    effects
        .filter_map(|effect| match effect {
            InspectEffect::SaveMetadata {
                expected_version,
                metadata,
                ..
            } => Some((expected_version, metadata)),
            _ => None,
        })
        .next()
}

fn comment(model: &mut ShellViewModel, text: &str) {
    model.reduce(ShellMessage::Inspect(InspectMessage::SetComment(
        text.into(),
    )));
}

/// 勾上标题、读到同组两集，写进整个系列。
fn writing() -> ShellViewModel {
    let mut model = scene(&[(FILE, episode())], FILE);
    tick(&mut model, "title", true);
    answer(&mut model, &["ep-1", "ep-2"]);
    send(&mut model, CompletionMessage::Apply(0));
    assert!(written(&mut model).is_some());
    model
}

/// 已经有值的默认不勾，写入只补空着的；勾了的才替换，按钮写几项。取消勾选就不换。
#[test]
fn only_ticked_fields_replace_what_is_there() {
    let mut model = scene(&[(FILE, episode())], FILE);
    answer(&mut model, &[]);
    let card = view(&model).candidates[0].clone();
    assert_eq!(fills(&card), [text("总集数", "12")]);
    let swaps: Vec<_> = card
        .swaps
        .iter()
        .map(|row| (row.label.as_str(), row.old.as_str(), row.new.as_str()))
        .collect();
    assert_eq!(
        swaps,
        [
            ("标题", "Mist Harbor Express", "雾港列车"),
            ("放送日期", "2026-10-29", "2026-10-08")
        ]
    );
    assert_eq!(pick(&model).count, 1);
    tick(&mut model, "airDate", true);
    tick(&mut model, "title", true);
    tick(&mut model, "title", false);
    assert_eq!(pick(&model).count, 2);
    assert_eq!(view(&model).candidates[0], card, "勾选不重建卡片");
    send(&mut model, CompletionMessage::Apply(0));
    assert_eq!(
        json!(saved(&mut model).expect("写当前文件")),
        json!({ "airDate": "2026-10-08", "episodeCount": 12 })
    );
    assert!(written(&mut model).is_none(), "没动分组字段");
}

/// 标题还是入库时的文件名时算空着，直接补；写出来一样的值不列。
#[test]
fn a_seeded_title_is_empty_and_equal_text_is_not_a_change() {
    let mut metadata = episode();
    metadata.insert("title".into(), json!("雾港列车 - 04"));
    metadata.insert("airDate".into(), json!("2026-10-08"));
    metadata.insert("episodeCount".into(), json!("12"));
    let mut model = scene(&[(FILE, metadata)], FILE);
    answer(&mut model, &[]);
    let card = &view(&model).candidates[0];
    assert_eq!(fills(card), [text("标题", "雾港列车")]);
    assert!(card.swaps.is_empty());
}

/// 勾了标题：默认写进整个系列，别的集只写标题；在线条目不写，说明它会留下。写完能一起撤销。
#[test]
fn a_grouping_field_goes_to_the_whole_group() {
    let mut model = scene(&[(FILE, episode())], FILE);
    assert!(!pick(&model).waiting, "没勾分组字段，不用等同组");
    tick(&mut model, "title", true);
    assert!(pick(&model).waiting, "不知道同组有谁时先不写");
    send(&mut model, CompletionMessage::Apply(0));
    assert!(saved(&mut model).is_none() && written(&mut model).is_none());

    answer(&mut model, &["ep-1", "ep-2", "online"]);
    let group = pick(&model).group.expect("写进整组的选择");
    assert_eq!(group.below, "title");
    assert_eq!(group.title, "标题写进整个系列");
    assert_eq!(
        group.note,
        "共 3 集。只改这一集，它会离开现在的系列。另有 1 个在线条目改不了，会留在原来的系列。"
    );
    assert!(group.whole);

    send(&mut model, CompletionMessage::Apply(0));
    assert!(saved(&mut model).is_none(), "整组走批量编辑");
    let patches = written(&mut model).expect("写进整组");
    let title = json!({ "title": "雾港列车" });
    let own = asset_id(FILE);
    assert_eq!(
        json!(patches),
        json!({
            "ep-1": title, "ep-2": title,
            own.clone(): { "title": "雾港列车", "episodeCount": 12 }
        })
    );
    assert!(view(&model).locked, "写着的时候不能再写");
    let ids = ["ep-1", "ep-2", own.as_str()];
    model.reduce(finish(false, &ids, &[]));
    assert!(view(&model).locked, "等新的版本号");
    reloaded(&mut model, 7);
    let shown = view(&model);
    assert_eq!(shown.read_note, "已更新 3 个文件");
    assert!(shown.can_undo);
    model.reduce(ShellMessage::Files(FilesMessage::Batch(BatchMessage::Undo)));
    let undoing = model.files.take_effects();
    assert!(
        undoing
            .iter()
            .any(|effect| matches!(effect, FilesEffect::UndoBatchMetadata { changes, .. } if changes.len() == 3)),
        "{undoing:?}"
    );
    model.reduce(finish(true, &ids, &[]));
    reloaded(&mut model, 8);
    assert_eq!(view(&model).read_note, "已撤销 3 个文件");
    assert!(!view(&model).can_undo);
}

/// 视频页上点一个字段只写这一个：普通字段写当前文件，分组字段写进整组，不管卡片上勾了什么。
#[test]
fn one_field_can_be_written_alone() {
    let one = |key: &str| CompletionMessage::ApplyField {
        index: 0,
        key: key.into(),
    };
    let mut model = scene(&[(FILE, episode())], FILE);
    send(&mut model, one("title"));
    assert!(saved(&mut model).is_none() && written(&mut model).is_none());
    send(&mut model, one("episodeCount"));
    assert_eq!(
        json!(saved(&mut model).expect("写当前文件")),
        json!({ "episodeCount": 12 })
    );

    let mut model = scene(&[(FILE, episode())], FILE);
    answer(&mut model, &["ep-1"]);
    send(&mut model, one("title"));
    let title = json!({ "title": "雾港列车" });
    assert_eq!(
        json!(written(&mut model).expect("写进整组")),
        json!({ "ep-1": title, asset_id(FILE): title })
    );
}

/// 取消「写进整个系列」只写当前文件；没有同组的文件时不出这个选择。
#[test]
fn the_group_can_be_left_out() {
    let mut model = scene(&[(FILE, episode())], FILE);
    tick(&mut model, "title", true);
    answer(&mut model, &["ep-1"]);
    let off = CompletionMessage::SetWhole {
        index: 0,
        on: false,
    };
    send(&mut model, off);
    assert!(!pick(&model).group.expect("选择还在").whole);
    send(&mut model, CompletionMessage::Apply(0));
    assert!(written(&mut model).is_none());
    assert_eq!(
        saved(&mut model).expect("只写这一集")["title"],
        json!("雾港列车")
    );

    let mut alone = scene(&[(FILE, episode())], FILE);
    tick(&mut alone, "title", true);
    answer(&mut alone, &[]);
    let pick = pick(&alone);
    assert!(pick.group.is_none() && !pick.waiting);
}

/// 空着的分组字段补上也会离组，同样写给整组；只是大小写不同时还在同一组，不问。
#[test]
fn filling_a_grouping_field_also_asks_and_case_does_not() {
    let mut metadata = episode();
    let candidate = json!({ "source": "bangumi", "fields": {
        "title": "MIST harbor express", "seasonTitle": "第一季"
    } });
    metadata.insert("providerCandidates".into(), json!([candidate]));
    let mut model = scene(&[(FILE, metadata)], FILE);
    answer(&mut model, &["ep-1"]);
    let group = pick(&model).group.expect("补季名也会离组");
    assert_eq!((group.below.as_str(), group.whole), ("seasonTitle", true));
    tick(&mut model, "title", true);
    assert_eq!(pick(&model).group, Some(group), "只改大小写不算离组");
}

/// 勾选只对这一条候选和这个文件有效：查到新的候选，或者换了文件，都从头来。
#[test]
fn ticks_do_not_move_to_another_candidate_or_file() {
    let files = [(FILE, episode()), ("雾港列车 - 05.mkv", episode())];
    let mut model = scene(&files, FILE);
    tick(&mut model, "airDate", true);
    open(&mut model, &files, "雾港列车 - 05.mkv");
    assert_eq!(pick(&model).count, 1);

    let mut model = scene(&files, FILE);
    tick(&mut model, "airDate", true);
    let mut metadata = episode();
    let other =
        json!({ "source": "bangumi", "fields": { "airDate": "2027-01-01", "episodeCount": 12 } });
    metadata.insert("providerCandidates".into(), json!([other]));
    model.reduce(ShellMessage::AssetDetailLoaded(Ok(detail(
        FILE, &metadata, 2,
    ))));
    assert!(pick(&model).replace.is_empty());
}

/// 右侧详情里也能写进整组：候选会动到分组字段时才读同组，别的文件不读。
#[test]
fn the_detail_card_reads_the_group_only_when_needed() {
    let asks = |metadata: Meta| {
        let mut model = click_card(FILE, &metadata);
        let loaded = detail(FILE, &metadata, 1);
        model.reduce(ShellMessage::AssetDetailLoaded(Ok(loaded)));
        !model.group_list.take_requests().is_empty()
    };
    assert!(asks(episode()));
    let mut plain = episode();
    plain.remove("providerCandidates");
    assert!(!asks(plain));
}

/// 组里还有字幕这些放不了的，也一起写，数目不说成几集。
#[test]
fn companions_are_written_but_not_counted_as_episodes() {
    let mut model = scene(&[(FILE, episode())], FILE);
    tick(&mut model, "title", true);
    answer(&mut model, &["ep-1", "ep-1.ass"]);
    let note = pick(&model).group.expect("写进整组的选择").note;
    assert!(note.starts_with("共 3 个文件。只改这一集"), "{note}");
    send(&mut model, CompletionMessage::Apply(0));
    let patches = written(&mut model).expect("写进整组");
    assert!(patches.contains_key("ep-1.ass"));
}

/// 真的点勾选框：卡片不重建、焦点还在框上，「写进整个系列」跟着出现和收起，按钮上的数目跟着变。
#[test]
fn clicking_a_tick_keeps_the_card_and_its_focus() {
    let (_, mut model) = crate::shell::acceptance_gap_models()
        .into_iter()
        .find(|(name, _)| *name == "live-anime")
        .expect("场景");
    // 视频页把唯一的候选写在字段旁边；插件画预览时仍是卡片。
    crate::shell::preview_fixture::drawn_by_plugin(&mut model);
    let mut harness = ShellHarness::mount_at(model, 1440.0, 1300.0);
    let shown = |harness: &ShellHarness| {
        (
            harness.find("写入 1 项").is_some(),
            harness.find("写入 2 项").is_some(),
            harness.find("标题写进整个系列").is_some(),
        )
    };
    let tick = harness.node("替换标题");
    assert_eq!(shown(&harness), (true, false, false));
    let (x, y) = {
        let world = harness.document().context().world();
        let place = world.layout_box(tick).expect("排版");
        (place.x + 8.0, place.y + place.height / 2.0)
    };
    for on in [true, false] {
        let messages = harness.click_messages(x, y);
        harness.settle(messages);
        harness.frame();
        assert_eq!(shown(&harness), (!on, on, on));
        assert_eq!(harness.node("替换标题"), tick, "还是同一个勾选框");
    }
    harness.focus(tick);
    let messages = harness.key_messages(" ");
    harness.settle(messages);
    harness.frame();
    assert_eq!(shown(&harness), (false, true, true));
    assert_eq!(harness.focused(), Some(tick));
}

/// 没读成同组的文件：不当成不成组，不写，点「写入」重读，读到了才能写进整组。
#[test]
fn a_failed_group_read_blocks_the_write_and_reads_again() {
    let mut model = scene(&[(FILE, episode())], FILE);
    tick(&mut model, "title", true);
    let (seq, target) = model.group_list.take_requests().pop().expect("读过同组");
    model.reduce(group_message(GroupMessage::Loaded {
        seq,
        target,
        result: Err("库正忙".into()),
    }));
    assert!(pick(&model).unread);
    send(&mut model, CompletionMessage::Apply(0));
    assert!(saved(&mut model).is_none() && written(&mut model).is_none());
    assert!(view(&model).error.contains("没读到同组"));
    answer(&mut model, &["ep-1"]);
    send(&mut model, CompletionMessage::Apply(0));
    assert!(written(&mut model).is_some());
    assert!(view(&model).error.is_empty());
}

/// 写整组的时候编辑器停住，读回新的版本号才放开，之后的保存带新版本号。文件不在当前列表里也一样。
#[test]
fn the_editor_waits_for_the_new_version() {
    let mut model = writing();
    model.files.rows.clear();
    assert!(!model.inspect.can_edit());
    // 写着的时候查到的候选先放进草稿。
    let patch = Meta::from([("year".into(), json!(2026))]);
    let kept = model.inspect.apply_metadata_patch(&asset_id(FILE), patch);
    assert!(kept.is_ok() && sent(&mut model).is_none());
    model.reduce(finish(false, &["ep-1", "ep-2", &asset_id(FILE)], &[]));
    assert!(!model.inspect.can_edit(), "还没读回新的版本号");
    reloaded(&mut model, 9);
    let (version, metadata) = sent(&mut model).expect("接着保存");
    assert_eq!(version, 9);
    assert_eq!(json!(metadata), json!({ "year": 2026 }));
}

/// 没写完就切到同组的另一集：它也在这一批里，同样等新的版本号；读回以后能编辑，切回去也能。
#[test]
fn switching_inside_the_group_does_not_get_stuck() {
    let other = "雾港列车 - 05.mkv";
    let files = [(FILE, episode()), (other, episode())];
    let mut model = scene(&files, FILE);
    tick(&mut model, "title", true);
    let ids = [asset_id(FILE), asset_id(other)];
    answer(&mut model, &[&ids[1]]);
    send(&mut model, CompletionMessage::Apply(0));
    open(&mut model, &files, other);
    assert!(!model.inspect.can_edit());
    model.reduce(finish(false, &[&ids[0], &ids[1]], &[]));
    let fresh = ShellMessage::RefreshAssetLoaded(Ok(detail(other, &episode(), 5)));
    model.reduce(fresh);
    assert!(model.inspect.can_edit());
    model.inspect.take_effects();
    comment(&mut model, "第五集");
    model.reduce(ShellMessage::Inspect(InspectMessage::SaveMetadata));
    assert_eq!(sent(&mut model).expect("能保存").0, 5);
    model.reduce(ShellMessage::Inspect(InspectMessage::MetadataSaved(Ok((
        "success".into(),
        detail(other, &episode(), 6),
    )))));
    open(&mut model, &files, FILE);
    assert!(model.inspect.can_edit());
}

/// 等重读的时候换了资源库，就放开编辑器；重读失败两次，停到重新打开这个文件。
#[test]
fn the_editor_is_released_when_the_reload_never_comes() {
    let own = asset_id(FILE);
    let done = || finish(false, &["ep-1", &own], &[]);
    let mut moved = writing();
    moved.reduce(done());
    moved.workspace.active_repo_id = Some("别的库".into());
    reloaded(&mut moved, 2);
    assert!(moved.inspect.can_edit());

    let mut failed = writing();
    failed.reduce(done());
    failed.inspect.take_effects();
    let error = || ShellMessage::RefreshAssetLoaded(Err("库正忙".into()));
    failed.reduce(error());
    let again = failed.inspect.take_effects();
    assert!(
        matches!(again.as_slice(), [InspectEffect::ReloadAsset { asset_id, .. }] if *asset_id == own),
        "再读一次：{again:?}"
    );
    assert!(!failed.inspect.can_edit());
    failed.reduce(error());
    assert!(!failed.inspect.can_edit(), "不拿旧版本号保存");
    let reason = failed.status.failure().expect("状态区说明原因");
    assert!(reason.message.contains("没读回最新的信息"));
    // 这时加的标签不收，留在输入框里。
    let tag = FilesMessage::SubmitTagDraft("海边".into());
    failed.reduce(ShellMessage::Files(tag));
    assert!(!failed.inspect.dirty());
    failed.reduce(ShellMessage::AssetDetailLoaded(Ok(detail(
        FILE,
        &episode(),
        9,
    ))));
    assert!(failed.inspect.can_edit());
    comment(&mut failed, "重新打开以后");
    failed.reduce(ShellMessage::Inspect(InspectMessage::SaveMetadata));
    assert_eq!(sent(&mut failed).expect("能保存").0, 9);
}

/// 还有没存好的改动时不撤销整组：先存会让这一集撤不回来，整组就拆开了。
#[test]
fn undo_waits_for_unsaved_edits() {
    let mut model = writing();
    model.reduce(finish(false, &["ep-1", "ep-2", &asset_id(FILE)], &[]));
    reloaded(&mut model, 2);
    comment(&mut model, "没存的");
    model.files.take_effects();
    model.reduce(ShellMessage::Files(FilesMessage::Batch(BatchMessage::Undo)));
    assert!(model.files.take_effects().is_empty());
    assert!(view(&model).read_note.contains("还没存好"));
    assert!(view(&model).can_undo, "存好以后还能撤");
}

/// 有的文件没写成或没撤成时说清楚它们会分在另一组；没撤成的留着，能再撤一次。
#[test]
fn a_partial_group_change_says_so_and_can_be_finished() {
    let own = asset_id(FILE);
    let mut model = writing();
    model.reduce(finish(false, &["ep-1", &own], &["磁盘只读"]));
    reloaded(&mut model, 2);
    let note = view(&model).read_note;
    assert!(
        note.contains("1 个失败") && note.contains("分在另一组"),
        "{note}"
    );
    let undo = || ShellMessage::Files(FilesMessage::Batch(BatchMessage::Undo));
    model.reduce(undo());
    model.reduce(finish(true, &[&own], &["之后又改过"]));
    reloaded(&mut model, 3);
    assert!(view(&model).can_undo);
    model.files.take_effects();
    model.reduce(undo());
    let effects = model.files.take_effects();
    let [FilesEffect::UndoBatchMetadata { changes, .. }] = effects.as_slice() else {
        panic!("再撤一次：{effects:?}");
    };
    assert_eq!(changes[0].0, "ep-1");
    assert_eq!(changes.len(), 1);
    assert!(model.inspect.can_edit(), "这一集不在里面，编辑器不用停住");
}

/// 勾了以后旧值变了：勾选作废，不换掉用户没看过的值。
#[test]
fn a_tick_only_covers_the_value_it_was_made_for() {
    let mut model = scene(&[(FILE, episode())], FILE);
    tick(&mut model, "airDate", true);
    let mut metadata = episode();
    metadata.insert("airDate".into(), json!("2026-11-01"));
    model.reduce(ShellMessage::AssetDetailLoaded(Ok(detail(
        FILE, &metadata, 2,
    ))));
    assert_eq!(pick(&model).count, 1);
}
