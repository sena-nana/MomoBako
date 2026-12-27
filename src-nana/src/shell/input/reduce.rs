//! 拖放、外部打开和关闭确认的归约。
//!
//! 服务请求只进入已有的移动、导入和附加效果。系统动作记到宿主请求里。

use crate::backend::services::repository::GatherMethod;
use crate::host_api::openable_url;
use crate::shell::admin::AdminMessage;
use crate::shell::archive_page;
use crate::shell::files::FileContext;
use crate::shell::gather::{self, Offered};
use crate::shell::launch_page;
use crate::shell::watch;

use super::support::{
    DIALOG_ATTACH_ID, DIALOG_DOWNLOAD_ID, DIALOG_EAGLE_LIBRARY_ID, DIALOG_EXPORT_ID,
    DIALOG_IMPORT_ARCHIVE_ID, DIALOG_IMPORT_FILES_ID, DIALOG_IMPORT_FOLDER_ID, DIALOG_PLUGIN_ID,
    DIALOG_RELOCATE_ID, DIALOG_REPOSITORY_EXPORT_ID, DIALOG_SOURCE_CACHE_ID, DIALOG_THUMBNAIL_ID,
    DIALOG_WATCH_ID, EXTERNAL_DRAG_SWITCH_DISTANCE, absolute_drag_paths, can_drag_entries,
    dropped_source_paths, filter_external_import_paths, internal_drag_distance,
    normalize_move_paths, resolve_drop_target, should_delegate_to_external_drag,
};
use super::{HostDragPhase, InputMessage, InputState, InternalSession};
use crate::shell::{ShellMessage, ShellViewModel, WorkspacePanel};

/// 为缺失资源库排队文件夹选择。没有活动仓库或正在处理时只记日志，不改页内路径框。
pub(crate) fn begin_relocate_dialog(model: &mut ShellViewModel) {
    if model.workspace.active_repo_id.is_none() || model.workspace.missing_busy() {
        eprintln!("Nana 当前不能打开重定向文件夹对话框");
        return;
    }
    model.workspace.missing_error.clear();
    model.input.queue_folder_dialog();
}

/// 点了关闭：按设置和有没有没保存的内容决定退出、收进托盘还是先问。
pub(crate) fn request_close(model: &mut ShellViewModel) {
    let dirty = model.close_is_dirty();
    let behavior = model.settings.close_behavior.clone();
    model
        .input
        .apply_close(super::support::decide_close(&behavior, dirty), dirty);
}

/// 拖放附加资源库的结果：失败写在空库面板上。不是拖放发起的附加不管。
pub(crate) fn note_attach(
    model: &mut ShellViewModel,
    result: &Result<crate::backend::services::repository::RepositorySummary, String>,
) {
    if !model.input.pending_attach {
        return;
    }
    model.input.pending_attach = false;
    match result {
        Ok(_) => model.input.empty_repository_error.clear(),
        Err(error) => {
            eprintln!("Nana 拖放附加资源库失败：{error}");
            model.input.empty_repository_error = error.clone();
        }
    }
}

