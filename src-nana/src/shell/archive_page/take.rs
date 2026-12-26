//! 把包里的东西取出来：放进资源库的文件夹，拖到左边的文件夹，或者交给别的程序。
//!
//! 取的是选中的那几个；没选时，正在看的那一个；都没有时整个包。放在哪默认是包所在的文件夹，整个包另建一个和包
//! 同名的文件夹，免得散在外面。改过放在哪以后，看着这个包的时候一直用改过的。

use nana_ui::icons_tabler::UPLOAD;
use nana_ui::runtime::view::fields::{self, HiddenWhenEmpty};
use nana_ui::runtime::view::{AnyView, IntoView, Signal, signal, widget};
use nana_ui::runtime::{Activate, AlignSpec, Button, LengthSpec, SemanticColorRole, Text};
use nana_ui_core::{ButtonKind, ControlSize, SpacingStep, TextWeight};

use super::super::files::{FileContext, FileDialog, queue_snapshot_after_file_change};
use super::super::files_view::{self, style};
use super::super::status::FailureSource;
use super::super::{ShellMessage, ShellViewModel};
use super::{ArchiveEffect, ArchiveMessage, Taken, archive_message, inside, locked, place};
use crate::backend::services::repository::ArchiveExtractResponse;

/// 要取的是哪些。
enum Chosen {
    /// 整个包。
    All,
    /// 资源库里的路径，带着包的那一段。
    Some(Vec<String>),
}

fn chosen(model: &ShellViewModel) -> Chosen {
    if files_view::previewing(model) {
        let path = model.inspect.open_path().unwrap_or_default();
        return Chosen::Some(vec![path.to_string()]);
    }
    let selected = model.files.selected_paths();
    if selected.is_empty() {
        Chosen::All
    } else {
        Chosen::Some(selected.to_vec())
    }
}

/// 能不能往资源库里放。
fn writable(model: &ShellViewModel) -> bool {
    model.workspace.active_repository().is_some_and(|item| {
        super::super::files::repository_is_writable(&item.status, &item.capabilities)
    })
}

/// 看着一个打开了的包，资源库又能写。
fn allowed(model: &ShellViewModel) -> bool {
    inside(model).is_some() && !locked(model) && writable(model)
}

/// 现在能不能取：上一次取完了才能再取。
pub(in crate::shell) fn can_take(model: &ShellViewModel) -> bool {
    allowed(model) && model.archives.taking.is_none()
}

/// 放在哪个文件夹，在资源库里的路径。
fn target(model: &ShellViewModel, chosen: &Chosen) -> String {
    if let Some(target) = &model.archives.target {
        return target.clone();
    }
    let archive = &model.archives.at;
    let folder = place::folder(place::outer(archive));
    match chosen {
        Chosen::Some(_) => folder.to_string(),
        Chosen::All if folder.is_empty() => place::archive_name(archive).to_string(),
        Chosen::All => format!("{folder}/{}", place::archive_name(archive)),
    }
}

/// 文件夹在界面上怎么写。
pub(in crate::shell) fn place_text(folder: &str) -> String {
    if folder.is_empty() {
        "全部".into()
    } else {
        folder.replace('/', " / ")
    }
}

/// 取出选中的或正在看的，什么都没选时取出整个包。
pub(super) fn take(model: &mut ShellViewModel) {
    let picked = chosen(model);
    let folder = target(model, &picked);
    match picked {
        Chosen::All => start(model, Vec::new(), folder),
        Chosen::Some(paths) => take_to(model, &paths, folder),
    }
}

/// 把这几个取出来放进资源库的 `folder`。
pub(in crate::shell) fn take_to(model: &mut ShellViewModel, paths: &[String], folder: String) {
    let prefix = format!("{}//", model.archives.at);
    let entries = paths
        .iter()
        .filter_map(|path| path.strip_prefix(&prefix))
        .filter(|entry| !entry.is_empty())
        .map(str::to_string)
        .collect::<Vec<_>>();
    if entries.len() != paths.len() {
        eprintln!("Nana 有的东西不在正在看的压缩包里，不取：{prefix}");
    }
    if !entries.is_empty() {
        start(model, entries, folder);
    }
}

fn start(model: &mut ShellViewModel, entries: Vec<String>, target: String) {
    if !can_take(model) {
        eprintln!("Nana 现在不能从压缩包里取东西");
        return;
    }
    if place::is_inside(&target) {
        eprintln!("Nana 不能取到压缩包里：{target}");
        return;
    }
    let Some(repo_id) = model.workspace.active_repo_id.clone() else {
        eprintln!("Nana 从压缩包里取东西时没有资源库");
        return;
    };
    let state = &mut model.archives;
    if state.at.is_empty() {
        eprintln!("Nana 没有打开的压缩包，取不了东西");
        return;
    }
    state.taking = Some(state.at.clone());
    state.taken = None;
    state.effects.push(ArchiveEffect::Take {
        repo_id,
        archive_path: state.at.clone(),
        entries,
        target,
    });
}

