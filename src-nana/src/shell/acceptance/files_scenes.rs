//! 文件页的对照场景：文件工具栏、文件列表、右侧详情、元数据编辑、右键菜单，以及复制、重命名、从文件夹导入、从 ZIP 导入、Eagle 导入、硬链接和导出对话框。
//!
//! 数据来自共用夹具：
//! 资源库「默认资源库」，根目录下 assets 文件夹、cover.png（2400000 B）和 notes/page.pdf（1820 B），
//! 修改时间都是 2026-10-08T08:00:00Z，目录树 assets → covers 不展开，默认网格展示。工作区从
//! `shell/acceptance/base_scene.rs` 的共用底子起步。
//! 15 页里的「冲突」「未保存」也在这里，都在同一个文件页上走单击选中、读回详情和编辑注释的产品归约。
//! 文件操作进行中和 Ctrl / Shift 多选两个场景也在这里。

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::backend::services::repository::{
    AssetDetail, AssetGroup, AssetSummary, FileBrowserSnapshot, MetadataEntry,
    RepositoryStructureCacheState, RevisionEntry,
};

use super::super::admin::AdminMessage;
use super::super::files::{
    DisplayMode, EntryMenu, FileDialog, FileRow, FileSort, FilesMessage, HardlinkPrompt, SortField,
};
use super::super::input::{HeldModifiers, InputMessage};
use super::super::inspect::InspectMessage;
use super::super::{
    InspectEffect, ShellMessage, ShellPage, ShellViewModel, ShortcutId, SidebarEffect,
    SidebarMessage, SidebarSmartFolder, WorkspacePanel,
};
use super::Scene;
use super::base_scene::{Base, NOW, REPO_ID, REPO_PATH, dir, file, settle, tagged_file};

pub(super) mod organize_scenes;

/// 右键菜单的落点。
const MENU_POINT: (f32, f32) = (400.0, 470.0);
/// 「未保存」页注释框里还没自动保存的草稿。离屏验收按这段文字找注释输入框。
const UNSAVED_COMMENT: &str = "第 2 页的表格还要核对。";
/// 「冲突」页本地改写的注释。
const LOCAL_COMMENT: &str = "封面改用暖色版本。";
/// 「冲突」页另一端已经存进服务器的注释。
const SERVER_COMMENT: &str = "封面定稿，沿用冷色版本。";

/// 验收用的最小 PDF：目录、页树和一页，文本是解析器从这一页的内容流里读出的 `MomoBako`。
pub(super) const PAGE_PDF: &[u8] = b"%PDF-1.4\n1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Contents 4 0 R >>\nendobj\n4 0 obj\n<< /Length 14 >>\nstream\n(MomoBako) Tj\nendstream\nendobj\ntrailer\n<< /Root 1 0 R >>\n%%EOF\n";

/// 本面板的离屏对照场景。
pub(super) const SCENES: &[Scene] = &[
    ("live-files", live_files_scene),
    ("live-files-selected", || selected_scene("notes/page.pdf")),
    ("files-selected-metadata", metadata_scene),
    ("files-history", history_scene),
    ("files-selected-folder", || selected_scene("assets")),
    ("live-menu", live_menu_scene),
    ("copy-dialog", copy_dialog_scene),
    ("rename-dialog", rename_dialog_scene),
    ("import-folder-dialog", import_folder_dialog_scene),
    ("import-zip-dialog", import_zip_dialog_scene),
    ("import-eagle-dialog", import_eagle_dialog_scene),
    ("import-eagle-move-dialog", import_eagle_move_dialog_scene),
    ("hardlink-dialog", hardlink_dialog_scene),
    ("export-dialog", export_dialog_scene),
    ("files-list-mode", || mode_scene(DisplayMode::List)),
    ("files-list-music", music_list_scene),
    ("files-adaptive", || mode_scene(DisplayMode::Adaptive)),
    ("files-masonry", || mode_scene(DisplayMode::Masonry)),
    ("files-mixed", mixed_scene),
    ("file-operation-progress", file_operation_progress_scene),
    ("files-multi-select", multi_select_scene),
    ("files-manual-group", manual_group_scene),
    ("rename-batch-dialog", rename_batch_scene),
    ("trash", trash_scene),
    ("uncategorized", || {
        category_scene(ShortcutId::Uncategorized)
    }),
    ("untagged", || category_scene(ShortcutId::Untagged)),
    ("recent", || category_scene(ShortcutId::Recent)),
    ("smart-folder", smart_folder_scene),
    ("assets-directory", assets_directory_scene),
    ("covers-directory", covers_directory_scene),
];