/// 拖放、外部打开和关闭确认消息的归约。
pub(crate) fn reduce(model: &mut ShellViewModel, message: InputMessage) {
    match message {
        InputMessage::BeginEntryDrag {
            path,
            selected,
            x,
            y,
            writable,
            trash,
            smart_folder,
            backend_kind,
            repo_root,
            hover_folder,
            over_browser,
        } => begin_drag(
            model,
            &path,
            &selected,
            x,
            y,
            writable,
            trash,
            smart_folder,
            &backend_kind,
            &repo_root,
            hover_folder,
            over_browser,
        ),
        InputMessage::EntryDragMove {
            x,
            y,
            bounds_width,
            bounds_height,
            hover_folder,
            over_browser,
        } => {
            drag_move(
                model,
                x,
                y,
                bounds_width,
                bounds_height,
                hover_folder,
                over_browser,
            );
        }
        InputMessage::EntryDragEnd {
            hover_folder,
            over_browser,
            has_pointer,
        } => {
            drag_end(model, hover_folder, over_browser, has_pointer);
        }
        InputMessage::WindowPointerLeave { x, y } => pointer_leave(model, x, y),
        InputMessage::WindowBlur => window_blur(model),
        InputMessage::DragOver {
            internal_transfer,
            writable,
            files_panel,
        } => drag_over(model, internal_transfer, writable, files_panel),
        InputMessage::DragLeave { nested } => drag_leave(model, nested),
        InputMessage::BrowserDrop {
            internal_transfer,
            paths,
            writable,
            trash,
            has_snapshot,
            repo_root,
        } => {
            browser_drop(
                model,
                internal_transfer,
                &paths,
                writable,
                trash,
                has_snapshot,
                &repo_root,
            );
        }
        InputMessage::FolderHover { path, trash } => {
            if !trash && model.input.hover_folder.as_deref() != Some(path.as_str()) {
                model.input.hover_folder = Some(path);
                model.mark_surface_dirty();
            }
        }
        InputMessage::FolderLeave(path) => {
            if model.input.hover_folder.as_deref() == Some(path.as_str()) {
                model.input.hover_folder = None;
                model.input.hover_on_sidebar = false;
                model.mark_surface_dirty();
            }
        }
        InputMessage::DataDrag { phase, offered } => data_drag(model, phase, offered),
        InputMessage::SidebarFileDrag { phase, paths } => sidebar_file_drag(model, phase, &paths),
        InputMessage::FolderDrop {
            path,
            internal_transfer,
            paths,
        } => folder_drop(model, &path, internal_transfer, &paths),
        InputMessage::EmptyDragOver {
            has_active_id,
            has_repository,
        } => {
            if has_active_id || has_repository {
                return;
            }
            model.input.drop_effect = "copy".into();
            model.input.dragging_repository_folder = true;
        }
        InputMessage::EmptyDragLeave { nested } => {
            if nested {
                return;
            }
            model.input.dragging_repository_folder = false;
        }
        InputMessage::EmptyDrop {
            has_active_id,
            has_repository,
            paths,
        } => {
            model.input.dragging_repository_folder = false;
            if has_active_id || has_repository {
                return;
            }
            if let Some(path) = dropped_source_paths(&paths).into_iter().next() {
                attach_folder(model, &path);
            }
        }
        InputMessage::HostDrag {
            phase,
            paths,
            has_repository,
            missing_repository,
            writable,
            files_panel,
            has_snapshot,
            repo_root,
        } => host_drag(
            model,
            phase,
            &paths,
            has_repository,
            missing_repository,
            writable,
            files_panel,
            has_snapshot,
            &repo_root,
        ),
        InputMessage::BoxSelect { paths, append } => box_select(model, &paths, append),
        InputMessage::PointerDrag(sample) => {
            super::gesture::record(&mut model.input.live_gesture, sample);
        }
        InputMessage::FooterHover(hovered) => model.input.footer_hover = hovered,
        InputMessage::OpenEntry {
            has_repo,
            absolute_path,
            path,
        } => open_entry(model, has_repo, &absolute_path, &path),
        InputMessage::RevealEntry { absolute_path } => reveal_entry(model, &absolute_path),
        InputMessage::OpenExternalUrl { url } => open_url(model, &url),
        InputMessage::StartExternalDrag {
            paths,
            trash,
            backend_kind,
            repo_root,
        } => {
            start_external_drag(&mut model.input, &paths, trash, &backend_kind, &repo_root);
        }
        InputMessage::ConfirmCloseAnswer(accept) => model.input.answer_close(accept),
        InputMessage::FileDialogCompleted {
            request_id,
            paths,
            failed,
        } => complete_dialog(model, request_id, &paths, failed),
        InputMessage::BeginDownloadFolder {
            plugin_id,
            method,
            payload,
            repository_id,
            progress,
        } => {
            model.input.pending_download = Some(super::source_prompt::PendingDownload {
                plugin_id,
                method,
                payload,
                repository_id,
                progress,
            });
            model.input.queue_download_dialog();
        }
        InputMessage::BeginThumbnailFile {
            repo_id,
            path,
            kind,
        } => super::thumbnail_prompt::begin(model, repo_id, path, kind),
        InputMessage::PasteThumbnail {
            repo_id,
            path,
            kind,
        } => super::thumbnail_prompt::paste(model, repo_id, path, kind),
        InputMessage::ClearThumbnail {
            repo_id,
            path,
            kind,
        } => super::thumbnail_prompt::clear(model, repo_id, path, kind),
        InputMessage::ClearDrag => model.input.clear_flags(),
    }
}

