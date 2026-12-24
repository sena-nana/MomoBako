//! 采纳会让文件离开现在的专辑时：问写进整组还是只写这个文件，能一起撤销；没读到同组就先不写。

use super::*;
use crate::shell::group_list::GroupMessage;
use crate::shell::view_harness::ShellHarness;

const SONG: &str = "夜航.flac";

/// 发出去的整组写入。
fn written(model: &mut ShellViewModel) -> Option<BTreeMap<String, BTreeMap<String, Value>>> {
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

fn ready() -> ShellViewModel {
    let mut model = scene("lookup-group");
    model.inspect.take_effects();
    model.files.take_effects();
    model
}

/// 当前文件照原样重读回来，编辑器放开。
fn reload(model: &mut ShellViewModel) {
    let row = model.files.rows.iter().find(|row| row.path == SONG);
    let mut row = row.expect("这首歌").clone();
    row.metadata = crate::shell::completion::metadata(model);
    let detail = crate::shell::acceptance::asset_detail(&row);
    model.reduce(ShellMessage::RefreshAssetLoaded(Ok(detail)));
}

fn whole(on: bool) -> LookupMessage {
    LookupMessage::SetWhole {
        plugin_id: PLUGIN.into(),
        index: 0,
        on,
    }
}

fn finished(model: &mut ShellViewModel, undo: bool, ids: &[String]) {
    model.reduce(ShellMessage::Files(FilesMessage::Batch(
        BatchMessage::Finished {
            repo_id: model.workspace.active_repo_id.clone().expect("资源库"),
            undo,
            result: Ok(BatchOutcome {
                changes: ids.iter().map(|id| (id.clone(), "r".into())).collect(),
                failures: Vec::new(),
            }),
        },
    )));
}

/// 分组字段默认写给整个专辑，其余字段和用完的候选只写这个文件；结果写在这一块，能一起撤销。
#[test]
fn adopting_all_writes_the_grouping_fields_to_the_whole_album() {
    let mut model = ready();
    let result = entry(&model).results.remove(0);
    let group = result.group.expect("问写不写进整组");
    assert_eq!(group.below, "albumArtist");
    assert_eq!(group.title, "专辑、专辑艺术家写进整个专辑");
    assert_eq!(
        group.note,
        "共 12 个文件。只改这个文件，它会离开现在的专辑。"
    );
    assert!(group.asks && !result.waiting);

    send(&mut model, adopt_message(0, None));
    assert!(model.inspect.take_effects().is_empty(), "整组走批量编辑");
    let patches = written(&mut model).expect("写进整组");
    assert_eq!(patches.len(), 12);
    let shared = json!({ "album": "夜航集（十周年版）", "albumArtist": "林间乐队" });
    assert_eq!(json!(patches["01.flac"]), shared);
    let tags = json!([{ "source": "音频标签", "fields": { "genre": "民谣" } }]);
    assert_eq!(
        json!(patches[SONG]),
        json!({
            "album": "夜航集（十周年版）", "albumArtist": "林间乐队",
            "year": 2019, "trackNumber": 3, "providerCandidates": tags
        })
    );
    assert!(LookupView::project(&model).locked, "写着的时候不能再采纳");

    let ids = patches.into_keys().collect::<Vec<_>>();
    finished(&mut model, false, &ids);
    let note = LookupView::project(&model).note;
    assert_eq!(
        (note.text.as_str(), note.can_undo),
        ("已更新 12 个文件", true)
    );
    model.files.take_effects();
    send(&mut model, LookupMessage::UndoAdopt);
    let undoing = model.files.take_effects();
    assert!(
        matches!(undoing.as_slice(), [FilesEffect::UndoBatchMetadata { changes, .. }] if changes.len() == 12),
        "{undoing:?}"
    );
    finished(&mut model, true, &ids);
    let note = LookupView::project(&model).note;
    assert_eq!(
        (note.text.as_str(), note.can_undo),
        ("已撤销 12 个文件", false)
    );
}

/// 单个「采纳」也照这个选择；没动分组字段的只写这个文件。
#[test]
fn adopting_one_field_follows_the_same_choice() {
    let mut model = ready();
    send(&mut model, adopt_message(0, Some("album")));
    let patches = written(&mut model).expect("写进整组");
    let album = json!({ "album": "夜航集（十周年版）" });
    assert!(patches.len() == 12 && patches.values().all(|patch| json!(patch) == album));

    let mut model = ready();
    send(&mut model, adopt_message(0, Some("year")));
    assert_eq!(json!(saved(&mut model)), json!({ "year": 2019 }));
    assert!(written(&mut model).is_none());
}

/// 取消勾选只写这个文件；另一个结果和重查以后的选择从头来。
#[test]
fn the_album_can_be_left_out() {
    let mut model = ready();
    send(&mut model, whole(false));
    let shown = LookupView::project(&model);
    assert!(shown.alone.contains(&(PLUGIN.to_string(), 0)));
    assert_eq!(
        shown.entries,
        LookupView::project(&ready()).entries,
        "勾选不重建"
    );
    send(&mut model, adopt_message(0, None));
    assert!(written(&mut model).is_none());
    let patch = saved(&mut model);
    assert_eq!(patch["album"], json!("夜航集（十周年版）"));
    assert!(patch.contains_key("providerCandidates"));

    let mut model = ready();
    send(&mut model, whole(false));
    send(&mut model, whole(true));
    assert!(LookupView::project(&model).alone.is_empty());
    send(&mut model, whole(false));
    send(&mut model, start(true));
    assert!(model.lookup.alone.is_empty(), "重查以后从头来");
}

/// 没读到同组的文件：动分组字段的先不写，点了就重读；别的字段照常。
#[test]
fn an_unread_album_blocks_only_the_grouping_fields() {
    let unread = || {
        let mut model = scene("lookup-group-unread");
        model.inspect.take_effects();
        model.files.take_effects();
        model
    };
    let mut model = unread();
    let group = entry(&model).results.remove(0).group.expect("写明没读到");
    assert_eq!(group.title, "没读到同一专辑的文件");
    assert!(!group.asks);
    for key in [None, Some("album")] {
        let mut model = unread();
        send(&mut model, adopt_message(0, key));
        assert!(model.inspect.take_effects().is_empty() && written(&mut model).is_none());
        assert_eq!(model.group_list.take_requests().len(), 1, "重读");
        let result = entry(&model).results.remove(0);
        assert!(result.waiting && result.group.is_none());
        let waiting = result.rows.iter().filter(|row| row.waiting);
        let waiting = waiting.map(|row| row.key.as_str()).collect::<Vec<_>>();
        assert_eq!(waiting, ["album", "albumArtist"]);
    }
    send(&mut model, adopt_message(0, Some("year")));
    assert_eq!(json!(saved(&mut model)), json!({ "year": 2019 }));
}

/// 采纳别的字段不动「只写这个文件」的选择。
#[test]
fn the_choice_survives_adopting_another_field() {
    let mut model = ready();
    send(&mut model, whole(false));
    send(&mut model, adopt_message(0, Some("year")));
    assert_eq!(LookupView::project(&model).alone.len(), 1);
}

/// 写完整组又单独采纳或重查：这个文件撤不回去了，只撤别的会拆开专辑，所以不再给撤销。
#[test]
fn a_later_change_retires_the_undo() {
    for again in [adopt_message(0, Some("year")), start(true)] {
        let mut model = ready();
        send(&mut model, adopt_message(0, Some("album")));
        let patches = written(&mut model).expect("写进整组");
        finished(&mut model, false, &patches.into_keys().collect::<Vec<_>>());
        assert!(LookupView::project(&model).note.can_undo);
        reload(&mut model);
        send(&mut model, again);
        let note = LookupView::project(&model).note;
        assert!(note.text.is_empty() && !note.can_undo, "{note:?}");
    }
}

/// 没读到同组，重读成功以后能写进整组，上一次的原因不留着。
#[test]
fn a_reread_album_can_be_written() {
    let mut model = scene("lookup-group-unread");
    model.files.take_effects();
    send(&mut model, adopt_message(0, None));
    let (seq, target) = model.group_list.take_requests().pop().expect("重读");
    let read = ready().group_list.members().cloned();
    model.reduce(ShellMessage::Group(GroupMessage::Loaded {
        seq,
        target,
        result: Ok(read),
    }));
    assert_eq!(LookupView::project(&model).note, Default::default());
    send(&mut model, adopt_message(0, None));
    assert_eq!(written(&mut model).expect("写进整组").len(), 12);
}

/// 还有没存好的改动时不写整组，说明原因；存好以后原因收起。
#[test]
fn unsaved_edits_hold_back_the_album() {
    let mut model = ready();
    model.reduce(ShellMessage::Inspect(
        crate::shell::InspectMessage::SetComment("没存的".into()),
    ));
    send(&mut model, adopt_message(0, None));
    assert!(written(&mut model).is_none());
    let note = LookupView::project(&model).note;
    assert!(note.text.contains("还没存好") && !note.can_undo, "{note:?}");
    assert_eq!(entry(&model).results.len(), 2, "结果还在");
    // 改回去就没有没存的了。
    model.reduce(ShellMessage::Inspect(
        crate::shell::InspectMessage::SetComment(String::new()),
    ));
    assert_eq!(LookupView::project(&model).note, Default::default());
}

/// 真的点勾选框：不重建，焦点留在框上。
#[test]
fn clicking_the_tick_keeps_it_in_place() {
    let mut harness = ShellHarness::mount_at(ready(), 1440.0, 1300.0);
    let tick = harness.node("写进整组");
    harness.focus(tick);
    let messages = harness.key_messages(" ");
    assert!(
        matches!(
            messages.as_slice(),
            [ShellMessage::Lookup(LookupMessage::SetWhole {
                on: false,
                ..
            })]
        ),
        "默认勾着"
    );
    harness.settle(messages);
    harness.frame();
    assert_eq!(harness.node("写进整组"), tick);
    assert_eq!(harness.focused(), Some(tick));
}
