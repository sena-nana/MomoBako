//! 「重复的」：读取和重读、选留哪份、合并锁住和收尾、换库换页、几千组只建露出来的。

use super::super::acceptance::duplicate_scenes::{
    answer_near, answer_same, board, near_board, near_page, open as open_page, same_group,
    same_page, send,
};
use super::super::operations::{OperationMessage, operation_message};
use super::super::view_harness::ShellHarness;
use super::super::{FilesEffect, acceptance_scene};
use super::*;
use crate::backend::services::repository::{
    DuplicateMergeFailure, OperationAction, OperationOutcome, OperationRequest, PartOf,
};

/// 列表读取交出去了几次：一样的、看着像的。
fn reads(model: &mut ShellViewModel) -> (usize, usize) {
    let effects = model.duplicates.take_effects();
    let count =
        |pick: fn(&DuplicateEffect) -> bool| effects.iter().filter(|effect| pick(effect)).count();
    (
        count(|effect| matches!(effect, DuplicateEffect::ListSame { .. })),
        count(|effect| matches!(effect, DuplicateEffect::ListNear { .. })),
    )
}

/// 交出去的合并。
fn merge(model: &mut ShellViewModel) -> Option<(DuplicateMergeRequest, Vec<String>)> {
    let effects = model.files.take_effects();
    let mut merges = effects.into_iter().filter_map(|effect| match effect {
        FilesEffect::MergeDuplicates { request, paths } => Some((request, paths)),
        _ => None,
    });
    let found = merges.next();
    assert!(merges.next().is_none(), "只交一次");
    found
}

fn done(request: &DuplicateMergeRequest) -> DuplicateMergeResponse {
    DuplicateMergeResponse {
        repo_id: request.repo_id.clone(),
        merged: request.groups.len(),
        trashed: request.groups.iter().map(|group| group.drop.len()).sum(),
        failures: Vec::new(),
        cancelled: false,
        operation_id: Some("op".into()),
    }
}

fn keys(model: &ShellViewModel) -> Vec<&str> {
    let list = model.duplicates.same.list.as_ref().expect("列表");
    let groups = list.files.groups.iter();
    groups.map(|group| group.key.as_str()).collect()
}

/// 不在这一页时不读；进来、翻到另一页、摘要重读时才读，正在读时不重复派发。
#[test]
fn the_lists_are_read_when_they_are_shown() {
    let mut model = acceptance_scene("operations-list");
    model.reload_duplicates();
    assert_eq!(reads(&mut model), (0, 0));
    model.reduce(ShellMessage::SetWorkspacePanel(WorkspacePanel::Duplicates));
    assert_eq!(reads(&mut model), (1, 0));
    model.reload_duplicates();
    assert_eq!(reads(&mut model), (0, 0), "上一次还没回来");
    answer_same(&mut model, Ok(board(0)));
    assert_eq!(reads(&mut model), (1, 0), "回来以后补读一次");
    answer_same(&mut model, Ok(board(0)));
    assert_eq!(reads(&mut model), (0, 0));
    send(&mut model, DuplicateMessage::ShowNear);
    assert_eq!(reads(&mut model), (1, 1));
}

/// 换了资源库：旧列表清掉，在途的结果不落到新的库上。
#[test]
fn another_library_starts_clean() {
    let mut model = same_page(board(0));
    model.reload_duplicates();
    let late = model.duplicates.generations().0;
    model.duplicates.clear();
    assert!(model.duplicates.same.list.is_none());
    let message = DuplicateMessage::SameLoaded {
        generation: late,
        took_ms: 1,
        result: Ok(board(0)),
    };
    send(&mut model, message);
    assert!(model.duplicates.same.list.is_none(), "上一个库的结果");
    model.duplicates.load("另一个");
    assert_eq!(reads(&mut model), (1, 0));
}

