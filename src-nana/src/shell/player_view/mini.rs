//! 正在播放的一条：小封面、曲名、播放 / 暂停和一根细进度。
//!
//! 平时在侧栏最下面，侧栏收起时在标题栏左边。点它打开正在放的那一项的预览，完整的播放条在那里。
//! 屏幕上已经有完整播放条时不出现，静止的图片也不算在放。播放位置每帧都变，走热信号。

use nana_ui::runtime::view::{AnyView, IntoView, Signal, fields, widget};
use nana_ui::runtime::{
    Activate, AlignSpec, IconButton, LengthSpec, ListItem, NodeStyle, RadiusTier,
    SemanticColorRole, Stack,
};
use nana_ui_core::{ControlSize, Icon, SpacingStep, TextWeight, TypeRole};

use super::super::field_bind::StyleField;
use super::super::player::PlayerMessage;
use super::super::view_part_primary::RouteKey;
use super::super::{ShellMessage, ShellViewModel, admin::style::LINE};
use super::bar::{BarProps, display_title, parts};
use super::icons;
use crate::theme_map::tiers::{self, Edge};

/// 封面边长 28、进度线高 2：没有对应的档，照写像素。
const COVER: f32 = 28.0;
const TRACK: f32 = 2.0;
/// 标题栏里的宽度。
const TITLE_WIDTH: f32 = 168.0;

/// 这一条要显示的状态。
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct MiniView {
    pub shown: bool,
    title: String,
    label: &'static str,
    cover: Option<String>,
    playing: bool,
    /// 没能播放的原因，写在曲名的位置。
    error: Option<String>,
    /// 播放源还没准备好，不能点。
    disabled: bool,
    duration_ms: u64,
}

impl MiniView {
    pub(crate) fn project(model: &ShellViewModel) -> Self {
        let bar = BarProps::from_model(model);
        let Some(item) = &bar.item else {
            return Self::default();
        };
        if bar.file_class == "image" && !bar.playing || full_bar_visible(model) {
            return Self::default();
        }
        Self {
            shown: true,
            title: display_title(&item.filename, &item.extension),
            label: bar.media_label(),
            cover: item.thumbnail_path.clone(),
            error: bar.error.clone(),
            playing: bar.playing,
            disabled: !bar.can_play && !bar.retry,
            duration_ms: bar.duration_ms,
        }
    }

    /// 曲名；没能播放时是原因，曲名还能从封面和无障碍名认出来。
    fn line(&self) -> String {
        self.error.clone().unwrap_or_else(|| self.title.clone())
    }

    /// 打开预览的无障碍名。
    fn open_label(&self) -> String {
        match &self.error {
            Some(error) => format!("打开没能播放的 {}：{error}", self.title),
            None => format!("打开正在播放的 {}", self.title),
        }
    }

    fn percent(&self, position: f64) -> f32 {
        if self.duration_ms == 0 {
            return 0.0;
        }
        (position / self.duration_ms as f64 * 100.0).clamp(0.0, 100.0) as f32
    }
}

/// 播放控制已经在屏幕上：预览页底下的播放条、作品页里正在放的那一轨、视频页的画面，或者播放集页的
/// 播放条。看图时没有，这一页放的不是播放器里那一项时也没有。
fn full_bar_visible(model: &ShellViewModel) -> bool {
    super::super::files_view::preview_bar_on_screen(model)
        || super::super::files_view::preview_on_screen(model)
            && super::super::page_track::holds_player(model)
        || RouteKey::of(model) == RouteKey::Playlists && model.player.listed.is_some()
}

/// 这一条放在哪。
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Place {
    Sidebar,
    TitleBar,
}

