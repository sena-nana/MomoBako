//! 导出那张卡片写什么：一句话里的几个词、按钮、大概多大、转不了的提醒、进度和结果。

use super::super::ShellViewModel;
use super::super::inspect_library::format_original_size;
use super::super::media_formats;
use super::export::{Done, shows_card};
use super::overview::ScopeKey;
use super::picks::descriptions;
use super::{Pick, Scope, estimate, leaf, task_id};
use crate::backend::services::repository::{
    ChosenGroups, TakeNaming, TakeResponse, export_formats,
};

/// 没导成的最多列几个，其余只写数目。
pub(super) const MOST_LINES: usize = 5;

/// 「存成」里的一项。
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub(in crate::shell) struct FormatChoice {
    /// 没有时照原来的格式。
    pub id: Option<String>,
    pub plugin_id: Option<String>,
    pub label: String,
    /// 问不问画质。
    pub quality: bool,
}

/// 正在导的进度。
#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::shell) struct ProgressView {
    pub text: String,
    pub percent: Option<f32>,
    pub cancelling: bool,
}

/// 这张卡片的投影。
#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::shell) struct ExportView {
    pub shown: bool,
    /// 「导出 3 项」。
    pub button: String,
    pub format: String,
    pub formats: Vec<FormatChoice>,
    pub max_edge: Option<u32>,
    pub quality: u8,
    /// 这种格式问不问画质。
    pub asks_quality: bool,
    pub place: String,
    pub archive: bool,
    pub naming: TakeNaming,
    /// 整库导出不编号。
    pub names: bool,
    /// 整库导出时说清楚它不能当备份。
    pub limits: String,
    pub metadata: bool,
    pub estimate: String,
    pub note: String,
    pub running: Option<ProgressView>,
    /// 上一次导完了怎么样。
    pub done: String,
    pub trouble: Vec<String>,
    /// 有导出来的东西可以看。
    pub output: bool,
}

/// 选中的合起来看，选的和设置没变时不重算。
#[derive(Debug)]
pub(super) struct Summary {
    scope: Scope,
    /// 「导出 3 项」。
    button: String,
    estimate: String,
    note: String,
}

impl Summary {
    fn of(model: &ShellViewModel, scope: Scope, format: &FormatChoice) -> Self {
        let (button, bytes, note) = match &scope {
            scope if scope.is_library() => ("导出整个资源库".into(), None, String::new()),
            Scope::Paths(paths) => {
                let (bytes, note) = described(model, paths, format);
                (format!("导出 {} 项", paths.len()), bytes, note)
            }
            Scope::Groups(groups) => counted(model, groups, format),
        };
        Self {
            scope,
            button,
            estimate: bytes.map_or_else(String::new, |bytes| {
                format!("约 {}", format_original_size(Some(bytes as f64)))
            }),
            note,
        }
    }
}

/// 列表里的这几项大概多大、有没有转不了的。
fn described(
    model: &ShellViewModel,
    paths: &[String],
    format: &FormatChoice,
) -> (Option<u64>, String) {
    let choices = &model.settings.export;
    let picks = descriptions(model, paths);
    let id = format.id.as_deref();
    let (max_edge, quality) = (choices.max_edge, choices.quality);
    // 有没读到内容的就不知道宽高，照后端数出来的估；还没数好时先不写。
    let resized = id.is_some() || max_edge.is_some();
    let bytes = if resized && picks.iter().any(|pick| pick.unread) {
        let counted = model.take.counted.of(paths);
        counted.and_then(|counted| estimate::shapes(&counted.shapes, id, max_edge, quality))
    } else {
        estimate::bytes(&picks, id, max_edge, quality)
    };
    (bytes, note(&picks, format, choices.max_edge.is_some()))
}

