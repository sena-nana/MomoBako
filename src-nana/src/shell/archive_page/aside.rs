//! 右栏里和包有关的两小块：分成几卷，各卷叫什么、多大；预览包里的文件时写它在哪，点包的名字回到那个包。

use nana_ui::runtime::view::fields::{self, HiddenWhenEmpty};
use nana_ui::runtime::view::{AnyView, IntoView, Signal, computed, each, signal, widget};
use nana_ui::runtime::{Activate, AlignSpec, JustifySpec, LengthSpec, SemanticColorRole, Text};
use nana_ui_core::{SpacingStep, TextWeight};

use super::super::ShellViewModel;
use super::super::files::{FileContext, FileRow, leave_preview};
use super::super::files_view::style;
use super::super::group_list::missing_label;
use super::{ArchiveMessage, archive_message, place};

/// 一套分卷：缺不缺，每一卷的文件名和大小。不是分卷时是空的。
#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::shell) struct Volumes {
    summary: String,
    files: Vec<(String, String)>,
}

impl Volumes {
    /// 从列表里挑出和 `row` 一套的，按第几卷排。
    pub(super) fn of(row: &FileRow, rows: &[&FileRow]) -> Self {
        let Some(set) = row.metadata.get("splitSet") else {
            return Self::default();
        };
        let folder = place::folder(&row.path);
        let mut volumes = rows
            .iter()
            .filter(|other| {
                other.metadata.get("splitSet") == Some(set) && place::folder(&other.path) == folder
            })
            .collect::<Vec<_>>();
        volumes.sort_by_key(|row| {
            let number = row.metadata.get("splitNumber");
            number
                .and_then(|number| number.as_i64())
                .unwrap_or(i64::MAX)
        });
        let state = row
            .asset_group
            .as_ref()
            .and_then(missing_label)
            .unwrap_or_else(|| "都在".into());
        Self {
            summary: format!("分成 {} 卷，{state}", volumes.len()),
            files: volumes
                .iter()
                .map(|row| (row.name.clone(), row.size_label.clone()))
                .collect(),
        }
    }

    #[cfg(test)]
    pub(super) fn written(&self) -> (&str, usize) {
        (&self.summary, self.files.len())
    }
}

/// 右栏里各卷那一段的常驻信号。
#[derive(Clone, Copy)]
pub(in crate::shell) struct VolumeSignals(Signal<Volumes>);

impl VolumeSignals {
    pub(in crate::shell) fn new(model: &ShellViewModel) -> Self {
        Self(signal(current(model)))
    }

    pub(in crate::shell) fn write(&self, model: &ShellViewModel) {
        self.0.try_set_if_changed(current(model));
    }
}

/// 正在看的包的各卷。
pub(super) fn current(model: &ShellViewModel) -> Volumes {
    let state = &model.archives;
    state.volumes.get(&state.at).cloned().unwrap_or_default()
}

/// 「分成 4 卷，都在」和每一卷的名字、大小。不是分卷时不占位。
pub(in crate::shell) fn volume_list(signals: VolumeSignals) -> AnyView {
    let view = signals.0;
    let rows = each(
        computed(move || view.with(|view| view.files.clone())),
        |(name, size): &(String, String)| (name.clone(), size.clone()),
        |(name, size)| {
            widget(
                style::row(SpacingStep::Lg)
                    .align(AlignSpec::Center)
                    .justify(JustifySpec::SpaceBetween)
                    .width(LengthSpec::Fill)
                    .min_width(LengthSpec::Px(0.0)),
            )
            .children((
                widget(line(&name, SemanticColorRole::Text).truncating())
                    .key(format!("archive-volume-{name}")),
                widget(line(&size, SemanticColorRole::Muted)),
            ))
        },
    );
    widget(
        style::column(SpacingStep::Lg)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0)),
    )
    .visible(move || view.with(|view| !view.files.is_empty()))
    .children((
        widget(line("", SemanticColorRole::Muted))
            .prop::<String, fields::text::value>(move || view.with(|view| view.summary.clone())),
        rows,
    ))
    .key("archive-volumes")
    .into_any()
}

/// 包里的一个文件在哪，写成能点的一行。不在包里时是空的。
#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::shell) struct Whereabouts {
    archive: String,
    name: String,
    /// 包名后面的话：「里」，或者「的 贴图 里」。
    rest: String,
}

impl Whereabouts {
    pub(in crate::shell) fn of(path: &str) -> Self {
        let Some((archive, inside)) = place::split(path) else {
            return Self::default();
        };
        Self {
            archive: archive.to_string(),
            name: place::archive_name(archive).to_string(),
            rest: match place::folder(inside) {
                "" => "里".into(),
                folder => format!("的 {} 里", folder.replace('/', " / ")),
            },
        }
    }

    pub(in crate::shell) fn is_empty(&self) -> bool {
        self.archive.is_empty()
    }
}

/// 「在 海雾素材包 的 贴图 里」，点包的名字去看那个包。
pub(in crate::shell) fn whereabouts_line(
    at: impl Fn() -> Whereabouts + Copy + Send + 'static,
) -> AnyView {
    let mut name = style::word_button("");
    name.style.set_foreground(Some(SemanticColorRole::Accent));
    widget(
        style::row(SpacingStep::Xs)
            .align(AlignSpec::Center)
            .wrap(true)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0)),
    )
    .visible(move || !at().is_empty())
    .children((
        widget(line("在", SemanticColorRole::Muted)),
        widget(name)
            .prop::<String, fields::button::label>(move || at().name)
            .key("archive-whereabouts")
            .on_cx(move |_, _: &Activate, cx| {
                cx.dispatch_program_all(archive_message(ArchiveMessage::ShowPack(at().archive)));
            }),
        widget(line("", SemanticColorRole::Muted))
            .prop::<String, HiddenWhenEmpty<fields::text::value>>(move || at().rest),
    ))
    .into_any()
}

/// 从预览里回到这个包的最外层。
pub(super) fn show_pack(model: &mut ShellViewModel, archive: &str) {
    let path = format!("{archive}//");
    leave_preview(model);
    if model.files.current_path != path {
        let ctx = FileContext::from_model(model);
        model.files.request_browse(&ctx, &path);
    }
}

/// 右栏里 13px 的字。
fn line(text: &str, color: SemanticColorRole) -> Text {
    style::text(
        text,
        13.0,
        TextWeight::Regular,
        color,
        13.0 * style::LINE_BODY,
    )
}
