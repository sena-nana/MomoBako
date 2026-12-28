//! 库类型视图的消息归约。

use super::super::ShellViewModel;
use super::super::files::{FileContext, FileRow};
use super::super::player::PlayerMessage;
use super::super::{ShellMessage, files_view};
use super::*;

/// 归约一条视图消息。播放交给播放器，作为后续消息返回。
pub(in crate::shell) fn reduce(
    model: &mut ShellViewModel,
    message: LibraryViewMessage,
) -> Option<ShellMessage> {
    match message {
        LibraryViewMessage::SelectView(view) => select_view(model, view),
        LibraryViewMessage::SelectGroup(group_id) => {
            let mode = model.input.modifiers.selection_mode();
            model.library_views.choose(&group_id, mode);
        }
        LibraryViewMessage::MoveToGroup { group_id, extend } => {
            let mode = match extend {
                true => SelectionMode::Range,
                false => SelectionMode::Replace,
            };
            model.library_views.choose(&group_id, mode);
        }
        LibraryViewMessage::SelectAllGroups => model.library_views.choose_all(),
        LibraryViewMessage::ClearGroups => model.library_views.choose_none(),
        LibraryViewMessage::Summarized { generation, result } => {
            model.library_views.summarized(generation, result);
        }
        LibraryViewMessage::OpenGroup {
            group_id,
            select_all,
        } => open_group(model, &group_id, select_all),
        LibraryViewMessage::CloseGroup => close_group(model),
        LibraryViewMessage::PlayGroup(group_id) => model
            .library_views
            .request_group(&group_id, EntriesFor::Play),
        LibraryViewMessage::Retry => {
            let shown = model.files.category_rows.len();
            reload(&mut model.library_views, shown);
        }
        LibraryViewMessage::Recognized { generation, result } => {
            recognized(model, generation, result)
        }
        LibraryViewMessage::GroupsLoaded { generation, result } => {
            groups_loaded(model, generation, result)
        }
        LibraryViewMessage::EntriesLoaded {
            generation,
            purpose,
            result,
        } => return entries_loaded(model, generation, purpose, result),
    }
    None
}

/// 换视图。再点一次正在看的视图时，从打开的组回到全部组。
fn select_view(model: &mut ShellViewModel, view: Option<String>) {
    let views = &mut model.library_views;
    if views.active == view {
        close_group(model);
        return;
    }
    let known = view
        .as_ref()
        .is_none_or(|id| views.tabs().iter().any(|(tab, _)| tab == id));
    if !known {
        eprintln!("Nana 这个文件夹没有视图：{view:?}");
        return;
    }
    views.active = view;
    views.sort = None;
    views.clear_content();
    views.loading = views.active.is_some();
    views.request_content(0);
    model.files.clear_library_rows();
    model.files.clear_selection();
}

fn open_group(model: &mut ShellViewModel, group_id: &str, select_all: bool) {
    let views = &mut model.library_views;
    let Some(group) = views
        .groups
        .iter()
        .find(|group| group.group_id == group_id)
        .cloned()
    else {
        eprintln!("Nana 视图里没有这一组：{group_id}");
        return;
    };
    views.choose_opened(group_id);
    views.opened = Some(group);
    views.select_all = select_all;
    views.blocked = false;
    views.loading = true;
    views.request_content(0);
    model.files.clear_library_rows();
    model.files.clear_selection();
}

/// 从一组回到全部组。组还在手上，封面立刻画回来，同时在后台重读一次。
fn close_group(model: &mut ShellViewModel) {
    let views = &mut model.library_views;
    if views.opened.take().is_none() {
        return;
    }
    views.select_all = false;
    views.loading = false;
    views.blocked = false;
    views.request_content(0);
    if let Some(group_id) = views.chosen.primary.clone() {
        views.request_tracks(&group_id);
    }
    show_covers(model);
}

fn recognized(model: &mut ShellViewModel, generation: u64, result: Result<FacetResponse, String>) {
    let plugins = enabled_plugins(model);
    let views = &mut model.library_views;
    if generation != views.kind_generation {
        return;
    }
    match result {
        Ok(response) => {
            views.facets = response.facets;
            views.plugins = plugins;
            apply_kind(model);
        }
        Err(error) => {
            // 统计不出来只是没有视图标签，文件列表照常用。
            eprintln!("Nana 认不出文件夹的资源库类型：{error}");
            views.recognizing = false;
            views.kind = None;
            views.active = None;
            views.clear_content();
            model.files.clear_library_rows();
        }
    }
}