/// 共用底子的文件页：网格、根目录、没有选择。
fn files_base_scene() -> ShellViewModel {
    Base::default().model()
}

/// 15 页的「未保存」：单击选中 notes/page.pdf、读回详情，再在注释框里输入草稿。
/// 自动保存还在 260ms 的等待里，草稿和读回的详情不同。
pub(super) fn seed_unsaved_edit(model: &mut ShellViewModel) {
    Base::default().seed(model);
    select_entry(model, "notes/page.pdf");
    model.reduce(ShellMessage::Inspect(InspectMessage::SetComment(
        UNSAVED_COMMENT.into(),
    )));
    model.page = ShellPage::UnsavedEdit;
}

/// 15 页的「冲突」：单击选中 cover.png、读回第 1 版详情，改写注释后等自动保存。
/// 另一端已经把它存成下一版，保存应答 `conflict` 带回服务器上的详情。
/// 本地草稿留在注释框里，元数据区写出冲突并给出「采用服务器版本」。
pub(super) fn seed_conflict(model: &mut ShellViewModel) {
    Base::default().seed(model);
    select_entry(model, "cover.png");
    model.reduce(ShellMessage::Inspect(InspectMessage::SetComment(
        LOCAL_COMMENT.into(),
    )));
    let saved = super::await_inspect_effect(model, |effect| match effect {
        InspectEffect::SaveMetadata {
            expected_version, ..
        } => Some(expected_version),
        _ => None,
    });
    match saved.and_then(|expected_version| server_detail(model, "cover.png", expected_version + 1))
    {
        Some(server) => model.reduce(ShellMessage::Inspect(InspectMessage::MetadataSaved(Ok((
            "conflict".into(),
            server,
        ))))),
        None => eprintln!("Nana 冲突场景没有等到 cover.png 的自动保存"),
    }
    model.page = ShellPage::Conflict;
}

/// 服务器上被另一端写成 `version` 版之后的素材详情：注释是另一端写入的内容。
fn server_detail(model: &ShellViewModel, path: &str, version: i64) -> Option<AssetDetail> {
    let Some(row) = model.files.rows.iter().find(|row| row.path == path) else {
        eprintln!("Nana 冲突场景找不到文件行：{path}");
        return None;
    };
    let mut detail = asset_detail(row);
    detail.summary.version = version;
    detail.metadata = vec![MetadataEntry {
        key: "comment".into(),
        value_type: "string".into(),
        value: Value::String(SERVER_COMMENT.into()),
        version,
        updated_at: NOW.into(),
    }];
    Some(detail)
}

/// 导入菜单展开，Eagle 的复制和剪切也展开。
fn live_files_scene() -> ShellViewModel {
    let mut model = files_base_scene();
    model.files.import_open = true;
    model.files.eagle_open = true;
    model
}

/// 单击选中一条：只选中、读元数据，不进入预览页，右侧显示详情。
fn selected_scene(path: &str) -> ShellViewModel {
    let mut model = files_base_scene();
    select_entry(&mut model, path);
    model
}

/// 带完整元数据的 cover.png：色板、注释、链接、评分、标签组、尺寸、时间和索引标签。
/// cover.png 有标签「封面」，仓库摘要里它不算未标签。
fn metadata_scene() -> ShellViewModel {
    let mut base = Base::default();
    for entry in base
        .entries
        .iter_mut()
        .filter(|entry| entry.path == "cover.png")
    {
        *entry = tagged_file("cover.png", 2_400_000, &["封面"], cover_metadata());
    }
    let mut model = base.model();
    select_entry(&mut model, "cover.png");
    model
}

/// 选中 cover.png，改过两次，展开「修改历史」。
fn history_scene() -> ShellViewModel {
    let mut model = metadata_scene();
    let Some(row) = model.files.rows.iter().find(|row| row.path == "cover.png") else {
        eprintln!("Nana 修改历史场景没有 cover.png");
        return model;
    };
    let mut detail = asset_detail(row);
    let revision = |id: &str, operation: &str, before, after| RevisionEntry {
        revision_id: id.into(),
        asset_id: detail.summary.asset_id.clone(),
        timestamp: NOW.into(),
        operation: operation.into(),
        before,
        after,
        source: "user".into(),
    };
    detail.revisions = vec![
        revision(
            "r3",
            "metadata.updated",
            json!({ "rating": 2 }),
            json!({ "rating": 4 }),
        ),
        revision(
            "r2",
            "metadata.updated",
            json!({}),
            json!({ "rating": 2, "comment": "定稿", "tagGroups": ["封面"] }),
        ),
        revision("r1", "metadata.seeded", Value::Null, json!({})),
    ];
    detail.can_undo = true;
    model.files.note_selected_only("cover.png");
    model.reduce(ShellMessage::AssetDetailLoaded(Ok(detail)));
    model.reduce(ShellMessage::Inspect(InspectMessage::ToggleHistory));
    let _ = model.inspect.take_effects();
    model
}

