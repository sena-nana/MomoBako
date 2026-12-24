//! 库类型视图的归约：认类型、切视图、打开一组、离开再回来，以及旧结果和失败。

use super::*;
use crate::shell::acceptance::library_scenes::{answer, music, photos, reply, scene, send};
use crate::shell::files::{FilesMessage, MoveStep, NavigationKey};
use crate::shell::{ShellMessage, ShortcutId, SidebarMessage};

fn listed(model: &ShellViewModel) -> Vec<String> {
    let ctx = FileContext::from_model(model);
    let rows = model.files.listed_rows(&ctx);
    rows.into_iter().map(|row| row.path.clone()).collect()
}

fn open(group_id: &str, select_all: bool) -> LibraryViewMessage {
    LibraryViewMessage::OpenGroup {
        group_id: group_id.into(),
        select_all,
    }
}

#[test]
fn a_music_folder_offers_its_views_and_lists_albums_by_year() {
    let model = scene(music(), "albums");
    let labels = model
        .library_views
        .tabs()
        .into_iter()
        .map(|(_, label)| label)
        .collect::<Vec<_>>();
    assert_eq!(labels, ["专辑", "艺术家", "最近", "缺信息"]);
    let Some(ViewBody::Groups(groups)) = model.library_views.body() else {
        panic!("专辑视图应当画封面：{:?}", model.library_views.body());
    };
    let albums = groups
        .iter()
        .map(|group| group.label.as_str())
        .collect::<Vec<_>>();
    assert_eq!(albums[..2], ["夜航", "山谷来信"], "清单写的是年份从新到旧");
    assert_eq!(
        model.files.category_rows.len(),
        6,
        "每张专辑一行代表文件，缩略图靠它生成"
    );
    assert!(listed(&model).is_empty(), "封面不是可以选的文件");
}

/// 打开专辑只列它的文件，按曲目排；「编辑」打开以后全选；关掉回到封面，选着的还是那张。
#[test]
fn opening_an_album_lists_its_tracks_and_closing_returns() {
    let songs = music();
    let mut model = scene(songs.clone(), "albums");
    send(&mut model, &songs, open("夜航", false));
    let rows = listed(&model);
    assert_eq!(rows.len(), 10);
    assert_eq!(rows[0], "夜航/01 出港.flac");
    assert!(model.files.selected_paths().is_empty());

    model.reduce(ShellMessage::Files(FilesMessage::OpenPath(String::new())));
    answer(&mut model, &songs);
    assert!(
        model.library_views.opened().is_none(),
        "点当前文件夹回到封面"
    );
    assert_eq!(
        model
            .library_views
            .selected_group()
            .map(|group| group.label.as_str()),
        Some("夜航")
    );
    assert_eq!(model.library_views.selected_tracks().len(), TRACKS);

    send(&mut model, &songs, open("白噪", true));
    assert_eq!(model.files.selected_paths().len(), 6, "编辑这一张时全选");
}

/// 方向键在封面之间移动，第一次按选中第一张。
#[test]
fn arrow_keys_move_between_covers() {
    let songs = music();
    let mut model = scene(songs, "albums");
    let step = |direction| {
        ShellMessage::Files(FilesMessage::MoveSelection(MoveStep {
            direction,
            extend: false,
        }))
    };
    let selected = |model: &ShellViewModel| {
        model
            .library_views
            .selected_group()
            .map(|group| group.label.clone())
    };
    model.reduce(step(NavigationKey::Right));
    assert_eq!(selected(&model).as_deref(), Some("夜航"));
    model.reduce(step(NavigationKey::Right));
    assert_eq!(selected(&model).as_deref(), Some("山谷来信"));
}

/// 到分类视图再回来：分类的行不混进视图的行，回来接着是专辑。
#[test]
fn leaving_and_returning_keeps_the_view() {
    let songs = music();
    let mut model = scene(songs.clone(), "albums");
    model.reduce(ShellMessage::Sidebar(SidebarMessage::SelectShortcut(
        ShortcutId::Untagged,
    )));
    assert!(model.library_views.body().is_none());
    assert_eq!(
        listed(&model).len(),
        songs.len(),
        "未标签列的是分类自己的行"
    );
    model.reduce(ShellMessage::Sidebar(SidebarMessage::SelectShortcut(
        ShortcutId::All,
    )));
    assert!(matches!(
        model.library_views.body(),
        Some(ViewBody::Loading)
    ));
    answer(&mut model, &songs);
    assert!(matches!(
        model.library_views.body(),
        Some(ViewBody::Groups(_))
    ));
}

/// 换了视图以后，前一个视图晚到的结果丢掉；读失败写在列表里，「文件」照常能看。
#[test]
fn stale_results_are_dropped_and_failures_are_shown() {
    let songs = music();
    let mut model = scene(songs.clone(), "albums");
    let select = |view: Option<&str>| {
        ShellMessage::LibraryView(LibraryViewMessage::SelectView(view.map(String::from)))
    };
    model.reduce(select(Some("artists")));
    let old = model.library_views.take_effects().remove(0);
    model.reduce(select(Some("albums")));
    model.reduce(ShellMessage::LibraryView(reply(&songs, old)));
    assert!(matches!(
        model.library_views.body(),
        Some(ViewBody::Loading)
    ));
    let Some(LibraryViewEffect::Groups { generation, .. }) =
        model.library_views.take_effects().pop()
    else {
        panic!("切回专辑应当重读分组");
    };
    model.reduce(ShellMessage::LibraryView(
        LibraryViewMessage::GroupsLoaded {
            generation,
            result: Err("读不了".into()),
        },
    ));
    assert!(matches!(
        model.library_views.body(),
        Some(ViewBody::Failed("读不了"))
    ));
    model.reduce(select(None));
    assert_eq!(listed(&model).len(), songs.len());
}

/// 时间线读全部照片，新的在前；换成列表展示时还是这些文件。
#[test]
fn the_timeline_lists_every_photo() {
    let shots = photos();
    let model = scene(shots.clone(), "timeline");
    assert!(matches!(
        model.library_views.body(),
        Some(ViewBody::Timeline)
    ));
    let rows = listed(&model);
    assert_eq!(rows.len(), shots.len());
    assert_eq!(rows[0], "2026-10/DSC_0000.jpg");
    assert_eq!(model.library_views.counts(), (shots.len(), 2));
}

/// 播放整张专辑：队列是它的十首，从第一首开始。
#[test]
fn playing_an_album_fills_the_queue() {
    let songs = music();
    let mut model = scene(songs.clone(), "albums");
    send(
        &mut model,
        &songs,
        LibraryViewMessage::PlayGroup("夜航".into()),
    );
    assert_eq!(model.player.queue.len(), 10);
    assert_eq!(
        model.player.current_item().map(|item| item.path.as_str()),
        Some("夜航/01 出港.flac")
    );
}

/// 选中文件以后，视图静默重读不丢选择；文件不在了才去掉。
#[test]
fn a_quiet_refresh_keeps_the_selection() {
    let mut songs = music();
    let mut model = scene(songs.clone(), "albums");
    send(&mut model, &songs, open("夜航", true));
    refresh(&mut model);
    assert!(matches!(model.library_views.body(), Some(ViewBody::Files)));
    songs.remove(0);
    answer(&mut model, &songs);
    assert_eq!(model.files.selected_paths().len(), 9);
}