/// 选留另一份以后，合并照选的交，别的文件变更锁住；结果回来就放开、拿掉、重读。
#[test]
fn merging_keeps_the_chosen_copy_and_locks_other_changes() {
    let mut model = same_page(board(0));
    model.files.take_effects();
    let group = board(0).groups[0].clone();
    let chosen = group.copies[1].picture.asset_id.clone();
    let choose = DuplicateMessage::Choose {
        group: group.key.clone(),
        asset_id: chosen.clone(),
    };
    send(&mut model, choose);
    send(&mut model, DuplicateMessage::MergeOne(group.key.clone()));
    let (request, paths) = merge(&mut model).expect("交出合并");
    assert_eq!(request.groups.len(), 1);
    assert_eq!(request.groups[0].keep, chosen);
    assert_eq!(request.groups[0].drop.len(), 2);
    assert!(paths.contains(&group.copies[0].picture.path) && paths.len() == 2);
    assert!(model.files.mutating, "并完以前不能改别的文件");
    send(&mut model, DuplicateMessage::MergeAll);
    send(&mut model, DuplicateMessage::KeepAll(group.key.clone()));
    assert!(merge(&mut model).is_none(), "一次只做一件");
    assert_eq!(reads(&mut model), (0, 0));

    let result = Ok(done(&request));
    send(&mut model, DuplicateMessage::Merged { request, result });
    assert!(!model.files.mutating && !model.duplicates.working);
    assert_eq!(keys(&model), ["city", "coast"]);
    assert_eq!(reads(&mut model).0, 1);
}

/// 「全部并好」不带会拆散一套的那几组；单点那一组照样能并。
#[test]
fn merge_all_leaves_out_groups_that_break_a_set() {
    let mut files = board(0);
    files.groups[1].copies[1].part_of = Some(PartOf {
        id: "model".into(),
        name: "街角".into(),
    });
    let mut model = same_page(files.clone());
    send(&mut model, DuplicateMessage::MergeAll);
    let (request, _) = merge(&mut model).expect("交出合并");
    let kept = request.groups.iter().map(|group| group.keep.as_str());
    assert_eq!(kept.collect::<Vec<_>>(), ["face-0", "coast-0"]);

    let mut model = same_page(files);
    send(&mut model, DuplicateMessage::MergeOne("city".into()));
    assert_eq!(
        merge(&mut model).expect("交出合并").0.groups[0].keep,
        "city-0"
    );
}

/// 列出来以后文件变了的没并成，原因留在那一组里，别的照样拿掉。
#[test]
fn a_group_that_changed_says_why() {
    let mut model = same_page(board(0));
    send(&mut model, DuplicateMessage::MergeAll);
    let (request, _) = merge(&mut model).expect("交出合并");
    let mut response = done(&request);
    response.failures.push(DuplicateMergeFailure {
        keep: "city-0".into(),
        error: "内容又变了".into(),
    });
    let result = Ok(response);
    send(&mut model, DuplicateMessage::Merged { request, result });
    assert_eq!(keys(&model), ["city"]);
    assert_eq!(model.duplicates.failures["city"], "内容又变了");
    let said = model.status.failure().expect("状态区说一句");
    assert!(said.message.contains("1 组"), "{}", said.message);
    let mut left = board(0);
    left.groups.truncate(1);
    answer_same(&mut model, Ok(left));
    assert!(model.duplicates.failures.is_empty(), "那一组不在了就不说了");
}

/// 出错或取消时不知道并到哪了：放开，照后端的重读，不自己拿掉。
#[test]
fn a_stopped_merge_reads_the_list_again() {
    for error in ["task cancelled", "磁盘满了"] {
        let mut model = same_page(board(0));
        send(&mut model, DuplicateMessage::MergeAll);
        let (request, _) = merge(&mut model).expect("交出合并");
        let result = Err(error.to_string());
        send(&mut model, DuplicateMessage::Merged { request, result });
        assert!(!model.files.mutating && !model.duplicates.working);
        assert_eq!((keys(&model).len(), reads(&mut model).0), (3, 1));
        let told = model.status.failure().is_some();
        assert_eq!(told, error == "磁盘满了", "取消不算出错");
    }
}

