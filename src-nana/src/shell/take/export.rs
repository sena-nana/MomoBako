//! 导出：转成什么、改多大、放到哪、叫什么，写成一句话，词点开就改。
//!
//! 选了几项时在详情里，右键、快捷键和整库导出在对话框里，说的是同一句话。选项存在应用设置里，下次还是这样。
//! 同时只有一次导出；关掉对话框不影响正在导的。

use super::super::ShellViewModel;
use super::super::admin;
use super::super::files::FileContext;
use super::{OnlineLookup, Scope, TakeEffect, cancelled, items, picks};
use crate::backend::services::repository::{
    TakeConvert, TakeItem, TakeNaming, TakeRequest, TakeResponse, TakeTarget,
};
use crate::settings::ExportChoices;
use crate::shell::input::TakeDialog;

#[derive(Clone, Debug)]
pub enum ExportMessage {
    /// 导出选中的，在对话框里。
    OpenSelected,
    /// 导出整个资源库。
    OpenLibrary,
    Close,
    /// 存成什么格式，插件的格式带着插件编号。都没有是照原来的。
    Format {
        format: Option<String>,
        plugin_id: Option<String>,
    },
    MaxEdge(Option<u32>),
    Quality(u8),
    Naming(TakeNaming),
    Metadata(bool),
    ChooseFolder,
    ChooseArchive,
    /// 系统对话框选好了，没选时为空。
    Placed {
        path: Option<String>,
        archive: bool,
    },
    Run,
    Cancel,
    Finished {
        ticket: u64,
        result: Result<TakeResponse, String>,
    },
    /// 在文件管理器里看导出来的。
    ShowOutput,
}

/// 正在导的这一次。
#[derive(Clone, Debug)]
pub(super) struct Running {
    ticket: u64,
    pub(super) scope: Scope,
    pub(super) cancelling: bool,
    /// 打包成 ZIP 时要存的位置。
    archive: Option<String>,
}

impl Running {
    pub(super) fn task_id(&self) -> String {
        super::task_id(self.ticket)
    }
}

/// 上一次导完的结果，对着同一批东西时才显示。
#[derive(Clone, Debug)]
pub(super) struct Done {
    pub(super) scope: Scope,
    pub(super) archive: Option<String>,
    pub(super) result: Result<TakeResponse, String>,
}

#[derive(Clone, Debug, Default)]
pub struct ExportState {
    /// 对话框开着时要导的是哪些。
    pub(in crate::shell) dialog: Option<Scope>,
    pub(super) running: Option<Running>,
    pub(super) done: Option<Done>,
    /// 点导出时还没有去处：选好就接着导。
    run_after_place: bool,
}

/// 那张卡片说的是哪些：对话框里的，或者详情里选中的几项、几组。
pub(super) fn scope(model: &ShellViewModel) -> Option<Scope> {
    if let Some(scope) = &model.take.export.dialog {
        return Some(scope.clone());
    }
    shows_card(model).then(|| Scope::chosen(model))
}

/// 选了几项，或者选了封面视图里的组时，详情里有那张卡片。
pub(super) fn shows_card(model: &ShellViewModel) -> bool {
    !FileContext::from_model(model).trash
        && !super::super::files_view::previewing(model)
        && (model.library_views.chosen_groups().is_some() || model.files.selected_paths().len() > 1)
}