fn begin_drag(
    model: &mut ShellViewModel,
    path: &str,
    selected: &[String],
    x: f32,
    y: f32,
    writable: bool,
    trash: bool,
    smart_folder: bool,
    backend_kind: &str,
    repo_root: &str,
    hover_folder: Option<String>,
    over_browser: bool,
) {
    if !can_drag_entries(writable, trash, smart_folder, backend_kind) {
        return;
    }
    let drag_paths = if selected.iter().any(|item| item == path) {
        selected.to_vec()
    } else {
        model.files.set_drag_selection(
            vec![path.to_string()],
            Some(path.to_string()),
            Some(path.to_string()),
        );
        // 成组素材折成一张卡片时，整组一起拖。
        let context = FileContext::from_model(model);
        model.files.complete_groups(&context);
        model.files.selected_paths().to_vec()
    };
    model.input.dragged_paths = drag_paths.clone();
    model.input.internal_active = true;
    model.input.session = Some(InternalSession {
        start_x: x,
        start_y: y,
        last_x: x,
        last_y: y,
        paths: drag_paths,
        delegated: false,
        repo_root: repo_root.to_string(),
        backend_kind: backend_kind.to_string(),
    });
    store_hover(model, hover_folder, over_browser);
}

fn store_hover(model: &mut ShellViewModel, hover_folder: Option<String>, over_browser: bool) {
    let current = model.files.current_path.clone();
    let next = resolve_drop_target(hover_folder.as_deref(), over_browser, &current);
    if model.input.hover_folder != next {
        model.input.hover_folder = next;
        model.mark_surface_dirty();
    }
}

fn drag_move(
    model: &mut ShellViewModel,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    hover_folder: Option<String>,
    over_browser: bool,
) {
    if !model.input.internal_active {
        return;
    }
    if let Some(session) = model.input.session.as_mut() {
        session.last_x = x;
        session.last_y = y;
    }
    store_hover(model, hover_folder, over_browser);
    let Some(session) = model.input.session.clone() else {
        return;
    };
    if session.delegated || session.paths.is_empty() {
        return;
    }
    if should_delegate_to_external_drag(
        session.start_x,
        session.start_y,
        session.last_x,
        session.last_y,
        x,
        y,
        width,
        height,
        EXTERNAL_DRAG_SWITCH_DISTANCE,
    ) {
        delegate(model, &session);
    }
}

fn delegate(model: &mut ShellViewModel, session: &InternalSession) {
    if let Some(active) = model.input.session.as_mut() {
        active.delegated = true;
    }
    let paths = session.paths.clone();
    let repo_root = session.repo_root.clone();
    let backend_kind = session.backend_kind.clone();
    model.input.finish_internal();
    if paths.iter().any(|path| archive_page::is_inside(path)) {
        archive_page::hand_out(model, paths, true);
        return;
    }
    // 代表整个文件夹的，拖出去的也是整个文件夹。
    let paths = model
        .files
        .disk_paths(&FileContext::from_model(model), &paths);
    start_external_drag(&mut model.input, &paths, false, &backend_kind, &repo_root);
}

