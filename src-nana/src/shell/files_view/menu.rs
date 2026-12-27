//! 文件右键菜单。
//!
//! 菜单本身、分组的展开、键盘和常驻都是共用的右键菜单（`context_menu.rs`），这里只给条目：
//! 「加入播放列表」「缩略图」是分组，点了在下面展开子项；回收站里的「彻底删除」要点两次。
//! 命令表里有的动作，名字和按键都从表里取（`MenuEntry::command`）。来源插件的条目动作不能用时禁用，紧跟着一行弱色小字写原因（原因不放进
//! 点两次才出现的确认文字：禁用的按钮点不了，那样原因永远显示不出来）。

use nana_ui::icons_tabler::{
    APP_WINDOW, CIRCLES_RELATION, CLIPBOARD, COPY, DOWNLOAD, EYE, FILES, FOLDER, FOLDER_OPEN,
    FOLDER_SYMLINK, PENCIL, PHOTO, PHOTO_OFF, PHOTO_PLUS, REFRESH, ROTATE, TRASH, UPLOAD,
};
use nana_ui::runtime::view::{AnyView, signal};

use super::super::admin::AdminMessage;
use super::super::admin::source_target::RepositoryDownload;
use super::super::archive_page::{self, ArchiveMessage};
use super::super::commands::Command;
use super::super::context_menu::{MenuAction, MenuChrome, MenuEntry, MenuView, context_menu};
use super::super::entry_actions::{self, FilePluginAction, FilePluginDispatch, SourceContext};
use super::super::files::{
    BatchMessage, FileContext, FileDialog, FileRow, FilesMessage, GroupOffer, OrganizeMessage,
};
use super::super::input::InputMessage;
use super::super::library_views::LibraryViewMessage;
use super::super::take::{self, ExportMessage, TakeMessage};
use super::super::view_part_overlay::session::Projected;
use super::super::workspace::WorkspacePanel;
use super::super::{ShellMessage, ShellViewModel};
use super::style;

/// 文件右键菜单的键前缀和消息：展开的分组、要点两次的项都归文件状态管。
const CHROME: MenuChrome = MenuChrome {
    prefix: "file",
    close: || ShellMessage::Files(FilesMessage::CloseEntryMenu),
    branch: Some(|branch, source, inside| {
        ShellMessage::Files(FilesMessage::MenuBranchChanged {
            branch,
            source,
            inside,
        })
    }),
    arm: Some(|id| ShellMessage::Files(FilesMessage::ArmMenuConfirm(id))),
};

fn files(message: FilesMessage) -> MenuAction {
    MenuAction::Files(message)
}

fn input(message: InputMessage) -> MenuAction {
    MenuAction::Input(message)
}

fn admin(message: AdminMessage) -> MenuAction {
    MenuAction::Admin(message)
}

/// 文件右键菜单的投影。
pub(crate) struct EntryMenuView;

impl EntryMenuView {
    /// 目标条目已经不在列表里时为 `None`。
    pub(crate) fn project(model: &ShellViewModel) -> Option<MenuView> {
        let menu = model.files.entry_menu.as_ref()?;
        if model.library_views.shows_groups() {
            let there = model.library_views.is_chosen(&menu.path);
            return there.then(|| MenuView::new(group_entries(model), None));
        }
        let ctx = FileContext::from_model(model);
        let row = model
            .files
            .listed_rows(&ctx)
            .into_iter()
            .find(|row| row.path == menu.path)?;
        let mut entries = menu_entries(model, row);
        let pending = model.files.menu_pending.as_deref();
        for entry in &mut entries {
            entry.pending = entry.confirm_label.is_some() && pending == Some(entry.id.as_str());
        }
        Some(MenuView::new(
            entries,
            model.files.menu_branch.open().map(str::to_string),
        ))
    }
}

/// 右键打开的条目菜单。没有目标或目标已不在列表里时不占浮层。
pub(super) fn entry_menu(model: &ShellViewModel) -> Option<AnyView> {
    let menu = model.files.entry_menu.clone()?;
    let Some(initial) = EntryMenuView::project(model) else {
        eprintln!("Nana 右键菜单的条目已经不在列表里：{}", menu.path);
        return None;
    };
    let view = signal(initial);
    Projected::register(view, EntryMenuView::project);
    Some(context_menu(view, menu.x, menu.y, CHROME))
}

