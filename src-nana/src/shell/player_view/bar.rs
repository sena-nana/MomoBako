//! 底部播放条。
//!
//! 卡片里上面是媒体行（封面、标题和次行，点了打开预览），下面是 NanaUI 的 `MediaTransportBar`：
//! 前导槽放循环模式、上一首、播放 / 暂停、下一首和当前队列，条自己画进度、「当前 / 总长」和音量弹层，
//! 图片、视频才有的停留时长和适应 / 填充放在条的第二行。窗口不宽于 1120px 时传输条换成 `Stacked`，
//! 进度单独占一行。当前队列是挂在队列按钮上的 `Popover`（`shell/player_view/bar/parts.rs`）。
//! 文件页、预览页和播放集页共用这一块，各自在有东西可放时建出来。
//!
//! 视图只建一次：同步时 [`BarSignals::write`] 写投影 [`BarProps`]、窗口断点和队列条目，字段原地改，
//! 播放进度另走热信号。只有传输条的第二行（图片、视频的设置）有没有、是哪一种变了，才换掉传输条。

use std::sync::Arc;

use nana_ui::Icon;
use nana_ui::runtime::view::{
    AnyView, FieldWrite, IntoView, MediaTransportBarSlotsElExt, Signal, Store, computed, dynamic,
    fields, signal, store, widget,
};
use nana_ui::runtime::{
    Activate, AlignSpec, ElevationRole, IconButton, LengthSpec, ListItem, MediaTransportBar,
    MediaTransportDensity, MediaTransportEvent, MediaTransportIcons, MediaTransportPlacement,
    RadiusTier, SemanticColorRole, Stack,
};
use nana_ui_core::{ControlSize, SpacingRole, SpacingStep, TextWeight, TypeRole};

use super::super::admin::style::LINE;
use crate::theme_map::tiers::{self, Elevated, Hairline};

use super::super::hot::HotSignals;
use super::super::player::{PlaybackMode, PlayerMessage, QueueItem, format_time};
use super::super::row_sync::sync_rows;
use super::super::{ShellMessage, ShellViewModel};
use super::icons;

pub(super) mod parts;

use parts::{QueueRow, TextLook, TextLookWrite};

/// 播放条要显示的全部状态。从壳层模型推导一次，视图只读这里。播放位置每帧都变，走热信号，不在里面。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct BarProps {
    /// 当前条目。预览音视频时是插在当前项后面的临时条目。
    pub item: Option<QueueItem>,
    /// 当前播放器登记的文件类别：image、video、audio，没有播放器时为空。
    pub file_class: String,
    pub supports_seek: bool,
    pub supports_volume: bool,
    pub can_play: bool,
    /// 当前项的播放源准备失败过：「播放」可点，点了重新准备（上一首、下一首照旧不可点）。
    pub retry: bool,
    pub playing: bool,
    pub mode: PlaybackMode,
    pub duration_ms: u64,
    pub volume: f32,
    pub image_seconds: u32,
    pub cover: bool,
    pub error: Option<String>,
    pub queue_open: bool,
    pub queue_len: usize,
    /// 刚从上次停下的这个位置接着放。
    pub resumed_ms: Option<u64>,
    /// 队列浮层滚动区的键：仓库和播放集，换播放集时列表回到顶部。
    pub queue_key: String,
    pub current_id: Option<String>,
}

/// 传输条第二行的种类：没有、图片（停留时长和画面适配）、视频（画面适配）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SettingsKind {
    None,
    Image,
    Video,
}

/// 播放条的信号。句柄是 `Copy` 的 id，值在路由信号的作用域里。
#[derive(Clone, Copy)]
pub(crate) struct BarSignals {
    view: Signal<BarProps>,
    /// 窗口不宽于 1120px。
    narrow: Signal<bool>,
    /// 当前队列的条目，浮层关着时为空。
    queue: Store<Vec<QueueRow>>,
}

