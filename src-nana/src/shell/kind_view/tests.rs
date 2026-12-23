//! 筛选到一种类型：进文件网格、出现这种类型的视图、换视图、退回去；成组卡片的进度和缺集。

use serde_json::json;

use super::*;
use crate::backend::services::repository::{AssetGroup, SmartFolderFilter};
use crate::shell::files::VirtualQuery;
use crate::shell::inspect::search::FilterList;
use crate::shell::plugin_ui::tests::bundled;
use crate::shell::plugin_ui::{PluginUis, UiPlace};
use crate::shell::sidebar::{SidebarEffect, SmartFolderResult};
use crate::shell::view_harness::ShellHarness;
use crate::shell::{
    DisplayMode, FileRow, FilesMessage, InspectMessage, ShellMessage, SidebarMessage,
};

const REPO: &str = "acceptance-repo";
const SERIES: &str = "momobako.library.anime/anime-series";
const WATCHING: &str = "momobako.library.anime/anime-watching";

/// 文件页，番剧插件已经装好。
fn model() -> ShellViewModel {
    let mut model = crate::shell::acceptance_gap_models()
        .into_iter()
        .find(|(name, _)| *name == "live-files-plain")
        .expect("文件页场景")
        .1;
    let (manifest, bundle) = bundled("library-anime");
    let plugins = std::slice::from_ref(&manifest);
    model.admin.plugin_uis = PluginUis::load(&[bundle], plugins, &PluginUis::default());
    model.admin.plugins = vec![manifest];
    model.files.display_mode = DisplayMode::Grid;
    model
}

/// 两部番剧：甲有 1、3 两集，看完第 1 集、第 3 集看到四成，缺第 2 集；乙只有一集。
fn episodes(model: &ShellViewModel) -> Vec<FileRow> {
    let file = model.files.rows.iter().find(|row| row.kind == "file");
    let file = file.expect("文件").clone();
    let row = |title: &str, number: i64, position, count, missing: Vec<i64>, progress| {
        let mut row = FileRow {
            path: format!("{title}{number}.mkv"),
            name: format!("{title}{number}.mkv"),
            asset_id: Some(format!("{title}{number}")),
            asset_kind: Some("anime".into()),
            asset_group: Some(AssetGroup {
                key: title.into(),
                label: "系列".into(),
                title: title.into(),
                subtitle: None,
                count,
                position,
                unit: Some("集".into()),
                missing,
            }),
            ..file.clone()
        };
        if let Some(progress) = progress {
            let progress: i64 = progress;
            row.metadata
                .insert("listeningProgress".into(), json!(progress));
        }
        row
    };
    vec![
        row("甲", 1, 1, 2, vec![2], Some(100)),
        row("甲", 3, 2, 2, vec![2], Some(40)),
        row("乙", 1, 1, 1, Vec::new(), None),
    ]
}

fn toggle_kind(kind: &str) -> ShellMessage {
    ShellMessage::Inspect(InspectMessage::ToggleFilter {
        key: FilterList::Kinds,
        value: kind.into(),
    })
}

/// 排下的按条件查询。
fn queried(model: &mut ShellViewModel) -> Option<String> {
    let effects = model.sidebar.take_effects();
    effects.into_iter().rev().find_map(|effect| match effect {
        SidebarEffect::QueryFilter { view_id, .. } => Some(view_id),
        _ => None,
    })
}

fn answer(id: String, rows: Vec<FileRow>, filter: SmartFolderFilter) -> ShellMessage {
    ShellMessage::Sidebar(SidebarMessage::SidebarSmartFolderQueried {
        repo_id: REPO.into(),
        smart_folder_id: id,
        result: Ok(SmartFolderResult {
            name: String::new(),
            filter,
            query: VirtualQuery {
                count: rows.len(),
                rows,
            },
        }),
    })
}

fn only_anime() -> SmartFolderFilter {
    SmartFolderFilter {
        asset_kinds: Some(vec!["anime".into()]),
        ..SmartFolderFilter::default()
    }
}

/// 筛到番剧，查询已经回来。
fn filtered() -> ShellHarness {
    let mut harness = ShellHarness::mount(model());
    harness.apply(toggle_kind("anime"));
    let id = queried(&mut harness.model).expect("要查网格");
    let rows = episodes(&harness.model);
    harness.apply(answer(id, rows, only_anime()));
    harness.flush();
    harness
}

fn listed(model: &ShellViewModel) -> Vec<&str> {
    let ctx = FileContext::from_model(model);
    let rows = model.files.listed_rows(&ctx);
    rows.iter().map(|row| row.path.as_str()).collect()
}

fn current(model: &ShellViewModel) -> Option<String> {
    ViewMenu::of(model).current
}

/// 插件的视图开着。
fn viewing(model: &ShellViewModel) -> bool {
    model.plugin_ui.surface(&UiPlace::View).is_some()
}