/// 组卡片菜单里各项的编号和能不能点，测试用。
#[cfg(test)]
pub(crate) fn group_menu(model: &ShellViewModel) -> Vec<(String, bool)> {
    let entries = group_entries(model).into_iter();
    entries
        .map(|entry| (entry.id.to_string(), entry.disabled))
        .collect()
}

/// 右键菜单里各项的编号，测试用。
#[cfg(test)]
pub(crate) fn entry_ids(model: &ShellViewModel, path: &str) -> Vec<String> {
    let ctx = FileContext::from_model(model);
    let rows = model.files.listed_rows(&ctx);
    let row = rows.into_iter().find(|row| row.path == path);
    let entries = row.map(|row| menu_entries(model, row)).unwrap_or_default();
    entries.iter().map(|entry| entry.id.to_string()).collect()
}

/// 右键菜单里「打开」和「定位」现在要交给系统的绝对路径。测试用来核对菜单和 `resolve_entry_absolute` 是同一条。
#[cfg(test)]
pub(crate) fn open_and_reveal_targets(
    model: &ShellViewModel,
    path: &str,
) -> Option<(String, String)> {
    let ctx = FileContext::from_model(model);
    let row = model
        .files
        .listed_rows(&ctx)
        .into_iter()
        .find(|row| row.path == path)?;
    let entries = menu_entries(model, row);
    let absolute = |id: &str| {
        entries
            .iter()
            .find(|entry| entry.id == id)
            .and_then(|entry| match &entry.action {
                Some(MenuAction::Input(InputMessage::OpenEntry { absolute_path, .. }))
                | Some(MenuAction::Input(InputMessage::RevealEntry { absolute_path })) => {
                    Some(absolute_path.clone())
                }
                _ => None,
            })
    };
    Some((absolute("open")?, absolute("reveal")?))
}

/// 压缩包里的条目：能看、能交给别的程序、能取出来，改不了。
fn packed_entries(
    model: &ShellViewModel,
    row: &FileRow,
    preview: MenuAction,
    open: MenuAction,
    reveal: MenuAction,
) -> Vec<MenuEntry> {
    let multiple = model.files.selected.len() > 1;
    let mut entries = if row.kind == "directory" {
        vec![
            MenuEntry::new("open", "进入", Some(EYE))
                .disabled(multiple)
                .message(files(FilesMessage::OpenPath(row.path.clone()))),
        ]
    } else {
        vec![
            MenuEntry::new("preview", "预览", Some(EYE))
                .disabled(multiple)
                .message(preview),
            MenuEntry::new("open", "打开", Some(EYE))
                .disabled(multiple)
                .message(open),
        ]
    };
    entries.extend(take_entries(model));
    entries.push(
        MenuEntry::new("take", "取出来", Some(UPLOAD))
            .disabled(!archive_page::can_take(model))
            .message(MenuAction::Archive(ArchiveMessage::Take)),
    );
    entries.push(MenuEntry::new("reveal", "定位", Some(FOLDER_OPEN)).message(reveal));
    entries
}

/// 怎么拿出去：换个软件打开、复制和导出，对选中的全部生效。
fn take_entries(model: &ShellViewModel) -> [MenuEntry; 4] {
    let ready = take::can_take(model);
    let entry = |id, command, icon, message| {
        MenuEntry::command(id, command, model, icon)
            .disabled(!ready)
            .message(MenuAction::Take(message))
    };
    let mut open = entry(
        "take-open",
        Command::OpenUsual,
        Some(APP_WINDOW),
        TakeMessage::OpenUsual,
    );
    open.label = take::open_label(model);
    let mut export = entry(
        "take-export",
        Command::Export,
        Some(DOWNLOAD),
        TakeMessage::Export(ExportMessage::OpenSelected),
    );
    export.label.push_str("...");
    [
        open,
        entry("take-copy", Command::Copy, Some(COPY), TakeMessage::Copy),
        entry(
            "take-copy-paths",
            Command::CopyPaths,
            Some(CLIPBOARD),
            TakeMessage::CopyPaths,
        ),
        export,
    ]
}