fn drag_end(
    model: &mut ShellViewModel,
    hover_folder: Option<String>,
    over_browser: bool,
    has_pointer: bool,
) {
    let Some(session) = model.input.session.clone() else {
        model.input.finish_internal();
        return;
    };
    if session.delegated {
        model.input.finish_internal();
        return;
    }
    let target = if has_pointer {
        let current = model.files.current_path.clone();
        resolve_drop_target(hover_folder.as_deref(), over_browser, &current)
    } else {
        model.input.hover_folder.clone()
    };
    let Some(target) = target else {
        model.input.finish_internal();
        return;
    };
    move_paths(model, &target);
}

fn move_paths(model: &mut ShellViewModel, target: &str) {
    let dragged = model
        .files
        .disk_paths(&FileContext::from_model(model), &model.input.dragged_paths);
    let sources = normalize_move_paths(&dragged, target);
    let trash = model.workspace.panel == WorkspacePanel::Trash;
    model.input.finish_internal();
    if sources.is_empty() || trash {
        return;
    }
    // 从压缩包里拖出来是取一份，包里面不能放东西。
    if sources.iter().any(|path| archive_page::is_inside(path)) {
        if !archive_page::is_inside(target) {
            archive_page::take_to(model, &sources, target.to_string());
        }
        return;
    }
    if archive_page::is_inside(target) {
        eprintln!("Nana 压缩包里不能放东西：{target}");
        return;
    }
    let repo_id = model.workspace.active_repo_id.clone().unwrap_or_default();
    model
        .files
        .enqueue_move(repo_id, sources, target.to_string());
}

fn pointer_leave(model: &mut ShellViewModel, x: f32, y: f32) {
    let Some(session) = model.input.session.clone() else {
        return;
    };
    if session.delegated || !model.input.internal_active {
        return;
    }
    if let Some(active) = model.input.session.as_mut() {
        active.last_x = x;
        active.last_y = y;
    }
    let Some(session) = model.input.session.clone() else {
        return;
    };
    if internal_drag_distance(
        session.start_x,
        session.start_y,
        session.last_x,
        session.last_y,
    ) >= EXTERNAL_DRAG_SWITCH_DISTANCE
    {
        delegate(model, &session);
    }
}

fn window_blur(model: &mut ShellViewModel) {
    let Some(session) = model.input.session.clone() else {
        return;
    };
    if session.delegated || !model.input.internal_active {
        return;
    }
    if internal_drag_distance(
        session.start_x,
        session.start_y,
        session.last_x,
        session.last_y,
    ) >= EXTERNAL_DRAG_SWITCH_DISTANCE
    {
        delegate(model, &session);
    }
}

fn drag_over(
    model: &mut ShellViewModel,
    internal_transfer: bool,
    writable: bool,
    files_panel: bool,
) {
    if !writable || !files_panel {
        return;
    }
    if internal_transfer || model.input.internal_active {
        model.input.drop_effect = "move".into();
        return;
    }
    model.input.drop_effect = "copy".into();
    model.input.external_active = true;
    model.input.dragging_files = true;
}

fn drag_leave(model: &mut ShellViewModel, nested: bool) {
    if nested || model.input.internal_active {
        return;
    }
    model.input.external_active = false;
    model.input.hover_folder = None;
    model.input.dragging_files = false;
}

fn browser_drop(
    model: &mut ShellViewModel,
    internal_transfer: bool,
    paths: &[String],
    writable: bool,
    trash: bool,
    has_snapshot: bool,
    repo_root: &str,
) {
    if internal_transfer || model.input.internal_active {
        let target = model
            .input
            .hover_folder
            .clone()
            .unwrap_or_else(|| model.files.current_path.clone());
        move_paths(model, &target);
        return;
    }
    model.input.external_active = false;
    model.input.dragging_files = false;
    if !writable || trash {
        return;
    }
    let sources = dropped_source_paths(paths);
    if sources.is_empty() {
        return;
    }
    import_external(model, &sources, has_snapshot, repo_root, None);
}

