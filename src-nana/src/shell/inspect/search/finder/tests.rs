//! 搜索框归约的测试：选建议变成条件、数量只认最近一次、去别处条件不留、打开命中条件留着。

use super::*;
use crate::shell::acceptance_scene;
use crate::shell::workspace::WorkspacePanel;

fn model() -> ShellViewModel {
    let mut model = acceptance_scene("live-files-plain");
    model.reduce(ShellMessage::Finder(FinderMessage::Close));
    model
}

fn send(model: &mut ShellViewModel, message: FinderMessage) {
    model.reduce(ShellMessage::Finder(message));
}

fn typed(model: &mut ShellViewModel, text: &str) {
    send(model, FinderMessage::SetText(text.into()));
}

/// 照原文找那一条是第几条。
fn text_row(model: &ShellViewModel) -> usize {
    let rows = suggest::list(model);
    rows.iter()
        .position(|row| row.pick == Pick::Text)
        .expect("照原文找")
}

/// 按打的字找的那几条。
fn words(model: &ShellViewModel) -> Vec<String> {
    let mut found = Vec::new();
    for item in &model.inspect.criteria.items {
        item.each_field(&mut |leaf| {
            if leaf.field == fields::TEXT {
                found.extend(fields::values(leaf));
            }
        });
    }
    found
}

fn viewing(model: &ShellViewModel) -> bool {
    model.workspace.panel == WorkspacePanel::SmartFolder && model.sidebar.filter_view().is_some()
}

/// 打字不改结果；照原文找成为条件，看的是文件网格；再加一次接在后面；去掉以后回到文件。
#[test]
fn words_become_a_condition_only_when_picked() {
    let mut model = model();
    typed(&mut model, "海 ");
    assert!(model.inspect.criteria.is_empty());
    assert_eq!(model.workspace.panel, WorkspacePanel::Files);
    let index = text_row(&model);
    send(&mut model, FinderMessage::Pick(index));
    assert!(viewing(&model));
    assert_eq!(words(&model), ["海"]);
    assert!(!model.inspect.search_ui.finder.open, "选了就收起");
    assert_eq!(model.inspect.search_ui.finder.text, "");
    assert!(
        !model
            .inspect
            .take_effects()
            .iter()
            .any(|effect| matches!(effect, InspectEffect::Search { .. })),
        "网格自己查，不再要一份命中列表"
    );
    typed(&mut model, "山");
    let index = text_row(&model);
    send(&mut model, FinderMessage::Pick(index));
    assert_eq!(words(&model), ["海", "山"]);
    send(&mut model, FinderMessage::RemoveLast);
    assert_eq!(words(&model), ["海"], "一次去掉一条");
    send(&mut model, FinderMessage::RemoveLast);
    assert!(model.inspect.criteria.is_empty());
    assert_eq!(model.workspace.panel, WorkspacePanel::Files);
}

/// 方向键在建议里走、到头停下，回车选高亮的一条；没打字时不选任何一条。
#[test]
fn arrows_move_and_enter_picks() {
    let mut model = model();
    send(&mut model, FinderMessage::Open);
    send(&mut model, FinderMessage::Submit);
    assert_eq!(model.workspace.panel, WorkspacePanel::Files);
    typed(&mut model, "红");
    assert_eq!(model.inspect.search_ui.finder.highlighted, Some(0));
    send(&mut model, FinderMessage::Move(-1));
    assert_eq!(model.inspect.search_ui.finder.highlighted, Some(0));
    for _ in 0..9 {
        send(&mut model, FinderMessage::Move(1));
    }
    let last = suggest::list(&model).len() - 1;
    assert_eq!(model.inspect.search_ui.finder.highlighted, Some(last));
    typed(&mut model, "红");
    send(&mut model, FinderMessage::Submit);
    assert_eq!(model.inspect.criteria.chosen(fields::COLOR), ["红色"]);
    assert!(viewing(&model));
}

