//! 右边一栏：系列的封面和名字、这个文件的几个字段，查到的候选用蓝字写在字段下面，点「换成这个」只换这一个。
//! 往下是评分、备注、标签、文件事实和更多信息。

use nana_ui::runtime::view::fields::{self, HiddenWhenEmpty};
use nana_ui::runtime::view::{AnyView, IntoView, Signal, computed, dynamic, each, widget};
use nana_ui::runtime::{Activate, AlignSpec, LengthSpec, RadiusTier, SemanticColorRole, Stack};
use nana_ui_core::{SpacingStep, TextWeight};

use super::strip::strip;
use super::{Medium, PageSignals};
use crate::shell::ShellViewModel;
use crate::shell::completion::{
    self, CompletionMessage, CompletionSignals, FieldOffer, FieldOffers, completion_message,
};
use crate::shell::field_labels::{field_label, field_text};
use crate::shell::files::FileContext;
use crate::shell::files_view::style::{self, column, row};
use crate::shell::files_view::{PreviewLook, thumbnail_box};
use crate::shell::inspect_library;
use crate::shell::inspect_metadata_view::{self, current_card_metadata};
use crate::shell::plugin_ui::plugin_block_list;
use crate::shell::read_page;
use crate::shell::work_page::PageParts;

/// 字段名那一列的宽，放得下四个字。
const LABEL: f32 = 54.0;
/// 名字那一行已经写了的字段。
const IN_NAME: [&str; 6] = [
    "title",
    "episodeNumber",
    "episodeTitle",
    "volumeNumber",
    "chapterNumber",
    "chapterTitle",
];
/// 当作系列名字的字段。
const HEADING: [&str; 2] = ["title", "workTitle"];

/// 一个字段：键、名字和值。
#[derive(Clone, Debug, PartialEq)]
struct Fact {
    key: String,
    label: String,
    value: String,
}

/// 右边一栏的投影。候选在 [`CompletionSignals`] 里，这里不抄。
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct AsideView {
    cover: Option<PreviewLook>,
    /// 系列名；不成组时没有。照一本书写时是这一本的名字。
    heading: String,
    /// 照一本书写时，下面那排同系列的几本叫什么系列。
    series: String,
    /// 宿主自己排的字段；`None` 时照插件的信息块画。
    facts: Option<Vec<Fact>>,
}

impl AsideView {
    pub(super) fn project(model: &ShellViewModel) -> Self {
        let Some(medium) = super::medium(model) else {
            return Self::default();
        };
        let cover = cover(model).map(|path| {
            let mut look = PreviewLook::default();
            look.texture = Some(path.clone()).filter(|path| model.files.cover_ready(path));
            look.icon = Some(medium.icon());
            look.slot = Some(path);
            look
        });
        let series = crate::shell::group_list::shown_heading(model)
            .map(|(title, _)| title)
            .unwrap_or_default();
        let (heading, series) = if read_page::bookish(model) {
            (read_page::own_title(model), series)
        } else {
            (series, String::new())
        };
        Self {
            cover,
            heading,
            series,
            facts: facts(model, medium),
        }
    }
}

/// 系列封面。视频是给这个文件另选过的缩略图：没有选过时缩略图就是它自己的一帧，画面上已经有了，不再放一遍。
/// 书是这一套第一本的封面，不成套或者照一本书写时是它自己的。
pub(super) fn cover(model: &ShellViewModel) -> Option<String> {
    let path = model.inspect.open_path()?;
    if super::medium(model) == Some(Medium::Book) {
        let (_, rows) = crate::shell::group_list::episode_list(model);
        let own = read_page::bookish(model);
        let mut rows = rows.into_iter().filter(|row| row.asset_id.is_some());
        if let Some(first) = rows.find(|row| !own || row.current) {
            return first.thumbnail;
        }
    }
    let context = FileContext::from_model(model);
    let rows = model.files.listed_rows(&context);
    let row = rows.iter().find(|row| row.path == path)?;
    let own = row.thumbnail_custom || super::medium(model) == Some(Medium::Book);
    row.thumbnail_path.clone().filter(|_| own)
}