fn import_external(
    model: &mut ShellViewModel,
    paths: &[String],
    has_snapshot: bool,
    repo_root: &str,
    folder: Option<&str>,
) {
    model.input.external_active = false;
    let target = folder
        .map(str::to_string)
        .or_else(|| model.input.hover_folder.clone())
        .unwrap_or_else(|| model.files.current_path.clone());
    model.input.hover_folder = None;
    model.input.hover_on_sidebar = false;
    if !has_snapshot {
        return;
    }
    let sources = if folder.is_some() {
        dropped_source_paths(paths)
    } else {
        filter_external_import_paths(paths, repo_root, &target)
    };
    if sources.is_empty() {
        return;
    }
    let parent = if target.is_empty() {
        None
    } else {
        Some(target)
    };
    gather::start(
        model,
        parent,
        GatherMethod::Drop,
        gather::path_items(sources),
    );
}

/// 侧栏目录树的系统文件拖放。悬停和 450ms 由坐标归约记下；这里只接收放下，并且只在目标是树上的文件夹时导入。
fn sidebar_file_drag(model: &mut ShellViewModel, phase: super::HostDragPhase, paths: &[String]) {
    let repository = model.workspace.active_repository();
    let writable = repository.is_some_and(|item| {
        super::super::files::repository_is_writable(&item.status, &item.capabilities)
    });
    let files_panel = model.workspace.panel == WorkspacePanel::Files;
    match phase {
        super::HostDragPhase::Enter | super::HostDragPhase::Over => {
            if writable && files_panel {
                model.input.external_active = true;
                model.input.dragging_files = true;
            } else {
                eprintln!("Nana 侧栏当前不接受拖入：writable={writable} files={files_panel}");
            }
        }
        super::HostDragPhase::Leave => {
            if model.input.hover_on_sidebar || model.input.internal_active {
                return;
            }
            model.input.external_active = false;
            model.input.dragging_files = false;
        }
        super::HostDragPhase::Drop => {
            model.input.external_active = false;
            model.input.dragging_files = false;
            let path =
                model.input.hover_folder.clone().filter(|path| {
                    model.input.hover_on_sidebar && model.sidebar.contains_folder(path)
                });
            if !writable || !files_panel {
                eprintln!("Nana 侧栏放下被拒绝：writable={writable} files={files_panel}");
                model.input.hover_on_sidebar = false;
                return;
            }
            let Some(path) = path else {
                eprintln!("Nana 侧栏放下没有落在目录树上的文件夹");
                model.input.hover_on_sidebar = false;
                return;
            };
            if dropped_source_paths(paths).is_empty() {
                eprintln!("Nana 侧栏放下没有文件");
                model.input.hover_folder = None;
                model.input.hover_on_sidebar = false;
                return;
            }
            folder_drop(model, &path, false, paths);
        }
    }
}

fn folder_drop(model: &mut ShellViewModel, path: &str, internal_transfer: bool, paths: &[String]) {
    if internal_transfer || model.input.internal_active {
        move_paths(model, path);
        return;
    }
    let sources = dropped_source_paths(paths);
    if sources.is_empty() {
        return;
    }
    model.input.external_active = false;
    model.input.dragging_files = false;
    model.input.hover_folder = None;
    model.input.hover_on_sidebar = false;
    let parent = if path.is_empty() {
        None
    } else {
        Some(path.to_string())
    };
    gather::start(
        model,
        parent,
        GatherMethod::Drop,
        gather::path_items(sources),
    );
}

