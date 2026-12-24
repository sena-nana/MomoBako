//! 压缩包列表、文件事实和文件列表上的 ASMR 摘要。
//!
//! 列表来自已经读出的压缩包条目。目录单击只选中，400 毫秒内再点同一目录才进入下一层，用的仍是这些名字。
//! 文件单击仍打开这一条。行首种类：目录写 DIR，文件用扩展名前四位大写，没有扩展名写 FILE。
//! 点开文件以后名单留在左边，右边舞台用现有预览画这一条。再点另一条，舞台换成那一条。
//! 没打开文件时舞台写提示：没在取文件时写当前目录和「选择内部文件进行预览」；正在取写「准备内部文件」；
//! 不能内联写文件名和「无法内联预览该文件类型」；取出失败写「无法预览内部文件」和原因。
//! 没有条目时工具条仍写「0 项」，列表里只写「空目录」。

use std::cell::RefCell;
use std::time::Instant;

use nana_ui::ButtonKind;
use nana_ui::runtime::view::{AnyView, IntoView, Signal, fields, tag_frame, text, untrack, widget};
use nana_ui::runtime::{
    Activate, AlignSpec, Button, EmptyState, JustifySpec, LengthSpec, List, ListItem, ListItemRole,
    SemanticColorRole, Stack, Text, TextHorizontalAlignment,
};
use nana_ui_core::{TextWeight, TypeRole};
use serde_json::Value;

use crate::backend::services::repository::PluginManifest;

use super::inspect::{ArchiveFileNotice, FileFacts, InspectState};
use super::{InspectMessage, ShellMessage, ShellViewModel};

use super::files::hardlink_label;
use super::files_view::style as files_style;
use nana_ui_core::SpacingStep;

mod archive;

pub(super) use archive::*;

const ARCHIVE_VIEW: &str = "momobako.preview.archive";
/// 和文件列表 `row_activation` 一样：间隔严格小于 400 毫秒才算连点。
const ARCHIVE_DOUBLE_CLICK_MS: u128 = 400;

thread_local! {
    /// 上一次点过的压缩包目录和时刻，认连点用。
    static LAST_ARCHIVE_DIR: RefCell<Option<(String, Instant)>> = const { RefCell::new(None) };
}

/// 压缩包目录的一次 Activate。第一次只选中；同一目录、间隔严格小于 400 毫秒的第二次才进入。
pub(super) fn archive_directory_activation(path: &str) -> InspectMessage {
    let open = LAST_ARCHIVE_DIR
        .with(|slot| directory_double_click(&mut slot.borrow_mut(), path, Instant::now()));
    if open {
        InspectMessage::EnterArchive(path.to_string())
    } else {
        InspectMessage::SelectArchive(path.to_string())
    }
}

/// 这次是不是连点。记下这一次的路径和时刻；凑成连点以后也记下，下一次按与这一次的间隔算。
pub(super) fn directory_double_click(
    slot: &mut Option<(String, Instant)>,
    path: &str,
    now: Instant,
) -> bool {
    let open = slot.as_ref().is_some_and(|(previous, at)| {
        previous == path && now.duration_since(*at).as_millis() < ARCHIVE_DOUBLE_CLICK_MS
    });
    *slot = Some((path.to_string(), now));
    open
}

const MODEL_VIEW: &str = "momobako.preview.model";
const PDF_VIEW: &str = "momobako.preview.pdf";
const OFFICE_VIEW: &str = "momobako.preview.office";

/// ASMR 资源库扩展开着没有：有启用、状态可用、声明了 `libraryExtension.libraryKind = "asmr"` 的插件。
/// 停用插件以后文件列表上的摘要不出现。
pub(super) fn asmr_enabled(plugins: &[PluginManifest]) -> bool {
    plugins.iter().any(|plugin| {
        plugin.enabled
            && !matches!(plugin.status.as_str(), "disabled" | "unavailable" | "error")
            && plugin
                .contributes
                .get("libraryExtension")
                .and_then(|extension| extension.get("libraryKind"))
                .and_then(Value::as_str)
                == Some("asmr")
    })
}

/// 压缩包视图改成目录列表。其它 view 仍走原来的文本。
pub(super) fn is_archive(view_id: &str) -> bool {
    view_id == ARCHIVE_VIEW
}