/// 来源自己管文件的库：没有并的按钮，直接发消息也不交；都留着照样能用。
#[test]
fn a_managed_library_cannot_be_merged() {
    let mut files = board(0);
    files.managed_by = Some("某个来源".into());
    let mut harness = ShellHarness::mount_at(same_page(files), 1440.0, 900.0);
    for key in ["duplicate-merge-all", "duplicate-merge-face"] {
        assert!(!visible(&harness, key), "{key}");
    }
    assert!(visible(&harness, "duplicate-keep-face"));
    let model = &mut harness.model;
    model.files.take_effects();
    send(model, DuplicateMessage::MergeAll);
    send(model, DuplicateMessage::MergeOne("face".into()));
    assert!(merge(model).is_none());
    send(model, DuplicateMessage::KeepAll("face".into()));
    let effects = model.duplicates.take_effects();
    assert!(matches!(effects.as_slice(), [DuplicateEffect::Keep(_)]));
}

/// 这个键现在画着。
fn visible(harness: &ShellHarness, key: &str) -> bool {
    harness.keyed(key).is_some_and(|node| {
        let context = harness.document().context();
        let layout = context.world().layout_box(node);
        layout.is_some_and(|layout| layout.width > 0.0 && layout.height > 0.0)
    })
}

/// 点另一份就改留它，列表不重建。
#[test]
fn clicking_a_copy_keeps_it() {
    let mut harness = ShellHarness::mount_at(same_page(board(0)), 1440.0, 900.0);
    let row = harness.keyed("duplicate-group-face").expect("那一组");
    let copy = harness.keyed("duplicate-copy-face-face-1").expect("第二份");
    let (x, y) = harness.center(copy);
    let messages = harness.click_messages(x, y);
    harness.settle(messages);
    assert_eq!(harness.model.duplicates.chosen["face"], "face-1");
    assert_eq!(harness.keyed("duplicate-group-face"), Some(row));
    assert_eq!(harness.keyed("duplicate-copy-face-face-1"), Some(copy));
}

/// 几千组：只建露出来的几行，缩略图也只要这几行的。
#[test]
fn thousands_of_groups_build_only_what_is_seen() {
    let mut files = board(5_000);
    for group in &mut files.groups {
        for copy in &mut group.copies {
            copy.picture.thumbnail_path = None;
        }
    }
    let harness = ShellHarness::mount_at(same_page(files), 1440.0, 900.0);
    let built = (0..5_000)
        .filter(|at| {
            let key = format!("duplicate-group-sketch-{at}");
            harness.keyed(&key).is_some()
        })
        .count();
    assert!((1..12).contains(&built), "建了 {built} 行");
    assert!(harness.keyed("duplicate-group-sketch-4999").is_none());
}

/// 还没看完时隔一会儿再问，看完了就不问；离开这一页也不问。
#[test]
fn unfinished_lists_are_asked_again() {
    let mut pictures = near_board();
    pictures.pending = 10;
    let mut model = near_page(pictures.clone());
    assert!(due_in(&model).is_some_and(|due| due >= 3_000));
    tick(&mut model, 1_000);
    assert_eq!(reads(&mut model), (0, 0));
    tick(&mut model, 60_000);
    assert_eq!(reads(&mut model), (0, 1));
    pictures.pending = 0;
    answer_near(&mut model, Ok(pictures));
    assert_eq!(due_in(&model), None);

    let mut files = board(0);
    files.similar_count = None;
    model = same_page(files);
    assert!(due_in(&model).is_some(), "几组还没数好");
    model.reduce(ShellMessage::SetWorkspacePanel(WorkspacePanel::Files));
    assert_eq!(due_in(&model), None);
}

/// 后台重数当中先写着上一次的数。
#[test]
fn the_known_count_stays_while_it_is_counted_again() {
    let mut model = same_page(board(0));
    model.reload_duplicates();
    let mut files = board(1);
    files.similar_count = None;
    answer_same(&mut model, Ok(files));
    let list = model.duplicates.same.list.as_ref().expect("列表");
    assert_eq!(list.files.similar_count, Some(64));
    assert!(due_in(&model).is_some());
}