impl BarSignals {
    /// 在当前作用域里建信号，初值是这一刻的投影。
    pub(crate) fn new(model: &ShellViewModel) -> Self {
        Self {
            view: signal(BarProps::from_model(model)),
            narrow: signal(model.narrow_viewport()),
            queue: store(queue_rows(model)),
        }
    }

    /// 播放条的状态。作品页把控制放在曲目里，读同一份。
    pub(crate) fn view(&self) -> Signal<BarProps> {
        self.view
    }

    /// 写入投影，只写变了的。
    pub(crate) fn write(&self, model: &ShellViewModel) {
        self.view.try_set_if_changed(BarProps::from_model(model));
        self.narrow.try_set_if_changed(model.narrow_viewport());
        sync_rows(self.queue, parts::queue_key, queue_rows(model));
    }
}

fn queue_rows(model: &ShellViewModel) -> Vec<QueueRow> {
    if !model.player.queue_open {
        return Vec::new();
    }
    model.player.queue.iter().map(QueueRow::from).collect()
}

impl BarProps {
    pub(crate) fn from_model(model: &ShellViewModel) -> Self {
        let player = &model.player;
        let item = player.current_item().cloned();
        // 没有当前项时仍按正在放的播放集的播放器类型取类别，封面才写「音频」而不是「媒体」。
        let definition = player
            .bar_player_type_id()
            .and_then(|id| definition(model, id));
        let session = &player.session;
        let error = session
            .error
            .clone()
            .filter(|error| !error.trim().is_empty());
        Self {
            file_class: definition
                .as_ref()
                .map(|value| value.file_class.clone())
                .unwrap_or_default(),
            supports_seek: definition.as_ref().is_some_and(|value| value.supports_seek),
            supports_volume: definition
                .as_ref()
                .is_some_and(|value| value.supports_volume),
            can_play: player.can_play,
            retry: player.retry_pending(),
            // 图标跟实际状态走：失败的会话不显示暂停。
            playing: session.status == "playing",
            mode: player.mode,
            duration_ms: session.duration_ms.unwrap_or(0),
            volume: session.volume.clamp(0.0, 1.0),
            image_seconds: (player.settings.image_duration_ms as f32 / 1000.0).round() as u32,
            cover: player.settings.object_fit_cover,
            // 有错误就写在次行，没有条目时也写。
            error,
            resumed_ms: player.just_resumed(),
            // 队列跟 `queue_open` 走，不因为当前项没了就收起。
            queue_open: player.queue_open,
            queue_len: player.queue.len(),
            queue_key: format!(
                "player-queue-list-{}-{}",
                super::key_part(player.repo_id.as_deref().unwrap_or_default()),
                super::key_part(
                    player
                        .listed
                        .as_ref()
                        .map(|detail| detail.playlist.playlist_id.as_str())
                        .unwrap_or("transient")
                )
            ),
            current_id: player.current_id.clone(),
            item,
        }
    }

    /// 粗体标题：有条目时是「正在播放」加去掉扩展名的文件名。
    pub(crate) fn title(&self) -> String {
        match &self.item {
            Some(item) if !item.filename.trim().is_empty() => {
                format!(
                    "正在播放 {}",
                    display_title(&item.filename, &item.extension)
                )
            }
            _ => "未选择播放内容".into(),
        }
    }

    /// 次行：错误优先，刚接着上次放时说一声从哪里接的，平时是「播放器 · 路径」，没有条目时提示先选播放集。
    pub(crate) fn subtitle(&self) -> String {
        if let Some(error) = &self.error {
            return error.clone();
        }
        if let Some(position) = self.resumed_ms {
            return format!("上次停在 {}，已接着播放", format_time(position));
        }
        match &self.item {
            Some(item) if !item.player_label.trim().is_empty() => {
                format!("{} · {}", item.player_label, item.path)
            }
            Some(item) => item.path.clone(),
            None => "选择播放集后可开始播放".into(),
        }
    }