/// 封面视图里组的菜单：进入这一组，或者把选着的整组拿出去。
fn group_entries(model: &ShellViewModel) -> Vec<MenuEntry> {
    let only = model.library_views.selected_group();
    let mut open = MenuEntry::command("open", Command::OpenSelected, model, Some(EYE))
        .disabled(only.is_none());
    open.label = "打开".into();
    if let Some(group) = only {
        open = open.message(MenuAction::LibraryView(LibraryViewMessage::OpenGroup {
            group_id: group.group_id.clone(),
            select_all: false,
        }));
    }
    let [_, take @ ..] = take_entries(model);
    std::iter::once(open).chain(take).collect()
}

/// 文件右键菜单的条目、顺序和禁用规则。
fn menu_entries(model: &ShellViewModel, row: &FileRow) -> Vec<MenuEntry> {
    let repository = model.workspace.active_repository();
    let repo_id = repository.map(|item| item.repo_id.clone());
    let absolute = super::super::input::resolve_entry_absolute(model, &row.path);
    let has_repo = repository.is_some();
    let trash = model.workspace.panel == WorkspacePanel::Trash;
    let smart = model.workspace.panel == WorkspacePanel::SmartFolder;
    let multiple = model.files.selected.len() > 1;
    let mutating = model.files.mutating;
    let file = row.kind == "file";
    let preview = || files(FilesMessage::OpenRow(row.path.clone()));
    let open = input(InputMessage::OpenEntry {
        has_repo,
        absolute_path: absolute.clone(),
        path: row.path.clone(),
    });
    let reveal = input(InputMessage::RevealEntry {
        absolute_path: absolute.clone(),
    });
    // 单个文件没有动作列表，从手动组里拿出来只在这里。
    let ctx = FileContext::from_model(model);
    let leave = (model.files.group_offer(&ctx) == Some(GroupOffer::Leave)).then(|| {
        MenuEntry::new("group-leave", "从组里拿出来", Some(CIRCLES_RELATION))
            .disabled(model.files.batch_busy())
            .message(files(FilesMessage::Batch(BatchMessage::ToggleGroup)))
    });
    if archive_page::is_inside(&row.path) {
        return packed_entries(model, row, preview(), open, reveal);
    }
    if smart {
        let mut entries = vec![
            MenuEntry::new("preview", "预览", Some(EYE))
                .disabled(!file)
                .message(preview()),
            MenuEntry::new("open", "打开", Some(EYE))
                .disabled(!file)
                .message(open),
            MenuEntry::new("reveal", "定位", Some(FOLDER_OPEN)).message(reveal),
        ];
        entries.extend(take_entries(model));
        entries.extend(leave);
        return entries;
    }
    let mut entries = Vec::new();
    if trash {
        entries.push(
            MenuEntry::command("restore", Command::Restore, model, Some(ROTATE))
                .disabled(mutating)
                .message(files(FilesMessage::RestoreSelected)),
        );
    }
    entries.push(
        MenuEntry::new("preview", "预览", Some(EYE))
            .disabled(!file || trash || multiple)
            .message(preview()),
    );
    let open_entry = if row.kind == "directory" {
        MenuEntry::new("open", "进入", Some(EYE))
            .message(files(FilesMessage::OpenPath(row.path.clone())))
    } else {
        MenuEntry::new("open", "打开", Some(EYE)).message(open)
    };
    entries.push(open_entry.disabled(trash || multiple));
    entries.push(
        MenuEntry::new("reveal", "定位", Some(FOLDER_OPEN))
            .disabled(trash)
            .message(reveal),
    );
    let [open_with, take @ ..] = take_entries(model);
    if !trash {
        entries.push(open_with);
    }
    entries.extend(leave);
    if !trash && !multiple {
        entries.extend(whole_folder_entries(model, row));
    }
    if !trash && !multiple {
        let playlists = playlist_entries(model, row);
        if !playlists.is_empty() {
            let label = if row.kind == "directory" {
                "整个加入播放列表"
            } else {
                "加入播放列表"
            };
            let mut group = MenuEntry::new("playlist-membership", label, None);
            group.children = playlists;
            entries.push(group);
        }
    }
    if !trash {
        let context = SourceContext::of(model);
        let actions = entry_actions::actions_for(&model.admin.plugins, row, &context);
        entries.extend(
            actions
                .iter()
                .map(|action| plugin_entry(action, repo_id.clone())),
        );
        // 禁用项后面各写一次原因：同一个原因只写一行。
        let mut reasons: Vec<&'static str> = Vec::new();
        for reason in actions.iter().filter_map(|action| action.unavailable) {
            if !reasons.contains(&reason) {
                reasons.push(reason);
            }
        }
        entries.extend(
            reasons
                .into_iter()
                .enumerate()
                .map(|(index, reason)| MenuEntry::note(&format!("plugin-note-{index}"), reason)),
        );
    }
    let mut thumbnail = MenuEntry::new("thumbnail", "缩略图", Some(PHOTO)).disabled(trash);
    thumbnail.children = thumbnail_entries(row, repo_id.clone());
    entries.push(thumbnail);
    // 拿出去的几条排在分组后面：菜单贴着窗口底边时，子菜单往下展开也还在窗口里。
    if !trash {
        entries.extend(take);
    }
    entries.push(
        MenuEntry::command("copy-target", Command::CopyTo, model, Some(FILES))
            .disabled(trash || mutating)
            .message(files(FilesMessage::OpenDialog(FileDialog::Copy))),
    );
    entries.push(
        MenuEntry::command("rename", Command::Rename, model, Some(PENCIL))
            .disabled(trash || mutating)
            .message(files(FilesMessage::OpenDialog(FileDialog::Rename))),
    );
    if model.files.selected.len() > 1 && model.files.can_organize(model) {
        entries.push(
            MenuEntry::new("organize", "按模板整理...", Some(FOLDER_SYMLINK))
                .message(files(FilesMessage::Organize(OrganizeMessage::Open))),
        );
    }
    let mut delete = MenuEntry::command("delete", Command::Delete, model, Some(TRASH))
        .disabled(mutating)
        .danger()
        .message(files(FilesMessage::DeleteSelected));
    delete.confirm_label = trash.then_some("确认彻底删除？再点一次");
    entries.push(delete);
    entries
}

