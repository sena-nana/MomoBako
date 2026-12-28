//! 详情里的一组：封面、名字、一行概要、播放 / 打开 / 编辑，和前几个文件。

use nana_ui::icons_tabler::{FOLDER_OPEN, PLAYER_PLAY};
use nana_ui::runtime::view::fields::{self, HiddenWhenEmpty};
use nana_ui::runtime::view::{AnyView, IntoView, Signal, computed, each, signal, widget};
use nana_ui::runtime::{
    Activate, AlignSpec, LengthSpec, RadiusTier, SemanticColorRole, Stack, TextHorizontalAlignment,
};
use nana_ui_core::{ButtonKind, Icon, SpacingStep};

use super::super::admin;
use super::super::field_labels::field_text;
use super::super::library_views::{LibraryViewMessage, words};
use super::super::{ShellMessage, ShellViewModel};
use super::cards::{PreviewLook, preview_box};
use super::groups;
use super::style::{self, ButtonLook};

/// 封面边长。
const COVER: f32 = 160.0;

/// 详情里的一行文件：序号、标题和时长。
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
struct Track {
    number: String,
    title: String,
    duration: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct GroupDetailView {
    id: String,
    title: String,
    line: String,
    /// 组里有能放的文件才有「播放」。
    playable: bool,
    edit: String,
    tracks: Vec<Track>,
    /// 「还有 5 首」，都列出来了时为空。
    more: String,
    preview: PreviewLook,
}

impl GroupDetailView {
    /// 选中的那一组；没有选中时为 `None`。
    pub(super) fn of(model: &ShellViewModel) -> Option<Self> {
        let views = &model.library_views;
        let (group, view) = (views.selected_group()?, views.view()?);
        let unit = views.unit();
        let index = views
            .groups()
            .iter()
            .position(|item| item.group_id == group.group_id)?;
        let tracks = views
            .selected_tracks()
            .iter()
            .enumerate()
            .map(|(index, row)| {
                let text = |key: &str| {
                    row.metadata
                        .get(key)
                        .map(|value| field_text(key, value))
                        .filter(|text| !text.is_empty())
                };
                Track {
                    number: text("trackNumber").unwrap_or_else(|| (index + 1).to_string()),
                    title: text("title").unwrap_or_else(|| row.display_title()),
                    duration: text("durationMs").unwrap_or_default(),
                }
            })
            .collect::<Vec<_>>();
        let rest = group.count.saturating_sub(tracks.len());
        Some(Self {
            id: group.group_id.clone(),
            title: group.label.clone(),
            line: words::detail_line(view, unit, group),
            playable: group
                .extensions
                .iter()
                .any(|extension| model.player.plays(extension)),
            edit: format!("编辑 {}", words::files(unit, group.count)),
            more: if rest > 0 && !tracks.is_empty() {
                format!("还有 {}", words::files(unit, rest))
            } else {
                String::new()
            },
            tracks,
            preview: groups::cover(model, index),
        })
    }

    pub(super) fn id(&self) -> &str {
        &self.id
    }
}

/// 建信号，初值空着，选中一组时再写。
pub(super) fn view_signal(model: &ShellViewModel) -> Signal<GroupDetailView> {
    signal(GroupDetailView::of(model).unwrap_or_default())
}

pub(super) fn group_card(view: Signal<GroupDetailView>) -> AnyView {
    let read = move |pick: fn(&GroupDetailView) -> String| move || view.with(pick);
    let cover = widget(Stack::column(0.0).width(LengthSpec::Px(COVER)))
        .children((preview_box(
            move || view.with(|view| view.preview.clone()),
            Some(COVER),
            COVER,
            34.0,
            RadiusTier::Xl,
            "group",
        ),))
        .key("group-detail-cover");
    let heading = widget(style::column(SpacingStep::Xs).width(LengthSpec::Fill)).children((
        widget(style::heading(""))
            .prop::<String, fields::text::value>(read(|view| view.title.clone()))
            .key("group-detail-title"),
        widget(style::subline(""))
            .prop::<String, fields::text::value>(read(|view| view.line.clone()))
            .key("group-detail-line"),
    ));
    let actions = widget(
        style::row(SpacingStep::Md)
            .wrap(true)
            .align(AlignSpec::Center)
            .with_layout(|layout| {
                crate::theme_map::tiers::row_gap(layout, SpacingStep::Md);
            }),
    )
    .children((
        action(view, "播放", Some(PLAYER_PLAY), "play", true, |id| {
            LibraryViewMessage::PlayGroup(id)
        })
        .visible(move || view.with(|view| view.playable)),
        action(
            view,
            "打开",
            Some(FOLDER_OPEN),
            "open",
            false,
            |group_id| LibraryViewMessage::OpenGroup {
                group_id,
                select_all: false,
            },
        ),
        action(view, "", None, "edit", false, |group_id| {
            LibraryViewMessage::OpenGroup {
                group_id,
                select_all: true,
            }
        })
        .prop::<String, fields::button::label>(read(|view| view.edit.clone())),
    ))
    .key("group-detail-actions");
    let tracks = each(
        computed(move || {
            view.with(|view| view.tracks.iter().cloned().enumerate().collect::<Vec<_>>())
        }),
        |(index, track): &(usize, Track)| (*index, track.clone()),
        |(index, track)| track_row(index, &track),
    )
    .key("group-detail-tracks");
    let more_look = ButtonLook {
        foreground: SemanticColorRole::Accent,
        padding_x: style::Inset::None,
        hover: None,
        ..ButtonLook::QUIET
    };
    let more = widget(
        style::styled_button("", None, more_look).content_align(TextHorizontalAlignment::Start),
    )
    .prop::<String, HiddenWhenEmpty<fields::button::label>>(read(|view| view.more.clone()))
    .key("group-detail-more")
    .on_cx(move |_, _: &Activate, cx| {
        let group_id = view.with_untracked(|view| view.id.clone());
        cx.dispatch_program_all(ShellMessage::LibraryView(LibraryViewMessage::OpenGroup {
            group_id,
            select_all: false,
        }));
    });
    widget(
        style::column(SpacingStep::Xxl)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0)),
    )
    .children((cover, heading, actions, tracks, more))
    .key("group-detail")
    .into_any()
}