    /// 封面里的类型字，按播放器类别取。
    pub(crate) fn media_label(&self) -> &'static str {
        media_type_label(&self.file_class)
    }

    pub(crate) fn has_item(&self) -> bool {
        self.item.is_some()
    }

    /// 图片和视频才有停留时长或画面适配。
    fn settings_kind(&self) -> SettingsKind {
        match self.file_class.as_str() {
            "image" if self.has_item() => SettingsKind::Image,
            "video" if self.has_item() => SettingsKind::Video,
            _ => SettingsKind::None,
        }
    }

    /// 上一首、下一首不可点。
    fn skip_disabled(&self) -> bool {
        !self.has_item() || !self.can_play
    }
}

/// 播放器定义：插件登记的贡献优先，其次是内置候选。
struct Definition {
    file_class: String,
    supports_seek: bool,
    supports_volume: bool,
}

fn definition(model: &ShellViewModel, player_type_id: &str) -> Option<Definition> {
    if let Some(contribution) = model
        .player
        .contributions
        .iter()
        .find(|item| item.player_type_id == player_type_id)
    {
        return Some(Definition {
            file_class: contribution.file_class.clone(),
            supports_seek: contribution.supports_seek,
            supports_volume: contribution.supports_volume,
        });
    }
    model
        .player
        .candidates
        .iter()
        .find(|item| item.player_type_id == player_type_id)
        .map(|candidate| Definition {
            file_class: candidate.file_class.clone(),
            supports_seek: candidate.supports_seek,
            supports_volume: candidate.supports_volume,
        })
}

pub(crate) fn media_type_label(class: &str) -> &'static str {
    match class {
        "image" => "图片",
        "video" => "视频",
        "audio" => "音频",
        _ => "媒体",
    }
}

/// 去掉扩展名后的标题。
pub(crate) fn display_title(filename: &str, extension: &str) -> String {
    let name = filename.trim();
    let extension = extension.trim().trim_start_matches('.');
    if name.is_empty() || extension.is_empty() {
        return name.to_string();
    }
    let suffix = format!(".{extension}");
    if name.len() > suffix.len()
        && name
            .to_ascii_lowercase()
            .ends_with(&suffix.to_ascii_lowercase())
    {
        name[..name.len() - suffix.len()].to_string()
    } else {
        name.to_string()
    }
}

/// 传输条上的当前位置（毫秒），按 1 毫秒的总长夹住。挂载和逐帧同步（热信号）共用这一份算法。
pub(crate) fn position_ms(current_ms: u64, duration_ms: u64) -> f64 {
    current_ms.min(duration_ms.max(1)) as f64
}

/// 播放条。卡片里上面是媒体行，下面是 NanaUI 的 `MediaTransportBar`；窗口不宽于 1120px 时传输条
/// 换成 `Stacked`，进度单独占一行，整张卡片是媒体、进度、按钮三行。卡片是 `--radius-2xl`、发丝边、
/// 主题的 `Surface` 抬起投影（[`Elevated`]），内边距左右 `Xxxl` 上下 `Xl`，都跟着主题变。
pub(crate) fn player_bar(signals: BarSignals, hot: HotSignals) -> AnyView {
    let view = signals.view;
    let card = Stack::column(0.0)
        .gap_step(SpacingStep::Lg)
        .padding_step(SpacingStep::Xxxl, SpacingStep::Xl)
        .surface(SemanticColorRole::Surface)
        .hairline(SemanticColorRole::BorderStrong)
        .radius(CARD_RADIUS)
        .painter(Elevated::rounded(ElevationRole::Surface, CARD_RADIUS));
    // 传输条只在自己更新时看第二行空不空，所以第二行换了种类就换掉整条，不在里面藏一行。
    let kind = computed(move || view.with(BarProps::settings_kind));
    let transport = dynamic(kind, move |kind: &SettingsKind| {
        transport_bar(signals, *kind, hot)
    });
    widget(card)
        .children((media(signals), transport))
        .key("player-card")
        .into_any()
}