/// 右键 cover.png，菜单落点固定。
fn live_menu_scene() -> ShellViewModel {
    let mut model = files_base_scene();
    model.files.set_drag_selection(
        vec!["cover.png".into()],
        Some("cover.png".into()),
        Some("cover.png".into()),
    );
    note_selection(&mut model, "cover.png");
    model.files.entry_menu = Some(EntryMenu {
        path: "cover.png".into(),
        x: MENU_POINT.0,
        y: MENU_POINT.1,
    });
    model
}

/// 右键 cover.png →「复制到…」，目标目录填 notes。
fn copy_dialog_scene() -> ShellViewModel {
    let mut model = files_base_scene();
    model.files.set_drag_selection(
        vec!["cover.png".into()],
        Some("cover.png".into()),
        Some("cover.png".into()),
    );
    note_selection(&mut model, "cover.png");
    model.files.present_copy("notes");
    model
}

/// `rename-dialog`：单击选中夹具里的 cover.png，再打开「重命名文件」。
///
/// 输入框停在这一条原来的名字，不提交，目录里的文件还叫 cover.png。夹具没有这条，或单击后没有
/// 正好选中它，就不打开对话框。
fn rename_dialog_scene() -> ShellViewModel {
    let mut model = files_base_scene();
    const PATH: &str = "cover.png";
    if !model
        .files
        .rows
        .iter()
        .any(|row| row.path == PATH && row.kind == "file")
    {
        eprintln!("Nana 重命名场景的夹具里没有 {PATH}，不打开对话框");
        settle(&mut model);
        return model;
    }
    select_entry(&mut model, PATH);
    let selected = model.files.selected_paths();
    if selected.len() != 1 || selected[0] != PATH {
        eprintln!("Nana 重命名场景没有选中 {PATH}，不打开对话框");
        settle(&mut model);
        return model;
    }
    model.reduce(ShellMessage::Files(FilesMessage::OpenDialog(
        FileDialog::Rename,
    )));
    if model.files.dialog != FileDialog::Rename {
        eprintln!("Nana 重命名场景没有打开对话框");
    }
    settle(&mut model);
    model
}

/// `import-folder-dialog`：在夹具文件页打开「从文件夹导入」。
///
/// 路径留空。夹具没有可当导入来源的外部目录，不填占位符里的示例路径，也不提交，目录条目保持原样。
fn import_folder_dialog_scene() -> ShellViewModel {
    let mut model = files_base_scene();
    let before = model
        .files
        .rows
        .iter()
        .map(|row| row.path.clone())
        .collect::<Vec<_>>();
    model.reduce(ShellMessage::Files(FilesMessage::OpenDialog(
        FileDialog::Import,
    )));
    if model.files.dialog != FileDialog::Import {
        eprintln!("Nana 文件夹导入场景没有打开对话框");
    }
    if !model.files.import_draft.is_empty() {
        eprintln!(
            "Nana 文件夹导入场景不该预填路径：{}",
            model.files.import_draft
        );
    }
    if model
        .files
        .rows
        .iter()
        .map(|row| row.path.as_str())
        .ne(before.iter().map(String::as_str))
    {
        eprintln!("Nana 文件夹导入场景不该改目录条目");
    }
    settle(&mut model);
    model
}

/// `import-zip-dialog`：在夹具文件页打开「从 ZIP 导入」。
///
/// 点这项会弹出原生「选择 ZIP 压缩包」。夹具里没有压缩包，路径留空，不把占位符写进输入框，也不提交。
fn import_zip_dialog_scene() -> ShellViewModel {
    empty_import_scene(FileDialog::ImportArchive, "ZIP 导入")
}

/// `import-eagle-dialog`：在夹具文件页打开「从 Eagle 复制导入」。
///
/// 复制和剪切都会弹出原生「选择 EagleLibrary 目录」。这里没有选中文件，路径留空。
/// 模式记成复制，标题才是这一句。不提交，不写完成提示、条数或目标目录。
fn import_eagle_dialog_scene() -> ShellViewModel {
    let mut model = files_base_scene();
    model.files.eagle_mode = "copy".into();
    finish_empty_import(&mut model, FileDialog::ImportEagle, "Eagle 导入");
    model
}

