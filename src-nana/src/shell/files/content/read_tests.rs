//! 什么时候读内容、什么时候重查：全选只读前几百件，对话框要的自己读；没读成隔一会儿再试；静默重查合并着发，
//! 先发的查询后到不用。

use super::tests::{answer, asked, content, deliver, list, mount, page, repo, requeried, showing};
use super::*;
use crate::shell::sidebar::SmartFolderResult;
use crate::shell::{FilesMessage, ShellMessage, ShellViewModel, SidebarEffect, SidebarMessage};

fn send(model: &mut ShellViewModel, message: FilesMessage) {
    model.reduce(ShellMessage::Files(message));
}

/// 时钟走这么久，到点的都跑。
fn pass(model: &mut ShellViewModel, ms: u64) {
    let (repo, now) = (repo(model), model.files.tick_prefetch(ms));
    model.files.poll_content(Some(&repo), now);
}

fn fail(model: &mut ShellViewModel) {
    let repo_id = repo(model);
    let result = Err("断了".into());
    send(model, FilesMessage::ContentLoaded { repo_id, result });
}

/// 一批批读完，返回读了哪些。
fn drain(model: &mut ShellViewModel) -> HashSet<String> {
    let mut read = HashSet::new();
    while let Some(ids) = asked(model) {
        assert!(ids.len() <= DIALOG_PAGE);
        assert!(ids.iter().all(|id| read.insert(id.clone())), "不重复读");
        deliver(model, page(&ids, "v1"));
    }
    read
}

/// 全选不把整个库读回来；动文件时每一个照样带着编号；批量重命名要字段，自己读全。
#[test]
fn everything_selected_reads_only_what_is_used() {
    let mut model = showing(list(2_500, 0, "v1"));
    send(&mut model, FilesMessage::SelectAll);
    assert_eq!(model.files.selected.len(), 2_500);
    let expected = model.files.expected_of(&model.files.selected);
    assert_eq!(expected.len(), 2_500);
    assert_eq!(expected[9].asset_id, "a9");
    let read = drain(&mut model);
    assert_eq!((read.len(), SELECTED_READ), (400, 400));
    assert!(model.files.content.unread > 0);

    let ctx = FileContext::from_model(&model);
    model.files.open_rename_batch(&ctx);
    send(
        &mut model,
        FilesMessage::RenameBatch(crate::shell::RenameMessage::SetPattern("{rating}".into())),
    );
    let problem = |model: &ShellViewModel| {
        let previews = model.files.rename_batch.previews();
        previews[2_400].problem.clone().unwrap_or_default()
    };
    assert!(problem(&model).contains("还没读到"), "{}", problem(&model));
    assert_eq!(drain(&mut model).len(), 2_500 - SELECTED_READ);
    assert_eq!(model.files.content.unread, 0);
    assert!(!problem(&model).contains("还没读到"));
}

/// 没读成隔一会儿再试两次；仍不行放下，写进状态区，后面的照读。
#[test]
fn a_failed_read_is_tried_again_and_then_told() {
    let mut model = showing(list(2_000, 0, "v1"));
    mount(&mut model, 0..20);
    let first = asked(&mut model).expect("内容");
    for wait in [RETRY_MS, RETRY_MS * 2] {
        fail(&mut model);
        assert!(model.status.failure().is_none(), "还要再试");
        pass(&mut model, wait - 1);
        assert_eq!(asked(&mut model), None, "没到点");
        pass(&mut model, 1);
        assert_eq!(asked(&mut model).as_ref(), Some(&first));
    }
    fail(&mut model);
    let told = model.status.failure().expect("写进状态区");
    assert!(told.message.contains("断了"), "{}", told.message);
    pass(&mut model, RETRY_MS * 9);
    assert_eq!(asked(&mut model), None, "放下了");
    mount(&mut model, 1_000..1_020);
    assert!(asked(&mut model).is_some(), "后面的照读");
}