/// 字段照类型声明的次序，名字那一行写了的不再写。书不成套时那一行只有文件名，字段全写；成套的末尾写有几本。
fn facts(model: &ShellViewModel, medium: Medium) -> Option<Vec<Fact>> {
    let grouped = crate::shell::group_list::shown_heading(model).is_some();
    let bookish = read_page::bookish(model);
    let named = medium == Medium::Video || grouped || bookish;
    // 同系列的几本就列在下面，不用再写有几本。
    let tally =
        crate::shell::group_list::tally(model).filter(|_| medium == Medium::Book && !bookish);
    let kind = completion::current_kind(model);
    let mut keys = model.admin.plugin_uis.plain_fields(kind.as_deref())?;
    // 系列名写在下面那排同系列的上面。
    keys.retain(|key| !(bookish && grouped && *key == "series"));
    let metadata = current_card_metadata(model);
    let mut facts = keys
        .into_iter()
        .filter(|key| !(named && IN_NAME.contains(key)))
        .filter_map(|key| Some((key, field_text(key, metadata.get(key)?))))
        .filter(|(_, value)| !value.is_empty())
        .map(|(key, value)| Fact {
            key: key.into(),
            label: field_label(key).into(),
            value,
        })
        .chain(tally.map(|(label, value)| Fact {
            key: "group-count".into(),
            label,
            value,
        }))
        .collect::<Vec<_>>();
    if bookish {
        join_published(&mut facts);
    }
    Some(facts)
}

/// 出版社和日期写成一行：「出版　海雾文库，2021 年 4 月」。
fn join_published(facts: &mut Vec<Fact>) {
    let find = |key: &str| facts.iter().position(|fact| fact.key == key);
    if let (Some(publisher), Some(date)) = (find("publisher"), find("publishedAt")) {
        facts[publisher].label = "出版".into();
        let date = facts[date].value.clone();
        facts[publisher].value.push_str(&format!("，{date}"));
        facts.retain(|fact| fact.key != "publishedAt");
    }
}

/// 一行字段，后面可能跟着候选。
#[derive(Clone, Debug, PartialEq)]
struct Line {
    fact: Fact,
    offer: Option<(usize, FieldOffer)>,
}

/// 字段和候选合到一起：文件上有的字段在前，只有候选有的接在后面。`headed` 时系列名的候选另写在名字下面。
fn lines(facts: &[Fact], offers: Option<FieldOffers>, headed: bool) -> Vec<Line> {
    let index = offers.as_ref().map_or(0, |offers| offers.index);
    let mut waiting = offers.map(|offers| offers.fields).unwrap_or_default();
    waiting.retain(|offer| !(headed && HEADING.contains(&offer.key.as_str())));
    let mut lines = facts
        .iter()
        .map(|fact| Line {
            offer: waiting
                .iter()
                .position(|offer| offer.key == fact.key)
                .map(|at| (index, waiting.remove(at))),
            fact: fact.clone(),
        })
        .collect::<Vec<_>>();
    lines.extend(waiting.into_iter().map(|offer| Line {
        fact: Fact {
            key: offer.key.clone(),
            label: offer.label.clone(),
            value: offer.old.clone(),
        },
        offer: Some((index, offer)),
    }));
    lines
}

