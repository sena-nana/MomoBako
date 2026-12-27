//! 不是素材、却排在素材前面的一张卡片：从外面拖东西进来时的「放在这里」，和刚收的东西库里已经有了时的说明。
//!
//! 它们和素材卡片走同一套排法，所以放在哪、多宽都跟着展示方式；不能选中，不能拖，右键没有菜单。

use nana_ui::runtime::view::{AnyView, IntoView, StorePath, fields, widget};
use nana_ui::runtime::{
    Activate, AlignSpec, JustifySpec, LengthSpec, RadiusTier, SemanticColorRole, Stack,
};
use nana_ui_core::{BorderStyle, SemanticColorMix, SpacingStep, TextWeight};

use super::super::super::ShellViewModel;
use super::super::super::archive_page;
use super::super::super::files::{DisplayMode, FileContext, FileRow};
use super::super::super::gather::{GatherMessage, Outcome, gather_message};
use super::super::super::library_views::ViewBody;
use super::super::style;
use super::{CardCell, CardFace, CardItem, CardView, PreviewLook, preview_box, tiles};
use crate::backend::services::repository::DuplicateChoice;
use crate::theme_map::tiers;

/// 卡片仓里这类卡片的 `kind`。
pub(super) const KIND: &str = "notice";
/// 瀑布流里「库里有了」这张多高，放得下两行字、一句说明和一排动作。
const KNOWN_HEIGHT: f32 = 196.0;
/// 说明里的小图。
const THUMBNAIL: (f32, f32) = (44.0, 54.0);
/// 「放在这里」的宽高比。
const HERE_ASPECT: f32 = 0.85;

/// 写什么。
#[derive(Clone, Debug, PartialEq)]
pub(in crate::shell::files_view) enum Notice {
    /// 从外面拖着东西停在列表上，松手就收进这里。
    Here,
    /// 库里已经有了，没有再收。
    Known { title: String, note: String },
}

impl Notice {
    /// 现在该有的那一张，连同它的卡片。
    pub(in crate::shell::files_view) fn face(model: &ShellViewModel) -> Option<CardFace> {
        let ctx = FileContext::from_model(model);
        let mode = model.files.layout();
        let listed = matches!(model.library_views.body(), None | Some(ViewBody::Files));
        let placed = !matches!(mode, DisplayMode::Timeline | DisplayMode::Modular);
        if ctx.is_virtual() || ctx.trash || !listed || !placed {
            return None;
        }
        if model.input.dragging_files && model.input.hover_folder.is_none() {
            return Some(face(Self::Here, PreviewLook::default()));
        }
        let known = known_shown(model).filter(|_| mode == DisplayMode::Masonry)?;
        Some(known_face(model, known))
    }
}

/// 正看着的文件夹里，刚才那一批有几件库里本来就有、还没改主意。
pub(in crate::shell::files_view) fn known_shown(model: &ShellViewModel) -> Option<&Outcome> {
    let ctx = FileContext::from_model(model);
    if ctx.is_virtual() || ctx.trash || archive_page::inside(model).is_some() {
        return None;
    }
    let outcome = model.gather.outcome_in(&model.files.current_path)?;
    (!outcome.known.is_empty()).then_some(outcome)
}

/// 「库里有了」不在网格里写时，写进标题下面那句话。
pub(in crate::shell::files_view) fn known_in_sentence(model: &ShellViewModel) -> bool {
    known_shown(model).is_some() && Notice::face(model).is_none()
}

fn face(notice: Notice, preview: PreviewLook) -> CardFace {
    let row = FileRow {
        kind: KIND.into(),
        path: "notice".into(),
        ..FileRow::default()
    };
    let aspect = match notice {
        Notice::Here => HERE_ASPECT,
        Notice::Known { .. } => 1.0,
    };
    CardFace {
        key: match notice {
            Notice::Here => "notice:here".into(),
            Notice::Known { .. } => "notice:known".into(),
        },
        preview: PreviewLook { aspect, ..preview },
        notice: Some(notice),
        ..CardFace::of(&row)
    }
}

fn known_face(model: &ShellViewModel, outcome: &Outcome) -> CardFace {
    let first = &outcome.known[0];
    let row = FileRow {
        kind: if first.asset_id.is_some() {
            "file".into()
        } else {
            "directory".into()
        },
        extension: std::path::Path::new(&first.path)
            .extension()
            .map(|extension| extension.to_string_lossy().to_lowercase()),
        path: first.path.clone(),
        texture_ready: first
            .thumbnail_path
            .as_deref()
            .is_some_and(|path| model.files.cover_ready(path)),
        thumbnail_path: first.thumbnail_path.clone(),
        ..FileRow::default()
    };
    let notice = Notice::Known {
        title: outcome.known_title(),
        note: outcome.known_note(),
    };
    face(notice, PreviewLook::of(&row))
}

/// 瀑布流里多高；图占满的那种按宽高比，说明固定。
pub(in crate::shell::files_view) fn masonry_height(face: &CardFace) -> Option<f32> {
    matches!(face.notice, Some(Notice::Known { .. })).then_some(KNOWN_HEIGHT)
}