/// `import-eagle-move-dialog`：同一个 Eagle 对话框，单独打开剪切模式。
///
/// 选目录时不区分模式，标题都是「选择 EagleLibrary 目录」，模式只在选中路径之后
/// 交给导入。离屏打不开系统选目录，标题用这个对话框在 `move` 时的那句「从 Eagle 剪切导入」。
/// 字段和按钮与复制相同。路径留空，不提交，不写完成提示、条数或目标目录。
fn import_eagle_move_dialog_scene() -> ShellViewModel {
    let mut model = files_base_scene();
    model.files.eagle_mode = "move".into();
    finish_empty_import(&mut model, FileDialog::ImportEagle, "Eagle 剪切导入");
    model
}

/// 打开一种导入对话框并核对它停在空路径上。目录条目和选择都保持原样。
fn empty_import_scene(dialog: FileDialog, name: &str) -> ShellViewModel {
    let mut model = files_base_scene();
    finish_empty_import(&mut model, dialog, name);
    model
}

/// 在已经铺好的文件页上打开导入对话框。没打开、预填了路径或改了目录时记下来，场景仍返回当前状态。
fn finish_empty_import(model: &mut ShellViewModel, dialog: FileDialog, name: &str) {
    let before = model
        .files
        .rows
        .iter()
        .map(|row| row.path.clone())
        .collect::<Vec<_>>();
    model.reduce(ShellMessage::Files(FilesMessage::OpenDialog(dialog)));
    if model.files.dialog != dialog {
        eprintln!("Nana {name}场景没有打开对话框");
    }
    if !model.files.import_draft.is_empty() {
        eprintln!("Nana {name}场景不该预填路径：{}", model.files.import_draft);
    }
    if !model.files.selected.is_empty() {
        eprintln!("Nana {name}场景不该选中文件");
    }
    if model
        .files
        .rows
        .iter()
        .map(|row| row.path.as_str())
        .ne(before.iter().map(String::as_str))
    {
        eprintln!("Nana {name}场景不该改目录条目");
    }
    settle(model);
}

/// 启动后读到一条硬链接候选：inbox/cover.png 与 cover.png 哈希一致。
fn hardlink_dialog_scene() -> ShellViewModel {
    let mut model = files_base_scene();
    model.files.present_hardlink(HardlinkPrompt {
        id: "link-1".into(),
        new_path: "inbox/cover.png".into(),
        existing_path: "cover.png".into(),
        size_label: "2.3 MB".into(),
    });
    model
}

/// 导出对话框本身。首页没有入口，场景直接挂导出对话框。
fn export_dialog_scene() -> ShellViewModel {
    let mut model = files_base_scene();
    model.files.present_export();
    model
}

fn mode_scene(mode: DisplayMode) -> ShellViewModel {
    let mut model = files_base_scene();
    model.files.display_mode = mode;
    model
}

/// 图片、音频、视频和文档混在一起的瀑布流：图上叠着播放按钮、时长和「动图」。
fn mixed_scene() -> ShellViewModel {
    let entry = |path: &str, kind: &str, metadata: &[(&str, serde_json::Value)]| {
        let metadata = metadata
            .iter()
            .map(|(key, value)| (key.to_string(), value.clone()))
            .collect();
        let mut entry = tagged_file(path, 2_400_000, &[], metadata);
        entry.asset_kind = Some(kind.into());
        entry
    };
    let mut base = Base::default();
    base.entries = vec![
        entry(
            "海边.png",
            "image",
            &[
                ("rating", 3.into()),
                ("width", 900.into()),
                ("height", 1200.into()),
            ],
        ),
        entry("夜航.mp3", "audio", &[("durationMs", 245_000.into())]),
        entry("片段.mp4", "video", &[("durationMs", 83_000.into())]),
        entry(
            "海边延时.gif",
            "image",
            &[
                ("width", 480.into()),
                ("height", 360.into()),
                ("frameCount", 36.into()),
                ("durationMs", 2_880.into()),
            ],
        ),
        entry("说明.pdf", "document", &[]),
    ];
    let mut model = base.model();
    model.files.display_mode = DisplayMode::Masonry;
    model
}