/// 播放条卡片的圆角档。
const CARD_RADIUS: RadiusTier = RadiusTier::Xxl;

/// 传输条：进度、「当前 / 总长」和音量弹层由 `MediaTransportBar` 自己画，前导槽放循环模式、上一首、
/// 播放 / 暂停、下一首和当前队列，第二行放图片、视频才有的设置。条自己的播放钮、设置菜单和全屏都藏起来。
///
/// 进度松手（或键盘每一步）才跳转，拖动中只预览读数；当前时间随播放时钟走热信号。
/// 音量拖动中每一格都写入。没有条目、或播放器既不能跳转也不能调音量时，进度和音量一起停用。
fn transport_bar(signals: BarSignals, kind: SettingsKind, hot: HotSignals) -> AnyView {
    let BarSignals { view, narrow, .. } = signals;
    let mut bar = MediaTransportBar::new()
        .placement(MediaTransportPlacement::Inline)
        .show_play(false)
        .show_settings(false)
        .show_fullscreen(false)
        .icons(MediaTransportIcons {
            play: icons::PLAY,
            pause: icons::PAUSE,
            volume: icons::VOLUME_2,
            volume_muted: icons::VOLUME_X,
            ..MediaTransportIcons::default()
        });
    bar.volume_label = Some("音量".into());
    let bar = widget(bar)
        .prop::<TransportState, TransportWrite>(move || {
            view.with(|view| TransportState::of(view, narrow.get()))
        })
        .prop::<f64, PositionMs>(hot.position)
        .leading(transport(signals))
        .key("player-transport-bar")
        .on_cx(|_, event: &MediaTransportEvent, cx| match *event {
            MediaTransportEvent::Seek(seconds) => {
                cx.dispatch_program_all(player_message(PlayerMessage::Seek(
                    (seconds.max(0.0) * 1000.0).round() as u64,
                )));
            }
            MediaTransportEvent::Volume(volume) => {
                cx.dispatch_program_all(player_message(PlayerMessage::SetVolume(
                    (volume / 100.0).clamp(0.0, 1.0) as f32,
                )));
            }
            _ => {}
        });
    if kind == SettingsKind::None {
        bar.into_any()
    } else {
        bar.secondary(parts::settings_row(signals, kind)).into_any()
    }
}

/// 传输条随播放状态变的字段，播放位置除外。
#[derive(Clone, Debug, PartialEq)]
struct TransportState {
    playing: bool,
    seekable: bool,
    disabled: bool,
    /// 总长，单位秒。
    duration: f64,
    /// 音量，0 到 100。
    volume: f64,
    density: MediaTransportDensity,
}

impl TransportState {
    fn of(view: &BarProps, narrow: bool) -> Self {
        Self {
            playing: view.playing,
            seekable: view.has_item() && view.duration_ms > 0 && view.supports_seek,
            disabled: !view.has_item() || (!view.supports_seek && !view.supports_volume),
            duration: view.duration_ms as f64 / 1000.0,
            volume: f64::from(view.volume) * 100.0,
            density: if narrow {
                MediaTransportDensity::Stacked
            } else {
                MediaTransportDensity::Regular
            },
        }
    }

    /// 传输条现在的这几个字段。
    fn read(bar: &MediaTransportBar) -> Self {
        Self {
            playing: bar.playing,
            seekable: bar.seekable,
            disabled: bar.disabled,
            duration: bar.duration,
            volume: bar.volume,
            density: bar.density,
        }
    }
}

/// 把 [`TransportState`] 写到传输条上。
struct TransportWrite;

impl FieldWrite<MediaTransportBar, TransportState> for TransportWrite {
    const FIELD: &'static str =
        "MediaTransportBar.playing+seekable+disabled+duration+volume+density";

    fn write(target: &mut MediaTransportBar, state: TransportState) {
        target.playing = state.playing;
        target.seekable = state.seekable;
        target.disabled = state.disabled;
        target.duration = state.duration;
        target.volume = state.volume;
        target.density = state.density;
    }

