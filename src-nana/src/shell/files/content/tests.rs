//! 查询结果的内容按需读：先读露出来的，补上以后行不动；翻页中途删了、改了、换了版本；选择认素材不认路径。

use std::collections::{BTreeMap, HashSet};

use nana_ui::runtime::StableNodeId;

use super::*;
use crate::backend::services::repository::{EntryListGroup, EntryRowGroup};
use crate::shell::sidebar::SmartFolderResult;
use crate::shell::view_harness::ShellHarness;
use crate::shell::{FilesMessage, ShellMessage, ShellViewModel, SidebarEffect, SidebarMessage};

/// 这么多件，每三件一组，前面 `grouped` 组。
pub(in crate::shell) fn list(count: usize, grouped: usize, revision: &str) -> EntryList {
    EntryList {
        revision: Some(revision.into()),
        seed: Some(7),
        total: count,
        kinds: vec!["image".into()],
        groups: (0..grouped)
            .map(|index| EntryListGroup {
                key: format!("组{index}"),
                label: "组".into(),
                title: format!("第 {index} 组"),
                count: 3,
                ..EntryListGroup::default()
            })
            .collect(),
        rows: (0..count)
            .map(|index| EntryRow {
                asset_id: format!("a{index}"),
                path: format!("图/{index}.png"),
                kind: Some(0),
                aspect: Some(1.5),
                pictured: true,
                size_bytes: 1000 + index as i64,
                collected_at: "2026-10-04T10:00:00Z".into(),
                group: (index < grouped * 3).then_some(EntryRowGroup {
                    index: index / 3,
                    position: index % 3 + 1,
                }),
                ..EntryRow::default()
            })
            .collect(),
        ..EntryList::default()
    }
}

/// 清单里这一件的全部内容。
pub(in crate::shell) fn content(id: &str) -> FileRow {
    let index = id.trim_start_matches('a').parse::<usize>().expect("编号");
    FileRow {
        path: format!("图/{index}.png"),
        name: format!("{index}.png"),
        kind: "file".into(),
        asset_id: Some(id.into()),
        asset_kind: Some("image".into()),
        extension: Some("png".into()),
        size_bytes: 1000 + index as i64,
        size_label: "1 KB".into(),
        modified_at: "2026-10-05T10:00:00Z".into(),
        thumbnail_path: Some(format!("/thumbs/{index}.png")),
        pixel_width: 300,
        pixel_height: 200,
        tags: vec![format!("标签{index}")],
        metadata: BTreeMap::from([("rating".to_string(), 3.into())]),
        ..FileRow::default()
    }
}

/// 智能文件夹面板开着，结果是这份清单，内容都还没有。
pub(in crate::shell) fn showing(list: EntryList) -> ShellViewModel {
    let mut model = crate::shell::acceptance_scene("smart-folder");
    model.sidebar.active_smart_folder_id = Some("参考".into());
    model.files.selected.clear();
    model.files.primary = None;
    answer(&mut model, list);
    model.files.take_effects();
    model.sidebar.take_effects();
    model
}

fn answer(model: &mut ShellViewModel, list: EntryList) {
    let result = SmartFolderResult {
        name: "参考".into(),
        query: Default::default(),
        unread: Vec::new(),
        found: VirtualQuery::of(list),
    };
    let message = SidebarMessage::SidebarSmartFolderQueried {
        repo_id: repo(model),
        smart_folder_id: "参考".into(),
        result: Ok(result),
    };
    model.reduce(ShellMessage::Sidebar(message));
}

fn repo(model: &ShellViewModel) -> String {
    model.workspace.active_repo_id.clone().expect("仓库")
}

/// 这几张卡片露出来，等到该读的时候。
fn mount(model: &mut ShellViewModel, range: std::ops::Range<usize>) {
    let cards = range.map(|index| format!("图/{index}.png")).collect();
    model.files.note_mounted_cards(cards);
    let (repo, now) = (repo(model), model.files.prefetch_clock + CONTENT_IDLE_MS);
    model.files.poll_content(Some(&repo), now);
}

/// 排下的那一批读取要哪些。
pub(in crate::shell) fn asked(model: &mut ShellViewModel) -> Option<Vec<String>> {
    let effects = model.files.take_effects().into_iter();
    let mut asked = effects.filter_map(|effect| match effect {
        FilesEffect::LoadContent { asset_ids, .. } => Some(asset_ids),
        _ => None,
    });
    let first = asked.next();
    assert!(asked.next().is_none(), "同时只读一批");
    first
}

fn deliver(model: &mut ShellViewModel, page: ContentPage) {
    let message = FilesMessage::ContentLoaded {
        repo_id: repo(model),
        result: Ok(page),
    };
    model.reduce(ShellMessage::Files(message));
}

pub(in crate::shell) fn page(ids: &[String], revision: &str) -> ContentPage {
    ContentPage {
        revision: Some(revision.into()),
        progress_revision: Some("p1".into()),
        rows: ids.iter().map(|id| content(id)).collect(),
    }
}