/// 音乐目录的列表：音频资源库插件声明的字段排成列，按专辑降序排。
fn music_list_scene() -> ShellViewModel {
    let song = |path: &str, artist: &str, album: &str, track: i64, ms: i64| {
        let mut entry = tagged_file(
            path,
            6_400_000,
            &[],
            BTreeMap::from([
                ("artist".to_string(), artist.into()),
                ("album".to_string(), album.into()),
                ("trackNumber".to_string(), track.into()),
                ("durationMs".to_string(), ms.into()),
            ]),
        );
        entry.asset_kind = Some("audio".into());
        entry
    };
    let mut base = Base::default();
    base.entries = vec![
        song("夜航.mp3", "林间", "海岸线的一整张长标题专辑", 1, 245_000),
        song("潮汐.mp3", "林间", "海岸线的一整张长标题专辑", 2, 198_000),
        song("清晨.flac", "山谷合唱团", "日出", 1, 3_725_000),
        file("备忘.txt", 1024),
    ];
    let mut model = base.model();
    model.files.display_mode = DisplayMode::List;
    model.files.sort = FileSort {
        field: SortField::Metadata("album".into()),
        descending: true,
    };
    model
}

/// 把 cover.png 拖进 assets，移动协议还没回来：任务弹层里「移动文件 · 移动到目标文件夹」从 36 每 220ms
/// 往上爬，停在上限 88；文件列写「正在处理文件」。点「任务」打开弹层。
fn file_operation_progress_scene() -> ShellViewModel {
    let mut model = files_base_scene();
    model.reduce(ShellMessage::Input(InputMessage::BeginEntryDrag {
        path: "cover.png".into(),
        selected: Vec::new(),
        x: 560.0,
        y: 280.0,
        writable: true,
        trash: false,
        smart_folder: false,
        backend_kind: "filesystem".into(),
        repo_root: REPO_PATH.into(),
        hover_folder: None,
        over_browser: true,
    }));
    model.reduce(ShellMessage::Input(InputMessage::EntryDragEnd {
        hover_folder: Some("assets".into()),
        over_browser: false,
        has_pointer: true,
    }));
    // 移动请求排下了，宿主不答，变更一直在进行中。
    let _ = model.files.take_effects();
    model.reduce(ShellMessage::Admin(AdminMessage::ToggleTaskPopover));
    climb_to_ceiling(&mut model);
    settle(&mut model);
    model
}

/// 单击 cover.png，Shift 单击 clip-01.png 选出一段，再 Ctrl 单击 clip-03.png 加进来。修饰键照产品由宿主在
/// 单击前记下；右侧详情跟着主选中项 clip-03.png，读回它的素材详情。
fn multi_select_scene() -> ShellViewModel {
    let mut base = Base::default();
    base.entries.extend([
        tagged_file("clip-01.png", 1024, &["参考", "封面"], BTreeMap::new()),
        tagged_file("clip-02.png", 1024, &["参考"], BTreeMap::new()),
        tagged_file("clip-03.png", 1024, &["参考"], BTreeMap::new()),
        file("clip-04.png", 1024),
    ]);
    let mut model = base.model();
    click_entry(&mut model, "cover.png", HeldModifiers::default());
    click_entry(
        &mut model,
        "clip-01.png",
        HeldModifiers {
            shift: true,
            command: false,
        },
    );
    click_entry(
        &mut model,
        "clip-03.png",
        HeldModifiers {
            shift: false,
            command: true,
        },
    );
    model.input.modifiers = HeldModifiers::default();
    note_selection(&mut model, "clip-03.png");
    model
}

/// 图片和文档手动合成了一组，折成一张卡片，选中它。
fn manual_group_scene() -> ShellViewModel {
    let mut base = Base::default();
    let names = ["人物参考.png", "植物速写.png", "采访笔记.txt"];
    base.entries
        .extend(names.iter().enumerate().map(|(index, name)| {
            let group = json!({ "id": "g1", "title": "夏日企划" });
            let mut entry = tagged_file(
                name,
                1024,
                &["参考"],
                BTreeMap::from([("manualGroup".into(), group)]),
            );
            entry.asset_group = Some(AssetGroup {
                noun: None,
                key: "g1".into(),
                label: "组".into(),
                title: "夏日企划".into(),
                subtitle: None,
                count: names.len(),
                position: index + 1,
                unit: None,
                missing: Vec::new(),
            });
            entry
        }));
    let mut model = base.model();
    click_entry(&mut model, names[0], HeldModifiers::default());
    model
}

/// 多选以后按 F2：模板加了序号，其中一个新名字和没选中的 clip-04.png 相同。
fn rename_batch_scene() -> ShellViewModel {
    let mut model = multi_select_scene();
    model.reduce(ShellMessage::Files(FilesMessage::OpenDialog(
        FileDialog::Rename,
    )));
    model.reduce(ShellMessage::Files(FilesMessage::RenameBatch(
        crate::shell::RenameMessage::SetPattern("clip-{02}".into()),
    )));
    model
}

