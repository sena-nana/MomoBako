//! 作品页：启动什么、什么时候才启动，截图全屏，晚到的结果。

use serde_json::json;

use super::*;
use crate::host_bridge::{perform, take_launched};
use crate::shell::acceptance::launch_scenes::{
    GAME, PROJECT, SETUP, answer_launch, game, project, software, work,
};
use crate::shell::image_view::{ImageViewMessage, image_message};
use crate::shell::view_harness::ShellHarness;

fn send(model: &mut ShellViewModel, message: LaunchMessage) {
    model.reduce(launch_message(message));
}

fn run(model: &mut ShellViewModel) {
    perform(model, |_, _| Ok(()), |_| Ok(()), || Ok(()));
}

/// 执行排下的宿主请求，交回启动了什么。
fn launched(model: &mut ShellViewModel) -> Vec<LaunchRequest> {
    run(model);
    take_launched(None)
}

#[test]
fn nothing_runs_until_the_button_is_pressed() {
    take_launched(None);
    let mut model = game(Vec::new());
    assert!(launched(&mut model).is_empty(), "打开页面不启动");
    send(&mut model, LaunchMessage::Start);
    let requests = launched(&mut model);
    assert_eq!(requests.len(), 1);
    assert!(requests[0].program.ends_with(GAME), "{requests:?}");
    assert!(requests[0].folder.ends_with("夜航灯塔"));
    assert_eq!(requests[0].asset.1, GAME);
    let recorded = model.launch.take_effects();
    assert!(
        matches!(&recorded[..], [LaunchEffect::Record { path, .. }] if path == GAME),
        "{recorded:?}"
    );
}

#[test]
fn a_failed_launch_is_told_and_not_counted() {
    take_launched(Some("没有访问权限"));
    let mut model = game(Vec::new());
    send(&mut model, LaunchMessage::Start);
    run(&mut model);
    assert_eq!(take_launched(None).len(), 1);
    assert!(model.launch.take_effects().is_empty(), "没启动成不记次数");
    let failure = model.status.failure().expect("状态栏写原因");
    assert_eq!(failure.message, "启动不了：没有访问权限");
}

#[test]
fn counting_moves_the_sentence_at_once() {
    take_launched(None);
    let mut model = game(Vec::new());
    assert_eq!(look::launches(&model).0, 14);
    send(&mut model, LaunchMessage::Start);
    launched(&mut model);
    answer_launch(&mut model, false);
    assert_eq!(look::launches(&model).0, 15);
}

#[test]
fn projects_open_their_folder_in_the_editor() {
    take_launched(None);
    let mut model = project();
    send(&mut model, LaunchMessage::Start);
    let requests = launched(&mut model);
    assert_eq!(requests[0].program, "/usr/bin/vscode");
    assert_eq!(requests[0].arguments.len(), 1);
    assert!(requests[0].arguments[0].ends_with("tide-clock"));
    assert_eq!(requests[0].asset.1, PROJECT);
}

#[test]
fn screenshots_fill_the_screen_and_leave_with_it() {
    let mut model = game(vec![image_message(ImageViewMessage::EnterFull)]);
    assert!(model.image_view.is_full() && staged(&model));
    assert_eq!(strip(&model).map(|(all, at)| (all.len(), at)), Some((7, 0)));
    model.reduce(image_message(ImageViewMessage::Step(1)));
    answer_launch(&mut model, false);
    assert_eq!(strip(&model).map(|(_, at)| at), Some(1));
    assert_eq!(model.inspect.open_path(), Some(GAME), "还是同一件");
    model.reduce(image_message(ImageViewMessage::LeaveFull));
    assert!(!staged(&model) && model.inspect.preview_pixels.is_none());
    assert_eq!(model.launch.picture, 1, "回到页面上还是刚才那张");
}

#[test]
fn late_answers_do_not_touch_another_page() {
    let mut model = game(Vec::new());
    let before = model.launch.pictures.clone();
    send(
        &mut model,
        LaunchMessage::PictureRead {
            ask: 9999,
            path: "夜航灯塔/shots/1.png".into(),
            result: Err("晚了".into()),
        },
    );
    send(
        &mut model,
        LaunchMessage::StageRead {
            ask: 9999,
            path: "夜航灯塔/shots/1.png".into(),
            result: Err("晚了".into()),
        },
    );
    assert_eq!(model.launch.pictures, before);
    assert!(model.status.failure().is_none());
}