pub(super) fn reduce(model: &mut ShellViewModel, message: ExportMessage) {
    match message {
        ExportMessage::OpenSelected => {
            if super::can_take(model) {
                open(model, Scope::chosen(model));
            } else {
                eprintln!("Nana 现在没有可以导出的东西");
            }
        }
        ExportMessage::OpenLibrary => open(model, Scope::library()),
        ExportMessage::Close => close(model),
        ExportMessage::Format { format, plugin_id } => choose(model, |choices| {
            choices.format = format;
            choices.plugin_id = plugin_id;
        }),
        ExportMessage::MaxEdge(edge) => choose(model, |choices| choices.max_edge = edge),
        ExportMessage::Quality(quality) => choose(model, |choices| choices.quality = quality),
        ExportMessage::Naming(naming) => choose(model, |choices| choices.naming = naming),
        ExportMessage::Metadata(with) => choose(model, |choices| choices.metadata = with),
        ExportMessage::ChooseFolder => model.input.queue_take_dialog(TakeDialog::Folder),
        ExportMessage::ChooseArchive => {
            let name = archive_name(model);
            model.input.queue_take_dialog(TakeDialog::Archive { name });
        }
        ExportMessage::Placed { path, archive } => placed(model, path, archive),
        ExportMessage::Run => run(model),
        ExportMessage::Cancel => match &mut model.take.export.running {
            Some(running) if !running.cancelling => {
                running.cancelling = true;
                let ticket = running.ticket;
                model.take.effects.push(TakeEffect::Cancel { ticket });
            }
            _ => eprintln!("Nana 没有可以取消的导出"),
        },
        ExportMessage::Finished { ticket, result } => finish(model, ticket, result),
        ExportMessage::ShowOutput => {
            let done = model.take.export.done.as_ref();
            let output = done.and_then(|done| done.result.as_ref().ok()?.output.clone());
            match output {
                // 文件夹打开看里面，压缩包在它的文件夹里选中。
                Some(output) => {
                    let archive = std::path::Path::new(&output).is_file();
                    model.input.remember_external(&output, archive);
                }
                None => eprintln!("Nana 还没有导出过东西"),
            }
        }
    }
}

fn open(model: &mut ShellViewModel, scope: Scope) {
    if model.workspace.active_repo_id.is_none() {
        eprintln!("Nana 导出时没有资源库");
        return;
    }
    model.take.export.done = None;
    model.take.export.dialog = Some(scope);
}

/// 关掉对话框。正在导的接着导。
pub(in crate::shell) fn close(model: &mut ShellViewModel) {
    model.take.export.dialog = None;
    model.take.export.run_after_place = false;
}

fn choose(model: &mut ShellViewModel, change: impl FnOnce(&mut ExportChoices)) {
    let before = model.settings.export.clone();
    change(&mut model.settings.export);
    if model.settings.export != before {
        admin::settings_changed(model);
    }
}

/// 压缩包默认叫什么：整库用资源库的名字，一项或一组用它的名字。
fn archive_name(model: &ShellViewModel) -> String {
    let name = match scope(model) {
        Some(Scope::Groups(groups)) => model.library_views.name_of(&groups),
        Some(scope) if scope.is_library() => model
            .workspace
            .active_repository()
            .map_or_else(|| "资源库".to_string(), |item| item.name.clone()),
        Some(Scope::Paths(paths)) if paths.len() > 1 => format!("{} 项素材", paths.len()),
        Some(Scope::Paths(paths)) => picks(model, &paths)
            .first()
            .map_or_else(|| "素材".to_string(), |pick| pick.name.clone()),
        None => "素材".to_string(),
    };
    format!("{name}.zip")
}

fn placed(model: &mut ShellViewModel, path: Option<String>, archive: bool) {
    let run_next = std::mem::take(&mut model.take.export.run_after_place);
    let Some(mut path) = path else {
        eprintln!("Nana 没有选导出到哪");
        return;
    };
    if archive && !path.to_lowercase().ends_with(".zip") {
        path.push_str(".zip");
    }
    choose(model, |choices| {
        choices.place = Some(path);
        choices.archive = archive;
    });
    if run_next {
        run(model);
    }
}