/// 按着 `modifiers` 单击一条：宿主先记下修饰键，再交单击消息。读素材的请求由调用方回答。
fn click_entry(model: &mut ShellViewModel, path: &str, modifiers: HeldModifiers) {
    model.input.modifiers = modifiers;
    model.reduce(ShellMessage::Files(FilesMessage::ActivateRow(path.into())));
    let _ = model.files.take_effects();
}

/// 照产品帧时钟推进任务弹层的仓库操作行，直到它爬到上限 88 不再动。
fn climb_to_ceiling(model: &mut ShellViewModel) {
    for _ in 0..64 {
        model.operation.tick(220);
    }
}

/// 元数据场景写在 cover.png 上的元数据。
fn cover_metadata() -> BTreeMap<String, Value> {
    let mut metadata = BTreeMap::new();
    metadata.insert(
        "comment".into(),
        Value::String("封面候选，等待确认配色。".into()),
    );
    metadata.insert(
        "link".into(),
        Value::String("https://example.com/cover".into()),
    );
    metadata.insert("rating".into(), Value::from(4));
    metadata.insert("tagGroups".into(), serde_json::json!(["封面", "参考"]));
    metadata.insert(
        "palette".into(),
        serde_json::json!(["#c7a566", "#73552f", "#d8dce2", "#3b82f6", "#1f2937"]),
    );
    metadata.insert("width".into(), Value::from(1920));
    metadata.insert("height".into(), Value::from(1080));
    metadata.insert("originalSizeBytes".into(), Value::from(2_400_000));
    metadata.insert(
        "addedToLibraryAt".into(),
        Value::String("2026-10-01T02:30:00Z".into()),
    );
    metadata.insert(
        "fileCreatedAt".into(),
        Value::String("2026-09-30T12:00:00Z".into()),
    );
    metadata
}

/// 单击选中：替换选择，文件再走一次素材详情。和产品里单击条目的路径一致。
fn select_entry(model: &mut ShellViewModel, path: &str) {
    model.reduce(ShellMessage::Files(
        super::super::files::FilesMessage::ActivateRow(path.into()),
    ));
    let _ = model.files.take_effects();
    note_selection(model, path);
}

/// 文件选中后读到的素材详情：摘要和元数据。
fn note_selection(model: &mut ShellViewModel, path: &str) {
    let Some(row) = model
        .files
        .rows
        .iter()
        .find(|row| row.path == path)
        .cloned()
    else {
        eprintln!("Nana 文件场景找不到要选中的条目：{path}");
        return;
    };
    if row.kind == "directory" {
        return;
    }
    // 刚单击过的已经记下了，详情只会读回来一次。
    if model.files.click_load.as_deref() != Some(path) {
        model.files.note_selected_only(path);
    }
    model.inspect.begin_selection(path);
    let detail = asset_detail(&row);
    model.reduce(ShellMessage::AssetDetailLoaded(Ok(detail)));
    let _ = model.inspect.take_effects();
}

/// `get_asset_detail` 对这一行的应答。
pub(in crate::shell) fn asset_detail(row: &FileRow) -> AssetDetail {
    let size_bytes = row
        .size_label
        .trim_end_matches(" B")
        .parse::<i64>()
        .unwrap_or(0);
    AssetDetail {
        asset_kind: None,
        summary: AssetSummary {
            work_folder: None,
            within_work: false,
            added_to_library_at: None,
            asset_id: row.asset_id.clone().unwrap_or_default(),
            repo_id: REPO_ID.into(),
            path: row.path.clone(),
            filename: row.name.clone(),
            extension: row.extension.clone().unwrap_or_default(),
            size_bytes,
            size_label: row.size_label.clone(),
            status: "ready".into(),
            modified_at: row.modified_at.clone(),
            last_accessed_at: None,
            version: 1,
            tags: row.tags.clone(),
            thumbnail_path: None,
            hardlink_group_id: None,
            hardlink_state: None,
            is_virtual: row.is_virtual,
            provider_id: row.provider_id.clone(),
            provider_item_id: row.provider_item_id.clone(),
            source_payload: row.source_payload.clone(),
            local_absolute_path: None,
        },
        metadata: row
            .metadata
            .iter()
            .map(|(key, value)| MetadataEntry {
                key: key.clone(),
                value_type: value_type(value).into(),
                value: value.clone(),
                version: 1,
                updated_at: NOW.into(),
            })
            .collect(),
        revisions: Vec::new(),
        can_undo: false,
        can_redo: false,
        progress: None,
    }
}

fn value_type(value: &Value) -> &'static str {
    match value {
        Value::Number(_) => "number",
        Value::Bool(_) => "boolean",
        Value::Array(_) | Value::Object(_) => "json",
        _ => "string",
    }
}