#[test]
fn a_chosen_entry_outside_the_list_never_runs() {
    take_launched(None);
    let mut model = game(Vec::new());
    let declared = Declared::default();
    let (entries, _, target) = plan::choices(
        &declared,
        GAME,
        Some("夜航灯塔"),
        model.launch.work().map(|work| &work.info),
        &[],
        json!("/bin/sh").as_str(),
    );
    assert_eq!(entries.len(), 2);
    assert_eq!(target, Target::File(GAME.into()));
    send(&mut model, LaunchMessage::Link("file:///bin/sh".into()));
    send(&mut model, LaunchMessage::Link("/bin/sh".into()));
    assert!(launched(&mut model).is_empty(), "说明里的链接启动不了程序");
}

#[test]
fn the_pages_say_what_the_boards_say() {
    let shown = |model, words: &[&str]| {
        let harness = ShellHarness::mount_at(model, 1440.0, 900.0);
        for word in words {
            let said = harness.nodes().into_iter().any(|node| {
                let label = node.label.unwrap_or_default();
                label.contains(word)
            });
            assert!(said, "页面上要有「{word}」");
        }
    };
    shown(
        game(Vec::new()),
        &[
            "开始玩",
            "日，开过 14 次",
            "Windows，64 位，1.2.0 版",
            "2025 年 11 月发行，简体中文",
        ],
    );
    let model = software();
    assert_eq!(model.inspect.open_path(), Some(SETUP));
    shown(
        model,
        &[
            "安装 3.2.1",
            "macOS，苹果芯片和英特尔通用，DMG",
            "Windows 10 以上，64 位",
        ],
    );
    shown(
        project(),
        &[
            "打开项目",
            "214 个源文件，9.0 MB",
            "先看这些",
            "潮位曲线改成平滑的",
        ],
    );
}

/// 列表里还没有它的内容时先取回来，照它记着的启动项启动；没取到就说出来，不猜一个启动。
#[test]
fn an_unread_entry_is_read_before_it_is_launched() {
    let config = "Config.exe";
    for read in [true, false] {
        take_launched(None);
        let mut model = game(Vec::new());
        let repo_id = model.launch.repo_id.clone();
        model.inspect = Default::default();
        let context = FileContext::from_model(&model);
        let row = model.files.listed_rows(&context).into_iter();
        let mut full = row.clone().find(|row| row.path == GAME).unwrap().clone();
        full.asset_id = Some("game".into());
        let mut blank = full.clone();
        full.metadata.insert(ENTRY.into(), json!(config));
        blank.metadata.clear();
        blank.content = crate::shell::files::RowContent::Blank {
            aspect: None,
            pictured: false,
        };
        model.files.rows = vec![blank].into();
        assert!(open_directly(&mut model, &repo_id, GAME));
        let Some(LaunchEffect::Open { ask, unread, .. }) = model.launch.take_effects().pop() else {
            panic!("没有去看里面有什么");
        };
        assert_eq!(unread.expect("要先读内容").asset_id, "game");
        let content = match read {
            true => Ok(Box::new(full)),
            false => Err("断了".to_string()),
        };
        let opened = LaunchMessage::Opened {
            ask,
            path: GAME.into(),
            result: Ok(Arc::new(work(GAME))),
            editors: Vec::new(),
            content: Some(content),
        };
        send(&mut model, opened);
        let requests = launched(&mut model);
        assert_eq!(requests.len(), usize::from(read));
        assert_eq!(model.status.failure().is_some(), !read);
        assert!(
            requests
                .iter()
                .all(|request| request.program.ends_with(config))
        );
    }
}

/// 点了「打开」、还在等插件回答时换了资源库：另一个库里同名的程序不能启动。
#[test]
fn switching_library_drops_a_pending_launch() {
    for switched in [false, true] {
        take_launched(None);
        let mut model = game(Vec::new());
        let repo_id = model.launch.repo_id.clone();
        model.inspect = Default::default();
        assert!(open_directly(&mut model, &repo_id, GAME));
        if switched {
            let repositories = &mut model.workspace.repositories;
            repositories
                .iter_mut()
                .for_each(|repo| repo.repo_id += "-other");
            model.workspace.active_repo_id = Some(repositories[0].repo_id.clone());
        }
        answer_launch(&mut model, false);
        assert_eq!(launched(&mut model).is_empty(), switched);
    }
}