    fn differs(target: &MediaTransportBar, state: &TransportState) -> bool {
        TransportState::read(target) != *state
    }
}

/// 传输条的当前时间。热信号给的是毫秒，条上按秒。
struct PositionMs;

impl FieldWrite<MediaTransportBar, f64> for PositionMs {
    const FIELD: &'static str = "MediaTransportBar.position(ms)";

    fn write(target: &mut MediaTransportBar, position_ms: f64) {
        target.position = position_ms / 1000.0;
    }

    fn differs(target: &MediaTransportBar, position_ms: &f64) -> bool {
        target.position != position_ms / 1000.0
    }
}

/// 媒体行：NanaUI 的 `ListItem`，行首 58px 封面，内容是粗体标题和次行。点它打开当前条目的预览；
/// 没有条目时整行停用，字和类型方块按主题停用档在卡片底色上淡化。
fn media(signals: BarSignals) -> AnyView {
    let view = signals.view;
    let idle = move || !view.with(BarProps::has_item);
    let dim = move || parts::dim_on(SemanticColorRole::Surface, idle());
    let title = move || view.with(BarProps::title);
    let look = move |role| move || TextLook { role, dim: dim() };
    // 两行字的宽度来自剩下的空间，不换行，超出时省略号收尾。
    let meta = widget(
        Stack::column(0.0)
            .gap_step(SpacingRole::Copy)
            .min_width(LengthSpec::Px(0.0))
            .grow(1.0)
            .shrink(1.0)
            .with_layout(|layout| layout.flex_basis = Some(LengthSpec::Px(0.0))),
    )
    .children((
        widget(parts::line(
            "",
            TypeRole::Section,
            TextWeight::Bold,
            SemanticColorRole::Text,
            LINE,
        ))
        .prop::<String, fields::text::value>(title)
        .prop::<TextLook, TextLookWrite>(look(SemanticColorRole::Text))
        .key("player-title"),
        widget(parts::line(
            "",
            TypeRole::Meta,
            TextWeight::Medium,
            SemanticColorRole::Muted,
            LINE,
        ))
        .prop::<String, fields::text::value>(move || view.with(BarProps::subtitle))
        .prop::<TextLook, TextLookWrite>(look(SemanticColorRole::Muted))
        .key("player-subtitle"),
    ));
    let mut row = ListItem::new("")
        .auto_height(true)
        .gap(tiers::space_px(SpacingStep::Xl));
    let layout = Arc::make_mut(&mut row.style.layout);
    tiers::gap(layout, SpacingStep::Xl);
    layout.width = Some(LengthSpec::Fill);
    layout.min_width = Some(LengthSpec::Px(0.0));
    // 路径空、只是 http(s)、读失败、不是图片或编不成图时写类型字。不下载，也不等文件列表把纹理传上来。
    let cover = parts::cover(
        58.0,
        "player-cover".into(),
        "播放条封面",
        move || {
            view.with(|view| {
                view.item
                    .as_ref()
                    .and_then(|item| item.thumbnail_path.clone())
            })
        },
        move || view.with(BarProps::media_label),
        dim,
    );
    widget(row)
        .prop::<String, fields::list_item::label>(title)
        .prop::<bool, fields::list_item::disabled>(idle)
        .leading(cover)
        .content(meta)
        .key("player-media")
        .on_cx(|_, _: &Activate, cx| {
            cx.dispatch_program_all(player_message(PlayerMessage::OpenPreview { item_id: None }))
        })
        .into_any()
}