/// 侧栏点一个分类视图。摘要里已经有的素材按分类规则筛进列表，点快捷方式不再读目录。
///
/// 夹具没有访问时间，最近使用就是空列表。不另造文件、时间和标签。
fn category_scene(id: ShortcutId) -> ShellViewModel {
    let mut model = Base::default().model();
    model.reduce(ShellMessage::Sidebar(SidebarMessage::SelectShortcut(id)));
    let browses = model.sidebar.take_browses();
    if !browses.is_empty() {
        eprintln!("Nana 分类视图不该再读目录：{id:?}");
    }
    settle(&mut model);
    model
}

/// `trash`：侧栏点「回收站」，再交回空目录。
///
/// 夹具摘要里回收站计数是 0，列表不编一条已删除文件。点快捷方式会排一次目录读取；
/// 场景已经用这份空目录应答，把读取从队列里拿走，准备帧才不会又写成「正在读取目录」。
fn trash_scene() -> ShellViewModel {
    let mut model = Base::default().model();
    model.reduce(ShellMessage::Sidebar(SidebarMessage::SelectShortcut(
        ShortcutId::Trash,
    )));
    let browses = model.sidebar.take_browses();
    if browses.is_empty() {
        eprintln!("Nana 回收站场景没有排下目录读取");
    }
    model.reduce(ShellMessage::FileBrowserLoaded(Ok(empty_trash_snapshot())));
    settle(&mut model);
    model
}

/// 打开智能文件夹以后的结果页。
///
/// 页头、空状态和列表都走现有查询协议：打开时排 `QuerySmartFolder`，查回来的行写进
/// `virtual_rows`，摘要写「N 条结果」和有值的条件。夹具侧栏读回的
/// 智能文件夹是空列表。没有文件夹就不查，也不编条目、条件和命中数；
/// 列表保持空。右侧空文案是只读虚拟视图的那组：眉题「智能文件夹」，
/// 「选择一个文件或文件夹」，「在中间列表中选择目标查看详情。」页头眉题是「分类视图」，
/// 名字查回来以前标题是「智能文件夹」，摘要行留空。没有可放的，不放播放条。
fn smart_folder_scene() -> ShellViewModel {
    let mut model = Base::default().model();
    match model.sidebar.smart_folders.first().cloned() {
        Some(folder) => open_loaded_smart_folder(&mut model, folder),
        None => {
            model.reduce(ShellMessage::SetWorkspacePanel(WorkspacePanel::SmartFolder));
        }
    }
    settle(&mut model);
    model
}

/// 夹具里已经有智能文件夹时打开第一项，并按查询协议交回结果。
///
/// 验收场景没有仓库数据库，查不了真实命中。查询请求排下以后不编一行、一个条件或一条命中数，
/// 列表继续空着。
fn open_loaded_smart_folder(model: &mut ShellViewModel, folder: SidebarSmartFolder) {
    let id = folder.id.clone();
    let name = folder.name.clone();
    model.reduce(ShellMessage::Sidebar(SidebarMessage::OpenSmartFolder(
        id.clone(),
    )));
    let queried = model.sidebar.take_effects().into_iter().any(|effect| {
        matches!(effect, SidebarEffect::QuerySmartFolder { smart_folder_id, .. } if smart_folder_id == id)
    });
    if queried {
        eprintln!("Nana 验收夹具没有查询库，智能文件夹「{name}」不编造命中");
    } else {
        eprintln!("Nana 打开智能文件夹「{name}」没有排下查询");
    }
}

/// `assets-directory`：侧栏打开夹具目录树里的 assets，再交回这一层真实存在的子项。
///
/// 标题是这一层的名字，下面写有几项。没有选中时右侧没有详情。
/// 子项只从夹具目录树和根目录条目里取。
fn assets_directory_scene() -> ShellViewModel {
    let base = Base::default();
    let entries = fixture_directory_entries(&base, "assets");
    let mut model = base.model();
    model.reduce(ShellMessage::Sidebar(SidebarMessage::OpenFolder(
        "assets".into(),
    )));
    let browses = model.sidebar.take_browses();
    if browses.is_empty() {
        eprintln!("Nana assets 目录场景没有排下目录读取");
    }
    model.reduce(ShellMessage::FileBrowserLoaded(Ok(directory_snapshot(
        "assets", entries,
    ))));
    settle(&mut model);
    model
}