/// 画出来。字和小图绑在卡片仓上，又收了一批时不重建。
pub(super) fn draw(cell: &CardCell, item: CardItem, current: &CardView) -> AnyView {
    match &current.face.notice {
        Some(Notice::Known { .. }) => known(cell, item),
        _ => here(cell),
    }
}

/// 虚线框。
fn dashed(role: SemanticColorRole, width: u8, height: f32) -> Stack {
    let frame = Stack::column(0.0)
        .radius(RadiusTier::Lg)
        .width(LengthSpec::Fill)
        .height(LengthSpec::Px(height))
        .min_width(LengthSpec::Px(0.0))
        .with_layout(|layout| {
            tiers::border(layout, width);
            layout.border_style = Some(BorderStyle::Dashed);
        });
    let mut style = frame.node_style();
    style.set_border(Some(role));
    frame.style(style)
}

fn here(cell: &CardCell) -> AnyView {
    let geometry = cell.geometry;
    let height = match (geometry.look, geometry.height) {
        (Some(_), _) => geometry.preview_height + tiles::RING * 2.0,
        (None, 0.0) if geometry.width > 0.0 => super::tile_height(geometry.preview_height, 0),
        (None, 0.0) => super::LIST_MIN_HEIGHT,
        (None, height) => height,
    };
    let frame = dashed(SemanticColorRole::Accent, 2, height)
        .align(AlignSpec::Center)
        .justify(JustifySpec::Center);
    let mut style = frame.node_style();
    style.interaction.base.background_mix =
        Some(SemanticColorMix::alpha(SemanticColorRole::Accent, 0.1));
    let words = style::text(
        "放在这里",
        13.0,
        TextWeight::Bold,
        SemanticColorRole::Accent,
        13.0 * style::LINE_BODY,
    );
    widget(frame.style(style))
        .children((widget(words),))
        .key("file-drop-here")
        .into_any()
}

fn known(cell: &CardCell, item: CardItem) -> AnyView {
    let read = move |pick: fn(&Notice) -> &str| {
        move || {
            item.try_with(|card| {
                card.face
                    .notice
                    .as_ref()
                    .map(|notice| pick(notice).to_string())
            })
            .flatten()
            .unwrap_or_default()
        }
    };
    let title = read(|notice| match notice {
        Notice::Known { title, .. } => title,
        Notice::Here => "",
    });
    let note = read(|notice| match notice {
        Notice::Known { note, .. } => note,
        Notice::Here => "",
    });
    let look = move || {
        item.try_with(|card| card.face.preview.clone())
            .unwrap_or_default()
    };
    let bold = |text: &str| {
        style::text(
            text,
            14.0,
            TextWeight::Bold,
            SemanticColorRole::Text,
            14.0 * 1.4,
        )
    };
    let head = widget(style::row(SpacingStep::Lg).align(AlignSpec::Center)).children((
        preview_box(
            look,
            Some(THUMBNAIL.0),
            THUMBNAIL.1,
            super::THUMBNAIL_ICON,
            RadiusTier::Md,
            &cell.key,
        ),
        widget(Stack::column(0.0).min_width(LengthSpec::Px(0.0))).children((
            widget(bold("")).prop::<String, fields::text::value>(title),
            widget(bold("没有再收")),
        )),
    ));
    let links = choices().into_iter().map(|(key, label, message)| {
        style::text_action(
            key,
            move || label.into(),
            SemanticColorRole::Accent,
            || Some(true),
            move || Some(gather_message(message.clone())),
        )
    });
    let frame = dashed(SemanticColorRole::BorderStrong, 2, cell.geometry.height)
        .gap_theme(SpacingStep::Md)
        .with_layout(|layout| tiers::padding(layout, &tiers::Edge::ALL, SpacingStep::Lg));
    widget(frame)
        .children((
            head,
            widget(style::wrapping(style::small_muted("")))
                .prop::<String, fields::text::value>(note),
            widget(style::row(SpacingStep::Lg).wrap(true)).children(links.collect::<Vec<_>>()),
        ))
        .key("file-known")
        .into_any()
}

/// 改主意的三样：键、字、要发的消息。
fn choices() -> [(&'static str, &'static str, GatherMessage); 3] {
    [
        (
            "gather-keep",
            "还是收",
            GatherMessage::Again(DuplicateChoice::KeepBoth),
        ),
        (
            "gather-replace",
            "换掉旧的",
            GatherMessage::Again(DuplicateChoice::Replace),
        ),
        ("gather-show", "去看它", GatherMessage::ShowKnown),
    ]
}

/// 写在句子里时，和句子里别的动作一样，下面一条细线。
pub(in crate::shell::files_view) fn sentence_choices(
    shown: impl Fn() -> bool + Clone + Send + 'static,
) -> Vec<AnyView> {
    let word = |(key, label, message): (&str, &'static str, GatherMessage)| {
        let shown = shown.clone();
        style::word_action(
            format!("{key}-word"),
            label,
            move || shown().then_some(true),
            move || Some(gather_message(message.clone())),
        )
    };
    choices().into_iter().map(word).collect()
}
