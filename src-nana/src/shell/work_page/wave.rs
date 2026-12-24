//! 当前那一轨的进度：两头是时间，中间是能拖的波形。没有波形时是一条进度线。
//!
//! 波形画在 NanaUI 的 `RangeField` 上，拖动、点按和键盘都是它的。放过的部分用强调色；只有换了一根竖条才重画。

use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use nana_ui::runtime::view::{AnyView, Computed, IntoView, Signal, computed, fields, widget};
use nana_ui::runtime::{
    AlignSpec, BoxPaint, LayoutBox, LengthSpec, NodeStyle, PaintColor, PaintContext, Painter,
    RangeField, SemanticColorRole, Text, TextHorizontalAlignment,
};
use nana_ui_core::{ControlSize, SemanticColorMix, SpacingStep};

use crate::shell::files_view::style::{self, row};
use crate::shell::page_track::{PageTrack, Playhead};
use crate::shell::player::{format_time, merge_peaks};
use crate::shell::player_view::bar::BarProps;
use crate::shell::waveform::BUCKETS;
use crate::theme_map::tiers::{self, Height};

/// 一根竖条的宽、两根之间的空，和最矮的高。
const BAR: f32 = 3.0;
const GAP: f32 = 2.0;
const LOWEST: f32 = 3.0;
/// 没有波形时进度线的粗细，和当前位置那一根的宽。
const LINE: f32 = 4.0;
const HEAD: f32 = 3.0;
/// 两头时间的宽，放得下「1:23:45」。
const TIME_WIDTH: f32 = 46.0;
/// 进度那一行。`position` 是播放器这一刻的毫秒，播放器在放别的时停在开头。
pub(super) fn progress(
    bar: Signal<BarProps>,
    position: Signal<f64>,
    track: Signal<PageTrack>,
    peaks: Signal<Option<Arc<[u8]>>>,
) -> AnyView {
    let head = Playhead::new(bar, position, track);
    let played = computed(move || {
        let total = head.duration();
        if total > 0.0 {
            (head.now() / total * BUCKETS as f64).round() as u16
        } else {
            0
        }
    });
    let look = move || range_style(peaks.get(), played.get());
    let range = head.range("work-progress", LINE, look);
    let time = |role, align, key: &'static str| {
        let mut text = style::small_muted("").color(role).nowrap(true);
        let layout = Arc::make_mut(&mut text.style.layout);
        layout.width = Some(LengthSpec::Px(TIME_WIDTH));
        layout.min_width = Some(LengthSpec::Px(TIME_WIDTH));
        layout.flex_shrink = Some(0.0);
        text.style.text_horizontal_alignment = align;
        (text, key)
    };
    let clock = |(text, key): (Text, &'static str), value: Computed<String>| {
        widget(text)
            .prop::<String, fields::text::value>(move || value.get())
            .key(key)
    };
    let elapsed = computed(move || format_time(head.now().max(0.0) as u64));
    let total = computed(move || match head.duration() {
        length if length > 0.0 => format_time(length as u64),
        _ => String::new(),
    });
    widget(
        row(SpacingStep::Md)
            .align(AlignSpec::Center)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0))
            .grow(0.0)
            .shrink(0.0),
    )
    .children((
        clock(
            time(
                SemanticColorRole::Accent,
                TextHorizontalAlignment::Start,
                "work-elapsed",
            ),
            elapsed,
        ),
        range,
        clock(
            time(
                SemanticColorRole::Muted,
                TextHorizontalAlignment::End,
                "work-duration",
            ),
            total,
        ),
    ))
    .key("work-progress-row")
    .into_any()
}

/// 还没放到的部分。底是强调色浅底，边框色在深色主题里看不清，用弱化字色淡下来。
const REST: PaintColor = PaintColor::Mix(SemanticColorMix::alpha(SemanticColorRole::Muted, 0.42));

/// 滑杆的样式：占满中间，不留内边距，外观换成波形。
fn range_style(peaks: Option<Arc<[u8]>>, played: u16) -> NodeStyle {
    let mut style = RangeField::new(0.0, 0.0, 1.0, 1.0).style;
    let layout = Arc::make_mut(&mut style.layout);
    tiers::height(layout, Height::Control(ControlSize::Large));
    layout.width = Some(LengthSpec::Fill);
    layout.min_width = Some(LengthSpec::Px(0.0));
    layout.flex_grow = Some(1.0);
    layout.flex_shrink = Some(1.0);
    layout.flex_basis = Some(LengthSpec::Px(0.0));
    style.painter = Some(Wave { peaks, played }.into());
    style
}

/// 波形，或者一条进度线。`played` 是放过了 [`BUCKETS`] 格里的几格。
#[derive(Clone, Debug)]
struct Wave {
    peaks: Option<Arc<[u8]>>,
    played: u16,
}

impl Painter for Wave {
    /// 算法：宽度放得下几根竖条，就把波形并成几格，每格一根，上下居中，高按最响的一格成比例；
    /// 中点在当前位置左边的是放过的。键盘焦点时在当前位置多画一根通高的线。
    fn paint(&self, cx: &mut PaintContext<'_>) {
        let bounds = cx.bounds();
        if bounds.width <= 0.0 || bounds.height <= 0.0 {
            return;
        }
        let state = cx.state();
        let done = if state.disabled {
            PaintColor::Role(SemanticColorRole::Faint)
        } else {
            PaintColor::Role(SemanticColorRole::Accent)
        };
        let split = bounds.width * f32::from(self.played) / BUCKETS as f32;
        let mut bar = |x: f32, width: f32, height: f32, role: PaintColor| {
            let rect = LayoutBox {
                x: bounds.x + x,
                y: bounds.y + (bounds.height - height) / 2.0,
                width,
                height,
            };
            cx.rounded_rect(rect, width.min(height) / 2.0, BoxPaint::fill(role));
        };
        match &self.peaks {
            Some(peaks) => {
                let count = ((bounds.width + GAP) / (BAR + GAP)).floor().max(1.0) as usize;
                let pitch = (bounds.width + GAP) / count as f32;
                for (index, peak) in merge_peaks(peaks, count).into_iter().enumerate() {
                    let x = index as f32 * pitch;
                    let height = (bounds.height * f32::from(peak) / 255.0).max(LOWEST);
                    let role = if x + BAR / 2.0 < split { done } else { REST };
                    bar(x, BAR, height, role);
                }
            }
            None => {
                bar(0.0, bounds.width, LINE, REST);
                if split > 0.0 {
                    bar(0.0, split.max(LINE), LINE, done);
                }
            }
        }
        if state.focused && !state.disabled {
            let x = (split - HEAD / 2.0).clamp(0.0, bounds.width - HEAD);
            bar(
                x,
                HEAD,
                bounds.height,
                PaintColor::Role(SemanticColorRole::Accent),
            );
        }
    }

    fn paint_key(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        self.peaks.hash(&mut hasher);
        self.played.hash(&mut hasher);
        hasher.finish()
    }
}
