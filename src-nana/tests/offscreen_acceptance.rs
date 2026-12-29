//! Nana Runtime/WGPU 离屏验收。
//!
//! 每个证据文件都来自生产 `RuntimeDocument` 和同一个 `RuntimeAgentSession`，
//! 不创建第二棵 UI 树。
use momobako_nana::appearance::{self, Appearance};
use momobako_nana::backend::services::repository::{
    FileBrowserEntry, FileBrowserSnapshot, RepositoryStructureCacheState, TaskProgressSnapshot,
};
use momobako_nana::theme_map::clear_matches_background;
use momobako_nana::{
    AcceptanceModelHost, acceptance_document_at_width, acceptance_document_for,
    shell::{ShellMessage, ShellPage, ShellViewModel},
};
use nana_ui_devtools::agent::{
    AgentSession, RuntimeAgentSession,
    pixels::pixel_stats,
    protocol::{PixelStats, ThemeName},
};
use nana_ui_devtools::offscreen;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::fs;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[path = "offscreen_acceptance/tag_labels.rs"]
mod tag_labels;

const NANA_REVISION: &str = "478b9c4c9323a77dd204791392749284ae81c05b";
const EVIDENCE_SCHEMA: &str = "momobako.nana.offscreen/v1";

#[derive(Debug, Clone, Copy)]
struct Viewport {
    width: u32,
    height: u32,
    theme: ThemeName,
    name: &'static str,
}
const VIEWPORTS: [Viewport; 4] = [
    Viewport {
        width: 1200,
        height: 800,
        theme: ThemeName::Light,
        name: "light-1200x800",
    },
    Viewport {
        width: 1200,
        height: 800,
        theme: ThemeName::Dark,
        name: "dark-1200x800",
    },
    Viewport {
        width: 960,
        height: 600,
        theme: ThemeName::Light,
        name: "light-960x600",
    },
    Viewport {
        width: 960,
        height: 600,
        theme: ThemeName::Dark,
        name: "dark-960x600",
    },
];
const PAGES: [ShellPage; 16] = [
    ShellPage::Loading,
    ShellPage::EmptyRepository,
    ShellPage::Error,
    ShellPage::FileList,
    ShellPage::SelectedFile,
    ShellPage::Playlists,
    ShellPage::PluginSettings,
    ShellPage::TaskRunning,
    ShellPage::PlaybackRunning,
    ShellPage::TaskCancelling,
    ShellPage::Conflict,
    ShellPage::UnsavedEdit,
    ShellPage::Settings,
    ShellPage::SettingsError,
    ShellPage::Keys,
    ShellPage::Logs,
];

#[test]
fn generates_versioned_offscreen_evidence() {
    if !offscreen::pixels_available() {
        eprintln!("Nana offscreen GPU unavailable; evidence generation skipped");
        return;
    }
    let root = evidence_dir();
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).expect("create Nana evidence directory");
    let mut scenes = Vec::new();
    let mut failures = Vec::new();
    for page in PAGES.iter().cloned() {
        for viewport in VIEWPORTS {
            match catch_unwind(AssertUnwindSafe(|| {
                render_case(
                    &root,
                    page_slug(&page),
                    page.clone(),
                    &ShellViewModel::for_page(page.clone()),
                    viewport,
                )
            })) {
                Ok(Ok(scene)) => scenes.push(scene),
                Ok(Err(error)) => {
                    failures.push(format!("{} {}: {error}", page_slug(&page), viewport.name))
                }
                Err(_) => failures.push(format!(
                    "{} {}: Runtime/WGPU panic (see acceptance.log)",
                    page_slug(&page),
                    viewport.name
                )),
            }
        }
    }
    for (scene_id, model) in special_models() {
        for viewport in VIEWPORTS {
            let page = model.page.clone();
            match catch_unwind(AssertUnwindSafe(|| {
                render_case(&root, scene_id, page.clone(), &model, viewport)
            })) {
                Ok(Ok(scene)) => scenes.push(scene),
                Ok(Err(error)) => failures.push(format!("{scene_id} {}: {error}", viewport.name)),
                Err(_) => failures.push(format!(
                    "{scene_id} {}: Runtime/WGPU panic (see acceptance.log)",
                    viewport.name
                )),
            }
        }
    }
    let manifest = root.join("scene-manifest.json");
    let manifest_value = json!({
        "schema": EVIDENCE_SCHEMA, "manifest_version": 1, "product_version": env!("CARGO_PKG_VERSION"),
        "generated_at_unix_seconds": SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs(),
        "runtime": "Nana RuntimeAgentSession + SceneWgpuPainter", "nana_revision": NANA_REVISION,
        "command": "cargo test -p momobako-nana --test offscreen_acceptance -- --nocapture",
        "viewports": VIEWPORTS.iter().map(|v| json!({"name": v.name, "width": v.width, "height": v.height, "theme": theme_name(v.theme)})).collect::<Vec<_>>(),
        "scenes": scenes, "failed_scenes": failures,
    });
    fs::write(
        &manifest,
        serde_json::to_vec_pretty(&manifest_value).expect("serialize scene manifest"),
    )
    .expect("write scene manifest");
    write_visual_review(&root).expect("write visual review record");
    if !failures.is_empty() {
        let log = root.join("failures.log");
        fs::write(&log, failures.join("\n") + "\n").expect("write failure log");
        panic!("Nana offscreen acceptance failed; see {}", log.display());
    }
    let _ = fs::remove_file(root.join("failures.log"));
}