/// 从网页拖来的图片、链接和文字：悬停的样子和文件一样，放下时收进指针底下的文件夹，没有就是正看着的。
fn data_drag(model: &mut ShellViewModel, phase: HostDragPhase, offered: Offered) {
    let can_collect = gather::can_collect(model);
    let hovering = matches!(phase, HostDragPhase::Enter | HostDragPhase::Over);
    model.input.external_active = hovering && can_collect;
    model.input.dragging_files = hovering && can_collect;
    if phase != HostDragPhase::Drop {
        return;
    }
    let folder = model.input.hover_folder.take();
    model.input.hover_on_sidebar = false;
    if !can_collect {
        eprintln!("Nana 现在看着的地方不能收从网页拖来的东西");
        return;
    }
    let folder = folder.unwrap_or_else(|| model.files.current_path.clone());
    let parent = Some(folder).filter(|folder| !folder.is_empty());
    gather::unpack(model, parent, GatherMethod::WebDrop, offered);
}

fn attach_folder(model: &mut ShellViewModel, path: &str) {
    let path = path.trim();
    if path.is_empty() {
        return;
    }
    model.input.empty_repository_error.clear();
    model.input.pending_attach = true;
    model.sidebar.queue_attach(path.to_string());
}

fn host_drag(
    model: &mut ShellViewModel,
    phase: HostDragPhase,
    paths: &[String],
    has_repository: bool,
    missing_repository: bool,
    writable: bool,
    files_panel: bool,
    has_snapshot: bool,
    repo_root: &str,
) {
    if !has_repository && !missing_repository {
        match phase {
            HostDragPhase::Enter | HostDragPhase::Over => {
                model.input.dragging_repository_folder = true
            }
            HostDragPhase::Leave => model.input.dragging_repository_folder = false,
            HostDragPhase::Drop => {
                model.input.dragging_repository_folder = false;
                if let Some(path) = dropped_source_paths(paths).into_iter().next() {
                    attach_folder(model, &path);
                }
            }
        }
        return;
    }
    if !writable || !files_panel {
        return;
    }
    match phase {
        HostDragPhase::Enter | HostDragPhase::Over => {
            model.input.external_active = true;
            model.input.dragging_files = true;
        }
        HostDragPhase::Leave => {
            // 悬停的文件夹按每次拖动的坐标记（`pointer_gesture::note_routed_input`），离开一个拖放目标
            // 不清它：指针从文件列挪到目录卡片或侧栏文件夹上时，框架先报旧目标离开，这时坐标已经把新目标记上。
            if model.input.hover_on_sidebar {
                model.input.external_active = true;
                model.input.dragging_files = true;
            } else {
                model.input.external_active = false;
                model.input.dragging_files = false;
            }
        }
        HostDragPhase::Drop => {
            model.input.external_active = false;
            model.input.dragging_files = false;
            if paths.is_empty() {
                return;
            }
            import_external(model, paths, has_snapshot, repo_root, None);
        }
    }
}

fn box_select(model: &mut ShellViewModel, paths: &[String], append: bool) {
    if append {
        if paths.is_empty() {
            return;
        }
        let mut next = model.files.selected_paths().to_vec();
        for path in paths {
            if !next.iter().any(|item| item == path) {
                next.push(path.clone());
            }
        }
        let primary = model
            .files
            .primary
            .clone()
            .or_else(|| paths.first().cloned());
        model
            .files
            .set_drag_selection(next, primary.clone(), primary);
        let context = FileContext::from_model(model);
        model.files.complete_groups(&context);
        return;
    }
    if paths.is_empty() {
        model.files.set_drag_selection(Vec::new(), None, None);
        return;
    }
    let primary = paths.first().cloned();
    model
        .files
        .set_drag_selection(paths.to_vec(), primary.clone(), primary);
    let context = FileContext::from_model(model);
    model.files.complete_groups(&context);
}