/// 静默重查了几次，带的什么种子。
fn requeried(model: &mut ShellViewModel) -> Vec<Option<u64>> {
    let effects = model.sidebar.take_effects().into_iter();
    effects
        .filter_map(|effect| match effect {
            SidebarEffect::QuerySmartFolder { seed, .. } => Some(seed),
            _ => None,
        })
        .collect()
}

#[test]
fn mounted_rows_are_read_first_and_filled_in_place() {
    let mut model = showing(list(5_000, 0, "v1"));
    assert_eq!(asked(&mut model), None, "什么也没露出来");
    mount(&mut model, 1_000..1_030);
    let ids = asked(&mut model).expect("露出来的要读");
    assert_eq!(ids[0], "a1000");
    assert_eq!(ids.len(), 30 + AHEAD * 2);
    let has = |id: &str| ids.iter().any(|known| known == id);
    assert!(has("a900") && has("a1129") && !has("a899") && !has("a1130"));

    // 在途时又翻走了，等这一批回来再读新的。
    mount(&mut model, 3_000..3_030);
    assert_eq!(asked(&mut model), None);
    let version = model.files.virtual_rows.version();
    deliver(&mut model, page(&ids, "v1"));
    assert_eq!(model.files.virtual_rows.version(), version, "行没有换");
    assert_eq!(model.files.virtual_rows[1_000].tags, ["标签1000"]);
    assert!(model.files.virtual_rows[2_000].blank());
    assert_eq!(asked(&mut model).expect("接着读")[0], "a3000");
    assert!(requeried(&mut model).is_empty());
}

/// 折着的组：露出来的是领头的，组里别的也要读，画面和时长都写在组的卡片上。
#[test]
fn members_of_a_mounted_group_are_read_too() {
    let mut spread = list(4_000, 1, "v1");
    // 第三个成员排在很后面。
    spread.rows.swap(2, 3_900);
    let mut model = showing(spread);
    mount(&mut model, 0..1);
    let ids = asked(&mut model).expect("内容");
    assert!(ids.contains(&"a2".to_string()), "{ids:?}");
    deliver(&mut model, page(&ids, "v1"));
    let group = model.files.virtual_rows[0].asset_group.as_ref();
    assert_eq!(group.expect("组留着").title, "第 0 组");
}

/// 读的时候发现文件没了：当场去掉，连同选择，再静默重查一次。
#[test]
fn a_missing_file_leaves_the_list_and_the_selection() {
    let mut model = showing(list(300, 0, "v1"));
    model.files.selected = vec!["图/3.png".into(), "图/4.png".into()];
    mount(&mut model, 0..20);
    let mut ids = asked(&mut model).expect("内容");
    ids.retain(|id| id != "a3");
    deliver(&mut model, page(&ids, "v2"));
    assert_eq!(model.files.virtual_rows.len(), 299);
    assert_eq!(model.files.selected, ["图/4.png"]);
    assert_eq!(requeried(&mut model), [Some(7)], "照原来的种子重查");
}

/// 版本变了只重查一次；清单没有版本、后来有了的也算。
#[test]
fn a_new_revision_is_asked_about_once() {
    for listed in [Some("v1"), None] {
        let mut found = list(2_000, 0, "");
        found.revision = listed.map(str::to_string);
        let mut model = showing(found.clone());
        mount(&mut model, 0..20);
        let ids = asked(&mut model).expect("内容");
        deliver(&mut model, page(&ids, "v2"));
        assert_eq!(requeried(&mut model).len(), 1, "{listed:?}");

        // 重查回来还是说不准：同一个版本不再请。
        answer(&mut model, found);
        assert!(!model.files.virtual_rows[0].blank(), "沿用读过的");
        mount(&mut model, 1_000..1_020);
        let ids = asked(&mut model).expect("内容");
        deliver(&mut model, page(&ids, "v2"));
        assert!(requeried(&mut model).is_empty(), "{listed:?}");
    }
}

/// 播放时进度一直在变：没用到进度的列表不理它，用到的等停下来再重查。
#[test]
fn progress_never_moves_the_list_while_playing() {
    for follows in [false, true] {
        let mut found = list(2_000, 0, "v1");
        found.progress_revision = follows.then(|| "p0".into());
        let mut model = showing(found);
        model.player.wants_playing = true;
        for start in [0, 500] {
            mount(&mut model, start..start + 20);
            let ids = asked(&mut model).expect("内容");
            deliver(&mut model, page(&ids, "v1"));
            assert!(requeried(&mut model).is_empty(), "正在放");
        }
        model.player.wants_playing = false;
        model.reduce(ShellMessage::Files(FilesMessage::CloseEntryMenu));
        assert_eq!(requeried(&mut model).len(), usize::from(follows));
        model.reduce(ShellMessage::Files(FilesMessage::CloseEntryMenu));
        assert!(requeried(&mut model).is_empty());
    }
}