/// 代表整个文件夹的条目：进去看里面，改回普通文件夹。改回去的在它的主文件上能再改回来。
fn whole_folder_entries(model: &ShellViewModel, row: &FileRow) -> Vec<MenuEntry> {
    let set = |id, label, whole| {
        MenuEntry::new(id, label, Some(FOLDER))
            .disabled(model.files.batch_busy())
            .message(files(FilesMessage::Batch(BatchMessage::WholeFolder {
                path: row.path.clone(),
                whole,
            })))
    };
    if let Some(folder) = &row.work_folder {
        return vec![
            MenuEntry::new("folder-inside", "打开文件夹看里面", Some(FOLDER_OPEN))
                .message(files(FilesMessage::OpenPath(folder.path.clone()))),
            set("folder-plain", "改回普通文件夹", false),
        ];
    }
    if row.was_whole() {
        return vec![set("folder-whole", "把整个文件夹当成一件", true)];
    }
    Vec::new()
}

/// 兼容的播放列表：名字前面打勾表示已经在里面。文件切换成员，目录和虚拟条目按路径加入。
fn playlist_entries(model: &ShellViewModel, row: &FileRow) -> Vec<MenuEntry> {
    let extension = row.extension.clone().unwrap_or_default();
    let asset_id = row.asset_id.clone().unwrap_or_default();
    model
        .player
        .membership_actions(&row.kind, &extension, &asset_id, row.is_virtual)
        .into_iter()
        .map(|action| {
            let name = model
                .player
                .playlists
                .iter()
                .find(|playlist| playlist.playlist_id == action.playlist_id)
                .map(|playlist| playlist.name.clone())
                .unwrap_or_else(|| action.label.clone());
            let toggle = MenuAction::Membership {
                playlist_id: action.playlist_id.clone(),
                kind: row.kind.clone(),
                extension: extension.clone(),
                asset_id: asset_id.clone(),
                is_virtual: row.is_virtual,
                path: row.path.clone(),
            };
            let mut entry = MenuEntry::new(
                &format!("playlist-{}", style::key_part(&action.playlist_id)),
                name,
                None,
            )
            .message(toggle);
            entry.checked = action.checked;
            entry
        })
        .collect()
}