/// 问放在哪。
pub(super) fn choose_place(model: &mut ShellViewModel) {
    let folder = target(model, &chosen(model));
    model.files.target_draft = folder;
    model.files.dialog = FileDialog::TakeTo;
}

/// 取完了：侧栏的文件夹和数目重读，写出放进了哪里，没取成的写原因。
pub(super) fn taken(
    model: &mut ShellViewModel,
    repo_id: &str,
    archive_path: &str,
    result: Result<ArchiveExtractResponse, String>,
) {
    let state = &mut model.archives;
    if state.taking.as_deref() == Some(archive_path) {
        state.taking = None;
    }
    if model.workspace.active_repo_id.as_deref() != Some(repo_id) {
        eprintln!("Nana 从压缩包取完时已经换了资源库：{repo_id}");
        return;
    }
    let done = match result {
        Ok(response) => {
            for failed in &response.failed {
                eprintln!("Nana 没能取出 {}：{}", failed.path, failed.reason);
            }
            if !response.paths.is_empty() {
                model.sidebar.reload_folder_tree(repo_id);
                queue_snapshot_after_file_change(model, false);
            }
            let trouble = response.failed.first().map(|first| {
                let name = place::leaf(&first.path);
                match response.failed.len() {
                    1 => format!("{name} 没取出来：{}", first.reason),
                    many => format!("{many} 个没取出来，{name}：{}", first.reason),
                }
            });
            Taken {
                folder: response.target_path,
                count: response.paths.len(),
                trouble: trouble.unwrap_or_default(),
            }
        }
        Err(error) => {
            eprintln!("Nana 从压缩包取东西失败 {archive_path}：{error}");
            Taken {
                folder: String::new(),
                count: 0,
                trouble: format!("没取出来：{error}"),
            }
        }
    };
    if model.archives.at == archive_path {
        model.archives.taken = Some(done);
    } else if !done.trouble.is_empty() {
        // 已经不在看这个包了，没取成的写在状态区。
        model.status.fail(FailureSource::Host, done.trouble);
    }
}

/// 打开放进去的那个文件夹。
pub(super) fn show_taken(model: &mut ShellViewModel) {
    if let Some(folder) = model
        .archives
        .taken
        .as_ref()
        .map(|taken| taken.folder.clone())
    {
        model.apply_open_folder(folder);
    }
}

/// 交给别的程序打开（`drag` 时拖出去）：先请后端取到临时目录。
pub(in crate::shell) fn hand_out(model: &mut ShellViewModel, paths: Vec<String>, drag: bool) {
    let Some(repo_id) = model.workspace.active_repo_id.clone() else {
        eprintln!("Nana 交给别的程序时没有资源库");
        return;
    };
    model.archives.effects.push(ArchiveEffect::HandOut {
        repo_id,
        paths,
        drag,
    });
}

pub(super) fn ready(model: &mut ShellViewModel, drag: bool, result: Result<Vec<String>, String>) {
    match result {
        Ok(files) if drag => model.input.drag_out(files),
        Ok(files) => {
            for file in files {
                model.input.remember_external(&file, false);
            }
        }
        Err(error) => {
            eprintln!("Nana 没能把压缩包里的文件交出去：{error}");
            model.status.fail(
                FailureSource::Host,
                format!("没能从压缩包里取出来：{error}"),
            );
        }
    }
}

/// 右栏里取出来的那一段。
#[derive(Clone, Debug, Default, PartialEq)]
struct TakeView {
    shown: bool,
    label: &'static str,
    busy: bool,
    place: String,
    /// 按钮下面的说明。
    note: String,
    /// 刚放进了哪里。
    done: String,
    trouble: String,
}