/// 换了结果以后才回来的失败不算在新结果头上。
#[test]
fn an_old_failure_does_not_count_against_new_rows() {
    let mut model = showing(list(2_000, 0, "v1"));
    mount(&mut model, 0..20);
    asked(&mut model).expect("内容");
    answer(&mut model, list(2_000, 0, "v2"));
    for _ in 0..RETRIES + 2 {
        fail(&mut model);
        assert!(model.files.content.failed.is_empty());
        assert!(model.status.failure().is_none());
        // 每次都换一份新的。
        pass(&mut model, RETRY_MS * 3);
        asked(&mut model).expect("照读");
        answer(&mut model, list(2_000, 0, "v2"));
    }
}

/// 滚动中一直不读，停下才读。
#[test]
fn nothing_is_read_while_scrolling() {
    let mut model = showing(list(3_000, 0, "v1"));
    for start in 0..10 {
        let cards = (start * 20..start * 20 + 20).map(|index| format!("图/{index}.png"));
        model.files.note_mounted_cards(cards.collect());
        pass(&mut model, CONTENT_IDLE_MS / 2);
        assert_eq!(asked(&mut model), None);
    }
    pass(&mut model, CONTENT_IDLE_MS);
    assert_eq!(asked(&mut model).expect("停下了")[0], "a180");
}

/// 文件一个接一个地不见：同一个版本只请一次重查。
#[test]
fn missing_files_ask_for_one_query_per_revision() {
    let mut model = showing(list(3_000, 0, "v1"));
    let mut asks = 0;
    for start in [0, 1_000, 2_000] {
        mount(&mut model, start..start + 20);
        let mut ids = asked(&mut model).expect("内容");
        let gone = ids.remove(3);
        deliver(&mut model, page(&ids, "v1"));
        model.sidebar.tick_requery(5_000);
        let there = |row: &FileRow| row.asset_id.as_ref() != Some(&gone);
        assert!(model.files.virtual_rows.iter().all(there), "当场去掉");
        let asked = requeried(&mut model).len();
        asks += asked;
        // 后端的索引还没赶上，重查回来还是有它。
        if asked > 0 {
            answer(&mut model, list(3_000, 0, "v1"));
        }
    }
    assert_eq!(asks, 1);
}

/// 连着请的重查合成一次，两次之间隔够了才发。
#[test]
fn quiet_queries_are_merged_and_spaced() {
    let mut model = showing(list(300, 0, "v1"));
    model.sidebar.requery_quietly();
    assert_eq!(requeried(&mut model).len(), 1, "头一次当场发");
    for _ in 0..5 {
        model.sidebar.requery_quietly();
    }
    answer(&mut model, list(300, 0, "v2"));
    assert!(requeried(&mut model).is_empty(), "刚查过");
    assert_eq!(model.sidebar.requery_due_in(), Some(1_000));
    model.sidebar.tick_requery(999);
    assert!(requeried(&mut model).is_empty());
    model.sidebar.tick_requery(1);
    assert_eq!(requeried(&mut model).len(), 1);
    answer(&mut model, list(300, 0, "v3"));
    model.sidebar.tick_requery(10_000);
    assert!(requeried(&mut model).is_empty(), "没有再请");
}

/// 排下的查询各是第几号。
fn sent(model: &mut ShellViewModel) -> Vec<u64> {
    let effects = model.sidebar.take_effects().into_iter();
    effects
        .filter_map(|effect| match effect {
            SidebarEffect::QuerySmartFolder { seq, .. } => Some(seq),
            _ => None,
        })
        .collect()
}

fn reply(model: &mut ShellViewModel, seq: u64, count: usize) {
    let result = SmartFolderResult {
        name: "参考".into(),
        query: Default::default(),
        unread: Vec::new(),
        found: VirtualQuery::of(list(count, 0, "v1")),
    };
    settle(model, seq, Ok(result));
}

fn settle(model: &mut ShellViewModel, seq: u64, result: Result<SmartFolderResult, String>) {
    let message = SidebarMessage::SidebarSmartFolderQueried {
        repo_id: repo(model),
        smart_folder_id: "参考".into(),
        seq,
        result,
    };
    model.reduce(ShellMessage::Sidebar(message));
}

