//! 在封面视图里选几组、把整组拿出去：选法、数目、复制、拖出、导出、菜单和命令。

use super::*;
use crate::backend::services::repository::{TakeFailure, TakeTarget};
use crate::shell::acceptance::library_scenes::{answer, music, scene, send};
use crate::shell::commands::Command;
use crate::shell::files::{FilesMessage, MoveStep, NavigationKey};
use crate::shell::input::{HeldModifiers, InputMessage};
use crate::shell::take::{
    CopiedGroups, ExportMessage, ExportView, TakeEffect, TakeMessage, preparing_text,
};
use crate::shell::{ShellMessage, files_view};

fn albums() -> ShellViewModel {
    scene(music(), "albums")
}

fn click(model: &mut ShellViewModel, group_id: &str, shift: bool, command: bool) {
    model.input.modifiers = HeldModifiers { shift, command };
    send(
        model,
        &music(),
        LibraryViewMessage::SelectGroup(group_id.into()),
    );
    model.input.modifiers = HeldModifiers::default();
}

fn chosen(model: &ShellViewModel) -> Vec<String> {
    let groups = model.library_views.chosen_groups();
    groups.map_or_else(Vec::new, |groups| groups.group_ids.clone())
}

fn take(model: &mut ShellViewModel, message: TakeMessage) -> Vec<TakeEffect> {
    model.take.take_effects();
    model.reduce(ShellMessage::Take(message));
    model.take.take_effects()
}

/// 单击、Ctrl、Shift、全选、方向键加 Shift 和框选，都按显示的次序交。
#[test]
fn covers_are_chosen_like_files() {
    let mut model = albums();
    click(&mut model, "潮汐记", false, false);
    click(&mut model, "夜航", false, true);
    assert_eq!(chosen(&model), ["夜航", "潮汐记"]);
    assert!(model.library_views.selected_group().is_none(), "选着两张");
    click(&mut model, "夜航", false, true);
    assert_eq!(chosen(&model), ["潮汐记"]);
    assert_eq!(
        model
            .library_views
            .primary_group()
            .map(|group| &*group.label),
        Some("潮汐记")
    );
    click(&mut model, "夜航", true, false);
    assert_eq!(chosen(&model).len(), 3, "从锚点到这里");

    let files = |message| ShellMessage::Files(message);
    model.reduce(files(FilesMessage::ClearSelection));
    assert!(chosen(&model).is_empty());
    let step = |extend| {
        files(FilesMessage::MoveSelection(MoveStep {
            direction: NavigationKey::Right,
            extend,
        }))
    };
    model.reduce(step(false));
    model.reduce(step(true));
    assert_eq!(chosen(&model), ["夜航", "山谷来信"]);
    model.reduce(files(FilesMessage::SelectAll));
    assert_eq!(chosen(&model).len(), model.library_views.groups().len());
    model.reduce(ShellMessage::Input(InputMessage::BoxSelect {
        paths: vec!["潮汐记".into()],
        append: false,
    }));
    assert_eq!(chosen(&model), ["潮汐记"]);
}

/// 复制和复制路径只交组的标识，写剪贴板在后台；没带上的说一声。
#[test]
fn copying_hands_over_the_groups() {
    let mut model = albums();
    click(&mut model, "夜航", false, false);
    click(&mut model, "山谷来信", false, true);
    let effects = take(&mut model, TakeMessage::Copy);
    let [
        TakeEffect::CopyGroups {
            ticket,
            request,
            only_paths: false,
            ..
        },
    ] = effects.as_slice()
    else {
        panic!("{effects:?}");
    };
    assert!(request.items.is_empty() && request.target == TakeTarget::Staging);
    let groups = request.groups.as_ref().expect("整组");
    assert_eq!(groups.group_ids, ["夜航", "山谷来信"]);
    assert_eq!(groups.group_by[0], "album");
    assert!(!groups.sort.is_empty(), "组里照曲目排");

    let done = CopiedGroups {
        failed: vec![TakeFailure {
            path: "夜航/01 出港.flac".into(),
            reason: "不见了".into(),
        }],
        lost: Vec::new(),
    };
    let ticket = *ticket;
    take(
        &mut model,
        TakeMessage::Copied {
            ticket,
            result: Ok(done),
        },
    );
    assert!(preparing_text(&model).is_empty());

    let effects = take(&mut model, TakeMessage::CopyPaths);
    assert!(matches!(
        effects.as_slice(),
        [TakeEffect::CopyGroups {
            only_paths: true,
            ..
        }]
    ));
}