/// 停下打字才数，带着现有条件；接着打以后先前的答复不算数。
#[test]
fn only_the_latest_count_is_kept() {
    let mut model = model();
    model.inspect.criteria.items = vec![Condition::field(fields::COLOR, "near", vec!["红色"])];
    let mut counted = Vec::new();
    for text in ["海", "海边"] {
        typed(&mut model, text);
        for _ in 0..40 {
            let step = crate::frame_clock::FrameStep::millis(16);
            crate::shell::poll_timers(&mut model, step);
        }
        for effect in model.inspect.take_effects() {
            if let InspectEffect::CountText {
                generation,
                request,
            } = effect
            {
                assert!(format!("{request:?}").contains("红色"), "带着现有条件");
                counted.push((generation, format!("{request:?}")));
            }
        }
    }
    assert_eq!(counted.len(), 2);
    assert!(!counted[0].1.contains("海边") && counted[1].1.contains("海边"));
    let answer = |generation, count| FinderMessage::TextCounted {
        generation,
        result: Ok(count),
    };
    send(&mut model, answer(counted[0].0, 9));
    assert_eq!(model.inspect.search_ui.finder.count, None);
    send(&mut model, answer(counted[1].0, 3));
    assert_eq!(model.inspect.search_ui.finder.count, Some(3));
}

/// 没有条件时选文件夹是去那里；有条件时改成在那里找。
#[test]
fn picking_a_folder_opens_it_or_narrows_the_search() {
    let mut model = model();
    let folder = model.sidebar.folders[0].clone();
    typed(&mut model, &folder.label);
    let rows = suggest::list(&model);
    let index = |rows: &[suggest::Suggestion]| {
        rows.iter()
            .position(|row| row.pick == Pick::Folder(folder.path.clone()))
            .expect("文件夹建议")
    };
    send(&mut model, FinderMessage::Pick(index(&rows)));
    assert_eq!(model.sidebar.current_directory, folder.path);
    assert_eq!(model.workspace.panel, WorkspacePanel::Files);

    typed(&mut model, "红色");
    send(&mut model, FinderMessage::Submit);
    typed(&mut model, &folder.label);
    let rows = suggest::list(&model);
    send(&mut model, FinderMessage::Pick(index(&rows)));
    assert!(viewing(&model));
    assert_eq!(model.inspect.search_ui.filter.scope.path, folder.path);
    let conditions = pills::list(&model);
    assert_eq!(conditions[0].kind, PillKind::Folder);
    send(&mut model, FinderMessage::Remove(PillKind::Folder));
    assert_eq!(model.inspect.search_ui.filter.scope.path, "");
    assert!(viewing(&model), "还有红色");
}

/// 去了别的页面或文件夹，条件不留；收起侧栏这些不算离开。
#[test]
fn leaving_the_results_drops_the_conditions() {
    let red = |model: &mut ShellViewModel| {
        typed(model, "红色");
        send(model, FinderMessage::Submit);
        assert!(viewing(model));
    };
    for (shown, away) in [
        (
            "回收站",
            ShellMessage::SetWorkspacePanel(WorkspacePanel::Trash),
        ),
        (
            "文件",
            ShellMessage::SetWorkspacePanel(WorkspacePanel::Files),
        ),
    ] {
        let mut model = model();
        red(&mut model);
        model.reduce(away);
        assert!(
            pills::list(&model).is_empty() && !viewing(&model),
            "{shown}"
        );
    }
    let mut model = model();
    red(&mut model);
    model.apply_open_folder("assets".into());
    model.reduce(ShellMessage::ToggleSidebar);
    assert!(pills::list(&model).is_empty(), "去了文件夹");
    red(&mut model);
    model.reduce(ShellMessage::ToggleSidebar);
    assert_eq!(model.inspect.criteria.chosen(fields::COLOR), ["红色"]);
}

/// 更多条件的快捷键：展开、再按收起；打字时先让出地方给建议。
#[test]
fn more_conditions_open_close_and_step_aside() {
    let mut model = model();
    send(&mut model, FinderMessage::OpenMore);
    assert!(model.inspect.filter_bar_open && FinderState::shown(&model));
    typed(&mut model, "红");
    assert!(!model.inspect.filter_bar_open && model.inspect.search_ui.finder.open);
    send(&mut model, FinderMessage::OpenMore);
    assert!(model.inspect.filter_bar_open);
    send(&mut model, FinderMessage::OpenMore);
    assert!(!model.inspect.filter_bar_open && !model.inspect.search_ui.finder.open);
}

/// 去掉文件夹条件只管这一次：条件清空以后，再找又是在眼前的文件夹里找。
#[test]
fn the_scope_returns_with_the_folder() {
    let mut model = model();
    model.files.current_path = "assets".into();
    model.reduce(ShellMessage::ToggleSidebar);
    let red = |model: &mut ShellViewModel| {
        typed(model, "红色");
        send(model, FinderMessage::Submit);
    };
    red(&mut model);
    assert_eq!(model.inspect.search_ui.filter.scope.path, "assets");
    send(&mut model, FinderMessage::Remove(PillKind::Folder));
    assert_eq!(model.inspect.search_ui.filter.scope.path, "");
    send(&mut model, FinderMessage::RemoveLast);
    assert!(pills::list(&model).is_empty());
    red(&mut model);
    assert_eq!(model.inspect.search_ui.filter.scope.path, "assets");
}