/// 模型视图在画面上补扩展名，旋转和缩放按钮不在这里。
pub(super) fn is_model(view_id: &str) -> bool {
    view_id == MODEL_VIEW
}

/// Office 和 PDF 走同一条预览工具条。压缩包和模型没有这条。
pub(super) fn is_office_pdf(view_id: &str) -> bool {
    view_id == PDF_VIEW || view_id == OFFICE_VIEW
}

/// PDF 读取中写「载入 PDF」，Office 写「转换文档」。
pub(super) fn is_pdf(view_id: &str) -> bool {
    view_id == PDF_VIEW
}

/// 预览数出页以后的第三项。翻页控件才写「当前 / 总数」。
pub(super) fn ready_page_label(total: usize) -> String {
    format!("{total} 页 PDF")
}

/// PDF 和 Office 预览列上方那条顶栏的内容：种类、扩展名和页数。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct DocumentBar {
    kind: String,
    extension: String,
    pages: Option<String>,
}

/// 预览列上方的种类、扩展名和第三项。
/// 已经数出页时第三项是「N 页 PDF」。还没有页数时写条目上的大小；
/// 大小是空的写「准备文档」，不编数字。Nana 不跑 office-convert，没有转换器名字可写。
pub(super) fn document_bar(model: &ShellViewModel, kind: &str) -> Option<DocumentBar> {
    let detail = model
        .inspect
        .page_nav()
        .map(|(_, total)| ready_page_label(total))
        .unwrap_or_else(|| pending_document_detail(&model.inspect.facts.size_label));
    document_bar_parts(kind, &document_extension(model), Some(detail))
}

/// 还没有页数时顶栏第三项。空白大小写成「准备文档」。
fn pending_document_detail(size_label: &str) -> String {
    let size = size_label.trim();
    if size.is_empty() {
        "准备文档".to_string()
    } else {
        size.to_string()
    }
}

/// 包内 PDF 的顶栏。扩展名和页数来自这一条，不拿外层压缩包的扩展名。
pub(super) fn document_bar_parts(
    kind: &str,
    extension: &str,
    pages: Option<String>,
) -> Option<DocumentBar> {
    let kind = kind.trim().to_string();
    let extension = extension
        .trim()
        .trim_start_matches('.')
        .to_ascii_uppercase();
    if kind.is_empty() && extension.is_empty() && pages.is_none() {
        return None;
    }
    Some(DocumentBar {
        kind,
        extension,
        pages,
    })
}

/// 顶栏：一排只显示的标签，第一枚是种类，正文色半粗。
pub(super) fn document_toolbar_view(bar: &DocumentBar) -> AnyView {
    let mut chips = Vec::new();
    if !bar.kind.is_empty() {
        chips.push(label_tag(&bar.kind, true, "inspect-doc-kind"));
    }
    if !bar.extension.is_empty() {
        chips.push(label_tag(&bar.extension, false, "inspect-doc-ext"));
    }
    if let Some(pages) = &bar.pages {
        chips.push(label_tag(pages, false, "inspect-doc-pages"));
    }
    let row = super::workbench::with_bottom_divider(
        files_style::row(SpacingStep::Md)
            .align(AlignSpec::Center)
            .with_layout(|layout| {
                crate::theme_map::tiers::padding(
                    layout,
                    &crate::theme_map::tiers::Edge::Y,
                    SpacingStep::Md,
                );
                layout.padding_left = Some(LengthSpec::Px(0.0));
                layout.padding_right = Some(LengthSpec::Px(0.0));
            })
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0)),
    );
    widget(row)
        .key("inspect-doc-toolbar")
        .children(chips)
        .into_any()
}

fn document_extension(model: &ShellViewModel) -> String {
    let from_facts = model.inspect.facts.extension.trim().trim_start_matches('.');
    if !from_facts.is_empty() {
        return from_facts.to_ascii_uppercase();
    }
    let path = model.inspect.target_path.as_deref().unwrap_or("");
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    name.rsplit_once('.')
        .map(|(_, extension)| extension.trim().to_ascii_uppercase())
        .filter(|extension| !extension.is_empty())
        .unwrap_or_default()
}

/// 只显示的标签：NanaUI 的 `tag_frame`（浅底、柔和细边、元信息字号），不能点。
/// `emphasis` 的一枚写种类，用正文色半粗；其余是弱色中等字重。预览顶栏和搜索命中都用它。
pub(crate) fn label_tag(label: &str, emphasis: bool, key: impl Into<String>) -> AnyView {
    label_tag_in(tag_frame(), label, emphasis, key)
}