/// 重查没查成：隔得一次比一次久再试两次，都不成才说，不再自己试；下一次来请重新算次数。
#[test]
fn a_failed_quiet_query_is_tried_again_a_few_times() {
    let mut model = showing(list(300, 0, "v1"));
    let busy = |model: &mut ShellViewModel| {
        let asked = sent(model);
        assert_eq!(asked.len(), 1, "同时只查一次");
        settle(model, asked[0], Err("数据库忙".into()));
    };
    for _ in 0..2 {
        // 读内容时发现版本变了，这个版本只来请这一次。
        model.sidebar.requery_quietly();
        for wait in [1_000, 2_000] {
            busy(&mut model);
            assert_eq!(model.sidebar.smart_error, "", "还在试，先不说");
            assert_eq!(model.sidebar.requery_due_in(), Some(wait));
            model.sidebar.tick_requery(wait - 1);
            assert!(sent(&mut model).is_empty(), "没到时候");
            model.sidebar.tick_requery(1);
        }
        busy(&mut model);
        assert_eq!(model.sidebar.smart_error, "数据库忙");
        assert_eq!(model.sidebar.requery_due_in(), None);
        model.sidebar.tick_requery(60_000);
        assert!(sent(&mut model).is_empty(), "试够了");
        assert_eq!(model.files.virtual_rows.len(), 300, "列表留着原来的");
    }
    model.sidebar.requery_quietly();
    busy(&mut model);
    model.sidebar.tick_requery(1_000);
    let again = sent(&mut model)[0];
    reply(&mut model, again, 9);
    assert_eq!(model.files.virtual_rows.len(), 9, "再试成了就换上");
    assert_eq!(model.sidebar.smart_error, "");
    assert_eq!(model.sidebar.requery_due_in(), None);
}

/// 一直没查成、又不停有人来请：还是隔够了才发一次，请的人多不会查得更勤。
#[test]
fn failing_queries_do_not_pile_up() {
    let mut model = showing(list(300, 0, "v1"));
    model.sidebar.requery_quietly();
    let mut asks = 0;
    for _ in 0..100 {
        for seq in sent(&mut model) {
            asks += 1;
            model.sidebar.requery_quietly();
            settle(&mut model, seq, Err("数据库忙".into()));
        }
        model.sidebar.requery_quietly();
        model.sidebar.tick_requery(100);
    }
    assert!((8..=11).contains(&asks), "十秒里发了 {asks} 次");
}

/// 静默重查还在途时改了条件：那次回来的不用，新的一次照常换上、清掉选择。
#[test]
fn an_answer_sent_before_the_conditions_changed_is_dropped() {
    let mut model = showing(list(300, 0, "v1"));
    model.files.selected = vec!["图/1.png".into()];
    model.sidebar.requery_quietly();
    let old = sent(&mut model)[0];
    model.sidebar.query_active_smart_folder();
    let new = sent(&mut model)[0];
    assert!(new > old);
    reply(&mut model, old, 5);
    assert_eq!(model.files.virtual_rows.len(), 300, "先发的不用");
    assert!(model.sidebar.smart_loading, "还在等新的");
    reply(&mut model, new, 9);
    assert_eq!(model.files.virtual_rows.len(), 9);
    assert!(model.files.selected.is_empty());
    reply(&mut model, old, 5);
    assert_eq!(model.files.virtual_rows.len(), 9);
}

/// 改的素材不在列表里时行的版本不变，不白白重铺一遍。
#[test]
fn an_edit_elsewhere_leaves_the_rows_alone() {
    let mut model = showing(list(300, 0, "v1"));
    let version = model.files.virtual_rows.version();
    model.files.edit_assets(|id| id == "没有", |_| {});
    model.files.edit_progress("没有", |_| {});
    assert_eq!(model.files.virtual_rows.version(), version);
    assert_eq!(content("a1").asset_id.as_deref(), Some("a1"));
}
