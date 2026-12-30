//! 「重复的」：读取和重读、选留哪份、合并锁住和收尾、换库换页、几千组只建露出来的。

use super::super::acceptance::duplicate_scenes::{
    answer_near, answer_same, board, crowd, near_board, near_page, open as open_page, same_group,
    same_page, send,
};
use super::super::operations::{OperationMessage, operation_message};
use super::super::view_harness::ShellHarness;
use super::super::{FilesEffect, acceptance_scene};
use super::*;
use crate::backend::services::repository::{
    DuplicateMergeFailure, OperationAction, OperationOutcome, OperationRequest, PartLink, PartOf,
    UnseenFiles,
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

/// 现在画着的几张。
fn drawn_now(model: &ShellViewModel) -> Drawn {
    Drawn::of(model.duplicates.comparing().expect("正在比的"))
}

/// 点「留这张」。
fn keep(model: &mut ShellViewModel, asset_id: &str) {
    let message = DuplicateMessage::KeepPicture {
        drawn: drawn_now(model),
        asset_id: asset_id.into(),
    };
    send(model, message);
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
    files.groups[1].copies[1].picture.part_of = Some(PartOf {
        id: "model".into(),
        name: "街角".into(),
        link: PartLink::Beside,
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
    keep(&mut model, &kept);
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

/// 正在比的几张。
fn compared_ids(model: &ShellViewModel) -> Vec<String> {
    let group = model.duplicates.comparing().into_iter();
    let members = group.flat_map(|group| &group.members);
    members.map(|member| member.asset_id.clone()).collect()
}

/// 只动画出来的 24 张，没画的留在组里接着比。
#[test]
fn pictures_that_were_not_drawn_stay() {
    let mut model = near_page(crowd(40));
    keep(&mut model, "crowd-0");
    let (request, paths) = merge(&mut model).expect("交出合并");
    assert_eq!((request.groups[0].drop.len(), paths.len()), (23, 23));
    assert_eq!(
        request.groups[0].seen.as_ref().map(|seen| seen.len()),
        Some(24)
    );
    let result = Ok(done(&request));
    send(&mut model, DuplicateMessage::Merged { request, result });
    let left = compared_ids(&model);
    assert_eq!(
        (left.len(), &*left[0], &*left[1]),
        (17, "crowd-0", "crowd-24")
    );
}

/// 扫到一张更大的，还是比着同一组；这一组没了就空着，不拿别的组顶上。
#[test]
fn the_compared_group_does_not_change_under_the_hand() {
    let mut model = near_page(near_board());
    send(&mut model, DuplicateMessage::Compare("street".into()));
    let mut grown = near_board();
    let street = grown.groups.iter().position(|group| group.key == "street");
    let mut street = grown.groups.remove(street.expect("那一组"));
    let mut larger = street.members[0].clone();
    larger.asset_id = "larger".into();
    street.members.insert(0, larger);
    street.key = "larger".into();
    grown.groups.push(street);
    model.reload_duplicates();
    answer_near(&mut model, Ok(grown));
    assert_eq!(compared_ids(&model), ["larger", "street-0", "street-1"]);

    let mut gone = near_board();
    gone.groups.retain(|group| group.key != "street");
    model.reload_duplicates();
    answer_near(&mut model, Ok(gone));
    assert_eq!(compared_ids(&model), [""; 0], "不能换成别的组");
    send(&mut model, DuplicateMessage::Compare("face".into()));
    assert_eq!(compared_ids(&model), ["face-0", "face-1"]);
}

/// 没并成的那几组散掉以后，状态区不再指着它们说。
#[test]
fn a_failure_whose_group_is_gone_is_told_in_the_status_line() {
    let mut model = same_page(board(0));
    send(&mut model, DuplicateMessage::MergeAll);
    let (request, _) = merge(&mut model).expect("交出合并");
    let mut response = done(&request);
    response.failures = ["city-0", "coast-0"]
        .map(|keep| DuplicateMergeFailure {
            keep: keep.into(),
            error: "内容又变了".into(),
        })
        .into();
    let result = Ok(response);
    send(&mut model, DuplicateMessage::Merged { request, result });
    let mut left = board(0);
    left.groups.retain(|group| group.key == "city");
    answer_same(&mut model, Ok(left));
    let told = |model: &ShellViewModel| model.status.failure().expect("说一句").message.clone();
    let said = told(&model);
    assert!(
        said.contains("内容又变了") && said.contains("1 组"),
        "{said}"
    );
    left = board(0);
    left.groups.clear();
    model.reload_duplicates();
    answer_same(&mut model, Ok(left));
    assert!(model.status.failure().is_none(), "那几组都没了，不再说");
}

/// 「不是一回事」和「合成一组」都只写记录，写好了接着比下一组。
#[test]
fn records_only_actions_do_not_touch_files() {
    let mut model = near_page(near_board());
    model.files.take_effects();
    let drawn = drawn_now(&model);
    send(&mut model, DuplicateMessage::Apart(drawn));
    let mut effects = model.duplicates.take_effects();
    let Some(DuplicateEffect::Keep(request)) = effects.pop() else {
        panic!("记下来：{effects:?}");
    };
    let seen = request.seen.iter();
    let seen = seen.map(|(id, content)| (id.as_str(), content.as_str()));
    let poster = [
        ("poster-0", "content-poster-0"),
        ("poster-1", "content-poster-1"),
    ];
    assert_eq!(seen.collect::<Vec<_>>(), poster);
    let result = Ok(None);
    send(&mut model, DuplicateMessage::Kept { request, result });
    assert_eq!(model.duplicates.current, "street");
    model.duplicates.take_effects();

    let drawn = drawn_now(&model);
    send(&mut model, DuplicateMessage::Combine(drawn));
    let mut effects = model.duplicates.take_effects();
    let Some(DuplicateEffect::Combine(request)) = effects.pop() else {
        panic!("合成一组：{effects:?}");
    };
    assert_eq!(request.title, "雨夜街道");
    assert!(merge(&mut model).is_none());
}

/// 画好以后又扫到新的一张：点下去带的是画出来时的几张，新来的留着接着比。
#[test]
fn a_picture_found_after_drawing_is_not_taken_along() {
    let mut model = near_page(near_board());
    let drawn = drawn_now(&model);
    let mut grown = near_board();
    let mut found = grown.groups[0].members[1].clone();
    found.asset_id = "poster-2".into();
    grown.groups[0].members.push(found);
    model.reload_duplicates();
    answer_near(&mut model, Ok(grown));
    let message = DuplicateMessage::KeepPicture {
        drawn,
        asset_id: "poster-0".into(),
    };
    send(&mut model, message);
    let (request, _) = merge(&mut model).expect("交出合并");
    assert_eq!(request.groups[0].drop, ["poster-1"]);
    let result = Ok(done(&request));
    send(&mut model, DuplicateMessage::Merged { request, result });
    assert_eq!(compared_ids(&model), ["poster-0", "poster-2"]);
}

/// 点画面上的「留这张」，交出去的也只有画出来的几张；剩几张写在句子里。
#[test]
fn the_button_only_takes_what_is_drawn() {
    let mut harness = ShellHarness::mount_at(near_page(crowd(40)), 1440.0, 900.0);
    assert!(harness.keyed("duplicate-pane-crowd-23").is_some());
    assert!(harness.keyed("duplicate-pane-crowd-24").is_none());
    let button = harness.keyed("duplicate-keep-crowd-0").expect("留这张");
    let (x, y) = harness.center(button);
    let messages = harness.click_messages(x, y);
    harness.settle(messages);
    let (request, _) = merge(&mut harness.model).expect("交出合并");
    assert_eq!(request.groups[0].drop.len(), 23);
}

/// 整组「不是一回事」，没画出来的也接着问。
#[test]
fn what_was_not_drawn_is_asked_next() {
    let mut model = near_page(crowd(40));
    let drawn = drawn_now(&model);
    send(&mut model, DuplicateMessage::Apart(drawn));
    let Some(DuplicateEffect::Keep(request)) = model.duplicates.take_effects().pop() else {
        panic!("记下来");
    };
    assert_eq!(request.seen.len(), 24);
    let result = Ok(None);
    send(&mut model, DuplicateMessage::Kept { request, result });
    let mut next = crowd(40);
    next.groups[0].members[1..].rotate_left(23);
    answer_near(&mut model, Ok(next));
    let ids = compared_ids(&model);
    assert_eq!((ids.len(), &*ids[0], &*ids[1]), (40, "crowd-0", "crowd-24"));
}

/// 定过的那几张马上从画面上拿掉，不等重读：接着点下去带不到它们。
#[test]
fn settled_pictures_leave_the_screen_at_once() {
    let mut model = near_page(crowd(30));
    let drawn = drawn_now(&model);
    send(&mut model, DuplicateMessage::Apart(drawn));
    let Some(DuplicateEffect::Keep(request)) = model.duplicates.take_effects().pop() else {
        panic!("记下来");
    };
    let result = Ok(None);
    send(&mut model, DuplicateMessage::Kept { request, result });
    let left = [0].into_iter().chain(24..30);
    let left: Vec<_> = left.map(|at| format!("crowd-{at}")).collect();
    assert_eq!(compared_ids(&model), left);
    keep(&mut model, "crowd-0");
    let (request, _) = merge(&mut model).expect("交出合并");
    assert_eq!(request.groups[0].drop, left[1..]);
}

/// 引用还没读完时不知道会不会拆散别的：不能全部并好，隔一会儿再问；单并一组照样能用。
#[test]
fn nothing_is_merged_together_while_references_are_read() {
    let mut files = board(0);
    files.reading = true;
    let mut model = same_page(files);
    assert!(due_in(&model).is_some());
    model.files.take_effects();
    send(&mut model, DuplicateMessage::MergeAll);
    assert!(merge(&mut model).is_none());
    send(&mut model, DuplicateMessage::MergeOne("face".into()));
    assert!(merge(&mut model).is_some());
}

/// 引用还没读完时单独并一组、留一张也拦不住，照实在那一组里说还没看完；看完就不说了。
#[test]
fn an_unfinished_reading_is_told_in_the_group() {
    let told = |harness: &ShellHarness| {
        let nodes = harness.nodes().into_iter().map(|node| format!("{node:?}"));
        nodes
            .filter(|node| node.contains("还没看完有没有别的文件用着"))
            .count()
    };
    for reading in [true, false] {
        let mut files = board(0);
        files.reading = reading;
        let groups = files.groups.len();
        let harness = ShellHarness::mount_at(same_page(files), 1440.0, 2400.0);
        // 标题句子里两样只说一样。
        let title = |words: &str| {
            let nodes = harness.nodes().into_iter().map(|node| format!("{node:?}"));
            nodes.filter(|node| node.contains(words)).count() > 0
        };
        assert_eq!(visible(&harness, "duplicate-merge-all"), !reading);
        assert_eq!(title("，能撤。"), !reading);
        assert_eq!(title("看完就能全部并好"), reading);
        let shown = told(&harness);
        assert_eq!(shown > 0, reading);
        assert!(shown <= groups);
        let mut near = near_board();
        near.reading = reading;
        let harness = ShellHarness::mount_at(near_page(near), 1440.0, 900.0);
        assert_eq!(told(&harness), usize::from(reading));
    }
}

/// 有打不开的文件时照实说是哪个，不能全部并好；不是还在看，不一直问。单并一组照样能用。
#[test]
fn a_file_that_cannot_be_seen_is_named() {
    let unseen = |count| {
        Some(UnseenFiles {
            count,
            name: "说明.html".into(),
        })
    };
    let mut files = board(0);
    files.unseen = unseen(1);
    let mut model = same_page(files.clone());
    assert_eq!(due_in(&model), None, "不用再问");
    model.files.take_effects();
    send(&mut model, DuplicateMessage::MergeAll);
    assert!(merge(&mut model).is_none());
    send(&mut model, DuplicateMessage::MergeOne("face".into()));
    assert!(merge(&mut model).is_some());
    let told = |harness: &ShellHarness, words: &str| {
        let nodes = harness.nodes().into_iter().map(|node| format!("{node:?}"));
        nodes.filter(|node| node.contains(words)).count()
    };
    let harness = ShellHarness::mount_at(same_page(files), 1440.0, 900.0);
    assert!(!visible(&harness, "duplicate-merge-all"));
    assert_eq!(told(&harness, "「说明.html」打不开或者太大"), 1);
    assert_eq!(told(&harness, "成套东西"), 0, "一处只说一样");
    let mut near = near_board();
    near.unseen = unseen(3);
    let harness = ShellHarness::mount_at(near_page(near), 1440.0, 900.0);
    assert_eq!(told(&harness, "「说明.html」等 3 个文件打不开或者太大"), 1);
}

/// 窗口窄、名字长时句子在里面折行，不伸到外面去。
#[test]
fn a_long_sentence_stays_inside_the_page() {
    let scenes = ["same", "near"].map(|page| format!("duplicates-{page}-unseen"));
    for (scene, (width, height)) in scenes
        .iter()
        .flat_map(|scene| [(960.0, 640.0), (1440.0, 900.0)].map(|size| (scene, size)))
    {
        let model = acceptance_scene(scene);
        let harness = ShellHarness::mount_at(model, width, height);
        let nodes = harness.nodes();
        let mut said = nodes
            .iter()
            .filter(|node| format!("{node:?}").contains("不知道用没用着"));
        let bounds = said.next().expect("画出来了").bounds;
        assert!(
            bounds.x + bounds.width <= width,
            "{scene} {width}：{bounds:?}"
        );
        assert!(bounds.width > 400.0, "不挤成一条：{bounds:?}");
    }
}

/// 换资源库时停掉上一个库的读引用，清掉记着的。
#[test]
fn another_library_stops_reading_the_last_one() {
    let mut model = same_page(board(0));
    model.duplicates.take_effects();
    let repo_id = model.workspace.active_repo_id.clone().expect("资源库");
    model.duplicates.load(&repo_id);
    model.duplicates.clear();
    let effects = format!("{:?}", model.duplicates.take_effects());
    assert!(effects.contains("Forget"), "{effects}");
    model.duplicates.clear();
    assert!(model.duplicates.take_effects().is_empty(), "只说一次");
}

/// 「都留着」记好以后能当场撤，撤的是那一条；换页或做别的就收起来。
#[test]
fn keeping_all_can_be_taken_back() {
    let settle = |harness: &mut ShellHarness| {
        send(&mut harness.model, DuplicateMessage::KeepAll("face".into()));
        let Some(DuplicateEffect::Keep(request)) = harness.model.duplicates.take_effects().pop()
        else {
            panic!("记下来");
        };
        let result = Ok(Some("keep-1".to_string()));
        let kept = duplicate_message(DuplicateMessage::Kept { request, result });
        harness.settle(vec![kept]);
    };
    let mut harness = ShellHarness::mount_at(same_page(board(0)), 1440.0, 900.0);
    assert!(!visible(&harness, "duplicate-undo-kept"));
    settle(&mut harness);
    harness.model.files.take_effects();
    let undo = harness.keyed("duplicate-undo-kept").expect("撤销");
    let (x, y) = harness.center(undo);
    let messages = harness.click_messages(x, y);
    harness.settle(messages);
    let effects = harness.model.files.take_effects();
    let undone = effects.iter().any(|effect| match effect {
        FilesEffect::ApplyOperation { request, .. } => {
            request.action == OperationAction::Undo
                && request.operation_id.as_deref() == Some("keep-1")
        }
        _ => false,
    });
    assert!(undone, "{effects:?}");

    let mut harness = ShellHarness::mount_at(same_page(board(0)), 1440.0, 900.0);
    settle(&mut harness);
    harness.settle(vec![duplicate_message(DuplicateMessage::ShowNear)]);
    assert!(!visible(&harness, "duplicate-undo-kept"));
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