/// 并排比留一张：交回列出来时的内容，处理完接着比下一组。
#[test]
fn keeping_a_picture_moves_on_to_the_next_group() {
    let mut model = near_page(near_board());
    send(&mut model, DuplicateMessage::Compare("street".into()));
    let kept = "street-1".to_string();
    send(&mut model, DuplicateMessage::KeepPicture(kept.clone()));
    let (request, paths) = merge(&mut model).expect("交出合并");
    let group = &request.groups[0];
    assert_eq!(
        (&group.keep, &*group.drop),
        (&kept, &["street-0".into()][..])
    );
    let seen = group.seen.as_ref().expect("列出来时的内容");
    assert_eq!(seen["street-0"], "content-street-0");
    assert_eq!(paths, ["夏日企划/雨夜街道.png"]);
    let result = Ok(done(&request));
    send(&mut model, DuplicateMessage::Merged { request, result });
    assert_eq!(model.duplicates.current, "face");
}

/// 「不是一回事」和「合成一组」都只写记录，写好了接着比下一组。
#[test]
fn records_only_actions_do_not_touch_files() {
    let mut model = near_page(near_board());
    model.files.take_effects();
    send(&mut model, DuplicateMessage::Apart);
    let mut effects = model.duplicates.take_effects();
    let Some(DuplicateEffect::Keep(request)) = effects.pop() else {
        panic!("记下来：{effects:?}");
    };
    assert_eq!(request.asset_ids, ["poster-0", "poster-1"]);
    let result = Ok(None);
    send(&mut model, DuplicateMessage::Kept { request, result });
    assert_eq!(model.duplicates.current, "street");
    model.duplicates.take_effects();

    send(&mut model, DuplicateMessage::Combine);
    let mut effects = model.duplicates.take_effects();
    let Some(DuplicateEffect::Combine(request)) = effects.pop() else {
        panic!("合成一组：{effects:?}");
    };
    let title = request.group.and_then(|group| group.title);
    assert_eq!(title.as_deref(), Some("雨夜街道"));
    assert!(merge(&mut model).is_none());
}

/// 撤销动到的记录：播放集变了就重读，在这一页时列表也重读。
#[test]
fn undo_reads_the_touched_records_again() {
    let undo = |kinds: &[&str]| {
        let mut model = same_page(board(0));
        model.sidebar.take_effects();
        let repo_id = model.workspace.active_repo_id.clone().expect("资源库");
        let request = OperationRequest {
            repo_id: repo_id.clone(),
            action: OperationAction::Undo,
            operation_id: Some("op".into()),
        };
        let result = Ok(OperationOutcome {
            repo_id,
            operation: None,
            changed: 1,
            moved: Vec::new(),
            asset_ids: Vec::new(),
            files_changed: false,
            record_kinds: kinds.iter().map(|kind| kind.to_string()).collect(),
            failures: Vec::new(),
        });
        let applied = OperationMessage::Applied { request, result };
        model.reduce(operation_message(applied));
        let playlists = format!("{:?}", model.sidebar.take_effects());
        (playlists.contains("Playlists"), reads(&mut model).0)
    };
    assert_eq!(undo(&["dismissed", "playlistItem"]), (true, 1));
    assert_eq!(undo(&["dismissed"]), (false, 1));
}

/// 侧栏那一行进得来，在这一页时亮着；不写数字。
#[test]
fn the_sidebar_row_opens_the_page() {
    let mut harness = ShellHarness::mount_at(acceptance_scene("operations-list"), 1440.0, 900.0);
    let row = harness.keyed("shortcut-duplicates").expect("侧栏那一行");
    let (x, y) = harness.center(row);
    let messages = harness.click_messages(x, y);
    harness.settle(messages);
    assert_eq!(harness.model.workspace.panel, WorkspacePanel::Duplicates);
    assert!(harness.keyed("duplicate-view").is_some());
}

/// 一开始读的时候写「正在比对」，读不出来写原因，已有的列表留着。
#[test]
fn a_failed_read_keeps_the_old_list() {
    let mut model = open_page();
    assert!(model.duplicates.same.first_reading());
    answer_same(&mut model, Ok(board(0)));
    model.reload_duplicates();
    answer_same(&mut model, Err("打不开".into()));
    assert_eq!(model.duplicates.same.error, "打不开");
    assert_eq!(keys(&model).len(), 3);
    model.reload_duplicates();
    let one = same_group("one", 1, &[("a.png", &[]), ("b.png", &[])]);
    let mut files = board(0);
    files.groups = vec![one];
    answer_same(&mut model, Ok(files));
    assert!(model.duplicates.same.error.is_empty());
}
