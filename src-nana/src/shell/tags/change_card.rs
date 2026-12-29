//! 并过去、删掉以前的那张卡片：先说清会改掉什么，再动手。浮在标签上面，画板 OrgMerge。

use nana_ui::runtime::view::Signal;
use nana_ui::runtime::view::{AnyView, IntoView, computed, dynamic, widget};
use nana_ui::runtime::{
    Activate, AlignSpec, LengthSpec, PositionSpec, RadiusTier, SemanticColorRole, Stack,
};
use nana_ui_core::{ControlPadding, ControlSize, ElevationRole, SpacingStep, TextWeight};

use super::super::ShellViewModel;
use super::super::files_view::style::{self, ButtonLook, Height, Inset};
use super::change::{ChangeCard, ChangeMessage, change_message};
use super::page::PageView;
use crate::backend::services::repository::TagChangePreview;
use crate::theme_map::tiers::{self, Elevated, Hairline};

/// 卡片多宽、离上面和右边多远，画板给的尺寸。
const WIDTH: f32 = 404.0;
const TOP: f32 = 158.0;
const RIGHT: f32 = 128.0;
const RADIUS: RadiusTier = RadiusTier::Xxl;

/// 主要动作：强调色的底。
pub(in crate::shell) const PRIMARY: ButtonLook = ButtonLook {
    height: Height::Control(ControlSize::Large),
    padding_x: Inset::Control(ControlPadding::Roomy),
    foreground: SemanticColorRole::AccentText,
    background: Some(SemanticColorRole::Accent),
    hover: Some(SemanticColorRole::AccentStrong),
    ..ButtonLook::TOOLBAR
};

#[derive(Clone, Debug, PartialEq)]
pub(super) struct CardView {
    title: String,
    lead: String,
    /// 会改掉的地方，一处一行。
    places: Vec<String>,
    tail: String,
    confirm: &'static str,
    /// 反过来留哪个；删掉时没有。
    swap: Option<String>,
    error: bool,
    ready: bool,
}

pub(super) fn project(model: &ShellViewModel) -> Option<CardView> {
    let card = model.tags.change.card()?;
    let preview = card.preview.as_ref();
    let known = preview.and_then(|preview| preview.as_ref().ok());
    let error = preview.and_then(|preview| preview.as_ref().err());
    let ChangeCard { from, into, .. } = card;
    let lead = match (known, error, into) {
        (_, Some(error), _) => format!("算不出会改掉哪些：{error}"),
        (None, ..) => "正在看会改掉哪些…".into(),
        (Some(preview), _, Some(_)) => {
            let both = match preview.overlap {
                0 => String::new(),
                both => format!("两个都有的 {both} 项只留一个，"),
            };
            format!("{both}并完是 {} 项。会一起改掉：", preview.result)
        }
        (Some(_), _, None) => "会从这些地方去掉：".into(),
    };
    let places = known.map(|preview| places(preview, into.is_some()));
    Some(CardView {
        title: match into {
            Some(into) => format!("把「{from}」并进「{into}」？"),
            None => format!("删掉「{from}」？"),
        },
        lead,
        places: places.unwrap_or_default(),
        tail: match into {
            Some(into) => format!("以后再收到「{from}」，自动写成「{into}」。并完能撤"),
            None => "删完能撤".into(),
        },
        confirm: match into {
            Some(_) => "并过去",
            None => "删掉",
        },
        swap: into.as_ref().map(|_| format!("反过来，留「{from}」")),
        error: error.is_some(),
        ready: known.is_some(),
    })
}

/// 会改掉的地方。删掉时条件留着不动，照实说。
fn places(preview: &TagChangePreview, merging: bool) -> Vec<String> {
    let used = &preview.used;
    let mut places = Vec::new();
    places.push(match (used.count, used.trashed_count) {
        (count, 0) => format!("{count} 项素材"),
        (0, trashed) => format!("回收站里的 {trashed} 项"),
        (count, trashed) => format!("{count} 项素材，还有回收站里的 {trashed} 项"),
    });
    for folder in &used.smart_folders {
        places.push(match merging {
            true => format!("智能文件夹「{}」的条件", folder.name),
            false => format!("智能文件夹「{}」的条件留着，会列不出东西", folder.name),
        });
    }
    for path in &used.folders {
        places.push(format!("「{}」收进来自动加的标签", last_part(path)));
    }
    for rule in &used.watch_rules {
        let source = last_part(&rule.source_path);
        places.push(format!("盯着「{source}」收进来自动加的标签"));
    }
    for action in &used.actions {
        places.push(format!("仓库动作「{}」", action.name));
    }
    places
}