/// 展开更多条件时看不见建议：方向键不动，回车先回到建议。
#[test]
fn hidden_suggestions_cannot_be_picked() {
    let mut model = model();
    send(&mut model, FinderMessage::OpenMore);
    send(&mut model, FinderMessage::Move(1));
    assert_eq!(model.inspect.search_ui.finder.highlighted, None);
    send(&mut model, FinderMessage::Submit);
    assert!(pills::list(&model).is_empty());

    typed(&mut model, "红色");
    send(&mut model, FinderMessage::OpenMore);
    send(&mut model, FinderMessage::Submit);
    assert!(pills::list(&model).is_empty() && !model.inspect.filter_bar_open);
    assert_eq!(model.inspect.search_ui.finder.text, "红色");
    send(&mut model, FinderMessage::Submit);
    assert_eq!(model.inspect.criteria.chosen(fields::COLOR), ["红色"]);
}

/// 打着字再点颜色：先前数的不算了，按新的条件重数。
#[test]
fn a_new_condition_counts_again() {
    let mut model = model();
    let count = |model: &mut ShellViewModel| {
        for _ in 0..40 {
            let step = crate::frame_clock::FrameStep::millis(16);
            crate::shell::poll_timers(model, step);
        }
        model
            .inspect
            .take_effects()
            .into_iter()
            .find_map(|effect| match effect {
                InspectEffect::CountText {
                    generation,
                    request,
                } => Some((generation, request)),
                _ => None,
            })
            .expect("问数量")
    };
    // 正看着全部资源库的结果时也按当前资源库数。
    model.inspect.criteria.items = items_of(parse_query("图"));
    model.inspect.search_ui.everywhere = true;
    typed(&mut model, "人");
    let (first, request) = count(&mut model);
    assert!(request.repo_id.is_some());
    let answer = |generation| FinderMessage::TextCounted {
        generation,
        result: Ok(31),
    };
    send(&mut model, answer(first));
    assert_eq!(model.inspect.search_ui.finder.count, Some(31));
    model.reduce(ShellMessage::Inspect(InspectMessage::ToggleValue {
        field: "media.color".into(),
        value: "红色".into(),
    }));
    assert_eq!(model.inspect.search_ui.finder.count, None);
    send(&mut model, answer(first));
    assert_eq!(model.inspect.search_ui.finder.count, None, "晚到的不算");
    let (_, request) = count(&mut model);
    assert!(format!("{request:?}").contains("红色"));
}

/// 在全部资源库里找时选文件夹，就只在那个文件夹里找。
#[test]
fn a_folder_ends_searching_everywhere() {
    let mut model = model();
    model.inspect.criteria.items = items_of(parse_query("图"));
    model.inspect.search_ui.everywhere = true;
    let folder = model.sidebar.folders[0].clone();
    typed(&mut model, &folder.label);
    let rows = suggest::list(&model);
    let index = rows
        .iter()
        .position(|row| row.pick == Pick::Folder(folder.path.clone()))
        .expect("文件夹建议");
    send(&mut model, FinderMessage::Pick(index));
    assert!(!model.inspect.search_ui.everywhere && viewing(&model));
    assert_eq!(pills::list(&model)[0].kind, PillKind::Folder);
}

/// 从结果打开一条以后条件留着；再去别的页面就不留。
#[test]
fn conditions_stay_with_an_opened_hit_only() {
    let mut model = model();
    model.inspect.criteria.items = items_of(parse_query("图"));
    model.inspect.search_ui.everywhere = true;
    model.workspace.panel = WorkspacePanel::Search;
    model.reduce(ShellMessage::ToggleSidebar);
    let row = super::super::SearchRow {
        repo_id: model.workspace.active_repo_id.clone().expect("资源库"),
        asset_id: "asset".into(),
        path: "assets/图.png".into(),
        ..Default::default()
    };
    super::super::open_hit(&mut model, row);
    model.reduce(ShellMessage::ToggleSidebar);
    assert_eq!(model.workspace.panel, WorkspacePanel::Files);
    assert_eq!(words(&model), ["图"]);
    model.reduce(ShellMessage::SetWorkspacePanel(WorkspacePanel::Logs));
    assert!(pills::list(&model).is_empty());
}