/// 整组的按后端数出来的写。还没问回来时按钮先写是哪几组。
fn counted(
    model: &ShellViewModel,
    groups: &ChosenGroups,
    format: &FormatChoice,
) -> (String, Option<u64>, String) {
    let Some(summary) = model.library_views.summary_of(groups) else {
        let name = model.library_views.name_of(groups);
        return (format!("导出 {name}"), None, String::new());
    };
    let choices = &model.settings.export;
    let (id, shapes) = (format.id.as_deref(), &summary.shapes);
    let bytes = estimate::shapes(shapes, id, choices.max_edge, choices.quality);
    let others = shapes
        .iter()
        .filter(|shape| !shape.folder && !media_formats::is_picture(&shape.extension));
    let note = match cannot(format, choices.max_edge.is_some()) {
        Some(cannot) => many_others(others.map(|shape| shape.files).sum(), &cannot),
        None => String::new(),
    };
    (format!("导出 {} 个文件", summary.files), bytes, note)
}

/// 能存成的格式：原来的、宿主自己写的、插件写的。
fn formats(model: &ShellViewModel) -> Vec<FormatChoice> {
    let host = |id: &str, label: &str, quality| FormatChoice {
        id: Some(id.into()),
        plugin_id: None,
        label: label.into(),
        quality,
    };
    let mut formats = vec![
        FormatChoice {
            label: "原来的格式".into(),
            ..FormatChoice::default()
        },
        host("jpeg", "JPEG", true),
        host("png", "PNG", false),
        host("webp", "WebP", false),
        host("bmp", "BMP", false),
    ];
    let written = export_formats(&model.admin.plugins);
    formats.extend(written.into_iter().map(|format| FormatChoice {
        id: Some(format.id),
        plugin_id: Some(format.plugin_id),
        label: format.label,
        quality: format.quality,
    }));
    formats
}

/// 上次选的格式。写它的插件停了或卸了，就照原来的格式。
pub(super) fn chosen_format(model: &ShellViewModel) -> FormatChoice {
    let choices = &model.settings.export;
    let mut formats = formats(model);
    let found = formats
        .iter()
        .position(|format| format.id == choices.format && format.plugin_id == choices.plugin_id);
    formats.swap_remove(found.unwrap_or(0))
}

impl ExportView {
    /// 详情里的那一张。对话框开着时详情里的不动。
    pub(in crate::shell) fn card(model: &ShellViewModel) -> Self {
        if model.take.export.dialog.is_some() {
            return Self::default();
        }
        if !shows_card(model) {
            return Self::default();
        }
        Self::of(model, super::chosen_key(model), || Scope::chosen(model))
    }

    /// 对话框里的那一张。
    pub(in crate::shell) fn dialog(model: &ShellViewModel) -> Option<Self> {
        let scope = model.take.export.dialog.as_ref()?;
        let key = ScopeKey::dialog(model, scope);
        Some(Self::of(model, key, || scope.clone()))
    }

    fn of(model: &ShellViewModel, key: ScopeKey<'_>, scope: impl FnOnce() -> Scope) -> Self {
        let choices = &model.settings.export;
        let format = chosen_format(model);
        let options = format!(
            "{format:?} {:?} {} {:?}",
            choices.max_edge,
            choices.quality,
            model.take.counted.stamp()
        );
        let summary = &model.take.summary;
        let summary = summary.get(key, options, || Summary::of(model, scope(), &format));
        let library = summary.scope.is_library();
        let state = &model.take.export;
        let done = state
            .done
            .as_ref()
            .filter(|done| done.scope == summary.scope && state.running.is_none());
        let (done_text, trouble) = done.map(outcome).unwrap_or_default();
        Self {
            shown: true,
            button: summary.button.clone(),
            note: summary.note.clone(),
            // 照原来的格式只改大小时，JPEG 也要重新压一遍，不过不拿它来问。
            asks_quality: format.quality,
            format: format.label,
            formats: formats(model),
            max_edge: choices.max_edge,
            quality: choices.quality,
            place: choices
                .place
                .as_deref()
                .map_or_else(|| "选个文件夹".into(), short_place),
            archive: choices.archive && choices.place.is_some(),
            naming: choices.naming,
            names: !library,
            limits: match (library, choices.metadata) {
                (false, _) => String::new(),
                (true, true) => "带上标签、评分、备注和来源，没有分组和历史，不能当备份用".into(),
                (true, false) => "只有文件，没有标签、分组和历史，不能当备份用".into(),
            },
            metadata: choices.metadata,
            estimate: summary.estimate.clone(),
            running: progress(model),
            done: done_text,
            trouble,
            output: done.is_some_and(|done| written(done).is_some()),
        }
    }
}