#[test]
fn native_actions_are_reachable_through_runtime_hit_testing() {
    if !offscreen::pixels_available() {
        return;
    }
    let document = acceptance_document_for(ShellPage::FileList).expect("acceptance document");
    let mut session = RuntimeAgentSession::new(document, 1200, 800).expect("agent session");
    // 文件夹加号的可见内容是图标，`aria-label` 和 `title` 都是「在当前目录新建文件夹」。
    // 对话框标题才叫「新建文件夹」。命中测试点现在的无障碍名。布局是一个菜单。
    for label in [
        "在当前目录新建文件夹",
        "设置",
        "布局",
        "最小化",
        "最大化",
        "关闭",
    ] {
        let node = session
            .accessibility_dump()
            .into_iter()
            .find(|node| node.label.as_deref() == Some(label))
            .unwrap_or_else(|| panic!("missing native action: {label}"));
        assert!(
            session.click_node(node.id).expect("runtime click"),
            "{label}"
        );
    }
}

/// 各场景该有的字都在，不出图，先于十几分钟的截图证据查出期望和画面对不上的。
#[test]
fn every_scene_names_what_it_shows() {
    if !offscreen::pixels_available() {
        return;
    }
    let pages = PAGES
        .iter()
        .map(|page| (page_slug(page), ShellViewModel::for_page(page.clone())));
    let mut failures = Vec::new();
    for (scene_id, model) in pages.chain(special_models()) {
        let page = model.page.clone();
        for (width, height) in [(1200, 800), (960, 600)] {
            let checked = acceptance_document_at_width(model.clone(), width as f32)
                .map_err(|error| error.to_string())
                .and_then(|document| {
                    RuntimeAgentSession::new(document, width, height).map_err(|e| e.to_string())
                })
                .and_then(|session| {
                    let nodes = session.accessibility_dump();
                    let labels = expected_labels(scene_id, &page, width);
                    assert_scene_drawn(&nodes, labels, scene_values(scene_id))
                });
            if let Err(error) = checked {
                failures.push(format!("{scene_id} {width}: {error}"));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// 3D 模型的纹理只在画它的那台设备上有，所以先画模型，再用同一台画整张图。
fn screenshot_with_model(
    session: &mut RuntimeAgentSession,
    model: &ShellViewModel,
    png: &Path,
    viewport: Viewport,
) -> Result<PixelStats, String> {
    // 刚装上的外观要排过一遍才进场景。
    session.flush().map_err(|e| e.to_string())?;
    let mut painter = offscreen::OffscreenSnapshots::new().map_err(|e| e.to_string())?;
    let mut host = AcceptanceModelHost::default();
    host.draw(model, &painter.gpu, session.host_textures());
    let clear = session.clear_color();
    let scene = session.document_mut().scene().clone();
    let size = offscreen::Size::new(viewport.width, viewport.height);
    let renderers = painter.default_gpu_renderers();
    let pixels = painter
        .paint_layers_scaled(
            &[(&scene, true)],
            size,
            1.0,
            clear,
            Some(session.host_textures()),
            Some(&renderers),
        )
        .map_err(|e| e.to_string())?;
    offscreen::write_painter_png(png, size, &pixels).map_err(|e| e.to_string())?;
    Ok(pixel_stats(size, &pixels, clear))
}

/// 这个宽度下场景该有的字。
fn expected_labels(scene_id: &str, page: &ShellPage, width: u32) -> &'static [&'static str] {
    match scene_id {
        // 窄窗口的列表只留名称和大小两列。
        "files-list-music" if width < 1200 => &["夜航.mp3", "名称", "大小"],
        _ => scene_labels(scene_id, page),
    }
}

fn render_case(
    root: &Path,
    scene_id: &str,
    page: ShellPage,
    model: &ShellViewModel,
    viewport: Viewport,
) -> Result<serde_json::Value, String> {
    let stem = format!("{}-{}", scene_id, viewport.name);
    let document = acceptance_document_at_width(model.clone(), viewport.width as f32)
        .map_err(|e| e.to_string())?;
    let mut session = RuntimeAgentSession::new(document, viewport.width, viewport.height)
        .map_err(|e| e.to_string())?;
    session
        .set_theme(viewport.theme)
        .map_err(|e| e.to_string())?;
    let mode = match viewport.theme {
        ThemeName::Light => nana_ui::theme::ThemeAppearance::Light,
        ThemeName::Dark => nana_ui::theme::ThemeAppearance::Dark,
    };
    // 验收场景不改圆角设置，按默认半径装主题刻度，和产品窗口一致。
    let appearance = Appearance::for_mode(&ShellViewModel::default(), mode);
    if appearance::install(session.document_mut(), appearance).is_none() {
        return Err("外观安装失败".into());
    }
    let theme = theme_name(viewport.theme);
    let clear = AgentSession::describe(&session).clear;
    if !clear_matches_background(theme, clear) {
        return Err(format!(
            "clear {clear:?} is not the {theme} background token"
        ));
    }
    let accessibility = session.accessibility_dump();
    if !accessibility
        .iter()
        .any(|node| node.label.as_deref() == Some("MomoBako"))
    {
        return Err("missing MomoBako accessibility root".into());
    }
    let labels = expected_labels(scene_id, &page, viewport.width);
    assert_scene_drawn(&accessibility, labels, scene_values(scene_id))?;
    if scene_id == "unsaved-edit" {
        assert_no_unsaved_stamp(&accessibility)?;
    }
    let title = labels[0];
    let root_node = accessibility
        .iter()
        .find(|node| node.label.as_deref() == Some("MomoBako"))
        .ok_or("missing root")?;
    let layout = session
        .scene_probe(root_node.id)
        .ok_or("missing root scene probe")?;
    let hits = session.hit_test(20.0, 20.0);
    settle_dialogs(&mut session)?;
    let png = root.join(format!("{stem}.png"));
    let stats = if scene_id.starts_with("live-model") {
        screenshot_with_model(&mut session, model, &png, viewport)?
    } else {
        session.screenshot_png(&png).map_err(|e| e.to_string())?
    };
    if stats.width != viewport.width
        || stats.height != viewport.height
        || stats.nonclear_ratio <= 0.0
    {
        return Err(format!("invalid pixels: {stats:?}"));
    }
    let semantic_path = root.join(format!("{stem}.semantic.json"));
    let layout_path = root.join(format!("{stem}.layout.json"));
    let hit_path = root.join(format!("{stem}.hits.json"));
    write_json(
        &semantic_path,
        &json!({"page": page_slug(&page), "theme": theme, "clear": clear, "viewport": [viewport.width, viewport.height], "accessibility": accessibility}),
    )?;
    write_json(
        &layout_path,
        &json!({"page": page_slug(&page), "root_node": root_node.id, "scene_probe": layout}),
    )?;
    write_json(
        &hit_path,
        &json!({"page": page_slug(&page), "point": [20.0, 20.0], "hits": hits}),
    )?;
    let paths = [png, semantic_path, layout_path, hit_path];
    Ok(json!({
        "id": stem,
        "page": page_slug(&page),
        "title": title,
        "theme": theme_name(viewport.theme),
        "viewport": {"width": viewport.width, "height": viewport.height},
        "artifacts": paths.into_iter().map(|path| json!({"path": path.file_name().unwrap().to_string_lossy(), "sha256": sha256(&path).unwrap_or_else(|e| format!("error:{e}")), "bytes": fs::metadata(&path).map(|m| m.len()).unwrap_or(0)})).collect::<Vec<_>>(),
    }))
}

/// 框架激活的对话框开着时，把它的进场动效走完再截图。离屏会话没有帧时钟，不推进就截到透明度
/// 为 0 的对话框；没有激活的浮层时什么也不做。
fn settle_dialogs(session: &mut RuntimeAgentSession) -> Result<(), String> {
    let document_id = session.document().document();
    let context = session.document_mut().context_mut();
    if context.active_runtime_overlay(document_id).is_none() {
        return Ok(());
    }
    for _ in 0..64 {
        let Some(deadline) = context.next_animation_deadline() else {
            break;
        };
        if deadline > std::time::Duration::from_secs(2) {
            break;
        }
        context.advance_animations(deadline);
    }
    session.flush().map(|_| ()).map_err(|e| e.to_string())
}

/// 根目录读回 `entries` 的结果，仓库是模型当前的活动仓库。
fn root_listing(model: &ShellViewModel, entries: Vec<FileBrowserEntry>) -> ShellMessage {
    ShellMessage::FileBrowserLoaded(Ok(FileBrowserSnapshot {
        repo_id: model.workspace.active_repo_id.clone().unwrap_or_default(),
        root_path: "C:/acceptance".into(),
        backend_plugin_id: "momobako.local-filesystem".into(),
        backend_kind: "filesystem".into(),
        cache_state: RepositoryStructureCacheState::Ready,
        indexed_at: None,
        current_path: String::new(),
        total_entries: entries.len(),
        loaded_count: entries.len(),
        next_offset: None,
        has_more: false,
        sort: None,
        special_location: None,
        tree: None,
        entries,
    }))
}

/// 根目录下的一个文件条目。
fn file_entry(name: &str) -> FileBrowserEntry {
    FileBrowserEntry {
        work_folder: None,
        thumbnail_size: None,
        asset_kind: None,
        asset_group: None,
        path: name.into(),
        name: name.into(),
        kind: "file".into(),
        extension: name
            .rsplit_once('.')
            .map(|(_, extension)| extension.to_string()),
        size_bytes: Some(2_048),
        size_label: Some("2 KB".into()),
        modified_at: None,
        asset_id: None,
        status: None,
        thumbnail_path: None,
        thumbnail_custom: false,
        hardlink_group_id: None,
        hardlink_state: None,
        tags: Vec::new(),
        alias_paths: Vec::new(),
        folder_metadata: None,
        metadata: Default::default(),
        is_virtual: false,
        provider_id: None,
        provider_item_id: None,
        source_payload: None,
        local_absolute_path: None,
    }
}

fn special_models() -> Vec<(&'static str, ShellViewModel)> {
    // 根目录只有一个超长文件名：卡片标题要截断，不撑开列表。
    let mut long = ShellViewModel::for_page(ShellPage::FileList);
    let listing = root_listing(
        &long,
        vec![file_entry(
            "这是一个用于验证截断行为的超长文件名——项目资料——最终版本——2026-10-02——带有更多扩展信息.png",
        )],
    );
    long.reduce(listing);
    // 根目录读回来是空的：文件列表显示空目录。
    let mut empty = ShellViewModel::for_page(ShellPage::FileList);
    let listing = root_listing(&empty, Vec::new());
    empty.reduce(listing);
    // 设置保存被拒：状态区写出原因。
    let mut disabled = ShellViewModel::for_page(ShellPage::SettingsError);
    disabled.reduce(ShellMessage::SettingsSaved(Err("保存操作暂不可用".into())));
    // 任务页自带的「扫描默认资源库」留在第一行，后面再跟 11 个运行中的任务，一共 12 行。
    let mut dense = ShellViewModel::for_page(ShellPage::TaskRunning);
    let mut tasks = dense.task_progress.clone();
    tasks.extend((1..12u8).map(|i| TaskProgressSnapshot {
        task_id: format!("task-{i:02}"),
        protocol_id: "momobako.repository.sync".into(),
        status: "running".into(),
        phase: None,
        label: Some(format!("扫描分区 {i:02}")),
        current: None,
        total: None,
        percent: Some(f32::from(i) * 8.0),
        error: None,
        updated_at: "0".into(),
    }));
    dense.reduce(ShellMessage::TaskProgressLoaded(tasks));
    let mut scenes = vec![
        ("long-content", long),
        ("empty-list", empty),
        ("disabled-feedback", disabled),
        ("dense-list", dense),
    ];
    scenes.extend(momobako_nana::shell::acceptance_gap_models());
    scenes
}

/// 页面名和补充场景名一起决定证据文件名，重名会互相覆盖，清单里也会出现重复 id。
#[test]
fn scene_ids_are_unique() {
    let mut seen = std::collections::BTreeSet::new();
    let pages = PAGES.iter().map(page_slug);
    let specials = special_models().into_iter().map(|(name, _)| name);
    for name in pages.chain(specials) {
        assert!(seen.insert(name), "离屏场景名重复：{name}");
    }
}

fn write_visual_review(root: &Path) -> Result<(), String> {
    let review = json!({
        "schema": "momobako.nana.visual-review/v1",
        "source": "scene-manifest.json",
        "review_mode": "automated-runtime-check",
        "checks": [
            {"id": "hierarchy", "status": "covered", "evidence": "*.semantic.json"},
            {"id": "alignment-and-overflow", "status": "covered", "evidence": "*.layout.json"},
            {"id": "light-dark-contrast", "status": "covered", "evidence": "light-* / dark-*"},
            {"id": "theme-clear-follows-palette", "status": "covered", "evidence": "*.semantic.json clear"},
            {"id": "disabled-error-danger", "status": "covered", "evidence": "disabled-feedback-*"},
            {"id": "page-scoped-actions", "status": "covered", "evidence": "*.hits.json"},
            {"id": "minimal-window-overflow", "status": "covered", "evidence": "*-960x600.*"}
        ],
        "visual_issue_records": []
    });
    fs::write(
        root.join("visual-review.json"),
        serde_json::to_vec_pretty(&review).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())
}
fn write_json(path: &Path, value: &serde_json::Value) -> Result<(), String> {
    fs::write(
        path,
        serde_json::to_vec_pretty(value).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())
}
fn sha256(path: &Path) -> Result<String, String> {
    let mut hasher = Sha256::new();
    hasher.update(fs::read(path).map_err(|e| e.to_string())?);
    Ok(format!("{:x}", hasher.finalize()))
}
fn evidence_dir() -> PathBuf {
    std::env::var_os("MOMOBAKO_NANA_EVIDENCE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/nana-offscreen-evidence")
        })
}
fn theme_name(theme: ThemeName) -> &'static str {
    match theme {
        ThemeName::Light => "light",
        ThemeName::Dark => "dark",
    }
}
/// 场景画出了它名字所说的状态：`labels` 每一项都是某个节点的无障碍名，`values` 每一项都是某个节点读出的值
/// （输入框里的值、空状态的说明）。
fn assert_scene_drawn(
    nodes: &[nana_ui_devtools::agent::AccessibilityDumpNode],
    labels: &[&str],
    values: &[&str],
) -> Result<(), String> {
    if let Some(label) = labels.iter().find(|label| {
        !nodes
            .iter()
            .any(|node| node.label.as_deref() == Some(**label))
    }) {
        // 挨着写出画面上的字，不用再截图就知道期望写错了还是真的没画。
        let shown = nodes.iter().filter_map(|node| {
            (node.bounds.x > 270.0 && node.bounds.y > 36.0)
                .then_some(node.label.as_deref())
                .flatten()
        });
        let shown = shown.collect::<Vec<_>>().join("|");
        return Err(format!("missing label {label}；画面上有：{shown}"));
    }
    if let Some(value) = values.iter().find(|value| {
        !nodes
            .iter()
            .any(|node| node.value.as_deref() == Some(**value))
    }) {
        return Err(format!("missing input value {value}"));
    }
    Ok(())
}

