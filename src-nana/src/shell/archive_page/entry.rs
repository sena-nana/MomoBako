//! 打开和离开压缩包，以及在包里时右栏写谁：没有选中东西时写包自己，选中时写那一个。

use super::super::files::{FileContext, FileRow, SelectionMode, follow_selection};
use super::super::sidebar::ShortcutId;
use super::super::workspace::{LibraryCategory, WorkspacePanel};
use super::super::{
    FilesEffect, ShellPage, ShellViewModel, files_view, font_page, inspect, inspect_view,
    model_page, read_page,
};
use super::{Origin, Volumes, inside, opens, place};

/// 打开列表里的一个压缩包。不是包、或者现在换不了目录时不动。
pub(in crate::shell) fn enter(model: &mut ShellViewModel, path: &str) -> bool {
    let ctx = FileContext::from_model(model);
    if ctx.trash || model.files.mutating {
        return false;
    }
    let rows = model.files.listed_rows(&ctx);
    let Some(row) = rows.iter().copied().find(|row| row.path == path) else {
        return false;
    };
    if !opens(model, row) {
        return false;
    }
    let volumes = Volumes::of(row, &rows);
    let row = row.clone();
    if inside(model).is_none() {
        model.archives.trail.clear();
        model.archives.volumes.clear();
        model.archives.origin = origin(model);
    }
    if model.archives.origin == Origin::Conditions && inside(model).is_none() {
        inspect::search::keep_conditions(model, place::folder(path));
    }
    let sort = ctx.is_virtual();
    model.workspace.panel = WorkspacePanel::Files;
    model.workspace.library_category = LibraryCategory::All;
    model.page = ShellPage::FileList;
    model.player.disarm_preview_audio();
    let ctx = FileContext::from_model(model);
    if sort {
        model.files.restore_order(&ctx);
    }
    model.archives.landing = None;
    model.archives.trail.push(row);
    model.archives.volumes.insert(path.to_string(), volumes);
    model.files.leave_aside();
    model.files.request_browse(&ctx, &format!("{path}//"))
}

fn origin(model: &ShellViewModel) -> Origin {
    if model.workspace.panel != WorkspacePanel::SmartFolder {
        return match model.workspace.library_category {
            LibraryCategory::All => Origin::Folder,
            category => Origin::Category(category),
        };
    }
    if model.sidebar.filter_view().is_some() {
        return Origin::Conditions;
    }
    let smart = model.sidebar.active_smart_folder_id.clone();
    smart.map_or(Origin::Folder, Origin::Smart)
}

/// 上一级。包里的文件夹一级级往上，出了最外面的包就回到打开它的地方，再选中它。
pub(super) fn back(model: &mut ShellViewModel) {
    let Some(path) = inside(model).map(str::to_string) else {
        eprintln!("Nana 不在压缩包里，没有上一级可回");
        return;
    };
    let above = place::above(&path);
    let leaving = path.ends_with("//");
    let archive = place::split(&path).map_or("", |(archive, _)| archive);
    if leaving {
        model.archives.landing = Some(archive.to_string());
    }
    if !place::is_inside(&above) {
        match model.archives.origin.clone() {
            Origin::Category(category) => {
                let shortcut = match category {
                    LibraryCategory::All => ShortcutId::All,
                    LibraryCategory::Uncategorized => ShortcutId::Uncategorized,
                    LibraryCategory::Untagged => ShortcutId::Untagged,
                    LibraryCategory::Recent => ShortcutId::Recent,
                };
                return model.apply_shortcut(shortcut);
            }
            Origin::Smart(id) => return model.apply_smart_folder(id),
            Origin::Conditions => return inspect::search::resume(model),
            Origin::Folder => {}
        }
    }
    // 回的是列表：右栏还写着这个包时不算在预览它，不然列表一到又把它打开了。
    model.page = ShellPage::FileList;
    let ctx = FileContext::from_model(model);
    model.files.leave_aside();
    model.files.request_browse(&ctx, &above);
}

/// 在包里，「上一级」这条命令归这里走。
pub(in crate::shell) fn steps_up(model: &ShellViewModel) -> bool {
    inside(model).is_some()
}