/// 路径的最后一级；最外层是「资源库」。
pub(super) fn last_part(path: &str) -> &str {
    let mut parts = path.rsplit(['/', '\\']).filter(|part| !part.is_empty());
    parts.next().unwrap_or("资源库")
}

/// 浮在标签上面的卡片，没有在问时不占位。
pub(super) fn card(view: Signal<PageView>) -> AnyView {
    let card = computed(move || view.with(|view| view.card.clone()));
    let shown = move || card.with(Option::is_some);
    let content = dynamic(card, |card: &Option<CardView>| match card {
        Some(card) => content(card),
        None => ().into_any(),
    });
    let place = Stack::column(0.0)
        .width(LengthSpec::Px(WIDTH))
        .with_layout(|layout| {
            layout.position = PositionSpec::Absolute;
            layout.offset_top = Some(LengthSpec::Px(TOP));
            layout.offset_right = Some(LengthSpec::Px(RIGHT));
        });
    widget(place)
        .visible(shown)
        .children((content,))
        .key("tags-card-slot")
        .into_any()
}

fn content(card: &CardView) -> AnyView {
    let ready = card.ready;
    let muted = |text: &str| {
        let text = style::body(text).color(SemanticColorRole::Muted);
        widget(style::wrapping(text))
    };
    let place = |text: &String| {
        widget(style::row(SpacingStep::Md))
            .children((
                widget(style::body("·")),
                widget(style::wrapping(style::body(text.clone()))),
            ))
            .into_any()
    };
    let title = style::wrapping(style::text(
        card.title.clone(),
        16.0,
        TextWeight::Bold,
        SemanticColorRole::Text,
        16.0 * style::LINE_BODY,
    ));
    let confirm = widget(style::styled_button(card.confirm, None, PRIMARY).disabled(!ready))
        .key("tags-card-confirm")
        .on_cx(|_, _: &Activate, cx| {
            cx.dispatch_program_all(change_message(ChangeMessage::Confirm));
        });
    let swap = card.swap.clone();
    let shown = swap.is_some();
    let buttons = widget(style::row(SpacingStep::Xxl).align(AlignSpec::Center)).children((
        confirm,
        style::text_action(
            "tags-card-swap",
            move || swap.clone().unwrap_or_default(),
            SemanticColorRole::Accent,
            move || shown.then_some(ready),
            || Some(change_message(ChangeMessage::Swap)),
        ),
        style::text_action(
            "tags-card-dismiss",
            || "算了".into(),
            SemanticColorRole::Muted,
            || Some(true),
            || Some(change_message(ChangeMessage::Dismiss)),
        ),
    ));
    let lead = match card.error {
        true => widget(style::wrapping(
            style::body(card.lead.clone()).color(SemanticColorRole::Danger),
        )),
        false => muted(&card.lead),
    };
    let places = card.places.iter().map(place).collect::<Vec<_>>();
    let shape = tiers::pad_xy(
        style::column(SpacingStep::Lg),
        SpacingStep::Xxl,
        SpacingStep::Xxl,
    )
    .width(LengthSpec::Fill)
    .surface(SemanticColorRole::Background)
    .hairline(SemanticColorRole::BorderSoft)
    .radius(RADIUS)
    .painter(Elevated::rounded(ElevationRole::Surface, RADIUS));
    widget(shape)
        .children((
            widget(title).key("tags-card-title"),
            lead.key("tags-card-lead"),
            widget(style::column(SpacingStep::Xs)).children(places),
            muted(&card.tail).key("tags-card-tail"),
            buttons,
        ))
        .key("tags-card")
        .into_any()
}