#[test]
fn filtering_to_one_kind_shows_the_grid_and_its_views() {
    let mut harness = filtered();
    let model = &harness.model;
    assert_eq!(model.workspace.panel, WorkspacePanel::SmartFolder);
    assert_eq!(model.sidebar.smart_title(), "全部");
    assert_eq!(filter_subline(model), "2 个系列");
    assert_eq!(filter_kinds(model), [("anime".into(), "番剧".into())]);
    let menu = ViewMenu::of(model);
    let labels = menu.items.iter().map(|item| item.label.as_str());
    assert_eq!(
        labels.collect::<Vec<_>>(),
        ["系列", "分集", "继续观看", "缺集"]
    );
    assert_eq!(menu.label, "番剧");
    assert_eq!(menu.current.as_deref(), Some(SERIES), "没选过用官方第一个");
    assert!(viewing(model));
    let query = active(model)
        .and_then(|(_, query)| query)
        .expect("视图的条件");
    assert_eq!(query["count"], 3);
    assert_eq!(query["groups"], 2);
    assert_eq!(query["filter"]["assetKinds"], json!(["anime"]));
    assert!(harness.find("缺第 2 集").is_some(), "成组卡片写缺哪一集");
    assert!(harness.find("类型：番剧").is_some());
    let status = harness.nodes().into_iter().find_map(|node| {
        let bounds = node.bounds;
        (node.label.as_deref() == Some("共 3 项")).then_some(bounds.y + bounds.height)
    });
    assert!(status.expect("状态条") <= 800.0, "视图把状态条挤出了窗口");
    harness.assert_same_as_fresh_mount();

    harness.apply(toggle_kind("anime"));
    assert_eq!(harness.model.workspace.panel, WorkspacePanel::Files);
    assert!(harness.model.sidebar.active_smart_folder_id.is_none());
    assert!(!viewing(&harness.model));
    assert!(ViewMenu::of(&harness.model).items.is_empty());
}

#[test]
fn views_are_remembered_for_the_kind() {
    let mut harness = filtered();
    let choose = |key: &str| ShellMessage::Files(FilesMessage::SetView(key.into()));
    harness.apply(choose(WATCHING));
    harness.flush();
    assert_eq!(listed(&harness.model), ["甲3.mkv"]);
    assert_eq!(filter_subline(&harness.model), "1 项");
    harness.assert_same_as_fresh_mount();

    // 去掉再筛回来，还是选过的那个；没有看到一半的就写一句说明。
    harness.apply(toggle_kind("anime"));
    harness.apply(toggle_kind("anime"));
    let id = queried(&mut harness.model).expect("再查一次");
    harness.apply(answer(id, Vec::new(), only_anime()));
    harness.flush();
    assert_eq!(current(&harness.model).as_deref(), Some(WATCHING));
    assert!(harness.find("没有看到一半的分集").is_some());

    harness.apply(ShellMessage::Files(FilesMessage::SetDisplayMode(
        DisplayMode::Masonry,
    )));
    assert_eq!(current(&harness.model), None, "通用布局也按类型记住");
    assert!(!viewing(&harness.model));
}

#[test]
fn an_answer_for_older_conditions_is_dropped() {
    let mut model = model();
    model.reduce(toggle_kind("anime"));
    let old = queried(&mut model).expect("第一次");
    model.reduce(toggle_kind("video"));
    let new = queried(&mut model).expect("第二次");
    let rows = episodes(&model);
    model.reduce(answer(old, rows.clone(), only_anime()));
    assert!(listed(&model).is_empty(), "先发的查询后到，不能用");
    model.reduce(answer(new, rows, only_anime()));
    assert_eq!(listed(&model).len(), 3);
    assert!(
        ViewMenu::of(&model).items.is_empty(),
        "两种类型时没有类型视图"
    );
}

#[test]
fn a_smart_folder_with_one_kind_uses_its_views_too() {
    let mut model = model();
    let open = |model: &mut ShellViewModel, filter| {
        model.workspace.panel = WorkspacePanel::SmartFolder;
        model.sidebar.active_smart_folder_id = Some("s".into());
        let rows = episodes(model);
        model.reduce(answer("s".into(), rows, filter));
        current(model)
    };
    assert_eq!(open(&mut model, only_anime()).as_deref(), Some(SERIES));
    let either = SmartFolderFilter {
        match_mode: Some("or".into()),
        ..only_anime()
    };
    assert_eq!(open(&mut model, either), None);
}

#[test]
fn a_watched_group_counts_its_episodes() {
    let mut harness = filtered();
    harness.apply(ShellMessage::Files(FilesMessage::SetDisplayMode(
        DisplayMode::Modular,
    )));
    harness.flush();
    assert!(harness.find("系列 · 已看 1 / 2 集").is_some());
}
