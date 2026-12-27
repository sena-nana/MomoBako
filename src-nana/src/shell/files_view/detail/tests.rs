//! 文件详情区的测试：删除时间和编辑器叠加对得上的素材元数据，事实行只读列表。

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::backend::services::repository::{
    AssetDetail, AssetSummary, FileBrowserEntry, MetadataEntry,
};
use crate::shell::files::local_time;
use crate::shell::{FileRow, InspectMessage, ShellMessage, ShellViewModel, WorkspacePanel};

use super::Projection;

const WHEN: &str = "2026-03-04T05:06:07Z";

/// 回收站里的一项：素材 id 对得上时，删除时间以详情为准；大小、格式、硬链接和修改时间只读列表行，
/// 列表行自己的元数据不改。
#[test]
fn facts_read_the_row_and_the_deleted_time_reads_the_matching_detail() {
    let path = "voice/a.mp3";
    let mut listed = click_selected(path, "asset", list_metadata("", "", "", "列表时间"));
    listed.workspace.panel = WorkspacePanel::Trash;
    let modified = local_time::format_or(WHEN, "");
    let before = Projection::of(&listed).entry;
    assert_eq!(before.dates, format!("{modified} 修改，列表时间 删除"));
    assert_eq!(before.subline, "voice", "写所在的文件夹");

    listed.reduce(ShellMessage::AssetDetailLoaded(Ok(asset_detail(
        path,
        "asset",
        "bin",
        "99 KB",
        "1999-01-01T00:00:00Z",
        Some("broken"),
        vec![meta("deletedAt", json!("详情时间"))],
    ))));
    let after = Projection::of(&listed).entry;
    assert_eq!(after.dates, format!("{modified} 修改，详情时间 删除"));
    assert_eq!(after.facts, "4 KB，MP3");
    assert_eq!(after.hardlink, "硬链接关联");
    let deleted = listed.files.rows[0].metadata.get("deletedAt");
    assert_eq!(deleted.and_then(Value::as_str), Some("列表时间"));
}

/// 没有选择时详情不出现，列表估宽时也不留它的地方；选中以后才出现，Ctrl+I 收起。
#[test]
fn the_detail_only_appears_with_a_selection() {
    let mut model = click_selected("a.mp3", "asset", BTreeMap::new());
    assert!(super::shown(&model));
    model.reduce(ShellMessage::Files(
        crate::shell::files::FilesMessage::ToggleDetail,
    ));
    assert!(!super::shown(&model), "收起了");
    model.reduce(ShellMessage::Files(
        crate::shell::files::FilesMessage::ToggleDetail,
    ));
    model.reduce(ShellMessage::Files(
        crate::shell::files::FilesMessage::ClearSelection,
    ));
    assert!(!super::shown(&model), "没有选中");
}