fn written(done: &Done) -> Option<&TakeResponse> {
    done.result
        .as_ref()
        .ok()
        .filter(|response| response.output.is_some() && !response.files.is_empty())
}

fn file_name(place: &str) -> &str {
    place.rsplit(['/', '\\']).next().unwrap_or(place)
}

/// 路径只写最后两段，太长读不完。
fn short_place(place: &str) -> String {
    let mark = if place.contains('\\') { '\\' } else { '/' };
    let parts = place
        .split(['\\', '/'])
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>();
    match parts.as_slice() {
        [] => place.to_string(),
        [one] => (*one).to_string(),
        [.., parent, last] => format!("{parent}{mark}{last}"),
    }
}

/// 不是图片的怎么了：转不成、改不了大小。都不用时没有。
fn cannot(format: &FormatChoice, resize: bool) -> Option<String> {
    match (&format.id, resize) {
        (Some(_), _) => Some(format!("转不成 {}", format.label)),
        (None, true) => Some("改不了大小".into()),
        (None, false) => None,
    }
}

/// 有几个不是图片。
fn many_others(count: usize, cannot: &str) -> String {
    match count {
        0 => String::new(),
        count => format!("有 {count} 个不是图片，{cannot}，会照原样复制过去"),
    }
}

/// 转不了格式的先说清楚：照原样复制过去。
fn note(picks: &[Pick], format: &FormatChoice, resize: bool) -> String {
    let Some(cannot) = cannot(format, resize) else {
        return String::new();
    };
    let others = picks
        .iter()
        .filter(|pick| !pick.folder && !pick.is_picture())
        .collect::<Vec<_>>();
    match others.as_slice() {
        [] => String::new(),
        [one] => {
            let kind = if media_formats::is_video(&one.extension) {
                "视频"
            } else if media_formats::is_sound(&one.extension) {
                "音频"
            } else {
                return format!("「{}」不是图片，{cannot}，会照原样复制过去", one.name);
            };
            format!("「{}」是{kind}，{cannot}，会照原样复制过去", one.name)
        }
        many => many_others(many.len(), &cannot),
    }
}

/// 导完以后的一句，和没导成的几行。
fn outcome(done: &Done) -> (String, Vec<String>) {
    let response = match &done.result {
        Ok(response) => response,
        Err(error) => return (String::new(), vec![error.clone()]),
    };
    let mut text = match response.files.len() {
        0 => String::new(),
        count => format!(
            "导出了 {count} 个，{}",
            format_original_size(Some(response.bytes as f64))
        ),
    };
    if let Some((wanted, made)) = done
        .archive
        .as_deref()
        .zip(response.output.as_deref())
        .map(|(wanted, made)| (file_name(wanted), file_name(made)))
        .filter(|(wanted, made)| wanted != made)
    {
        text.push_str(&format!("。原来的「{wanted}」没动，这次存成「{made}」"));
    }
    // 动图只留第一帧这一类，说一句就够了。
    let noted = response
        .files
        .iter()
        .filter_map(|file| Some((leaf(&file.source), file.note.as_deref()?)))
        .collect::<Vec<_>>();
    match noted.as_slice() {
        [] => {}
        [(name, said)] => text.push_str(&format!("。「{name}」{said}")),
        [(name, said), ..] => {
            text.push_str(&format!("。{} 个有变化，「{name}」{said}", noted.len()));
        }
    }
    let failed = &response.failed;
    let mut trouble = failed
        .iter()
        .take(MOST_LINES)
        .map(|failed| format!("「{}」没导出来：{}", leaf(&failed.path), failed.reason))
        .collect::<Vec<_>>();
    if failed.len() > MOST_LINES {
        trouble.push(format!("还有 {} 个没导出来", failed.len() - MOST_LINES));
    }
    (text, trouble)
}

