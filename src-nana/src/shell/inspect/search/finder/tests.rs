//! 搜索框归约的测试：选建议变成条件、数量只认最近一次、去别处条件不留、打开命中条件留着。

use super::*;
use crate::shell::acceptance_gap_models;
use crate::shell::workspace::WorkspacePanel;

fn model() -> ShellViewModel {
    let mut model = acceptance_gap_models()
        .into_iter()
        .find(|(name, _)| *name == "live-files-plain")
        .expect("场景")
        .1;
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

fn viewing(model: &ShellViewModel) -> bool {
    model.workspace.panel == WorkspacePanel::SmartFolder && model.sidebar.filter_view().is_some()
}

/// 打字不改结果；照原文找成为条件，看的是文件网格；再加一次接在后面；去掉以后回到文件。
#[test]
fn words_become_a_condition_only_when_picked() {
    let mut model = model();
    typed(&mut model, "海 ");
    assert_eq!(model.inspect.query, "");
    assert_eq!(model.workspace.panel, WorkspacePanel::Files);
    let index = text_row(&model);
    send(&mut model, FinderMessage::Pick(index));
    assert!(viewing(&model));
    assert_eq!(model.inspect.query, "海");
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
    assert_eq!(model.inspect.query, "海 山");
    send(&mut model, FinderMessage::RemoveLast);
    assert_eq!(model.inspect.query, "");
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
    assert_eq!(model.inspect.filters.colors, ["红色"]);
    assert!(viewing(&model));
}

/// 停下打字才数，带着现有条件；接着打以后先前的答复不算数。
#[test]
fn only_the_latest_count_is_kept() {
    let mut model = model();
    model.inspect.filters.colors = vec!["红色".into()];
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
                counted.push((generation, request.query));
            }
        }
    }
    let queries = counted.iter().map(|(_, query)| query.as_str());
    assert_eq!(queries.collect::<Vec<_>>(), ["海", "海边"]);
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
    let conditions = conditions::list(&model);
    assert_eq!(conditions[0].condition, Condition::Folder);
    send(&mut model, FinderMessage::Remove(Condition::Folder));
    assert_eq!(model.inspect.search_ui.filter.scope.path, "");
    assert!(viewing(&model), "还有红色");
}

/// 去了别的页面或文件夹，条件不留；在结果里打开素材再回来，条件还在。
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
            conditions::list(&model).is_empty() && !viewing(&model),
            "{shown}"
        );
    }
    let mut model = model();
    red(&mut model);
    model.apply_open_folder("assets".into());
    model.reduce(ShellMessage::ToggleSidebar);
    assert!(conditions::list(&model).is_empty(), "去了文件夹");
    red(&mut model);
    model.reduce(ShellMessage::ToggleSidebar);
    assert_eq!(model.inspect.filters.colors, ["红色"]);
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