/// 在途时打了分：回来的可能是改之前的，丢掉再读。
#[test]
fn content_read_before_an_edit_is_dropped() {
    let mut model = showing(list(300, 0, "v1"));
    mount(&mut model, 0..20);
    let ids = asked(&mut model).expect("内容");
    let edited = &mut model.files.virtual_rows[0];
    edited.tags = vec!["刚加的".into()];
    deliver(&mut model, page(&ids, "v1"));
    assert_eq!(model.files.virtual_rows[0].tags, ["刚加的"]);
    assert!(asked(&mut model).is_some(), "再读一次");
}

/// 静默重查以后，选着的改了名就跟过去；原来的路径上换成别的文件时不算选着。
#[test]
fn the_selection_follows_the_asset_not_the_path() {
    let mut model = showing(list(300, 0, "v1"));
    model.files.selected = vec!["图/1.png".into(), "图/2.png".into(), "图/3.png".into()];
    model.files.primary = Some("图/1.png".into());
    model.sidebar.requery_quietly();
    let mut moved = list(300, 0, "v2");
    moved.rows[1].path = "图/改过名.png".into();
    moved.rows[2].asset_id = "a9999".into();
    answer(&mut model, moved);
    assert_eq!(model.files.selected, ["图/改过名.png", "图/3.png"]);
    assert_eq!(model.files.primary.as_deref(), Some("图/改过名.png"));
}

/// 全选以后内容一批批读完；动文件时每一个都带着编号，不用等内容。
#[test]
fn everything_selected_is_read_in_batches() {
    let mut model = showing(list(2_500, 0, "v1"));
    model.reduce(ShellMessage::Files(FilesMessage::SelectAll));
    assert_eq!(model.files.selected.len(), 2_500);
    let ctx = FileContext::from_model(&model);
    let expected = model.files.expected_of(&ctx, &model.files.selected);
    assert_eq!(expected.len(), 2_500);
    assert_eq!(expected[9].asset_id, "a9");
    let mut read = HashSet::new();
    let mut batches = 0;
    while let Some(ids) = asked(&mut model) {
        assert!(ids.len() <= SELECTED_PAGE);
        read.extend(ids.iter().cloned());
        deliver(&mut model, page(&ids, "v1"));
        batches += 1;
        assert!(batches < 9, "读完就停");
    }
    assert_eq!(read.len(), 2_500);
    assert_eq!(model.files.content.unread, 0);
}

/// 读不回来的不在同一份结果里反复试；代表整个文件夹的按文件夹的路径核对。
#[test]
fn a_failed_read_is_not_repeated() {
    let mut found = list(300, 0, "v1");
    found.rows[0].work_folder = Some("图".into());
    let mut model = showing(found);
    let ctx = FileContext::from_model(&model);
    let whole = model.files.expected_of(&ctx, &["图".to_string()]);
    assert_eq!((whole[0].path.as_str(), whole.len()), ("图", 1));
    mount(&mut model, 0..20);
    asked(&mut model).expect("内容");
    let message = FilesMessage::ContentLoaded {
        repo_id: repo(&model),
        result: Err("断了".into()),
    };
    model.reduce(ShellMessage::Files(message));
    assert_eq!(asked(&mut model), None);
    assert!(model.files.virtual_rows[0].blank());
}

/// 内容补上时只写变了的那几张：卡片节点不换、位置不动，画出来和重新挂载的一样。
#[test]
fn filling_content_keeps_the_cards_in_place() {
    for grouped in [0, 4] {
        let mut found = list(400, grouped, "v1");
        found.rows[2].kind = None;
        let mut harness = ShellHarness::mount(showing(found));
        // 哪些露出来由窗口在每一帧报上来，这里照样报一次。
        mount(&mut harness.model, 0..40);
        let ids = asked(&mut harness.model).expect("内容");
        harness.sync();
        harness.flush();
        let before = cards(&harness);
        assert!(before.len() > 5, "{}", before.len());
        let message = FilesMessage::ContentLoaded {
            repo_id: repo(&harness.model),
            result: Ok(page(&ids, "v1")),
        };
        harness.apply(ShellMessage::Files(message));
        harness.flush();
        let after = cards(&harness);
        assert_eq!(before, after, "每三件一组的前 {grouped} 组");
        let again = ShellHarness::mount(harness.model.clone());
        assert_eq!(texts(&harness), texts(&again));
    }
}

/// 建出来的卡片：键、节点和位置。
fn cards(harness: &ShellHarness) -> Vec<(String, StableNodeId, [f32; 2])> {
    let context = harness.document().context();
    let order = context
        .world()
        .document_order(harness.document().document());
    let mut cards = Vec::new();
    for id in order {
        let Some(path) = context.assembly_path(id) else {
            continue;
        };
        let key = path.rsplit('/').next().unwrap_or_default();
        if key.starts_with("file-row-") {
            let (x, y) = harness.center(id);
            cards.push((key.to_string(), id, [x, y]));
        }
    }
    cards
}

fn texts(harness: &ShellHarness) -> Vec<(Option<String>, Option<String>)> {
    let nodes = harness.nodes().into_iter();
    nodes
        .map(|node| {
            (
                node.label.map(|label| label.to_string()),
                node.value.map(|value| value.to_string()),
            )
        })
        .collect()
}