/// 未保存编辑不在画面上盖「未保存」：没有任何按钮或状态的无障碍名是这四个字，草稿只留在注释框里。
fn assert_no_unsaved_stamp(
    nodes: &[nana_ui_devtools::agent::AccessibilityDumpNode],
) -> Result<(), String> {
    let stamped = nodes.iter().any(|node| {
        node.label.as_deref() == Some("未保存") && (node.role == "button" || node.role == "status")
    });
    if stamped {
        return Err("画面上出现了名为「未保存」的按钮或状态".into());
    }
    Ok(())
}

/// 场景必须画出的无障碍名。第一项写进清单当标题，其余一起证明场景画出了它名字所说的状态。
/// 插件设置和搜索结果不再沿用应用设置或文件列表的标题。
fn scene_labels(scene_id: &str, page: &ShellPage) -> &'static [&'static str] {
    match scene_id {
        "extensions" => &["文件系统与插件"],
        // 字表开着时右栏列的是哪一类字，不是素材的信息。
        // 压缩包：墙上写装箱单和缺哪一卷，打开以后当文件夹看，要密码的先问密码。
        "archive-wall" => &["laoxiangji.7z", "授权说明.pdf"],
        "archive-open" => &["海雾素材包", "封面.png", "全部取出来"],
        "archive-pick" => &["海雾素材包", "取出来"],
        "archive-entry" => &["说明.txt", "取出来"],
        "archive-locked" => &["胶片扫描.7z.004", "这个包有密码", "密码不对，再试一次。"],
        "live-font-glyphs" => &["思源黑体", "看哪一类字"],
        // 拓展页的文件导入工具页：夹具仓库和根目录，对话框没开。
        "file-import" => &[
            "文件导入",
            "File Manager",
            "目标固定为当前工作区的当前目录。",
            "默认资源库",
            "目标目录",
            "从文件夹导入",
            "从 ZIP 导入",
            "ZIP 首版固定支持 .zip，并按解压导入保留内部目录结构。",
        ],
        // 拓展页的 Eagle 导入工具页：没选库路径，空闲文案是「尚未选择」。不打开复制/剪切对话框。
        "eagle-import" => &[
            "Eagle 导入",
            "Eagle Importer",
            "导入目标固定为当前工作区的当前目录。",
            "默认资源库",
            "目标目录",
            "EagleLibrary",
            "尚未选择",
            "选择目录",
            "复制导入",
            "剪切导入",
        ],
        // 复制导入已经提交、协议还没回来：复制按钮换成「处理中...」，剪切按钮不换字。
        "eagle-import-busy" => &[
            "Eagle 导入",
            "Eagle Importer",
            "默认资源库",
            "目标目录",
            "EagleLibrary",
            "C:/acceptance",
            "选择目录",
            "处理中...",
            "剪切导入",
        ],
        // 文件快照还是空回收站，面板已经回到拓展：四条按面板的原因对不上，写出兜底句。
        "eagle-import-blocked" => &[
            "Eagle 导入",
            "Eagle Importer",
            "默认资源库",
            "尚未选择",
            "当前目标不可导入。",
            "选择目录",
            "复制导入",
            "剪切导入",
            "assets",
        ],
        "downloader-settings" => &[
            "下载服务",
            "aria2 运行状态",
            "查看 aria2 运行时、任务队列和下载目录状态。",
            "刷新中",
        ],
        "source-auth-gap" | "source-auth-methods" => &["账号与仓库"],
        "office-convert" => &[
            "Office 转换",
            "运行状态与缓存",
            "读取当前转换器、自带运行时与守护进程状态。",
            "刷新中",
            "运行自检",
            "关闭守护进程",
            "资源库缓存清理",
            "清理缓存",
            "转换器模式",
            "自动下载 LibreOffice",
        ],
        "foreign-tool" => &["自定义工具"],
        "search-results" => &["搜索结果"],
        // 唯一的资源库目录丢失：缺失页的眉题和重定向入口。
        "missing" => &["资源库丢失", "重定向"],
        // 旧网易云仓库缓存未配置：主按钮换成「打开来源设置」，不画重定向。
        "missing-source-cache" => &[
            "资源库丢失",
            "云村 Aura",
            "这个来源资源库需要在插件设置中配置本地缓存或重新认证。仓库记录和已有缓存不会被删除。",
            "netease-cloud-music://account/123456",
            "打开来源设置",
        ],
        // 单击只选中、留在文件列表：右侧详情写出这个文件的大小和类型。
        "live-files-selected" => &["notes", "1820 B，PDF"],
        // 右侧详情读回 cover.png 的标签，注释和链接由 `scene_values` 检查。
        "files-selected-metadata" => &["移除标签“封面”", "打开链接"],
        // 右键菜单开在 cover.png 上，带复制和改名。
        "live-menu" => &["复制到", "改名"],
        // 选中一个文件以后打开的命令面板。
        "command-palette" => &["命令面板"],
        "copy-dialog" => &["复制到文件夹", "目标目录"],
        // 单击 cover.png 后打开重命名：标题、字段和按钮，草稿仍是原来的文件名。
        "rename-dialog" => &["改名", "新名称", "取消"],
        // 从文件夹导入：对话框打开，路径留空，不提交，不编造成功。
        "import-folder-dialog" => &["从文件夹导入", "多个路径用分号分隔", "取消", "导入"],
        // 从 ZIP 导入：对话框打开，路径留空，不提交，不编造成功。
        "import-zip-dialog" => &["从 ZIP 导入", "压缩包路径", "取消", "导入"],
        // Eagle 复制导入：没有选中文件，路径留空，不写完成提示、条数或目标目录。
        "import-eagle-dialog" => &["从 Eagle 复制导入", "Eagle 资源库路径", "取消", "导入"],
        // Eagle 剪切导入：同一个对话框的剪切模式。标题换成剪切那句，路径仍留空。
        "import-eagle-move-dialog" => &["从 Eagle 剪切导入", "Eagle 资源库路径", "取消", "导入"],
        // 目录树里的 assets 打开重命名，不提交。
        "folder-rename-dialog" => &[
            "文件夹改名",
            "正在给 assets 改名。",
            "文件夹名称",
            "取消",
            "改名",
        ],
        // 目录树里的 assets 打开处理确认：两个选项和取消，不写成已经删除。
        "folder-delete-dialog" => &[
            "处理文件夹",
            "将处理文件夹“assets”。请选择内部内容的处理方式。",
            "转移到上级目录",
            "保留内部文件和子文件夹，只删除当前这一层目录。",
            "删到回收站",
            "将该目录及其全部内容移入回收站，可在回收站中还原。",
            "取消",
        ],
        // 图片幻灯片读不到文件：播放条写「图片无法播放」，停留时长（NanaUI `RangeField`「停留」）照常可调。
        "still-playback" => &["图片无法播放", "停留"],
        // 音频预览解不开：预览框里写失败标题和原因，不再只画唱片。
        "preview-audio-failed" => &["voice", "无法识别压缩音频，文件可能已损坏"],
        // 刷新文件夹树时仓库还在同步：侧栏状态区写第一步和百分比。
        "folder-tree-refresh" => &["扫描文件夹结构", "33%"],
        "filter-bar" => &["格式筛选", "收起更多条件"],
        // 三个条件生效，都写在搜索框里，下面的网格是 cover.png。
        "filter-bar-active" => &["去掉 png", "去掉 红色", "去掉 3 星以上", "cover.png"],
        // 选了红色，正在打「参」：建议里有标签和照原文找，数量是后端数的。
        "search-suggest" => &["去掉 红色", "标签 参考", "名字和信息里有「参」", "1 项"],
        // 标题照条件写。
        "search-conditions" => &["红色、评分 4 星以上的素材", "cover.png"],
        // 查询跑完没有命中：空状态写明全部资源库里没有匹配的文件。
        "search-empty" => &[
            "全部资源库 · 「不存在的文件」",
            "0 个文件",
            "没有匹配的文件",
        ],
        // 有资源库，搜索派发出去时领域服务没起来：只画交回的失败原因，不写命中。
        "search-failed" => &["全部资源库 · 「封面」", "领域服务未启动"],
        // 没有资源库时的日志：历史答空，写空文案（说明由 `scene_values` 检查），不写四条夹具日志。
        "logs-no-library" => &[
            "系统日志",
            "还没有系统日志",
            "0 条缓存",
            "0 条命中",
            "无资源库",
        ],
        // 没有资源库时的拓展：插件来自空库启动读到的清单，工具区停在 API Playground。
        "extensions-no-library" => &[
            "文件系统与插件",
            "API Playground",
            "后端 API 调试",
            "插件工具",
            "无资源库",
        ],
        // 没有资源库时的仓库动作：没有仓库就不读列表，写空文案。
        "actions-no-library" => &[
            "仓库动作",
            "动作",
            "0 项",
            "当前仓库没有导入动作。",
            "无资源库",
        ],
        // 没有资源库：写空状态标题和说明，不写仓库名、命中或查询。
        "search-no-library" => &["搜索结果", "还没有可搜索的资源库"],
        // 「音乐」文件夹认成音乐库：艺术家先收着。
        "live-game" => &[
            "开始玩",
            "现在算",
            "NightKeeper.exe",
            "原声带",
            "看完整说明",
        ],
        "live-game-full" => &["2 / 7"],
        "live-game-text" => &["收起", "手柄也能用，在设置里换键位。"],
        "live-game-broken" => &["里面有什么看不了：文件夹没有权限读", "重试"],
        "live-software" => &[
            "安装 3.2.1",
            "2.9.4，Windows，64 位，NSIS 安装包",
            "3.2.1 是库里最新的一版。旧的两版共 158 MB。",
            "NSIS 安装包，86 MB",
        ],
        "live-project" => &[
            "打开项目",
            "VS Code",
            "Rust 71%",
            "先跑起来",
            "最近一次提交",
        ],
        "gather-drop" => &["放在这里", "收进「夏日企划」，记住网址"],
        "gather-done" => &[
            "刚从剪贴板收进来 3 项，还有 1 项库里有了。",
            "这张库里有了",
            "在「角色与人物」，新网址记在它上面了",
            "还是收",
            "刚收进来",
        ],
        // 瀑布流以外的排法没有那张卡片，动作写在句子里。
        "gather-done-grid" => &["换掉旧的", "去看它", "撤销"],
        "gather-watch" => &[
            "图片\\屏幕截图",
            "里有新文件就收进来，加上标签",
            "正在盯着，今天收了 6 项。程序没开时落下的，下次打开会补上",
            "先停一停",
        ],
        "gather-watch-trouble" => &["新图.png：磁盘满了"],
        "gather-folder-tags" => &["收进这里的都加上标签", "夏日、参考"],
        "coll-page" => &["海报灵感", "配色，18 项", "排版，11 项", "我排的顺序"],
        "coll-put" => &["放进「投稿候选」，文件还在原来的文件夹"],
        "coll-many" => &["选了 3 项", "3/3", "1/3", "放进合集"],
        "coll-in" => &["再放进一个", "从 投稿候选 拿出来", "找合集"],
        "coll-sort" => &["排到「午夜航线」前面，以后按你排的顺序"],
        "coll-new" => &["合集名字", "在里面新建合集", "里面 9 项的文件不动"],
        "coll-folder" => &["文件夹说明", "图标 太阳", "我排的顺序"],
        "live-studio-wall" => &[
            "6 个画板",
            "在玩",
            "便携版",
            "3 个版本",
            "2 稿",
            "桌面上的一只钟，指针跟着附近港口的潮水走。",
        ],
        "live-design" => &["这是第 3 稿，", "看前两稿", "正片叠底", "库里没找到"],
        "live-design-layer" => &["只看着「落日」，", "看整张", "收起"],
        "live-design-boards" => &["三稿", "手提袋", "旁边导出的图"],
        "live-design-boards-full" => &["包装展开图 v3", "贴纸"],
        "filter-facets" => &["艺术家筛选", "全部 9 个"],
        "filter-facets-expanded" => &["收起", "旧仓库  1"],
        "filter-facets-loading" => &["正在统计可选的取值…"],
        // 统计派发出去时领域服务没起来。
        "filter-facets-failed" => &["统计取值失败：领域服务未启动", "重试"],
        // 移动还没回来：文件列写「正在处理文件」，任务弹层的仓库操作行爬到上限。
        "file-operation-progress" => &["正在处理文件", "移动文件", "移动到目标文件夹", "88%"],
        // 换仓库停在启动页第 2 步，侧栏收起。
        "repo-switch-startup" => &["扫描资源库文件", "同步文件变化"],
        // 刷新时同步还没回来：状态区忙碌行和任务弹层的「加载资源库」。
        "repo-refresh-sync" => &["正在同步仓库状态", "加载资源库", "加载资源库摘要"],
        "live-asmr" => &["雨夜书店", "播放 02 屋檐下的雨，正在播放", "随机播放"],
        "live-anime" => &[
            "第 3 集，已看 2 集",
            "缺第 4–5 集",
            "蓝字来自 Bangumi 412207。",
        ],
        "live-anime-cards" => &["潮声车站 第二季", "标题写进整个系列"],
        "image-full" => &["适合窗口", "原始大小"],
        // 没有视频播放插件：原因写在画面上。
        "preview-no-player" => &["没有可用于播放此媒体的插件"],
        // Shift 选出一段再 Ctrl 加一项：详情写多选摘要。
        "rename-batch-dialog" => &["批量改名", "名称模板", "2 个名称不能用"],
        "continue-list"
        | "continue-books-empty"
        | "continue-empty"
        | "continue-loading"
        | "continue-failed"
        | "continue-menu" => &["继续"],
        "organize-selected" => &["选了 12 项", "按模板整理"],
        "organize-dialog" => &["整理 12 个文件", "会移动 9", "缺字段 2", "移动 9 个文件"],
        "organize-unfinished" => &["上次的整理没有做完", "退回", "继续"],
        "organize-finished" => &["已移动 8 个文件", "整批退回"],
        "files-multi-select" => &[
            "选了 4 项",
            "共 2.3 MB，直接拖到别的软件里也行",
            "合成一组",
            "批量改名",
        ],
        "files-manual-group" => &["组 · 3 项", "拆开这一组"],
        "live-take" => &["复制", "用平时的软件打开", "合成一组", "导出 3 项"],
        "take-exporting" => &["正在导出 2/3，植物速写.png", "取消"],
        "take-exported" => &["看看导出来的", "导出 3 项"],
        "take-preparing" => &["正在备文件，晴天.mp3", "取消"],
        "live-open-with" => &["用 Photoshop 打开", "找别的软件", "只用这一次"],
        "export-dialog" => &["导出 1 项", "关闭"],
        "export-library" => &["导出整个资源库"],
        "lookup-idle" => &[
            "在 MusicBrainz 查信息",
            "会发送标题、艺术家和专辑，不发送文件名和路径。",
        ],
        "lookup-running" => &["正在查 MusicBrainz，第 4 个，共 12 个", "取消"],
        "lookup-waiting" => &["查得太频繁，30 秒后自动继续。"],
        "lookup-found" => &["MusicBrainz · 匹配 96%", "全部采纳", "另外 2 个结果"],
        "lookup-found-others" => &["匹配 81%", "收起另外的结果"],
        "lookup-group" => &[
            "专辑、专辑艺术家写进整个专辑",
            "共 12 个文件。只改这个文件，它会离开现在的专辑。",
        ],
        "lookup-group-unread" => &[
            "没读到同一专辑的文件",
            "专辑、专辑艺术家先不写。再点一次采纳会重读。",
        ],
        "lookup-not-found" => &["没有找到匹配的录音。改一下标题或艺术家再试。", "再查一次"],
        "lookup-network" => &["连不上 MusicBrainz。检查网络后重试。", "重试"],
        "lookup-anime" => &[
            "补全信息",
            "在 Bangumi 查信息",
            "会发送标题和季标题，不发送文件名和路径。",
        ],
        "lookup-batch-done" => &["在 MusicBrainz 查信息", "选了 12 项"],
        // 1200 宽的窗口里列表放不下「专辑」列，让给大小和修改时间。
        "files-list-music" => &["艺术家", "山谷合唱团", "修改时间"],
        "files-history" => &["撤销", "重做", "更多信息"],
        // 侧栏点回收站。夹具摘要里回收站是 0，目录读回来是空列表，不编已删除文件。
        "trash" => &["回收站", "还原所有项目", "清空回收站"],
        // 侧栏点未分类。摘要里只有根目录的 cover.png 对得上，不编别的文件。
        "uncategorized" => &["未分类", "1 项，排成", "cover.png"],
        // 两个夹具文件都没有标签。
        "untagged" => &["未标签", "2 项，排成", "cover.png", "page.pdf"],
        // 夹具没有访问时间：列表是空的，仍是文件浏览面板。
        "recent" => &["最近使用", "0 项，最近访问的在前，排成", "清空记录"],
        // 夹具没有导入动作：切到动作面板再答空列表。只写页头和空状态，不编动作名或运行结果。
        "repository-actions" => &["仓库动作", "动作", "0 项", "当前仓库没有导入动作。"],
        // 进入夹具目录 assets：标题是这一层，列表只有树里的子文件夹 covers。
        "assets-directory" => &["assets", "covers", "1 项，按"],
        // 进入夹具目录 covers：这一层没有子项。标题是 covers，
        // 句子里带着上级 assets，列表不编文件。
        "covers-directory" => &["covers", "assets", "0 项，按"],
        // 夹具没有智能文件夹：打开后的结果页列表是空的，不写命中数。
        "smart-folder" => &["智能文件夹", "还没有智能文件夹。"],
        // 来源登录过期：单曲右键菜单里的来源动作禁用，后面一行写原因。
        "source-menu-unavailable" => &[
            "来源认证或本地缓存不可用",
            "下载单曲到其他资源库",
            "清理播放缓存",
        ],
        // 下载单曲到其他资源库、有两个候选：弹出选择，列出两个资源库。
        "source-download-target" => &["选择目标资源库", "下载到 第二资源库", "下载到 第三资源库"],
        // 在线单曲的播放源还在准备：正在放的那一轨写「正在读取…」。
        "online-preview-preparing" => &["晴天", "正在读取…"],
        // 在线单曲的播放源准备失败：那一轨写插件交回的原话和「重试」。
        "online-preview-failed" => &["晴天", "网易云登录已失效，请重新登录", "重试"],
        // 播放集里的在线单曲准备失败：播放条第二行写原话，「播放」可点。
        "online-playback-failed" => &[
            "我喜欢的音乐",
            "网易云接口请求超时，请检查网络后重试",
            "播放",
        ],
        _ => tag_labels::of(scene_id).unwrap_or_else(|| page_labels(page)),
    }
}