/// 单击选中时，星级、备注、链接和标签叠上对得上的素材详情，不按原始素材详情填。
///
/// 详情还没到时用列表。编号对得上时同键以详情为准，详情没有的键留着列表的；空 comment 退回 note。
/// 不退回素材摘要上的索引标签。编号对不上不叠。正在输入时这一次详情不盖草稿。
#[test]
fn the_editor_overlays_the_matching_detail() {
    let path = "voice/a.mp3";
    let mut listed = activate(path, editor_list());
    assert_eq!(
        listed.inspect.draft_comment(),
        "列表备注",
        "详情还没回来，空 comment 用列表 note"
    );
    assert_eq!(
        listed.inspect.draft_link(),
        " https://list.example ",
        "链接留着列表里的空白"
    );
    assert_eq!(listed.inspect.draft_rating(), 2);
    assert_eq!(listed.inspect.draft_tags(), ["列表".to_string()]);

    listed.reduce(ShellMessage::AssetDetailLoaded(Ok(editor_detail(
        path,
        "asset",
        vec![meta("comment", json!("详情注释"))],
        vec!["索引".into()],
    ))));
    assert!(!super::super::previewing(&listed), "单击不进预览页");
    assert_eq!(listed.inspect.draft_comment(), "详情注释", "同键以详情为准");
    assert_eq!(
        listed.inspect.draft_link(),
        " https://list.example ",
        "详情没有链接，不改成空"
    );
    assert_eq!(listed.inspect.draft_rating(), 2, "详情没有评分，不改成 0");
    assert_eq!(
        listed.inspect.draft_tags(),
        ["列表".to_string()],
        "没有标签组时不退回索引标签"
    );
    assert_eq!(
        listed.files.rows[0]
            .metadata
            .get("comment")
            .and_then(Value::as_str),
        Some(""),
        "列表行元数据不改"
    );

    let mut blank = activate(path, editor_list());
    blank.reduce(ShellMessage::AssetDetailLoaded(Ok(editor_detail(
        path,
        "asset",
        vec![meta("comment", json!(""))],
        Vec::new(),
    ))));
    assert_eq!(
        blank.inspect.draft_comment(),
        "列表备注",
        "空 comment 退回列表里的 note"
    );

    let mut other = activate(path, editor_list());
    other.reduce(ShellMessage::AssetDetailLoaded(Ok(editor_detail(
        path,
        "other",
        vec![
            meta("comment", json!("别人的注释")),
            meta("link", json!("https://other.example")),
            meta("rating", json!(5)),
            meta("tagGroups", json!(["别人"])),
        ],
        vec!["索引".into()],
    ))));
    assert_eq!(
        other.inspect.draft_comment(),
        "列表备注",
        "素材 id 对不上不叠"
    );
    assert_eq!(other.inspect.draft_link(), " https://list.example ");
    assert_eq!(other.inspect.draft_rating(), 2);
    assert_eq!(other.inspect.draft_tags(), ["列表".to_string()]);

    let mut typing = activate(path, editor_list());
    typing.reduce(ShellMessage::Inspect(InspectMessage::SetComment(
        "正在输入".into(),
    )));
    typing.reduce(ShellMessage::AssetDetailLoaded(Ok(editor_detail(
        path,
        "asset",
        vec![
            meta("comment", json!("详情注释")),
            meta("link", json!("https://detail.example")),
            meta("rating", json!(5)),
        ],
        Vec::new(),
    ))));
    assert!(!super::super::previewing(&typing), "这一次详情仍留在详情卡");
    assert_eq!(
        typing.inspect.draft_comment(),
        "正在输入",
        "正在输入时详情不冲掉草稿"
    );
    assert_eq!(
        typing.inspect.draft_link(),
        "https://detail.example",
        "没动过的跟详情"
    );
    assert_eq!(typing.inspect.draft_rating(), 5);
}

/// 单击选中一条带编辑器元数据的文件，详情还没回来。
fn activate(path: &str, metadata: BTreeMap<String, Value>) -> ShellViewModel {
    let mut model = ShellViewModel::default();
    model.files.rows = vec![FileRow::from_entry(&file_entry(path, "asset", metadata))].into();
    model.reduce(ShellMessage::Files(
        crate::shell::files::FilesMessage::ActivateRow(path.into()),
    ));
    model
}

fn editor_list() -> BTreeMap<String, Value> {
    let mut metadata = list_metadata("", " https://list.example ", "列表备注", "列表时间");
    metadata.insert("rating".into(), json!(2));
    metadata.insert("tagGroups".into(), json!(["列表"]));
    metadata
}

fn editor_detail(
    path: &str,
    asset_id: &str,
    metadata: Vec<MetadataEntry>,
    tags: Vec<String>,
) -> AssetDetail {
    let mut detail = asset_detail(
        path,
        asset_id,
        "bin",
        "99 KB",
        "1999-01-01T00:00:00Z",
        Some("broken"),
        metadata,
    );
    detail.summary.tags = tags;
    detail
}

/// 单击选中、详情还没把预览页打开。`click_load` 对得上时详情回来仍留在列表。
fn click_selected(path: &str, asset_id: &str, metadata: BTreeMap<String, Value>) -> ShellViewModel {
    let mut model = ShellViewModel::default();
    model.files.rows = vec![FileRow::from_entry(&file_entry(path, asset_id, metadata))].into();
    model.files.primary = Some(path.to_string());
    model.files.selected = vec![path.to_string()];
    model.files.select_only = Some(path.to_string());
    model.files.click_load = Some(path.to_string());
    model
}

fn list_metadata(comment: &str, link: &str, note: &str, deleted: &str) -> BTreeMap<String, Value> {
    BTreeMap::from([
        ("comment".into(), json!(comment)),
        ("link".into(), json!(link)),
        ("note".into(), json!(note)),
        ("deletedAt".into(), json!(deleted)),
    ])
}