/// 前导槽里的循环模式、上一首、播放 / 暂停、下一首和当前队列，都是 NanaUI 的 `IconButton`
/// （队列是 `Popover` 的图标触发器）。
///
/// 只有循环模式有悬停提示（当前模式名）。每个按钮都有无障碍名，读屏读得出名字。
fn transport(signals: BarSignals) -> AnyView {
    let view = signals.view;
    let skip_disabled = move || view.with(BarProps::skip_disabled);
    let mode = move || view.with(|view| mode_look(view.mode));
    let play = move || {
        if view.with(|view| view.playing) {
            (icons::PAUSE, "暂停")
        } else {
            (icons::PLAY, "播放")
        }
    };
    widget(
        Stack::row(0.0)
            .gap_step(SpacingStep::Xs)
            .grow(0.0)
            .shrink(0.0)
            .align(AlignSpec::Center),
    )
    .children((
        widget(transport_button(mode().0, mode().1))
            .prop::<Icon, fields::icon_button::icon>(move || mode().0)
            .prop::<Arc<str>, fields::icon_button::label>(move || Arc::from(mode().1))
            .prop::<&'static str, ButtonTooltip>(move || mode().1)
            .prop::<bool, fields::icon_button::disabled>(move || !view.with(BarProps::has_item))
            .key("player-cycle-mode")
            .on_cx(|_, _: &Activate, cx| {
                cx.dispatch_program_all(player_message(PlayerMessage::CycleMode))
            }),
        widget(transport_button(icons::SKIP_BACK, "上一首"))
            .prop::<bool, fields::icon_button::disabled>(skip_disabled)
            .key("player-previous")
            .on_cx(|_, _: &Activate, cx| {
                cx.dispatch_program_all(player_message(PlayerMessage::PlayPrevious))
            }),
        widget(transport_button(play().0, play().1))
            .prop::<Icon, fields::icon_button::icon>(move || play().0)
            .prop::<Arc<str>, fields::icon_button::label>(move || Arc::from(play().1))
            .prop::<bool, fields::icon_button::disabled>(move || {
                view.with(|view| view.skip_disabled() && !view.retry)
            })
            .key("player-play")
            .on_cx(move |_, _: &Activate, cx| {
                let playing = view.with_untracked(|view| view.playing);
                cx.dispatch_program_all(player_message(PlayerMessage::SetPlaying(!playing)))
            }),
        widget(transport_button(icons::SKIP_FORWARD, "下一首"))
            .prop::<bool, fields::icon_button::disabled>(skip_disabled)
            .key("player-next")
            .on_cx(|_, _: &Activate, cx| {
                cx.dispatch_program_all(player_message(PlayerMessage::PlayNext {
                    natural_end: false,
                }));
            }),
        parts::queue_popover(signals),
    ))
    .key("player-transport")
    .into_any()
}

/// 循环模式的图标和名字。
pub(in crate::shell) fn mode_look(mode: PlaybackMode) -> (Icon, &'static str) {
    match mode {
        PlaybackMode::Shuffle => (icons::SHUFFLE, "随机播放"),
        PlaybackMode::SingleLoop => (icons::REPEAT_1, "单曲循环"),
        PlaybackMode::ListLoop => (icons::REPEAT, "列表循环"),
    }
}

/// 传输按钮：小号 `IconButton`，外观按主题配方。`label` 是无障碍名。
fn transport_button(icon: Icon, label: &str) -> IconButton {
    IconButton::new(icon, label).size(ControlSize::Small)
}

/// 图标按钮的悬停提示。
struct ButtonTooltip;

impl FieldWrite<IconButton, &'static str> for ButtonTooltip {
    const FIELD: &'static str = "IconButton.tooltip";

    fn write(target: &mut IconButton, label: &'static str) {
        *target = target.clone().with_tooltip(label);
    }

    fn differs(target: &IconButton, label: &&'static str) -> bool {
        target
            .tooltip
            .as_ref()
            .is_none_or(|tooltip| tooltip.label.as_ref() != *label)
    }
}

fn player_message(message: PlayerMessage) -> ShellMessage {
    ShellMessage::Player(message)
}

#[cfg(test)]
pub(crate) fn props_for_test(model: &ShellViewModel) -> BarProps {
    BarProps::from_model(model)
}

#[cfg(test)]
mod cover_and_queue_tests;

#[cfg(test)]
mod narrow_card_layout_tests;

#[cfg(test)]
mod seek_drag_tests;