/// 同 [`label_tag`]，框由调用方在 `tag_frame` 上改过，例如浮在画面上要换成不透明的底。
pub(crate) fn label_tag_in(
    frame: Stack,
    label: &str,
    emphasis: bool,
    key: impl Into<String>,
) -> AnyView {
    let (color, weight) = if emphasis {
        (SemanticColorRole::Text, TextWeight::Semibold)
    } else {
        (SemanticColorRole::Muted, TextWeight::Medium)
    };
    widget(frame)
        .children((widget(
            Text::new(label.to_string())
                .role(TypeRole::Meta)
                .weight(weight)
                .color(color),
        ),))
        .key(key.into())
        .into_any()
}

/// 预览右侧的文件信息：尺寸和硬链接没有时不占行。
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct FactsView {
    /// 图片写「图片信息」。
    pub(super) image: bool,
    pub(super) dimensions: String,
    pub(super) extension: String,
    pub(super) size: String,
    pub(super) hardlink: String,
    pub(super) modified: String,
}

impl FactsView {
    /// 正在预览的这一条。尺寸优先用列表里记下的，没有时用解出来的图片宽高。
    pub(super) fn project(model: &ShellViewModel) -> Self {
        let recorded = model.inspect.open_path().and_then(|path| {
            let row = super::inspect_view::list_fact_row(model, path)?;
            let side = |key: &str| row.metadata.get(key)?.as_u64().filter(|side| *side > 0);
            Some((side("width")?, side("height")?))
        });
        let natural = super::image_view::natural(model)
            .map(|(width, height)| (u64::from(width), u64::from(height)));
        Self {
            image: super::image_view::showing_image(model),
            dimensions: recorded
                .or(natural)
                .map(|(width, height)| format!("{width} × {height}"))
                .unwrap_or_default(),
            ..Self::of(&model.inspect.facts)
        }
    }

    /// 从文件事实取文字。
    pub(super) fn of(facts: &FileFacts) -> Self {
        Self {
            extension: if facts.extension.trim().is_empty() {
                "文件".to_string()
            } else {
                facts.extension.clone()
            },
            size: if facts.size_label.trim().is_empty() {
                "未知".to_string()
            } else {
                facts.size_label.clone()
            },
            hardlink: hardlink_label(facts.hardlink_state.as_deref()).to_string(),
            modified: super::files::local_time::format_or(&facts.modified_at, "未记录"),
            ..Self::default()
        }
    }
}

/// 预览右侧的文件信息：一行一条，标签在左，值在右，按字段绑定。
pub(super) fn fact_column(facts: Signal<FactsView>) -> AnyView {
    let title = move || {
        facts.with(|view| {
            if view.image {
                "图片信息"
            } else {
                "文件信息"
            }
            .to_string()
        })
    };
    widget(
        files_style::column(SpacingStep::Md)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0)),
    )
    .children((
        widget(files_style::section_title(&untrack(title)))
            .prop::<String, fields::text::value>(title),
        fact_row(facts, "尺寸", "inspect-stat-dimensions", |view| {
            &view.dimensions
        }),
        fact_row(facts, "大小", "inspect-stat-size", |view| &view.size),
        fact_row(facts, "格式", "inspect-stat-type", |view| &view.extension),
        fact_row(facts, "硬链接", "inspect-stat-hardlink", |view| {
            &view.hardlink
        }),
        fact_row(facts, "修改", "inspect-stat-modified", |view| {
            &view.modified
        }),
    ))
    .key("inspect-file-facts")
    .into_any()
}

/// 标签占的宽，和插件画的信息那几行对齐。
const FACT_LABEL: f32 = 72.0;