fn meta(key: &str, value: Value) -> MetadataEntry {
    MetadataEntry {
        key: key.into(),
        value_type: "string".into(),
        value,
        version: 1,
        updated_at: String::new(),
    }
}

fn file_entry(path: &str, asset_id: &str, metadata: BTreeMap<String, Value>) -> FileBrowserEntry {
    FileBrowserEntry {
        work_folder: None,
        thumbnail_size: None,
        asset_kind: None,
        asset_group: None,
        path: path.into(),
        name: "a.mp3".into(),
        kind: "file".into(),
        extension: Some("mp3".into()),
        size_bytes: Some(4096),
        size_label: Some("4 KB".into()),
        modified_at: Some(WHEN.into()),
        asset_id: Some(asset_id.into()),
        status: Some("ready".into()),
        thumbnail_path: None,
        thumbnail_custom: false,
        hardlink_group_id: None,
        hardlink_state: Some("linked".into()),
        tags: Vec::new(),
        alias_paths: Vec::new(),
        folder_metadata: None,
        metadata,
        is_virtual: false,
        provider_id: None,
        provider_item_id: None,
        source_payload: None,
        local_absolute_path: None,
    }
}

fn asset_detail(
    path: &str,
    asset_id: &str,
    extension: &str,
    size: &str,
    modified: &str,
    hardlink: Option<&str>,
    metadata: Vec<MetadataEntry>,
) -> AssetDetail {
    AssetDetail {
        asset_kind: None,
        summary: AssetSummary {
            work_folder: None,
            within_work: false,
            added_to_library_at: None,
            asset_id: asset_id.into(),
            repo_id: "repo".into(),
            path: path.into(),
            filename: "a.mp3".into(),
            extension: extension.into(),
            size_bytes: 99,
            size_label: size.into(),
            status: "ready".into(),
            modified_at: modified.into(),
            last_accessed_at: None,
            version: 2,
            tags: Vec::new(),
            thumbnail_path: None,
            hardlink_group_id: None,
            hardlink_state: hardlink.map(str::to_string),
            is_virtual: false,
            provider_id: None,
            provider_item_id: None,
            source_payload: None,
            local_absolute_path: None,
        },
        metadata,
        revisions: Vec::new(),
        can_undo: false,
        can_redo: false,
        progress: None,
    }
}

/// 选中折起来的一组：详情写组名、说明和按次序排的成员；打开成员进它的预览；再选上别的就回到多选。
#[test]
fn a_selected_group_lists_its_members_and_opens_them() {
    use crate::backend::services::repository::AssetGroup;
    use crate::shell::{DisplayMode, FilesMessage};
    let mut model = click_selected("b.mp3", "b", BTreeMap::new());
    let group = |position| {
        Some(AssetGroup {
            noun: None,
            key: "专辑".into(),
            label: "专辑".into(),
            title: "雨声".into(),
            subtitle: Some("林屿".into()),
            count: 2,
            position,
            unit: None,
            missing: Vec::new(),
        })
    };
    let mut first = model.files.rows[0].clone();
    first.path = "a.mp3".into();
    first.name = "a.mp3".into();
    first.asset_id = Some("a".into());
    first.asset_group = group(1);
    let mut other = first.clone();
    other.path = "x.png".into();
    other.asset_id = Some("x".into());
    other.asset_group = None;
    model.files.rows[0].asset_group = group(2);
    model.files.rows.extend([first, other]);
    model.files.display_mode = DisplayMode::Masonry;
    model.reduce(ShellMessage::Files(FilesMessage::ActivateRow(
        "b.mp3".into(),
    )));

    let projected = Projection::of(&model);
    assert_eq!(projected.summary.title, "雨声");
    assert_eq!(projected.summary.subline, "专辑 · 林屿 · 2 项");
    let paths = projected.members.iter().map(|member| member.path.as_str());
    assert_eq!(paths.collect::<Vec<_>>(), ["a.mp3", "b.mp3"]);

    model.files.selected.push("x.png".into());
    assert_eq!(Projection::of(&model).summary.title, "选了 3 项");

    model.reduce(ShellMessage::Files(FilesMessage::OpenRow("a.mp3".into())));
    assert!(model.files.preview_open(Some("a.mp3")));
    assert_eq!(model.files.primary.as_deref(), Some("a.mp3"));
}