/// 导出那张卡片写实际的文件数；内容重读以后数目还在。
#[test]
fn the_export_card_counts_files() {
    let mut model = albums();
    click(&mut model, "夜航", false, false);
    assert_eq!(ExportView::card(&model).button, "导出 10 个文件");
    click(&mut model, "山谷来信", false, true);
    let card = ExportView::card(&model);
    assert!(card.shown && !card.estimate.is_empty());
    assert_eq!(card.button, "导出 22 个文件");
    refresh(&mut model);
    assert_eq!(ExportView::card(&model).button, "导出 22 个文件");
    answer(&mut model, &music());
    assert_eq!(ExportView::card(&model).button, "导出 22 个文件");

    model.settings.export.place = Some("/tmp/交付".into());
    let effects = take(&mut model, TakeMessage::Export(ExportMessage::Run));
    let [TakeEffect::Export { request, .. }] = effects.as_slice() else {
        panic!("{effects:?}");
    };
    assert!(request.items.is_empty());
    assert_eq!(
        request.groups.as_ref().map(|groups| groups.group_ids.len()),
        Some(2)
    );
}

/// 数目问得慢：先写是哪几组；后来又换了选的，前一次的不算。
#[test]
fn a_late_count_is_dropped() {
    let mut model = albums();
    model.reduce(ShellMessage::LibraryView(LibraryViewMessage::SelectGroup(
        "夜航".into(),
    )));
    assert_eq!(ExportView::card(&model).button, "导出 夜航");
    let mut late = model.library_views.take_effects();
    late.retain(|effect| matches!(effect, LibraryViewEffect::Summarize { .. }));
    click(&mut model, "山谷来信", false, false);
    let reply = crate::shell::acceptance::library_scenes::reply(&music(), late.remove(0));
    model.reduce(ShellMessage::LibraryView(reply));
    assert_eq!(ExportView::card(&model).button, "导出 12 个文件");
}

/// 拖一张没选着的先换成只选它；拖出窗口时把整组交出去，在库里没有地方可放。
#[test]
fn dragging_a_cover_takes_the_group() {
    let mut model = albums();
    click(&mut model, "夜航", false, false);
    model.take.take_effects();
    model.reduce(ShellMessage::Input(InputMessage::BeginEntryDrag {
        path: "山谷来信".into(),
        selected: Vec::new(),
        x: 300.0,
        y: 300.0,
        writable: true,
        trash: false,
        smart_folder: false,
        backend_kind: "filesystem".into(),
        hover_folder: None,
        over_browser: true,
    }));
    assert_eq!(chosen(&model), ["山谷来信"]);
    model.reduce(ShellMessage::Input(InputMessage::EntryDragMove {
        x: -40.0,
        y: 300.0,
        bounds_width: 1200.0,
        bounds_height: 800.0,
        hover_folder: None,
        over_browser: false,
    }));
    let effects = model.take.take_effects();
    let [TakeEffect::Prepare { request, .. }] = effects.as_slice() else {
        panic!("{effects:?}");
    };
    let groups = request.groups.as_ref().expect("整组");
    assert_eq!(groups.group_ids, ["山谷来信"]);
}

/// 右键和命令：一张能进去，几张只能拿出去；Ctrl+Enter 也是进去，不逐个打开。
#[test]
fn menus_and_commands_follow_the_choice() {
    let mut model = albums();
    assert!(Command::Copy.messages(&model).is_none());
    let menu = |path: &str| {
        ShellMessage::Files(FilesMessage::OpenEntryMenu {
            path: path.into(),
            x: 1.0,
            y: 1.0,
        })
    };
    model.reduce(menu("夜航"));
    assert_eq!(chosen(&model), ["夜航"]);
    let entries = files_view::group_menu(&model);
    let ids = entries.iter().map(|(id, _)| id.as_str());
    assert_eq!(
        ids.collect::<Vec<_>>(),
        ["open", "take-copy", "take-copy-paths", "take-export"]
    );
    assert!(entries.iter().all(|(_, disabled)| !disabled));
    for command in [Command::OpenSelected, Command::OpenUsual] {
        let messages = command.messages(&model);
        assert!(matches!(
            messages.as_deref(),
            Some([ShellMessage::LibraryView(LibraryViewMessage::OpenGroup { group_id, .. })])
                if group_id == "夜航"
        ));
    }
    click(&mut model, "潮汐记", false, true);
    let entries = files_view::group_menu(&model);
    assert!(entries[0].1 && entries[1..].iter().all(|(_, disabled)| !disabled));
    assert!(Command::OpenSelected.messages(&model).is_none());
    assert!(Command::OpenUsual.messages(&model).is_none());
    assert!(Command::Export.messages(&model).is_some());
}