/// 正在播放的一条。`allowed` 是放它的地方现在在不在屏幕上。
pub(crate) fn mini_player(
    view: Signal<MiniView>,
    position: Signal<f64>,
    place: Place,
    allowed: impl Fn() -> bool + Send + 'static,
) -> AnyView {
    let key = match place {
        Place::Sidebar => "mini-player",
        Place::TitleBar => "title-mini-player",
    };
    let cover = parts::cover(
        COVER,
        format!("{key}-cover"),
        "正在播放封面",
        move || view.with(|view| view.cover.clone()),
        move || view.with(|view| view.label),
        || None,
    );
    let mut row = ListItem::new("").auto_height(true);
    {
        let layout = std::sync::Arc::make_mut(&mut row.style.layout);
        tiers::gap(layout, SpacingStep::Lg);
        layout.flex_grow = Some(1.0);
        layout.flex_shrink = Some(1.0);
        layout.flex_basis = Some(LengthSpec::Px(0.0));
        layout.min_width = Some(LengthSpec::Px(0.0));
    }
    let name = widget(parts::line(
        "",
        TypeRole::Meta,
        TextWeight::Regular,
        SemanticColorRole::Text,
        LINE,
    ))
    .prop::<String, fields::text::value>(move || view.with(MiniView::line))
    .key(format!("{key}-title"));
    let open = widget(row)
        .prop::<String, fields::list_item::label>(move || view.with(MiniView::open_label))
        .leading(cover)
        .content(name)
        .key(format!("{key}-open"))
        .on_cx(|_, _: &Activate, cx| {
            cx.dispatch_program_all(ShellMessage::Player(PlayerMessage::OpenPreview {
                item_id: None,
            }))
        });
    let look = move || {
        if view.with(|view| view.playing) {
            (icons::PAUSE, "暂停")
        } else {
            (icons::PLAY, "播放")
        }
    };
    let play = widget(IconButton::new(look().0, look().1).size(ControlSize::Small))
        .prop::<Icon, fields::icon_button::icon>(move || look().0)
        .prop::<std::sync::Arc<str>, fields::icon_button::label>(move || look().1.into())
        .prop::<bool, fields::icon_button::disabled>(move || view.with(|view| view.disabled))
        .key(format!("{key}-play"))
        .on_cx(move |_, _: &Activate, cx| {
            let playing = view.with_untracked(|view| view.playing);
            cx.dispatch_program_all(ShellMessage::Player(PlayerMessage::SetPlaying(!playing)))
        });
    let percent = move || view.with(|view| view.percent(position.get()));
    let track = widget(line(LengthSpec::Fill, SemanticColorRole::BorderSoft))
        .children((
            widget(line(LengthSpec::Percent(0.0), SemanticColorRole::Accent))
                .prop::<NodeStyle, StyleField>(move || {
                    line(LengthSpec::Percent(percent()), SemanticColorRole::Accent).node_style()
                })
                .key(format!("{key}-fill")),
        ))
        .key(format!("{key}-track"));
    let frame = Stack::column(0.0)
        .gap_step(SpacingStep::Xs)
        .min_width(LengthSpec::Px(0.0));
    let frame = match place {
        Place::Sidebar => frame.width(LengthSpec::Fill).with_layout(|layout| {
            tiers::padding(layout, &Edge::X, SpacingStep::Xs);
            tiers::padding(layout, &[Edge::Bottom], SpacingStep::Md);
        }),
        Place::TitleBar => frame
            .width(LengthSpec::Px(TITLE_WIDTH))
            .grow(0.0)
            .shrink(1.0)
            .with_layout(|layout| tiers::margin(layout, &[Edge::Left], SpacingStep::Lg)),
    };
    widget(frame)
        .visible(move || allowed() && view.with(|view| view.shown))
        .children((
            widget(
                Stack::row(0.0)
                    .gap_step(SpacingStep::Sm)
                    .align(AlignSpec::Center)
                    .width(LengthSpec::Fill)
                    .min_width(LengthSpec::Px(0.0)),
            )
            .children((open, play)),
            track,
        ))
        .key(key)
        .into_any()
}

/// 进度线的一段。
fn line(width: LengthSpec, color: SemanticColorRole) -> Stack {
    Stack::row(0.0)
        .width(width)
        .height(LengthSpec::Px(TRACK))
        .grow(0.0)
        .shrink(0.0)
        .surface(color)
        .radius(RadiusTier::Full)
}
