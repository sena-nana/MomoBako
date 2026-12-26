//! 视图读取的先后和失败：晚到的结果、读到一半、后台重读失败、打开的组没了，以及大文件夹里只改几张卡片。

use std::time::Instant;

use super::*;
use crate::backend::services::repository::FileBrowserEntry;
use crate::shell::acceptance::library_scenes::{answer, music, photos, reply, scene, send};
use crate::shell::files::FilesMessage;
use crate::shell::view_harness::ShellHarness;
use crate::shell::{ShellMessage, ShortcutId, SidebarMessage};

fn view(message: LibraryViewMessage) -> ShellMessage {
    ShellMessage::LibraryView(message)
}

/// 让一个读文件的请求失败。
fn fail(model: &mut ShellViewModel, effect: LibraryViewEffect) {
    let LibraryViewEffect::Entries {
        generation,
        purpose,
        ..
    } = effect
    else {
        panic!("应当是读文件：{effect:?}");
    };
    model.reduce(view(LibraryViewMessage::EntriesLoaded {
        generation,
        purpose,
        result: Err("数据库忙".into()),
    }));
}

/// 同一批照片复制到 `count` 张，路径各不相同。
fn many(count: usize) -> Vec<FileBrowserEntry> {
    let base = photos();
    (0..count)
        .map(|index| {
            let mut entry = base[index % base.len()].clone();
            entry.path = format!("批量/{index:06}.jpg");
            entry.name = format!("{index:06}.jpg");
            entry.asset_id = Some(format!("photo-{index}"));
            entry
        })
        .collect()
}

/// 离开文件夹以后才回来的统计丢掉，不清分类列表，回来时视图还在。
#[test]
fn recognition_arriving_after_leaving_is_dropped() {
    let songs = music();
    let mut model = scene(songs.clone(), "albums");
    refresh(&mut model);
    let late = model.library_views.take_effects().remove(0);
    model.reduce(ShellMessage::Sidebar(SidebarMessage::SelectShortcut(
        ShortcutId::Untagged,
    )));
    let listed = model.files.category_rows.len();
    assert!(listed > 0);
    model.reduce(view(reply(&songs, late)));
    assert_eq!(model.files.category_rows.len(), listed);
    assert_eq!(model.library_views.active.as_deref(), Some("albums"));
}

/// 连着选两张专辑：先选的那张后回来，不盖掉正在看的。
#[test]
fn tracks_of_an_earlier_choice_do_not_replace_the_current_ones() {
    let songs = music();
    let mut model = scene(songs.clone(), "albums");
    for album in ["夜航", "白噪"] {
        model.reduce(view(LibraryViewMessage::SelectGroup(album.into())));
    }
    let mut reads = model.library_views.take_effects();
    let current = reads.pop().expect("后选的");
    let earlier = reads.pop().expect("先选的");
    model.reduce(view(reply(&songs, current)));
    model.reduce(view(reply(&songs, earlier)));
    let tracks = model.library_views.selected_tracks();
    assert!(!tracks.is_empty() && tracks.iter().all(|row| row.path.starts_with("白噪/")));
}

/// 点了播放以后后台重读，照样放；连点两张时后点的算数。
#[test]
fn playing_survives_a_refresh_and_the_last_choice_wins() {
    let songs = music();
    let mut model = scene(songs.clone(), "albums");
    model.reduce(view(LibraryViewMessage::PlayGroup("夜航".into())));
    let first = model.library_views.take_effects().remove(0);
    model.reduce(view(LibraryViewMessage::PlayGroup("白噪".into())));
    let second = model.library_views.take_effects().remove(0);
    refresh(&mut model);
    model.reduce(view(reply(&songs, second)));
    assert_eq!(model.player.queue.len(), 6);
    model.reduce(view(reply(&songs, first)));
    assert_eq!(model.player.queue.len(), 6, "先点的那张后回来，不换队列");
}

/// 第二页没读出来：第一页照样能看，写明只读出一部分，重试以后读全。
#[test]
fn a_failed_later_page_keeps_the_rows_and_can_be_retried() {
    let shots = many(FIRST_PAGE + 20);
    let mut model = scene(photos(), "timeline");
    refresh(&mut model);
    let mut later = None;
    while later.is_none() {
        let effects = model.library_views.take_effects();
        assert!(!effects.is_empty(), "没有再要第二页");
        for effect in effects {
            if matches!(
                &effect,
                LibraryViewEffect::Entries {
                    purpose: EntriesFor::Rows { append: true },
                    ..
                }
            ) {
                later = Some(effect);
            } else {
                model.reduce(view(reply(&shots, effect)));
            }
        }
    }
    fail(&mut model, later.expect("第二页"));
    assert!(matches!(
        model.library_views.body(),
        Some(ViewBody::Timeline)
    ));
    assert_eq!(model.files.category_rows.len(), FIRST_PAGE);
    assert_eq!(model.library_views.partial_error(), Some("数据库忙"));

    model.reduce(ShellMessage::Files(FilesMessage::RetryLibraryView));
    answer(&mut model, &shots);
    assert_eq!(model.files.category_rows.len(), shots.len());
    assert_eq!(model.library_views.partial_error(), None);
}