/// 来源插件的条目动作。下载到本地先弹目录对话框，下载到其他资源库先选目标资源库；「创建播放列表」在本地建播放集。
/// 不能用的动作禁用，原因写在后面一行。
fn plugin_entry(action: &FilePluginAction, repository_id: Option<String>) -> MenuEntry {
    let message = match &action.dispatch {
        FilePluginDispatch::Call {
            plugin_id,
            method,
            payload,
        } => admin(AdminMessage::CallFilePlugin {
            plugin_id: plugin_id.clone(),
            method: method.clone(),
            payload: payload.clone(),
            repository_id,
        }),
        FilePluginDispatch::AskFolder {
            plugin_id,
            method,
            payload,
            progress,
        } => input(InputMessage::BeginDownloadFolder {
            plugin_id: plugin_id.clone(),
            method: method.clone(),
            payload: payload.clone(),
            repository_id,
            progress: progress.clone(),
        }),
        FilePluginDispatch::AskRepository {
            plugin_id,
            method,
            payload,
            progress,
            parent_path,
        } => admin(AdminMessage::BeginRepositoryDownload(RepositoryDownload {
            plugin_id: plugin_id.clone(),
            method: method.clone(),
            payload: payload.clone(),
            repository_id,
            progress: progress.clone(),
            parent_path: parent_path.clone(),
        })),
        FilePluginDispatch::CreatePlaylist(playlist) => admin(AdminMessage::CreateSourcePlaylist {
            playlist: playlist.clone(),
            repository_id,
        }),
    };
    MenuEntry::new(&action.value.replace('/', "-"), action.label.clone(), None)
        .disabled(action.unavailable.is_some())
        .message(message)
}

/// 「缩略图」分组的子项：选文件、从剪贴板、取消自定义（只有自定义过才可点）、刷新。
fn thumbnail_entries(row: &FileRow, repo_id: Option<String>) -> Vec<MenuEntry> {
    let path = row.path.clone();
    let kind = row.kind.clone();
    let custom = |build: fn(String, String, String) -> InputMessage| -> MenuAction {
        match repo_id.clone() {
            Some(repo_id) => input(build(repo_id, path.clone(), kind.clone())),
            None => {
                eprintln!("Nana 自定义缩略图缺少仓库");
                files(FilesMessage::NoteError("自定义缩略图缺少仓库。".into()))
            }
        }
    };
    vec![
        MenuEntry::new(
            "thumbnail-custom-file",
            "自定义缩略图（选择文件）",
            Some(PHOTO_PLUS),
        )
        .message(custom(|repo_id, path, kind| {
            InputMessage::BeginThumbnailFile {
                repo_id,
                path,
                kind,
            }
        })),
        MenuEntry::new(
            "thumbnail-custom-clipboard",
            "新增自定义缩略图（从剪贴板）",
            Some(CLIPBOARD),
        )
        .message(custom(|repo_id, path, kind| InputMessage::PasteThumbnail {
            repo_id,
            path,
            kind,
        })),
        MenuEntry::new(
            "thumbnail-clear-custom",
            "取消自定义缩略图",
            Some(PHOTO_OFF),
        )
        .disabled(!row.thumbnail_custom)
        .message(custom(|repo_id, path, kind| InputMessage::ClearThumbnail {
            repo_id,
            path,
            kind,
        })),
        MenuEntry::new("thumbnail-refresh", "刷新缩略图", Some(REFRESH))
            .message(files(FilesMessage::RefreshThumbnail(row.path.clone()))),
    ]
}

#[cfg(test)]
mod tests;