fn action(
    view: Signal<GroupDetailView>,
    label: &'static str,
    icon: Option<Icon>,
    key: &str,
    primary: bool,
    message: fn(String) -> LibraryViewMessage,
) -> nana_ui::runtime::view::El<nana_ui::runtime::Button> {
    let button = if primary {
        admin::style::action(label, icon, ButtonKind::Primary, false)
    } else {
        style::styled_button(
            label,
            icon,
            ButtonLook {
                background: Some(SemanticColorRole::Background),
                ..ButtonLook::TOOLBAR
            },
        )
    };
    widget(button)
        .key(format!("group-detail-{key}"))
        .on_cx(move |_, _: &Activate, cx| {
            let id = view.with_untracked(|view| view.id.clone());
            cx.dispatch_program_all(ShellMessage::LibraryView(message(id)));
        })
}

/// 一行：序号、标题（放不下就截断）、时长，上边一条发丝线。
fn track_row(index: usize, track: &Track) -> AnyView {
    let row = style::row(SpacingStep::Lg)
        .align(AlignSpec::Center)
        .width(LengthSpec::Fill)
        .min_width(LengthSpec::Px(0.0))
        .with_layout(|layout| {
            crate::theme_map::tiers::padding(
                layout,
                &[crate::theme_map::tiers::Edge::Bottom],
                SpacingStep::Md,
            );
        });
    let mut title = style::body(track.title.clone()).truncating();
    {
        let layout = std::sync::Arc::make_mut(&mut title.style.layout);
        layout.flex_grow = Some(1.0);
        layout.flex_shrink = Some(1.0);
        layout.flex_basis = Some(LengthSpec::Px(0.0));
        layout.min_width = Some(LengthSpec::Px(0.0));
    }
    let mut number = style::small_muted(track.number.clone()).nowrap(true);
    std::sync::Arc::make_mut(&mut number.style.layout).min_width = Some(LengthSpec::Px(16.0));
    widget(style::top_rule(row, SpacingStep::Md))
        .children((
            widget(number),
            widget(title),
            widget(style::small_muted(track.duration.clone()).nowrap(true)),
        ))
        .key(format!("group-track-{index}"))
        .into_any()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::ShellMessage;
    use crate::shell::acceptance::library_scenes::{music, photos, scene};
    use crate::shell::files::{FilesMessage, MoveStep, NavigationKey};

    /// 有没有「播放」看组里的文件能不能放，和是哪种资源库无关。
    #[test]
    fn a_group_can_be_played_when_it_holds_something_playable() {
        let mut shots = photos();
        for shot in &mut shots {
            shot.metadata.insert("camera".into(), "X100V".into());
        }
        for (entries, view, playable) in [(music(), "albums", true), (shots, "camera", false)] {
            let mut model = scene(entries, view);
            model.reduce(ShellMessage::Files(FilesMessage::MoveSelection(MoveStep {
                direction: NavigationKey::Right,
                extend: false,
            })));
            let detail = GroupDetailView::of(&model).expect("选中了一组");
            assert_eq!(detail.playable, playable, "{view}");
        }
    }
}