/// 第一次就没读出来才换成错误画面，也能重试；后台重读失败留着原来的内容。
#[test]
fn a_failed_refresh_keeps_the_content() {
    let songs = music();
    let mut model = scene(songs.clone(), "albums");
    model.reduce(view(open("夜航")));
    let first = model.library_views.take_effects().remove(0);
    fail(&mut model, first);
    assert!(matches!(
        model.library_views.body(),
        Some(ViewBody::Failed("数据库忙"))
    ));
    model.reduce(ShellMessage::Files(FilesMessage::RetryLibraryView));
    answer(&mut model, &songs);
    assert_eq!(model.files.category_rows.len(), 10);

    refresh(&mut model);
    let reread = model
        .library_views
        .take_effects()
        .into_iter()
        .find(|effect| {
            matches!(
                effect,
                LibraryViewEffect::Entries {
                    purpose: EntriesFor::Rows { .. },
                    ..
                }
            )
        })
        .expect("重读");
    fail(&mut model, reread);
    assert!(matches!(model.library_views.body(), Some(ViewBody::Files)));
    assert_eq!(model.files.category_rows.len(), 10);
}

fn open(group_id: &str) -> LibraryViewMessage {
    LibraryViewMessage::OpenGroup {
        group_id: group_id.into(),
        select_all: false,
    }
}

/// 打开着的专辑整张改了名：回到全部专辑，不留一个空列表。
#[test]
fn an_opened_group_that_is_gone_returns_to_all_groups() {
    let mut songs = music();
    let mut model = scene(songs.clone(), "albums");
    send(&mut model, &songs, open("夜航"));
    for song in &mut songs {
        if song.path.starts_with("夜航/") {
            song.metadata.insert("album".into(), "夜航 2".into());
        }
    }
    refresh(&mut model);
    answer(&mut model, &songs);
    assert!(model.library_views.opened().is_none());
    let Some(ViewBody::Groups(groups)) = model.library_views.body() else {
        panic!("应当回到封面：{:?}", model.library_views.body());
    };
    assert!(groups.iter().any(|group| group.label == "夜航 2"));
}

/// 在视图里读取过文件信息，回到「文件」时重读这个文件夹。
#[test]
fn returning_to_files_rereads_a_folder_changed_in_the_view() {
    let songs = music();
    let mut model = scene(songs, "albums");
    model.files.take_effects();
    model.files.note_rows_stale();
    model.reduce(view(LibraryViewMessage::SelectView(None)));
    let effects = model.files.take_effects();
    assert!(
        effects
            .iter()
            .any(|effect| matches!(effect, crate::shell::files::FilesEffect::Browse { .. })),
        "{effects:?}"
    );
}

/// 只改几张卡片走的是单独一条路，画面要和整棵新挂的一样：选中、缩略图写回、列表和时间线都比。
#[test]
fn patched_cards_match_a_fresh_mount() {
    let shots = photos();
    for list in [false, true] {
        let mut model = scene(shots.clone(), "timeline");
        if list {
            model.files.display_mode = crate::shell::files::DisplayMode::List;
        }
        // 先选一张，详情已经在右边：列表中途变窄时，量过的月份标题会留着高度，新挂的还只有估计值。
        model.reduce(ShellMessage::Files(FilesMessage::ActivateRow(
            shots[0].path.clone(),
        )));
        let mut harness = ShellHarness::mount(model);
        for index in [1, 3] {
            harness.apply(ShellMessage::Files(FilesMessage::ActivateRow(
                shots[index].path.clone(),
            )));
            harness.flush();
            harness.assert_same_as_fresh_mount();
        }
        let edited = harness.model.files.category_rows.edit_where(
            |row| row.path == shots[3].path,
            |row| row.name = "改过.jpg".into(),
        );
        assert_eq!(edited, 1);
        harness.sync();
        harness.flush();
        harness.assert_same_as_fresh_mount();
    }
}

/// 五万张照片里单击一张的耗时。默认跳过：
/// `cargo test -p momobako-nana --lib fifty_thousand_photos -- --ignored --nocapture`。
#[test]
#[ignore]
fn click_timing_with_fifty_thousand_photos() {
    let shots = many(50_000);
    let mut harness = ShellHarness::mount(scene(shots.clone(), "timeline"));
    let mut measure = |what: &str, message: fn(&FileBrowserEntry) -> ShellMessage| {
        let started = Instant::now();
        for index in 0..10 {
            harness.apply(message(&shots[index * 7]));
        }
        eprintln!("Nana 五万张照片{what}：{:?}", started.elapsed() / 10);
    };
    measure("单击", |entry| {
        ShellMessage::Files(FilesMessage::ActivateRow(entry.path.clone()))
    });
    measure("方向键", |_| {
        ShellMessage::Files(FilesMessage::MoveSelection(crate::shell::files::MoveStep {
            direction: crate::shell::files::NavigationKey::Right,
            extend: false,
        }))
    });
    let started = Instant::now();
    for _ in 0..10 {
        harness.sync();
    }
    eprintln!("Nana 五万张照片没变时同步：{:?}", started.elapsed() / 10);
}