/// 一行文件信息。值为空时不占位，长值随处折行。
fn fact_row(
    facts: Signal<FactsView>,
    label: &str,
    key: &str,
    pick: fn(&FactsView) -> &String,
) -> AnyView {
    let value = move || facts.with(|view| pick(view).clone());
    let mut name = files_style::small_muted(label).nowrap(true);
    {
        let layout = std::sync::Arc::make_mut(&mut name.style.layout);
        layout.width = Some(LengthSpec::Px(FACT_LABEL));
        layout.flex_shrink = Some(0.0);
    }
    let mut text = files_style::text(
        untrack(value),
        13.0,
        TextWeight::Regular,
        SemanticColorRole::Text,
        13.0 * files_style::LINE_BODY,
    );
    {
        let layout = std::sync::Arc::make_mut(&mut text.style.layout);
        layout.min_width = Some(LengthSpec::Px(0.0));
        layout.text_ext.overflow_wrap = Some(nana_ui_core::OverflowWrapSpec::Anywhere);
    }
    widget(
        files_style::row(SpacingStep::Md)
            .align(AlignSpec::Center)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0)),
    )
    .visible(move || !value().is_empty())
    .key(key.to_string())
    .children((
        widget(name).key(format!("{key}-label")),
        widget(text)
            .prop::<String, fields::text::value>(value)
            .key(format!("{key}-value")),
    ))
    .into_any()
}

/// 1024 以下写 B，其余换成 KB、MB、GB、TB，10 以上取整、以下留一位小数。无效数字记日志并写「未记录」。
pub(super) fn format_original_size(value: Option<f64>) -> String {
    let Some(value) = value else {
        return "未记录".into();
    };
    if !value.is_finite() || value < 0.0 {
        eprintln!("Nana 原始大小无效：{value}");
        return "未记录".into();
    }
    if value < 1024.0 {
        return format!("{} B", plain_number(value));
    }
    let units = ["KB", "MB", "GB", "TB"];
    let mut size = value / 1024.0;
    let mut index = 0;
    while size >= 1024.0 && index < units.len() - 1 {
        size /= 1024.0;
        index += 1;
    }
    let text = if size >= 10.0 {
        format!("{size:.0}")
    } else {
        format!("{size:.1}")
    };
    format!("{text} {}", units[index])
}

fn plain_number(value: f64) -> String {
    if value.fract() == 0.0 {
        format!("{value:.0}")
    } else {
        value.to_string()
    }
}

/// 文件列表上一行的 ASMR 摘要：RJ 号（没有时是作品 ID）、作品名（没有时是标题）、
/// 收听状态、进度、有歌词状态时「歌词」，用「 · 」连起来。不是 ASMR 条目时是空串；扩展插件开没开由调用方看。
///
/// 标题和文件名一样时不算作品名：后端给每个素材种下的 `title` 就是文件名，卡片上已经有了，不再重复一遍。
pub(super) fn file_summary(row: &super::files::FileRow) -> String {
    if row.kind == "directory" || !super::inspect_shortcuts::matches_entry("asmr", &row.metadata) {
        return String::new();
    }
    let text = |key: &str| match row.metadata.get(key) {
        Some(Value::String(text)) => text.trim().to_string(),
        Some(Value::Number(number)) => number.to_string(),
        Some(Value::Bool(flag)) => flag.to_string(),
        _ => String::new(),
    };
    let first = |keys: &[&str]| {
        keys.iter()
            .map(|key| text(key))
            .find(|value| !value.is_empty())
            .unwrap_or_default()
    };
    let title = Some(text("title"))
        .filter(|title| *title != row.name)
        .unwrap_or_default();
    let work = Some(text("workTitle"))
        .filter(|work| !work.is_empty())
        .unwrap_or(title);
    // 进度表里有这一条时用它，没有时用旧的收听字段。
    let progress = first(&["progressPercent", "listeningProgress"])
        .parse::<f64>()
        .ok()
        .filter(|progress| progress.is_finite())
        .map(|progress| format!("{}%", progress.round()));
    let lyric = if text("lyricStatus").is_empty() {
        String::new()
    } else {
        "歌词".to_string()
    };
    [
        first(&["rjCode", "workId"]),
        work,
        listening_label(&super::playback_progress::listening_status(&row.metadata)),
        progress.unwrap_or_default(),
        lyric,
    ]
    .into_iter()
    .filter(|part| !part.is_empty())
    .collect::<Vec<_>>()
    .join(" · ")
}

/// 收听状态的标签：认得的三种翻成中文，别的原样。
pub(super) fn listening_label(status: &str) -> String {
    match status {
        "unlistened" => "未收听".into(),
        "listening" => "收听中".into(),
        "listened" => "已听完".into(),
        other => other.into(),
    }
}

#[cfg(test)]
mod tests;