/// 正在导的进度，从任务快照里取。
fn progress(model: &ShellViewModel) -> Option<ProgressView> {
    let running = model.take.export.running.as_ref()?;
    let task = task(model, &running.task_id());
    let text = if running.cancelling {
        "正在取消".into()
    } else {
        task_text("正在导出", task)
    };
    Some(ProgressView {
        text,
        percent: task.and_then(|task| task.percent),
        cancelling: running.cancelling,
    })
}

type Task = crate::backend::services::repository::TaskProgressSnapshot;

/// 这一次的任务。按编号认，上一次的快照还留着也不会看错。
fn task<'a>(model: &'a ShellViewModel, id: &str) -> Option<&'a Task> {
    model.task_progress.iter().find(|task| task.task_id == id)
}

/// 「正在导出 3/10，晨雾山谷.png」。
fn task_text(what: &str, task: Option<&Task>) -> String {
    let Some(task) = task else {
        return what.to_string();
    };
    let mut text = what.to_string();
    if let Some((current, total)) = task.current.zip(task.total).filter(|(_, total)| *total > 1) {
        text.push_str(&format!(" {}/{total}", (current + 1).min(total)));
    }
    if let Some(label) = task.label.as_deref().filter(|label| !label.is_empty()) {
        text.push_str(&format!("，{label}"));
    }
    text
}

/// 正在备要交出去的文件时写什么。没有在备、或者一下子就好用不着说的，为空。
pub(in crate::shell) fn preparing_text(model: &ShellViewModel) -> String {
    match shown_preparing(model) {
        Some((_, task)) if waits(task) => "前面还在备，轮到就开始".into(),
        Some((_, task)) => task_text("正在备文件", Some(task)),
        None => String::new(),
    }
}

/// 还排着队。
fn waits(task: &Task) -> bool {
    task.status == "queued"
}

/// 详情里说的是哪一次备文件：后点的先说。
pub(super) fn shown_preparing(model: &ShellViewModel) -> Option<(&super::Preparing, &Task)> {
    model.take.preparing.iter().rev().find_map(|work| {
        let task = task(model, &task_id(work.ticket))?;
        (task.phase.is_some() || waits(task)).then_some((work, task))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_show_their_last_two_parts() {
        assert_eq!(short_place("C:\\Users\\我\\桌面\\交付"), "桌面\\交付");
        assert_eq!(short_place("/home/a/b.zip"), "a/b.zip");
        assert_eq!(short_place("D:\\"), "D:");
    }

    #[test]
    fn what_cannot_be_converted_is_said_first() {
        let jpeg = FormatChoice {
            id: Some("jpeg".into()),
            label: "JPEG".into(),
            ..FormatChoice::default()
        };
        let pick = |name: &str, extension: &str| Pick {
            name: name.into(),
            extension: extension.into(),
            ..Pick::default()
        };
        let video = pick("晨雾山谷", "mp4");
        assert_eq!(
            note(&[video.clone(), pick("人物", "png")], &jpeg, false),
            "「晨雾山谷」是视频，转不成 JPEG，会照原样复制过去"
        );
        assert_eq!(
            note(&[video.clone(), pick("说明", "txt")], &jpeg, false),
            "有 2 个不是图片，转不成 JPEG，会照原样复制过去"
        );
        assert_eq!(note(&[video], &FormatChoice::default(), false), "");
    }
}