pub(super) fn aside(signals: PageSignals, parts: PageParts, medium: Medium) -> AnyView {
    let (view, metadata) = (signals.aside, parts.metadata);
    let found = metadata.completion();
    let headed = move || view.with(|view| !view.heading.is_empty());
    let title = widget(style::wrapping(style::text(
        "",
        20.0,
        TextWeight::Bold,
        SemanticColorRole::Text,
        20.0 * 1.4,
    )))
    .prop::<String, HiddenWhenEmpty<fields::text::value>>(move || {
        view.with(|view| view.heading.clone())
    })
    .key("watch-series");
    let renamed = computed(move || {
        let offers = found.offers().filter(|_| headed())?;
        let index = offers.index;
        let offer = offers
            .fields
            .into_iter()
            .find(|offer| HEADING.contains(&offer.key.as_str()))?;
        Some((index, offer))
    });
    let renamed = dynamic(renamed, move |offer: &Option<(usize, FieldOffer)>| {
        offer.clone().map_or_else(
            || ().into_any(),
            |(index, offer)| suggestion(index, offer, found),
        )
    });
    let rows = each(
        computed(move || {
            let facts = view.with(|view| view.facts.clone()).unwrap_or_default();
            lines(&facts, found.offers(), headed())
        }),
        |line: &Line| format!("{line:?}"),
        move |line| fact_line(line, found),
    )
    .container(
        widget(full(SpacingStep::Lg))
            .visible(move || {
                view.with(|view| view.facts.as_ref().is_some_and(|facts| !facts.is_empty()))
                    || found
                        .offers()
                        .is_some_and(|offers| !offers.fields.is_empty())
            })
            .key("watch-facts"),
    );
    let plugin = widget(full(SpacingStep::Xs))
        .visible(move || view.with(|view| view.facts.is_none()))
        .children((plugin_block_list(parts.blocks, "preview-plugin"),));
    let facts = widget(full(SpacingStep::Xxs)).children((
        inspect_library::fact_column(parts.facts),
        inspect_metadata_view::metadata_link(metadata),
    ));
    let bookish = signals.bookish;
    let others = widget(full(SpacingStep::Lg))
        .visible(move || view.with(|view| !view.series.is_empty()))
        .children((
            widget(style::wrapping(style::small_muted("")))
                .prop::<String, fields::text::value>(move || view.with(|view| view.series.clone()))
                .key("read-series"),
            strip(signals, medium.small_cell(), move || bookish.get()),
        ));
    widget(full(SpacingStep::Xxl))
        .children((
            cover_box(view, medium),
            widget(full(SpacingStep::Xs))
                .visible(headed)
                .children((title, renamed)),
            widget(full(SpacingStep::Lg)).children((rows, plugin, source(found))),
            completion::completion_found(found),
            inspect_metadata_view::metadata_words(metadata),
            others,
            facts,
            completion::completion_tools(found),
            inspect_metadata_view::metadata_more(metadata),
        ))
        .key("watch-aside")
        .into_any()
}

fn full(step: SpacingStep) -> Stack {
    column(step)
        .width(LengthSpec::Fill)
        .min_width(LengthSpec::Px(0.0))
        .grow(0.0)
        .shrink(0.0)
}

fn cover_box(view: Signal<AsideView>, medium: Medium) -> AnyView {
    let (width, height) = medium.cover();
    let look = move || view.with(|view| view.cover.clone()).unwrap_or_default();
    widget(Stack::row(0.0).grow(0.0).shrink(0.0))
        .visible(move || view.with(|view| view.cover.is_some()))
        .children((thumbnail_box(
            look,
            width,
            height,
            RadiusTier::Lg,
            "watch-cover",
        ),))
        .key("watch-cover")
        .into_any()
}