fn groups_loaded(
    model: &mut ShellViewModel,
    generation: u64,
    result: Result<GroupResponse, String>,
) {
    let views = &mut model.library_views;
    if generation != views.generation {
        return;
    }
    let response = match result {
        Ok(response) => response,
        Err(error) => return failed(views, "分组", error),
    };
    views.groups = response.groups;
    views.total = response.total;
    views.missing = response.missing;
    let cards = views
        .view()
        .is_some_and(|view| view.layout == ViewLayout::Cards);
    if !cards {
        return;
    }
    views.loading = false;
    views.reread_chosen();
    show_covers(model);
}

fn entries_loaded(
    model: &mut ShellViewModel,
    generation: u64,
    purpose: EntriesFor,
    result: Result<FileBrowserSnapshot, String>,
) -> Option<ShellMessage> {
    let views = &mut model.library_views;
    let current = if purpose == EntriesFor::Play {
        views.play_generation
    } else {
        views.generation
    };
    if generation != current {
        return None;
    }
    let snapshot = match (result, &purpose) {
        (Ok(snapshot), _) => snapshot,
        (Err(error), EntriesFor::Rows { .. }) => {
            views.select_all = false;
            failed(views, "文件", error);
            return None;
        }
        (Err(error), _) => {
            eprintln!("Nana 读取视图里的文件失败：{error}");
            if purpose == EntriesFor::Play {
                model.status.fail(
                    super::super::status::FailureSource::Playlist,
                    format!("读不出要播放的文件：{error}"),
                );
            }
            return None;
        }
    };
    let rows = snapshot
        .entries
        .iter()
        .map(FileRow::from_entry)
        .collect::<Vec<_>>();
    match purpose {
        EntriesFor::Tracks(group_id) => {
            // 连着选两组时，先选的那组可能后回来。
            if views.chosen.primary.as_ref() == Some(&group_id) {
                views.tracks = Tracks { group_id, rows };
            }
            None
        }
        EntriesFor::Play if model.workspace.active_repo_id.as_ref() != Some(&snapshot.repo_id) => {
            eprintln!("Nana 要播放的文件读回来时已经换了资源库，不播放");
            None
        }
        EntriesFor::Play => Some(ShellMessage::Player(PlayerMessage::PlayFiles {
            repo_id: snapshot.repo_id,
            rows,
        })),
        EntriesFor::Rows { append } => {
            let read = rows.len();
            // 打开着的一组改了名或者删光了，回到全部组。
            if views.opened.is_some() && snapshot.total_entries == 0 {
                close_group(model);
                return None;
            }
            views.loading = false;
            views.rows_total = snapshot.total_entries;
            model.files.replace_library_rows(rows, append);
            let shown = model.files.category_rows.len();
            // 读到空页说明总数和内容对不上（中途删过文件），到此为止，不再追。
            if read > 0 && shown < snapshot.total_entries {
                model.library_views.request_rows(shown, NEXT_PAGE, true);
                return None;
            }
            model.files.prune_library_selection();
            if std::mem::take(&mut model.library_views.select_all) {
                settle(model);
                let ctx = FileContext::from_model(model);
                model.files.select_all(&ctx);
            }
            None
        }
    }
}

/// 手上有内容时留着，只记下错误；第一次就没读出来才换成错误画面。
fn failed(views: &mut LibraryViewsState, what: &str, error: String) {
    eprintln!("Nana 读取视图的{what}失败：{error}");
    views.blocked |= std::mem::take(&mut views.loading);
    views.error = error;
}

/// 封面卡片的缩略图也走文件行：每组一行代表文件，顺序和组一样，生成和解码沿用文件列表的队列。画着封面时文件看不见，
/// 也就不选着文件。
fn show_covers(model: &mut ShellViewModel) {
    let covers = model
        .library_views
        .groups
        .iter()
        .map(files_view::cover_row)
        .collect();
    model.files.replace_library_rows(covers, false);
    model.files.clear_selection();
}