/// 记一次访问，再交给系统程序打开。两件事并行：访问记录在任务里写，回来再改
/// 「最近使用」；记录失败只记日志，不挡住打开：访问记录是附带的账。
fn open_entry(model: &mut ShellViewModel, has_repo: bool, absolute_path: &str, path: &str) {
    if !has_repo || absolute_path.trim().is_empty() {
        if has_repo && !path.trim().is_empty() && absolute_path.trim().is_empty() {
            eprintln!("Nana 这条没有可打开的本地文件：{path}");
        }
        return;
    }
    if archive_page::is_inside(path) {
        archive_page::hand_out(model, vec![path.to_string()], false);
        return;
    }
    let repo_id = model.workspace.active_repo_id.clone();
    // 游戏、软件和项目从自己的启动项启动，起来以后再记访问。
    if let Some(repo_id) = &repo_id
        && launch_page::open_directly(model, repo_id, path)
    {
        return;
    }
    model.input.remember_external(absolute_path, false);
    match repo_id {
        Some(repo_id) => model.request_entry_access(&repo_id, path),
        None => eprintln!("Nana 打开条目时没有活动资源库，不记访问：{path}"),
    }
}

fn reveal_entry(model: &mut ShellViewModel, absolute_path: &str) {
    if absolute_path.trim().is_empty() {
        eprintln!("Nana 没有可定位的本地文件");
        return;
    }
    model.input.remember_external(absolute_path, true);
}

/// 打开外部网址。只放行 `host_api::openable_url` 认的协议，别的入口发来的也一样拦下。
fn open_url(model: &mut ShellViewModel, url: &str) {
    let url = url.trim();
    if url.is_empty() {
        return;
    }
    if !openable_url(url) {
        eprintln!("Nana 不打开这个网址，协议不在允许范围内：{url}");
        return;
    }
    model.input.remember_external(url, false);
}

/// 回收站、非 filesystem 或没有绝对路径时直接失败，不记请求。其余只排队 `DragOut`。
fn start_external_drag(
    input: &mut InputState,
    paths: &[String],
    trash: bool,
    backend_kind: &str,
    repo_root: &str,
) {
    if trash || backend_kind != "filesystem" {
        input.external_drag_result = Some(false);
        return;
    }
    let absolute = absolute_drag_paths(paths, repo_root);
    if absolute.is_empty() {
        input.external_drag_result = Some(false);
        return;
    }
    input.drag_out(absolute);
}