impl TakeView {
    fn project(model: &ShellViewModel) -> Self {
        if !allowed(model) {
            return Self::default();
        }
        let picked = chosen(model);
        let state = &model.archives;
        let busy = state.taking.is_some();
        let label = match (&picked, busy) {
            (_, true) => "正在取出来",
            (Chosen::All, false) => "全部取出来",
            (Chosen::Some(_), false) => "取出来",
        };
        let note = match &picked {
            Chosen::All => String::new(),
            Chosen::Some(paths) if paths.len() > 1 => format!(
                "取出来的是单独一份，会记着来自{}。包本身不变。也能直接拖到左边的文件夹，或者拖进别的软件。",
                place::archive_name(&state.at)
            ),
            Chosen::Some(_) => "还在包里，所以不能打标签和评分。取出来以后就是普通素材。".into(),
        };
        let taken = state.taken.as_ref();
        Self {
            shown: true,
            label,
            busy,
            place: place_text(&target(model, &picked)),
            note,
            done: taken
                .filter(|taken| taken.count > 0)
                .map(|taken| place_text(&taken.folder))
                .unwrap_or_default(),
            trouble: taken.map(|taken| taken.trouble.clone()).unwrap_or_default(),
        }
    }
}

/// 取出来那一段的常驻信号。
#[derive(Clone, Copy)]
pub(in crate::shell) struct TakeSignals(Signal<TakeView>);

impl TakeSignals {
    pub(in crate::shell) fn new(model: &ShellViewModel) -> Self {
        Self(signal(TakeView::project(model)))
    }

    pub(in crate::shell) fn write(&self, model: &ShellViewModel) {
        self.0.try_set_if_changed(TakeView::project(model));
    }
}

/// 「取出来」、放在哪、说明和结果。不在包里时不占位。
pub(in crate::shell) fn take_section(signals: TakeSignals) -> AnyView {
    let view = signals.0;
    let read = move |pick: fn(&TakeView) -> &String| move || view.with(|view| pick(view).clone());
    let mut button = Button::new("取出来")
        .kind(ButtonKind::Primary)
        .size(ControlSize::Large)
        .icon(UPLOAD);
    crate::theme_map::control_weight(
        std::sync::Arc::make_mut(&mut button.style.layout),
        TextWeight::Semibold,
    );
    let take = widget(button)
        .prop::<String, fields::button::label>(move || view.with(|view| view.label.to_string()))
        .prop::<bool, fields::button::disabled>(move || view.with(|view| view.busy))
        .key("archive-take")
        .on_cx(|_, _: &Activate, cx| {
            cx.dispatch_program_all(archive_message(ArchiveMessage::Take));
        });
    let word =
        |key: &'static str, label: fn(&TakeView) -> &String, message: fn() -> ShellMessage| {
            widget(style::word_button(""))
                .prop::<String, fields::button::label>(read(label))
                .key(key)
                .on_cx(move |_, _: &Activate, cx| cx.dispatch_program_all(message()))
        };
    let line = || {
        widget(
            style::row(SpacingStep::Xs)
                .align(AlignSpec::Center)
                .wrap(true)
                .width(LengthSpec::Fill)
                .min_width(LengthSpec::Px(0.0)),
        )
    };
    let place = line().children((
        widget(small("放在")),
        word(
            "archive-take-place",
            |view| &view.place,
            || archive_message(ArchiveMessage::ChoosePlace),
        ),
    ));
    let done = line()
        .visible(move || view.with(|view| !view.done.is_empty()))
        .children((
            widget(small("已经放进")),
            word(
                "archive-taken",
                |view| &view.done,
                || archive_message(ArchiveMessage::ShowTaken),
            ),
        ));
    let mut trouble = style::wrapping(small(""));
    trouble
        .style
        .set_foreground(Some(SemanticColorRole::Danger));
    widget(
        style::column(SpacingStep::Md)
            .align(AlignSpec::Start)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0)),
    )
    .visible(move || view.with(|view| view.shown))
    .children((
        take,
        place,
        done,
        widget(trouble)
            .prop::<String, HiddenWhenEmpty<fields::text::value>>(read(|view| &view.trouble))
            .key("archive-take-trouble"),
        widget(style::wrapping(small("")))
            .prop::<String, HiddenWhenEmpty<fields::text::value>>(read(|view| &view.note))
            .key("archive-take-note"),
    ))
    .key("archive-take-section")
    .into_any()
}

/// 右栏里 13px 的弱化字。
fn small(text: &str) -> Text {
    style::text(
        text,
        13.0,
        TextWeight::Regular,
        SemanticColorRole::Muted,
        13.0 * style::LINE_BODY,
    )
}

/// 改放在哪：对话框里写好了路径。
pub(in crate::shell) fn set_place(model: &mut ShellViewModel) {
    let folder = super::super::files::normalize_path(&model.files.target_draft);
    if place::is_inside(&folder) {
        eprintln!("Nana 不能取到压缩包里：{folder}");
        return;
    }
    model.archives.target = Some(folder);
    let ctx = FileContext::from_model(model);
    model
        .files
        .reduce(&ctx, super::super::files::FilesMessage::CloseDialog);
}