/// `covers-directory`：从夹具目录树进入 assets/covers，只画这一层真实存在的子项。
///
/// 夹具树里 covers 没有子文件夹，根目录条目也没有路径正好落在这一层的文件，所以列表是空的。
/// 标题是 covers，句子里带着上级 assets。侧栏停在 covers。
fn covers_directory_scene() -> ShellViewModel {
    let base = Base::default();
    let entries = fixture_directory_entries(&base, "assets/covers");
    if entries.is_empty() {
        eprintln!("Nana 验收夹具的 assets/covers 没有子项，目录页不编造文件");
    }
    let mut model = base.model();
    model.reduce(ShellMessage::Sidebar(SidebarMessage::OpenFolder(
        "assets/covers".into(),
    )));
    let browses = model.sidebar.take_browses();
    if browses.is_empty() {
        eprintln!("Nana covers 目录场景没有排下目录读取");
    }
    model.reduce(ShellMessage::FileBrowserLoaded(Ok(directory_snapshot(
        "assets/covers",
        entries,
    ))));
    settle(&mut model);
    model
}

/// 夹具里某个目录的直属子项：目录树里的子文件夹，再加上根目录条目里路径正好落在这一层的文件。
///
/// 不把更深层的条目提上来，也不补夹具里没有的文件。目录树找不到这一层时记日志，只留条目里对得上的。
fn fixture_directory_entries(
    base: &Base,
    path: &str,
) -> Vec<crate::backend::services::repository::FileBrowserEntry> {
    use crate::backend::services::repository::{FileBrowserEntry, FileTreeNode};
    fn find<'a>(nodes: &'a [FileTreeNode], path: &str) -> Option<&'a FileTreeNode> {
        for node in nodes {
            if node.path == path {
                return Some(node);
            }
            if let Some(found) = find(&node.children, path) {
                return Some(found);
            }
        }
        None
    }
    /// 路径正好是 `parent` 的下一级，中间不再夹别的目录。
    fn direct_child(parent: &str, path: &str) -> bool {
        let rest = if parent.is_empty() {
            path
        } else {
            let Some(rest) = path
                .strip_prefix(parent)
                .and_then(|rest| rest.strip_prefix('/'))
            else {
                return false;
            };
            rest
        };
        !rest.is_empty() && !rest.contains('/')
    }
    let Some(node) = find(&base.tree, path) else {
        eprintln!("Nana 验收夹具的目录树里没有 {path}，目录页只留条目里对得上的");
        return base
            .entries
            .iter()
            .filter(|entry| direct_child(path, &entry.path))
            .cloned()
            .collect();
    };
    let mut entries: Vec<FileBrowserEntry> =
        node.children.iter().map(|child| dir(&child.path)).collect();
    for entry in base
        .entries
        .iter()
        .filter(|entry| direct_child(path, &entry.path))
    {
        if entries
            .iter()
            .any(|item| item.path == entry.path && item.kind == entry.kind)
        {
            continue;
        }
        entries.push(entry.clone());
    }
    entries
}

/// 某一层目录的浏览快照。条目数照交回的列表写，不另造分页。
fn directory_snapshot(
    path: &str,
    entries: Vec<crate::backend::services::repository::FileBrowserEntry>,
) -> FileBrowserSnapshot {
    let total = entries.len();
    FileBrowserSnapshot {
        repo_id: REPO_ID.into(),
        root_path: REPO_PATH.into(),
        backend_plugin_id: "momobako.source.local-filesystem".into(),
        backend_kind: "local-filesystem".into(),
        cache_state: RepositoryStructureCacheState::Ready,
        indexed_at: Some(NOW.into()),
        current_path: path.into(),
        total_entries: total,
        loaded_count: total,
        next_offset: None,
        has_more: false,
        sort: None,
        special_location: None,
        tree: None,
        entries,
    }
}

/// 回收站根目录的空快照。`special_location` 是 `trash`，条目数为 0。
fn empty_trash_snapshot() -> FileBrowserSnapshot {
    FileBrowserSnapshot {
        repo_id: REPO_ID.into(),
        root_path: REPO_PATH.into(),
        backend_plugin_id: "momobako.source.local-filesystem".into(),
        backend_kind: "local-filesystem".into(),
        cache_state: RepositoryStructureCacheState::Ready,
        indexed_at: Some(NOW.into()),
        current_path: String::new(),
        total_entries: 0,
        loaded_count: 0,
        next_offset: None,
        has_more: false,
        sort: None,
        special_location: Some("trash".into()),
        tree: None,
        entries: Vec::new(),
    }
}

#[cfg(test)]
mod trash_scene_tests;

#[cfg(test)]
mod category_scene_tests;

#[cfg(test)]
mod smart_folder_scene_tests;

#[cfg(test)]
mod assets_directory_scene_tests;

#[cfg(test)]
mod covers_directory_scene_tests;

#[cfg(test)]
mod fixture_dialog_scene_tests;