/// 双击以外的路打开了一个包的预览（搜索命中、快捷访问、前后翻看）：当文件夹打开。
pub(super) fn open_previewed(model: &mut ShellViewModel) {
    if !files_view::previewing(model) || model.files.loading {
        return;
    }
    if let Some(path) = model.inspect.open_path().map(str::to_string)
        && model
            .plugin_ui
            .surface(&super::super::plugin_ui::UiPlace::Preview)
            .is_none()
    {
        enter(model, &path);
    }
}

/// 回到了外面：列表里有刚看完的包时选中它。用户已经选了别的就不管了。
pub(super) fn land(model: &mut ShellViewModel) {
    let Some(path) = model.archives.landing.as_deref() else {
        return;
    };
    let ctx = FileContext::from_model(model);
    if model.files.loading || ctx.smart_folder && model.sidebar.smart_loading {
        return;
    }
    if !model.files.selected.is_empty() {
        model.archives.landing = None;
        return;
    }
    let listed = model.files.listed_rows(&ctx);
    if !listed.iter().any(|row| row.path == path) {
        return;
    }
    let path = path.to_string();
    model.archives.landing = None;
    if let Some(follow) = model
        .files
        .activate_row(&ctx, &path, SelectionMode::Replace)
    {
        model.files.bring_into_view();
        follow_selection(model, &ctx, &follow);
    }
}

/// 正在看的包自己那一行。
pub(in crate::shell) fn pack_row(model: &ShellViewModel) -> Option<&FileRow> {
    let archive = &model.archives.at;
    let trail = &model.archives.trail;
    trail.iter().rev().find(|row| &row.path == archive)
}

/// 在包里又没选东西时，右栏写包自己。套着的包没有素材，只写它在外面那个包里的样子。
pub(super) fn show_pack(model: &mut ShellViewModel) {
    if let Some(landing) = model.archives.landing.as_deref()
        && !model.files.loading
    {
        // 从套着的包出来。
        let path = landing.to_string();
        model.archives.landing = None;
        let ctx = FileContext::from_model(model);
        let listed = model.files.rows.iter().any(|row| row.path == path);
        if listed
            && let Some(follow) = model
                .files
                .activate_row(&ctx, &path, SelectionMode::Replace)
        {
            model.files.bring_into_view();
            follow_selection(model, &ctx, &follow);
            return;
        }
    }
    if !model.files.selected.is_empty()
        || model.files.primary.is_some()
        || files_view::previewing(model)
    {
        return;
    }
    let Some(row) = pack_row(model) else {
        return;
    };
    if model.inspect.target_path.as_deref() == Some(row.path.as_str()) {
        return;
    }
    let row = row.clone();
    model.inspect.begin_selection(&row.path);
    model.files.look_aside(&row.path);
    let repo_id = model.workspace.active_repo_id.clone().unwrap_or_default();
    match &row.asset_id {
        Some(asset_id) => {
            inspect_view::seed_preview_facts(model, &row.path);
            inspect_view::seed_detail_card_editor(model, &row.path);
            model.files.push_effect(FilesEffect::LoadAsset {
                repo_id,
                asset_id: asset_id.clone(),
            });
        }
        None => {
            model.files.read_aside();
            model.inspect.note_loose(&repo_id, &row, false);
        }
    }
}

/// 选中或打开了包里的一个文件：没有素材可读，直接照列表这一行写，打开时接着读内容。
pub(in crate::shell) fn show_entry(model: &mut ShellViewModel, row: &FileRow) {
    if !place::is_inside(&row.path) {
        return;
    }
    let Some(repo_id) = model.workspace.active_repo_id.clone() else {
        eprintln!("Nana 看压缩包里的文件时没有资源库：{}", row.path);
        return;
    };
    let open = model.files.preview_open(Some(&row.path));
    model.files.read_aside();
    if open {
        model.page = ShellPage::SelectedFile;
    }
    // 书、字体和 3D 模型由自己的页打开。
    let own = read_page::is_book(model, &row.path, |key| row.metadata.get(key).cloned())
        || font_page::shown(model)
        || model_page::shown(model);
    model.inspect.note_loose(&repo_id, row, open && !own);
    if let Some(session) = model.inspect.media_session().cloned() {
        model.player.adopt_session(session);
    }
}
