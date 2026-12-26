//! 壳层 ViewModel 状态转换回归测试。

use super::{FilesMessage, ShellMessage, ShellPage, ShellViewModel};

/// 「未保存」页的脏状态来自注释草稿，关窗时按脏处理。
#[test]
fn unsaved_edit_page_keeps_the_draft_dirty() {
    let model = ShellViewModel::for_page(ShellPage::UnsavedEdit);
    assert_eq!(model.page, ShellPage::UnsavedEdit);
    assert!(model.close_is_dirty());
}

/// 名称为空或没有选类型时提交（含回车）不建、对话框留着；
/// 能建时排下请求，对话框也留着，等结果回来再关。
#[test]
fn playlist_creation_requires_name_and_player_type() {
    let created = |model: &mut ShellViewModel| {
        model
            .sidebar
            .take_effects()
            .into_iter()
            .filter(|effect| matches!(effect, super::SidebarEffect::CreatePlaylist { .. }))
            .count()
    };
    let mut model = ShellViewModel::for_page(ShellPage::Playlists);
    model.reduce(ShellMessage::OpenPlaylistDialog);
    model.selected_new_playlist_player_type_id = None;
    model.reduce(ShellMessage::CreatePlaylist);
    assert!(model.playlist_dialog_open, "名称为空不提交");
    model.reduce(ShellMessage::NewPlaylistNameChanged("我的列表".into()));
    model.reduce(ShellMessage::CreatePlaylist);
    assert!(model.playlist_dialog_open, "没有播放类型不提交");
    assert_eq!(created(&mut model), 0);
    model.reduce(ShellMessage::SelectPlaylistPlayer(
        "momobako.playlist.audio-sequence".into(),
    ));
    model.reduce(ShellMessage::CreatePlaylist);
    assert_eq!(created(&mut model), 1);
    assert!(
        model.playlist_dialog_open && model.playlist_creating,
        "等创建结果回来才关"
    );
}

/// 设置页只有主题会写设置文件。读回的设置整份替换（读的这段时间没改过时），保存结果不回写内存，缓存上限
/// 和关闭行为照旧留给缓存和关窗流程；校验失败进状态区，不切页面。
#[test]
fn settings_results_keep_the_fields_without_a_settings_card() {
    let mut model = ShellViewModel::for_page(ShellPage::Settings);
    let loaded = crate::settings::ApplicationSettings {
        theme: "dark".into(),
        thumbnail_cache_limit_mb: 512,
        default_playlist_player_type_id: Some("momobako.playlist.audio-sequence".into()),
        close_behavior: "minimizeToTray".into(),
        shortcuts: Default::default(),
    };
    model.reduce(ShellMessage::SettingsLoaded(Ok((loaded.clone(), None))));
    assert_eq!(model.settings, loaded);
    model.reduce(ShellMessage::SettingsThemeChanged("light".into()));
    model.reduce(ShellMessage::SettingsSaved(Err(
        "缩略图缓存上限必须在 64–16384 MB 之间".into(),
    )));
    assert_eq!(model.page, ShellPage::Settings);
    assert!(
        model
            .status
            .failure()
            .is_some_and(|failure| failure.message.starts_with("保存应用设置失败"))
    );
    let saved = crate::settings::ApplicationSettings {
        theme: "light".into(),
        ..loaded
    };
    model.reduce(ShellMessage::SettingsSaved(Ok(saved.clone())));
    assert_eq!(model.page, ShellPage::Settings);
    assert_eq!(model.settings, saved);
}

fn playlist_detail(
    repo_id: &str,
    playlist_id: &str,
) -> crate::backend::services::repository::PlaylistDetail {
    use crate::backend::services::repository::{PlaylistDetail, PlaylistSummary};
    PlaylistDetail {
        playlist: PlaylistSummary {
            playlist_id: playlist_id.into(),
            repo_id: repo_id.into(),
            name: "早晨".into(),
            player_type_id: "audio".into(),
            player_plugin_id: "audio".into(),
            player_label: "音频".into(),
            file_class: "audio".into(),
            item_count: 0,
            sort_order: 0,
            created_at: String::new(),
            updated_at: String::new(),
        },
        items: Vec::new(),
    }
}

/// 播放集页上点开的是哪一张。
fn listed(model: &ShellViewModel) -> Option<&str> {
    let detail = model.player.listed.as_ref()?;
    Some(&detail.playlist.playlist_id)
}

