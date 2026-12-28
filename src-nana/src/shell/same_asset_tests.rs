//! 两个资源库带着同一个库内编号时，里面的素材编号和路径都一样。换资源库以前发出去的事这时才有结果，
//! 不能落到现在这个资源库的同编号素材上。

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};

use crate::backend::services::repository::{
    AssetDetail, AssetSummary, FilePreviewSourceResponse, MetadataEntry, PlaylistMembershipSnapshot,
};

use super::player::PlayerMessage;
use super::workspace_switch_tests::{ALPHA, BETA, directory, finish_switch, ready_on_alpha};
use super::{
    FilesMessage, InspectEffect, InspectMessage, ShellMessage, ShellViewModel, SidebarMessage,
};

const ASSET: &str = "asset-same";
const PATH: &str = "cover.png";

fn detail(repo_id: &str, version: i64, rating: i64) -> AssetDetail {
    AssetDetail {
        summary: AssetSummary {
            asset_id: ASSET.into(),
            repo_id: repo_id.into(),
            path: PATH.into(),
            filename: PATH.into(),
            extension: "png".into(),
            size_bytes: 12,
            size_label: "12 B".into(),
            status: "ready".into(),
            modified_at: String::new(),
            last_accessed_at: None,
            version,
            tags: Vec::new(),
            thumbnail_path: None,
            hardlink_group_id: None,
            hardlink_state: None,
            is_virtual: false,
            provider_id: None,
            provider_item_id: None,
            source_payload: None,
            local_absolute_path: None,
            work_folder: None,
            within_work: false,
            added_to_library_at: None,
        },
        metadata: vec![MetadataEntry {
            key: "rating".into(),
            value_type: "number".into(),
            value: json!(rating),
            version: 1,
            updated_at: String::new(),
        }],
        asset_kind: None,
        revisions: Vec::new(),
        can_undo: false,
        can_redo: false,
        progress: None,
    }
}

/// 目录里有那个素材，并且打开了它。
fn open(model: &mut ShellViewModel, repo_id: &str, version: i64, rating: i64) {
    let mut listed = directory(repo_id, "", &[PATH]);
    listed.entries[0].asset_id = Some(ASSET.into());
    listed.entries[0].metadata = BTreeMap::from([("rating".into(), json!(rating))]);
    model.reduce(ShellMessage::FileBrowserLoaded(Ok(listed)));
    let detail = detail(repo_id, version, rating);
    model.reduce(ShellMessage::AssetDetailLoaded(Ok(detail)));
}

fn switch(model: &mut ShellViewModel, repo_id: &str) {
    model.reduce(ShellMessage::Sidebar(
        SidebarMessage::SelectRepositoryFromSwitcher(repo_id.into()),
    ));
    finish_switch(model, repo_id);
}

fn saves(model: &mut ShellViewModel) -> Vec<(String, i64)> {
    let effects = model.inspect.take_effects().into_iter();
    effects
        .filter_map(|effect| match effect {
            InspectEffect::SaveMetadata {
                repo_id,
                expected_version,
                ..
            } => Some((repo_id, expected_version)),
            _ => None,
        })
        .collect()
}

fn listed_rating(model: &ShellViewModel) -> Option<Value> {
    model
        .files
        .rows
        .iter()
        .next()?
        .metadata
        .get("rating")
        .cloned()
}

/// 换走时写出去的评分晚到：现在这个素材的编辑器、列表和版本号都不动，接着能照自己的版本号保存。
#[test]
fn a_late_save_leaves_the_other_library_alone() {
    let mut model = ready_on_alpha();
    open(&mut model, ALPHA, 7, 1);
    model.reduce(ShellMessage::Inspect(InspectMessage::SetRating(5)));
    switch(&mut model, BETA);
    assert_eq!(saves(&mut model), [(ALPHA.to_string(), 7)]);
    open(&mut model, BETA, 3, 2);
    assert_eq!(
        model.inspect.draft_rating(),
        2,
        "不接着用另一个资源库的草稿"
    );

    let saved = Ok(("success".to_string(), detail(ALPHA, 8, 5)));
    model.reduce(ShellMessage::Inspect(InspectMessage::MetadataSaved(saved)));
    assert_eq!(model.inspect.draft_rating(), 2);
    assert_eq!(listed_rating(&model), Some(json!(2)));
    let shown = model.files.detail_metadata(Some(ASSET)).unwrap();
    assert_eq!(shown["rating"], json!(2));

    model.reduce(ShellMessage::Inspect(InspectMessage::SetRating(4)));
    model.reduce(ShellMessage::Inspect(InspectMessage::SaveMetadata));
    assert_eq!(saves(&mut model), [(BETA.to_string(), 3)]);
}

/// 一批写入停住的只是那个资源库里的素材；它的结果也放不开另一个资源库停着的。
#[test]
fn a_batch_holds_only_its_own_library() {
    let mut model = ready_on_alpha();
    open(&mut model, ALPHA, 1, 1);
    let ids = || BTreeSet::from([ASSET.to_string()]);
    model.inspect.begin_batch_write(ALPHA, ids()).unwrap();
    assert!(!model.inspect.can_edit());
    switch(&mut model, BETA);
    open(&mut model, BETA, 1, 1);
    assert!(model.inspect.can_edit());

    model.inspect.begin_batch_write(BETA, ids()).unwrap();
    model.inspect.end_batch_write(ALPHA, None);
    assert!(!model.inspect.can_edit(), "自己那一批还没写完");
    model.inspect.end_batch_write(BETA, None);
    assert!(model.inspect.can_edit());
}

/// 图片、缩略图和播放集成员的结果晚到，都不写进现在这个资源库。
#[test]
fn late_pictures_and_memberships_are_dropped() {
    let mut model = ready_on_alpha();
    open(&mut model, ALPHA, 1, 1);
    switch(&mut model, BETA);
    open(&mut model, BETA, 1, 1);
    let source = FilePreviewSourceResponse {
        repo_id: ALPHA.into(),
        path: PATH.into(),
        token: "alpha-token".into(),
        local_path: None,
        media_type: "image/png".into(),
        size_bytes: 4,
        modified_at: None,
    };
    model.reduce(ShellMessage::PreviewPixelsLoaded {
        source,
        pixels: Err("坏了".into()),
    });
    assert_eq!(model.inspect.preview_token, None);
    assert!(model.inspect.error.is_empty());

    model.reduce(ShellMessage::Files(FilesMessage::ThumbnailSaved {
        repo_id: ALPHA.into(),
        path: PATH.into(),
        thumbnail_path: Some("alpha.png".into()),
        custom: true,
    }));
    assert!(
        model
            .files
            .rows
            .iter()
            .all(|row| row.thumbnail_path.is_none())
    );

    let known = vec!["playlist-beta".to_string()];
    let memberships = &mut model.player.memberships;
    memberships.insert(ASSET.into(), known.clone());
    model.reduce(ShellMessage::Player(PlayerMessage::MembershipSaved {
        repo_id: ALPHA.into(),
        result: Ok(PlaylistMembershipSnapshot {
            asset_id: ASSET.into(),
            playlist_ids: vec!["playlist-alpha".into()],
        }),
    }));
    assert_eq!(model.player.memberships[ASSET], known);
}
