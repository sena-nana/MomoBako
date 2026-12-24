//! 同组列表：什么时候读、哪些结果作数、每一行写什么，以及打开、随机播放和加入播放集。

use super::projection::{GroupView, RowMark};
use super::{GroupMessage, GroupTarget, group_message};
use crate::backend::services::repository::{
    AssetGroup, AssetGroupMember, AssetGroupMembers, AssetProgress,
};
use crate::shell::player::{PlaybackMode, PlayerEffect};
use crate::shell::preview_fixture::{Meta, REPO, asset_id, audio, open, scene};
use crate::shell::view_harness::ShellHarness;
use crate::shell::{ShellMessage, ShellViewModel};

fn progress(status: &str, percent: f64) -> AssetProgress {
    AssetProgress {
        status: status.into(),
        percent,
        position_ms: Some(1_000),
        duration_ms: Some(494_000),
        position_label: None,
        last_opened_at: "2026-12-01T00:00:00Z".into(),
    }
}

fn member(path: &str, number: Option<i64>, progress: Option<AssetProgress>) -> AssetGroupMember {
    AssetGroupMember {
        asset_id: asset_id(path),
        path: path.into(),
        extension: path
            .rsplit_once('.')
            .map(|(_, ext)| ext)
            .unwrap_or("")
            .into(),
        is_virtual: false,
        title: path.rsplit('/').next().unwrap_or(path).into(),
        number,
        duration_ms: progress.is_none().then_some(1_300_000),
        progress,
    }
}

fn group(unit: Option<&str>, missing: &[i64], members: Vec<AssetGroupMember>) -> AssetGroupMembers {
    AssetGroupMembers {
        group: AssetGroup {
            key: "k".into(),
            label: "作品".into(),
            title: "雨夜书店".into(),
            subtitle: None,
            count: members.len(),
            position: 1,
            unit: unit.map(str::to_string),
            missing: missing.to_vec(),
        },
        members,
    }
}

fn files() -> Vec<(&'static str, Meta)> {
    vec![
        ("a/1.mp3", audio(Some("a"), &[])),
        ("a/2.mp3", audio(Some("a"), &[])),
    ]
}

/// 停在 `a/1.mp3` 的预览上，同组还有一个不在当前列表里的 `b/3.mp3`。
fn tracks() -> ShellViewModel {
    let mut model = scene(&files(), "a/1.mp3");
    let members = vec![
        member("a/1.mp3", None, Some(progress("finished", 100.0))),
        member("a/2.mp3", None, Some(progress("inProgress", 38.0))),
        member("b/3.mp3", None, None),
    ];
    answer(&mut model, "a/1.mp3", Ok(Some(group(None, &[], members))));
    model
}

fn answer(
    model: &mut ShellViewModel,
    path: &str,
    result: Result<Option<AssetGroupMembers>, String>,
) {
    let target = GroupTarget {
        repo_id: REPO.into(),
        asset_id: asset_id(path),
    };
    let seq = model.group_list.seq;
    model.reduce(group_message(GroupMessage::Loaded {
        seq,
        target,
        result,
    }));
}

fn count(model: &ShellViewModel) -> Option<String> {
    GroupView::project(model).head.map(|head| head.count)
}

/// 打开预览就读这个素材的同组成员；换素材再读，晚到的旧结果不要；离开预览清掉。
#[test]
fn members_follow_the_previewed_asset() {
    let mut model = scene(&files(), "a/1.mp3");
    let asked = model.group_list.take_requests();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].1.asset_id, asset_id("a/1.mp3"));

    open(&mut model, &files(), "a/2.mp3");
    assert_eq!(model.group_list.take_requests().len(), 1);
    answer(
        &mut model,
        "a/1.mp3",
        Ok(Some(group(None, &[], vec![member("a/1.mp3", None, None)]))),
    );
    assert_eq!(count(&model), None, "已经换了素材，旧结果不画");

    let mut model = tracks();
    open(&mut model, &files(), "a/2.mp3");
    assert_eq!(
        count(&model).as_deref(),
        Some("3 轨，已听 1 轨"),
        "换到同组的另一项，列表留着"
    );
    model.reduce(ShellMessage::Files(crate::shell::FilesMessage::ExitPreview));
    assert_eq!(count(&model), None, "离开预览页");
}

/// 读取失败不丢已经读到的列表；重读由内容变化触发一次。
#[test]
fn a_failed_reload_keeps_the_list() {
    let mut model = tracks();
    model.group_list.take_requests();
    model.group_list.mark_stale();
    model.reduce(group_message(GroupMessage::Open("没有".into())));
    assert_eq!(model.group_list.take_requests().len(), 1);
    answer(&mut model, "a/1.mp3", Err("库忙".into()));
    assert!(count(&model).is_some());
    assert!(model.group_list.take_requests().is_empty());
}