fn complete_dialog(
    model: &mut ShellViewModel,
    request_id: u64,
    paths: &[String],
    failed: Option<String>,
) {
    if let Some(error) = failed {
        eprintln!("Nana 文件对话框失败：{error}");
        if request_id == DIALOG_EXPORT_ID {
            model.admin.external_message.clear();
            model.admin.external_error = format!("导出失败：{error}");
        } else if request_id == DIALOG_PLUGIN_ID {
            model.admin.action_message.clear();
            model.admin.action_error = format!("插件包选择失败：{error}");
        } else if request_id == DIALOG_RELOCATE_ID {
            model.workspace.missing_error = format!("文件夹选择失败：{error}");
        } else if request_id == DIALOG_ATTACH_ID {
            model.status.fail(
                crate::shell::status::FailureSource::Repository,
                format!("文件夹选择失败：{error}"),
            );
        } else if request_id == DIALOG_DOWNLOAD_ID {
            eprintln!("Nana 下载目录选择失败：{error}");
            model.input.pending_download = None;
        } else if request_id == DIALOG_THUMBNAIL_ID {
            super::thumbnail_prompt::complete(model, &[], Some(error));
        } else if request_id == DIALOG_SOURCE_CACHE_ID {
            eprintln!("Nana 来源缓存目录选择失败：{error}");
        } else if request_id == DIALOG_EAGLE_LIBRARY_ID {
            model.input.take_eagle_dialog_followup();
            eprintln!("Nana EagleLibrary 目录选择失败：{error}");
        } else if request_id == DIALOG_REPOSITORY_EXPORT_ID {
            eprintln!("Nana 资源库导出路径选择失败：{error}");
            model.files.export.notice.clear();
            model.files.export.error = format!("导出路径选择失败：{error}");
        } else if request_id == DIALOG_WATCH_ID {
            eprintln!("Nana 要盯着的文件夹选择失败：{error}");
            watch::picked(model, None);
        } else if is_import(request_id) {
            eprintln!("Nana 导入路径选择失败：{error}");
            crate::shell::admin::drop_tool_file_import(model);
        }
        return;
    }
    let path = paths.iter().find(|path| !path.trim().is_empty()).cloned();
    if request_id == DIALOG_EXPORT_ID {
        model.admin.external_message.clear();
        model.reduce(ShellMessage::Admin(AdminMessage::CompleteExport(path)));
        return;
    }
    if request_id == DIALOG_PLUGIN_ID {
        model.admin.action_message.clear();
        model.reduce(ShellMessage::Admin(AdminMessage::InstallArchive(path)));
        return;
    }
    if request_id == DIALOG_RELOCATE_ID {
        // 空白视为取消。非空交给 submit_missing_path，由它推 RelocateRepository。
        let Some(path) = path else {
            eprintln!("Nana 取消重定向文件夹选择");
            return;
        };
        model.workspace.set_path_draft(path);
        model.workspace.submit_missing_path();
        return;
    }
    if request_id == DIALOG_ATTACH_ID {
        let Some(path) = path else {
            eprintln!("Nana 取消添加资源库文件夹选择");
            return;
        };
        model.sidebar.set_attach_path(path);
        if !model.sidebar.submit_attach() {
            eprintln!("Nana 添加资源库文件夹没有提交");
        }
        return;
    }
    if request_id == DIALOG_DOWNLOAD_ID {
        let Some(path) = path else {
            eprintln!("Nana 取消下载目录选择");
            model.input.pending_download = None;
            return;
        };
        super::source_prompt::submit_download(model, path);
        return;
    }
    if request_id == DIALOG_THUMBNAIL_ID {
        super::thumbnail_prompt::complete(model, paths, None);
        return;
    }
    if request_id == DIALOG_SOURCE_CACHE_ID {
        let Some(path) = path else {
            eprintln!("Nana 取消来源缓存目录选择");
            return;
        };
        model.reduce(ShellMessage::Admin(AdminMessage::SetSourceCachePath(path)));
        return;
    }
    if request_id == DIALOG_EAGLE_LIBRARY_ID {
        let followup = model.input.take_eagle_dialog_followup();
        let Some(path) = path else {
            eprintln!("Nana 取消 EagleLibrary 目录选择");
            return;
        };
        model.reduce(ShellMessage::Admin(AdminMessage::SetEagleLibraryPath(path)));
        if let Some(mode) = followup {
            model.reduce(ShellMessage::Admin(AdminMessage::RunEagleImport(mode)));
        }
        return;
    }
    if request_id == DIALOG_REPOSITORY_EXPORT_ID {
        let Some(path) = path else {
            eprintln!("Nana 取消资源库导出路径选择");
            return;
        };
        model.files.set_export_field("output", path);
        model.files.export.error.clear();
        return;
    }
    if request_id == DIALOG_WATCH_ID {
        watch::picked(model, path);
        return;
    }
    if is_import(request_id) {
        let folder = request_id == DIALOG_IMPORT_FOLDER_ID;
        let archive = request_id == DIALOG_IMPORT_ARCHIVE_ID;
        if path.is_none() {
            eprintln!("Nana 取消导入路径选择");
            crate::shell::admin::drop_tool_file_import(model);
            return;
        }
        if gather::picked(model, paths.to_vec(), archive) {
            crate::shell::admin::begin_tool_file_import(model, folder);
        } else {
            eprintln!("Nana 导入没有提交");
            crate::shell::admin::drop_tool_file_import(model);
        }
        return;
    }
    eprintln!("Nana 忽略未知的文件对话框：{request_id}");
}

/// 选要收进来的东西：几个文件、一个文件夹，或者一个压缩包。
fn is_import(request_id: u64) -> bool {
    matches!(
        request_id,
        DIALOG_IMPORT_FILES_ID | DIALOG_IMPORT_FOLDER_ID | DIALOG_IMPORT_ARCHIVE_ID
    )
}