/// 选的格式现在还有没有：插件停了就退回照原来的格式。
pub(super) fn convert(model: &ShellViewModel) -> Option<TakeConvert> {
    let choices = &model.settings.export;
    let format = super::export_view::chosen_format(model);
    if format.id.is_none() && choices.max_edge.is_none() {
        return None;
    }
    // 藏着的画质不起作用：照原来的格式时没有地方看、也没有地方改它。
    let quality = format.quality.then_some(choices.quality);
    Some(TakeConvert {
        format: format.id,
        plugin_id: format.plugin_id,
        max_edge: choices.max_edge,
        quality,
    })
}

fn run(model: &mut ShellViewModel) {
    if model.take.export.running.is_some() {
        eprintln!("Nana 上一次导出还没完");
        return;
    }
    let Some(scope) = scope(model).filter(|scope| !scope.is_empty()) else {
        eprintln!("Nana 没有要导出的东西");
        return;
    };
    let Some(repo_id) = model.workspace.active_repo_id.clone() else {
        eprintln!("Nana 导出时没有资源库");
        return;
    };
    let choices = model.settings.export.clone();
    let Some(path) = choices.place.clone() else {
        model.take.export.run_after_place = true;
        model.input.queue_take_dialog(TakeDialog::Folder);
        return;
    };
    let mut online = None;
    let (items, groups) = match &scope {
        Scope::Groups(groups) => (Vec::new(), Some((**groups).clone())),
        scope if scope.is_library() => {
            let whole = TakeItem {
                path: String::new(),
                download: None,
                asset_id: None,
            };
            (vec![whole], None)
        }
        Scope::Paths(paths) => {
            let picks = picks(model, paths);
            online = OnlineLookup::of(model, &picks);
            (items(&picks), None)
        }
    };
    let (naming, metadata) = (choices.naming, choices.metadata);
    let archive = choices.archive.then(|| path.clone());
    let target = if choices.archive {
        TakeTarget::Archive {
            path,
            naming,
            metadata,
        }
    } else {
        TakeTarget::Folder {
            path,
            naming,
            metadata,
        }
    };
    let request = TakeRequest {
        repo_id,
        items,
        groups,
        urgent: false,
        convert: convert(model),
        picture: false,
        target,
    };
    let ticket = model.take.ticket();
    let state = &mut model.take.export;
    state.done = None;
    state.running = Some(Running {
        ticket,
        scope,
        cancelling: false,
        archive,
    });
    model.take.effects.push(TakeEffect::Export {
        ticket,
        request,
        online,
    });
}

fn finish(model: &mut ShellViewModel, ticket: u64, result: Result<TakeResponse, String>) {
    let state = &mut model.take.export;
    if state.running.as_ref().map(|running| running.ticket) != Some(ticket) {
        eprintln!("Nana 收到不认识的导出结果：{ticket}");
        return;
    }
    let Some(running) = state.running.take() else {
        return;
    };
    let result = match result {
        Err(error) if cancelled(&error) => Err(match running.archive {
            Some(_) => "取消了，没写完的压缩包已经删掉",
            None => "取消了，已经写好的留着",
        }
        .to_string()),
        Err(error) => Err(format!("没导出成：{error}")),
        done => done,
    };
    let trouble = match &result {
        Ok(response) => {
            // 后端已经逐个记过。
            for failed in response.failed.iter().take(super::export_view::MOST_LINES) {
                eprintln!("Nana 没能导出 {}：{}", failed.path, failed.reason);
            }
            (!response.failed.is_empty())
                .then(|| format!("有 {} 个没导出来", response.failed.len()))
        }
        Err(error) => {
            eprintln!("Nana 导出没有做完：{error}");
            Some(error.clone())
        }
    };
    model.take.export.done = Some(Done {
        scope: running.scope.clone(),
        archive: running.archive,
        result,
    });
    // 已经不在看那一批了，没成的写在状态区。
    if let Some(trouble) = trouble.filter(|_| scope(model).as_ref() != Some(&running.scope)) {
        let source = super::super::status::FailureSource::Host;
        model.status.warn(source, trouble);
    }
}