/// 每一行的次序号、标记、进度和时长。
#[test]
fn rows_show_progress_marks_and_durations() {
    let model = tracks();
    let view = GroupView::project(&model);
    let head = view.head.expect("有同组列表");
    assert_eq!((head.label.as_str(), head.shuffle), ("作品", true));
    let rows = view
        .rows
        .iter()
        .map(|row| {
            (
                row.number.as_str(),
                row.current,
                row.mark == RowMark::Finished,
                row.percent,
                row.duration.as_str(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        rows,
        [
            ("1", true, true, None, ""),
            ("2", false, false, Some(38.0), ""),
            ("3", false, false, None, "21:40"),
        ]
    );
}

/// 有编号的组写「已看几 / 几」，缺的号按位置插进去，连着缺的合成一行，它们都不能点。
#[test]
fn numbered_groups_show_their_gaps() {
    let mut model = tracks();
    let episodes = vec![
        member("s/2.mp4", Some(2), Some(progress("finished", 100.0))),
        member("s/4.mp4", Some(4), None),
        member("s/8.mp4", Some(8), None),
    ];
    answer(
        &mut model,
        "a/1.mp3",
        Ok(Some(group(Some("集"), &[3, 5, 6, 7], episodes))),
    );
    let view = GroupView::project(&model);
    let head = view.head.expect("有同组列表");
    assert_eq!(head.count, "已看 1 / 3 集，缺 4 集");
    assert!(!head.shuffle, "画面不给随机播放");
    let rows = view
        .rows
        .iter()
        .map(|row| {
            (
                row.number.as_str(),
                row.asset_id.is_some(),
                row.title.as_str(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        rows,
        [
            ("2", true, "2.mp4"),
            ("3", false, "缺这一集"),
            ("4", true, "4.mp4"),
            ("5", false, "缺第 5–7 集"),
            ("8", true, "8.mp4"),
        ]
    );
}

/// 播放写回进度以后，列表里那一行和数量当场变。
#[test]
fn recorded_progress_lands_on_the_row() {
    let mut model = tracks();
    crate::shell::playback_progress::land(
        &mut model,
        REPO,
        &asset_id("a/2.mp3"),
        Some(&progress("finished", 100.0)),
    );
    assert_eq!(count(&model).as_deref(), Some("3 轨，已听 2 轨"));
}

/// 不在当前文件列表里的成员也能打开，文件列表停在原来的目录。
#[test]
fn a_member_outside_the_list_opens() {
    let mut model = tracks();
    model.inspect.take_effects();
    let folder = model.files.current_path.clone();
    model.reduce(group_message(GroupMessage::Open(asset_id("b/3.mp3"))));
    assert_eq!(model.inspect.open_path(), Some("b/3.mp3"));
    assert!(crate::shell::files_view::previewing(&model));
    assert_eq!(model.files.current_path, folder);
    assert!(count(&model).is_some(), "还在这一组里，列表不闪");
    model.reduce(group_message(GroupMessage::Open(asset_id("a/2.mp3"))));
    assert_eq!(model.inspect.open_path(), Some("a/2.mp3"));
}

/// 随机播放把整组放进队列，每一项都轮得到。
#[test]
fn shuffle_queues_the_whole_group() {
    let mut model = tracks();
    model.reduce(group_message(GroupMessage::Shuffle));
    let player = &model.player;
    assert_eq!(player.mode, PlaybackMode::Shuffle);
    let mut paths = player
        .queue
        .iter()
        .map(|item| item.path.as_str())
        .collect::<Vec<_>>();
    paths.sort_unstable();
    assert_eq!(paths, ["a/1.mp3", "a/2.mp3", "b/3.mp3"]);
    assert_eq!(player.shuffle_order.len(), 3);
    assert_eq!(player.shuffle_order.first(), player.current_id.as_ref());
}

/// 加入播放集按组内次序发一次请求；只读的资源库不发。
#[test]
fn the_group_joins_a_playlist_in_order() {
    let mut model = tracks();
    model.player.take_effects();
    model.reduce(group_message(GroupMessage::AddTo("pl".into())));
    let Some(PlayerEffect::AddByPaths(request)) = model.player.take_effects().pop() else {
        panic!("应当发出加入播放集的请求");
    };
    assert_eq!(request.playlist_id, "pl");
    assert_eq!(request.paths, ["a/1.mp3", "a/2.mp3", "b/3.mp3"]);

    for repository in &mut model.workspace.repositories {
        repository.capabilities.clear();
    }
    model.reduce(group_message(GroupMessage::AddTo("pl".into())));
    assert!(model.player.take_effects().is_empty());
}

/// 打开的成员不在列表视口里时滚过去，已经看得到就不动。
#[test]
fn the_list_scrolls_to_the_open_member() {
    // 两个成员都在当前列表里：预览框下的前后素材一直在，列表的高度不变。
    let mut rows = files();
    rows.push(("a/30.mp3", audio(Some("a"), &[])));
    let mut model = scene(&rows, "a/1.mp3");
    let mut members: Vec<_> = (3..=30)
        .map(|index| member(&format!("a/{index}.mp3"), None, None))
        .collect();
    members.push(member("a/1.mp3", None, None));
    answer(&mut model, "a/1.mp3", Ok(Some(group(None, &[], members))));
    let mut harness = ShellHarness::mount(model);
    harness.frame();
    let scroll = harness.keyed("group-list-scroll").expect("列表");
    let offset = |harness: &ShellHarness| {
        let scroll = harness.keyed("group-list-scroll").expect("列表");
        let world = harness.document().context().world();
        world.scroll_offset(scroll).expect("滚动区").y
    };
    let view = harness
        .document()
        .context()
        .world()
        .layout_box(scroll)
        .expect("排版");
    let shown = offset(&harness);
    let bottom = 29.0 * super::view::ROW_HEIGHT;
    assert!(
        shown + view.height >= bottom && shown < bottom,
        "最后一行露出来：{shown}"
    );
    harness.apply(group_message(GroupMessage::Open(asset_id("a/30.mp3"))));
    harness.frame();
    assert_eq!(offset(&harness), shown, "上一行本来就看得到");
}

/// 音频预览下面有同组列表时，唱片整个画在矮的那一条里，标题不重复。
#[test]
fn the_record_fits_above_the_list() {
    let (_, model) = crate::shell::acceptance_gap_models()
        .into_iter()
        .find(|(name, _)| *name == "live-asmr")
        .expect("场景");
    let harness = ShellHarness::mount(model);
    let world = harness.document().context().world();
    let place = |key: &str| {
        let id = harness.keyed(key).unwrap_or_else(|| panic!("没有 {key}"));
        world.layout_box(id).expect("排版")
    };
    let (frame, record) = (place("inspect-preview-box"), place("inspect-audio-record"));
    assert!(record.y >= frame.y && record.y + record.height <= frame.y + frame.height);
    assert!(record.width > 100.0 && record.width == record.height);
    assert!(harness.keyed("inspect-audio-caption").is_none());
}

/// 作品目录里的歌词、封面和说明书也在组里，但不算一轨：列表、随机播放和加入播放集都只管声音。
#[test]
fn companions_are_not_tracks() {
    let mut model = tracks();
    let members = vec![
        member("a/1.mp3", None, None),
        member("a/1.lrc", None, None),
        member("a/2.mp3", None, None),
        member("a/cover.jpg", None, None),
        member("a/readme.pdf", None, None),
    ];
    answer(&mut model, "a/1.mp3", Ok(Some(group(None, &[], members))));
    let view = GroupView::project(&model);
    let head = view.head.expect("有同组列表");
    assert_eq!(head.count, "2 轨");
    assert!(head.shuffle);
    let titles = view
        .rows
        .iter()
        .map(|row| row.title.as_str())
        .collect::<Vec<_>>();
    assert_eq!(titles, ["1.mp3", "2.mp3"]);
    model.player.take_effects();
    model.reduce(group_message(GroupMessage::AddTo("pl".into())));
    let Some(PlayerEffect::AddByPaths(request)) = model.player.take_effects().pop() else {
        panic!("应当发出加入播放集的请求");
    };
    assert_eq!(request.paths, ["a/1.mp3", "a/2.mp3"]);
    model.reduce(group_message(GroupMessage::Shuffle));
    assert_eq!(model.player.queue.len(), 2);
}

/// 同一个素材先后读两次，先发的后到时不要；读的时候落下的进度，回来以后再读一次。
#[test]
fn only_the_latest_reload_counts() {
    let mut model = tracks();
    let first = model.group_list.seq;
    model.group_list.mark_stale();
    model.reduce(group_message(GroupMessage::Open("没有".into())));
    assert_eq!(model.group_list.seq, first + 1);
    model.group_list.take_requests();
    model.reduce(group_message(GroupMessage::Loaded {
        seq: first,
        target: GroupTarget {
            repo_id: REPO.into(),
            asset_id: asset_id("a/1.mp3"),
        },
        result: Ok(None),
    }));
    assert!(count(&model).is_some(), "先发的那次不作数");
    crate::shell::playback_progress::land(
        &mut model,
        REPO,
        &asset_id("a/2.mp3"),
        Some(&progress("finished", 100.0)),
    );
    model.reduce(group_message(GroupMessage::Open("没有".into())));
    assert_eq!(model.group_list.take_requests().len(), 1);
}