/// 「季　第一季」；有候选时值下面接一行蓝字和动作。
fn fact_line(line: Line, found: CompletionSignals) -> AnyView {
    let Line { fact, offer } = line;
    let mut label = style::text(
        fact.label,
        13.0,
        TextWeight::Regular,
        SemanticColorRole::Muted,
        13.0 * style::LINE_BODY,
    );
    let layout = std::sync::Arc::make_mut(&mut label.style.layout);
    layout.width = Some(LengthSpec::Px(LABEL));
    layout.min_width = Some(LengthSpec::Px(LABEL));
    layout.flex_shrink = Some(0.0);
    let value = (!fact.value.is_empty()).then(|| {
        widget(style::wrapping(words(
            fact.value.clone(),
            SemanticColorRole::Text,
        )))
        .key(format!("watch-value-{}", fact.key))
    });
    let offer = offer.map(|(index, offer)| suggestion(index, offer, found));
    let side = widget(
        column(SpacingStep::Xxs)
            .min_width(LengthSpec::Px(0.0))
            .grow(1.0)
            .shrink(1.0)
            .with_layout(|layout| layout.flex_basis = Some(LengthSpec::Px(0.0))),
    )
    .children((value, offer));
    widget(
        row(SpacingStep::Xs)
            .align(AlignSpec::Start)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0)),
    )
    .children((widget(label), side))
    .key(format!("watch-fact-{}", fact.key))
    .into_any()
}

fn words(text: String, role: SemanticColorRole) -> nana_ui::runtime::Text {
    style::text(
        text,
        13.0,
        TextWeight::Regular,
        role,
        13.0 * style::LINE_BODY,
    )
}

/// 蓝字候选，右边「换成这个」；文件上空着时是「记下来」。
fn suggestion(index: usize, offer: FieldOffer, found: CompletionSignals) -> AnyView {
    let FieldOffer {
        key,
        old,
        value,
        ready,
        ..
    } = offer;
    let action = if old.is_empty() {
        "记下来"
    } else {
        "换成这个"
    };
    let node = format!("watch-offer-{key}");
    let mut value = style::wrapping(words(value, SemanticColorRole::Accent));
    let layout = std::sync::Arc::make_mut(&mut value.style.layout);
    layout.flex_grow = Some(1.0);
    layout.flex_shrink = Some(1.0);
    layout.flex_basis = Some(LengthSpec::Px(0.0));
    let write = style::text_action(
        format!("watch-take-{key}"),
        move || action.into(),
        SemanticColorRole::Accent,
        move || Some(ready && found.writable().0),
        move || {
            Some(completion_message(CompletionMessage::ApplyField {
                index,
                key: key.clone(),
            }))
        },
    );
    widget(
        row(SpacingStep::Md)
            .align(AlignSpec::Start)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0)),
    )
    .children((widget(value).key(node), write))
    .into_any()
}

/// 「蓝字来自 Bangumi 412207。换一部」。候选的值文件上都有了、又没有封面时不写。
fn source(found: CompletionSignals) -> AnyView {
    let offers = computed(move || {
        found
            .offers()
            .filter(|offers| !offers.fields.is_empty() || offers.cover_url.is_some())
    });
    let said = move || {
        offers.with(|offers| {
            offers.as_ref().map_or_else(String::new, |offers| {
                if offers.fields.is_empty() {
                    format!("来自 {}。", offers.source)
                } else {
                    format!("蓝字来自 {}。", offers.source)
                }
            })
        })
    };
    let other = widget(style::word_button("换一部"))
        .key("watch-other")
        .on_cx(move |_, _: &Activate, _| found.open_tools());
    let cover =
        move || offers.with(|offers| offers.as_ref().and_then(|offers| offers.cover_url.clone()));
    let shown = cover;
    let save = style::text_action(
        "watch-save-cover",
        || "用作封面".into(),
        SemanticColorRole::Accent,
        move || shown().map(|_| found.writable().1),
        move || cover().map(|url| completion_message(CompletionMessage::SaveCover(url))),
    );
    widget(
        row(SpacingStep::Sm)
            .wrap(true)
            .align(AlignSpec::Center)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0)),
    )
    .visible(move || offers.with(Option::is_some))
    .children((
        widget(style::small_muted(""))
            .prop::<String, fields::text::value>(said)
            .key("watch-source"),
        other,
        save,
    ))
    .key("watch-source-line")
    .into_any()
}