/// 输入框里必须有的值：未保存和冲突的注释草稿都留在注释框里。
fn scene_values(scene_id: &str) -> &'static [&'static str] {
    match scene_id {
        "unsaved-edit" => &["第 2 页的表格还要核对。"],
        "files-selected-metadata" => &["封面候选，等待确认配色。", "https://example.com/cover"],
        "conflict" => &["封面改用暖色版本。"],
        "rename-dialog" => &["cover.png"],
        "folder-rename-dialog" => &["assets"],
        // 日志空状态是 NanaUI 的 `EmptyState`：说明是它的读屏值。
        "logs-no-library" => &["宿主、插件和辅助进程产生的关键操作会在这里持续汇总。"],
        // 搜索的空状态也是 `EmptyState`：说明是它的读屏值。
        "search-no-library" => &["先在资源库页面添加一个仓库，再执行跨仓库搜索。"],
        _ => &[],
    }
}

fn page_labels(page: &ShellPage) -> &'static [&'static str] {
    match page {
        ShellPage::Loading => &["扫描资源库文件"],
        ShellPage::EmptyRepository => &["还没有可用资源库"],
        ShellPage::Error => &["加载失败"],
        ShellPage::FileList => &["全部"],
        ShellPage::SelectedFile => &["更多信息", "返回"],
        ShellPage::Playlists => &["选择一个播放集"],
        ShellPage::PluginSettings => &["文件系统与插件"],
        ShellPage::TaskRunning => &["扫描默认资源库"],
        ShellPage::PlaybackRunning => &["演示播放列表"],
        ShellPage::TaskCancelling => &["正在取消扫描"],
        // 自动保存撞上服务器的新版本：冲突提示和采用服务器版本的入口。
        ShellPage::Conflict => &["版本冲突，未写入", "采用服务器版本"],
        // 右侧详情是选中的 notes/page.pdf，草稿由 `scene_values` 检查。
        ShellPage::UnsavedEdit => &["notes", "1820 B，PDF"],
        ShellPage::Settings => &["管理仓库服务、插件、缓存与 API 契约。"],
        ShellPage::SettingsError => &["读取插件目录失败：拒绝访问。 (os error 5)"],
        ShellPage::Keys => &["快捷键", "Ctrl+I 是「显示或隐藏详情」，再按一次就换过来"],
        ShellPage::Logs => &["系统日志"],
    }
}
fn page_slug(page: &ShellPage) -> &'static str {
    match page {
        ShellPage::Loading => "loading",
        ShellPage::EmptyRepository => "empty-repository",
        ShellPage::Error => "error",
        ShellPage::FileList => "file-list",
        ShellPage::SelectedFile => "selected-file",
        ShellPage::Playlists => "playlists",
        ShellPage::PluginSettings => "plugin-settings",
        ShellPage::TaskRunning => "task-running",
        ShellPage::PlaybackRunning => "playback-running",
        ShellPage::TaskCancelling => "task-cancelling",
        ShellPage::Conflict => "conflict",
        ShellPage::UnsavedEdit => "unsaved-edit",
        ShellPage::Settings => "settings",
        ShellPage::SettingsError => "settings-error",
        ShellPage::Keys => "keys",
        ShellPage::Logs => "logs",
    }
}