/// 「新建」菜单里的新建文件夹：文件表面收下以后交给侧栏的文件夹对话框，在当前目录里建。
#[test]
fn the_create_menu_opens_the_folder_dialog() {
    let mut model = ShellViewModel::for_page(ShellPage::FileList);
    model.files.current_path = "assets".into();
    model.reduce(ShellMessage::Files(FilesMessage::CreateFolderHere));
    assert!(model.sidebar.folder_dialog.open);
    assert_eq!(model.sidebar.folder_dialog.parent, "assets");
}

/// 播放集详情只写播放集的状态，不改页面身份：主区走哪条路由由面板决定。
#[test]
fn stale_playlist_detail_keeps_the_bound_repository_screen() {
    let mut model = ShellViewModel::default();
    model.reduce(ShellMessage::PlaylistDetailLoaded(Ok(playlist_detail(
        "repo-b", "pl",
    ))));
    assert_eq!(model.page, ShellPage::Loading);
    assert_eq!(listed(&model), Some("pl"));

    let mut model = ShellViewModel::default();
    model.page = ShellPage::FileList;
    model.sidebar.bind_repository(Some("repo-a"), false);
    model.reduce(ShellMessage::PlaylistDetailLoaded(Ok(playlist_detail(
        "repo-b", "pl",
    ))));
    assert_eq!(model.page, ShellPage::FileList);
    assert!(listed(&model).is_none());

    model.reduce(ShellMessage::PlaylistDetailLoaded(Ok(playlist_detail(
        "repo-a", "pl",
    ))));
    assert_eq!(model.page, ShellPage::FileList);
    assert_eq!(listed(&model), Some("pl"));
}

/// 壳层视图只发一种 `ShellMessage`，`dispatch_program` 同帧同类型只留最后一条，会吞掉操作。
/// 所有视图一律用 `dispatch_program_all`。
#[test]
fn views_never_use_the_coalescing_dispatch() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut pending = vec![root];
    let mut offenders = Vec::new();
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(&dir).expect("读源码目录") {
            let path = entry.expect("读目录项").path();
            if path.is_dir() {
                pending.push(path);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                let text = std::fs::read_to_string(&path).expect("读源码");
                let needle = concat!(".dispatch_program", "(");
                offenders.extend(
                    text.lines()
                        .enumerate()
                        .filter(|(_, line)| line.contains(needle))
                        .map(|(index, _)| format!("{}:{}", path.display(), index + 1)),
                );
            }
        }
    }
    assert!(
        offenders.is_empty(),
        "改用 dispatch_program_all：{offenders:?}"
    );
}

#[test]
fn browse_select_and_playlist_remove_queue_effects_only_with_active_repository() {
    let mut bare = ShellViewModel::default();
    bare.reduce(ShellMessage::SelectFile {
        path: "pics/a.png".into(),
        asset_id: Some("asset-1".into()),
    });
    bare.reduce(ShellMessage::OpenDirectory("docs".into()));
    bare.reduce(ShellMessage::RemovePlaylistItem {
        playlist_id: "pl-1".into(),
        item_id: "item-1".into(),
    });
    assert!(bare.inspect.take_effects().is_empty());
    assert!(bare.files.take_effects().is_empty());
    assert!(bare.player.take_effects().is_empty());

    let mut model = ShellViewModel::default();
    model.repository_id = Some("repo-1".into());
    model.reduce(ShellMessage::SelectFile {
        path: "pics/a.png".into(),
        asset_id: Some("asset-1".into()),
    });
    assert!(matches!(
        model.inspect.take_effects().as_slice(),
        [super::InspectEffect::LoadAsset { repo_id, asset_id }]
            if repo_id == "repo-1" && asset_id == "asset-1"
    ));

    model.reduce(ShellMessage::OpenDirectory("docs".into()));
    assert!(matches!(
        model.files.take_effects().as_slice(),
        [super::FilesEffect::Browse {
            repo_id,
            path,
            trash: false,
            offset: 0,
            limit: 200,
            append: false,
        }] if repo_id == "repo-1" && path == "docs"
    ));

    model.reduce(ShellMessage::RemovePlaylistItem {
        playlist_id: "pl-1".into(),
        item_id: "item-1".into(),
    });
    assert!(matches!(
        model.player.take_effects().as_slice(),
        [super::player::PlayerEffect::RemoveItem(req)]
            if req.repo_id == "repo-1" && req.playlist_id == "pl-1" && req.playlist_item_id == "item-1"
    ));
}
