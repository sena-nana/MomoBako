//! 语言占比的横条和图例。作品页的右栏和插件模板里的 `ShareBar` 用同一种画法。

use nana_ui::runtime::view::{AnyView, IntoView, dynamic, widget};
use nana_ui::runtime::{LengthSpec, RadiusTier, SemanticColorRole, Stack};
use nana_ui_core::{OverflowSpec, PaintColor, SpacingStep};
use nana_ui_template::Props;
use serde_json::Value;

use super::files_view::style::{self, row};
use crate::backend::services::mutsuki_host::WorkLanguage;

/// 比例条的高。
const BAR: f32 = 8.0;
/// 插件用别的名字写「剩下的」时，也并进「别的」。
const REST: &str = "其他";

/// 比例条上的几种语言。小得画不出来的并进「别的」。
pub(super) fn shares(languages: &[WorkLanguage]) -> Vec<WorkLanguage> {
    const SMALLEST: f32 = 3.0;
    const MOST: usize = 4;
    let total: f32 = languages.iter().map(|one| one.percent.max(0.0)).sum();
    let named = languages.iter().filter(|one| one.name != REST);
    let mut kept: Vec<WorkLanguage> = named
        .take(MOST)
        .enumerate()
        .filter(|(at, one)| *at == 0 || one.percent >= SMALLEST)
        .map(|(_, one)| one.clone())
        .collect();
    let rest = total - kept.iter().map(|one| one.percent).sum::<f32>();
    if rest >= 0.5 {
        kept.push(WorkLanguage {
            name: "别的".into(),
            percent: rest,
            color: String::new(),
        });
    }
    kept
}

/// 一条，按占比分成几段。
pub(super) fn bar(languages: &[WorkLanguage]) -> AnyView {
    let bar = row(SpacingStep::Xxs)
        .width(LengthSpec::Fill)
        .height(LengthSpec::Px(BAR))
        .radius(RadiusTier::Full)
        .with_layout(|layout| {
            layout.overflow_x = OverflowSpec::Hidden;
            layout.overflow_y = OverflowSpec::Hidden;
        });
    let parts = languages.iter().map(|one| {
        let part = Stack::row(0.0)
            .grow(one.percent.max(0.1))
            .shrink(1.0)
            .min_width(LengthSpec::Px(0.0))
            .height(LengthSpec::Fill)
            .with_layout(|layout| layout.flex_basis = Some(LengthSpec::Px(0.0)));
        widget(painted(part, one))
    });
    widget(bar).children(parts.collect::<Vec<_>>()).into_any()
}

/// 语言自己的颜色；没有给的用灰的。
pub(super) fn painted(stack: Stack, language: &WorkLanguage) -> Stack {
    match style::hex_rgba(&language.color) {
        Some(rgba) => stack.with_layout(|layout| {
            layout.paint_colors.background = Some(PaintColor::srgb(rgba));
        }),
        None => stack.surface(SemanticColorRole::Faint),
    }
}

/// 模板里的 `ShareBar`：`parts` 是 `[{ name, percent, color }]`，写错的当没有。
pub(super) fn share_bar(props: &Props) -> AnyView {
    let parts = props.get("parts");
    let shown = nana_ui::runtime::view::computed(move || {
        parts.with(|parts: &Value| {
            let parts = serde_json::from_value::<Vec<WorkLanguage>>(parts.clone());
            shares(&parts.unwrap_or_default())
        })
    });
    let bar = dynamic(shown, |parts: &Vec<WorkLanguage>| bar(parts));
    let frame = Stack::column(0.0)
        .width(LengthSpec::Fill)
        .min_width(LengthSpec::Px(0.0));
    let base = frame.clone();
    props
        .style(widget(frame), move |frame| {
            frame.prop::<nana_ui::runtime::NodeStyle, super::field_bind::StyleField>(move || {
                base.clone().node_style()
            })
        })
        .children((bar,))
        .into_any()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_languages_become_the_rest() {
        let one = |name: &str, percent| WorkLanguage {
            name: name.into(),
            percent,
            color: "#111111".into(),
        };
        let shares = shares(&[
            one("Rust", 71.0),
            one("TypeScript", 22.0),
            one("CSS", 2.0),
            one(REST, 5.0),
        ]);
        let names = shares.iter().map(|one| (one.name.as_str(), one.percent));
        assert_eq!(
            names.collect::<Vec<_>>(),
            [("Rust", 71.0), ("TypeScript", 22.0), ("别的", 7.0)]
        );
    }
}
