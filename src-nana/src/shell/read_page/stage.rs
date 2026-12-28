//! 书的画面和叠在上面的控制：底下的带子里是进度线、第几页（有目录时点开是目录）、翻页方式和全屏。页面和全屏共用。
//!
//! 双页时两页在中缝贴着、整体居中；从右往左读的先看右边一页，进度线也从右边填起。指针停在进度线上时出现
//! 那一页的小图卡。压在画面上的东西深浅主题一样，文字书的跟着纸色（`looks.rs`）。

use nana_ui::runtime::view::{
    AnyView, FieldWrite, IntoView, NodeRef, Signal, Store, computed, dynamic, fields, signal,
    store, untrack, widget,
};
use nana_ui::runtime::{
    AlignSpec, GpuTextureView, JustifySpec, LengthSpec, NodeStyle, PointerHoverChanged,
    PointerMoved, RadiusTier, RangeChanged, RangeDragging, RangeField, RangeInput,
    SemanticColorRole, SizeChanged, Stack, ViewContext,
};
use nana_ui_core::{OverflowSpec, PaintColor, PositionSpec, SpacingStep, TextWeight};

use super::looks::Look;
use super::outline::{self, ChapterList, Mark};
use super::outline_menu;
use super::pages::{self, Face, MINI, PageSlot};
use super::strip::{self, Line};
use super::text::percent;
use super::type_menu::{self, TypeView};
use super::ways::{Way, pick_of};
use super::{Layout, ReadMessage, ReadState, read_message};
use crate::shell::ShellViewModel;
use crate::shell::field_bind::StyleField;
use crate::shell::files_view::bind::fill_container;
use crate::shell::files_view::style;
use crate::shell::image_view::{controls_visible, cover, dark_colors};
use crate::shell::inspect::{PreviewBody, rgba_png_data_url};
use crate::shell::media_page::menu;
use crate::shell::media_page::on_media::{
    LINE, LineLook, back, band, clock, controls, line_look, notice, screen,
};
use crate::shell::row_sync::sync_rows;
use crate::theme_map::tiers::{self, Edge};
use std::sync::Arc;

/// 整块画面和能点的那一层的键，指针在不在上面按它们认（`image_view/input.rs`）。
pub(in crate::shell) const STAGE: &str = "read-stage";
pub(in crate::shell) const SURFACE: &str = "read-surface";
/// 画面的宽高比：放得下摊开的两页，左右留一点。
const RATIO: f32 = 832.0 / 576.0;
/// 小图卡的宽，和它离进度线多远。
const CARD: f32 = 104.0;
const CARD_GAP: f32 = 4.0;
/// 画面里除了小图，进度线那一带和卡里的字、边距占的高。
const CARD_ROOM: f32 = 124.0;

/// 摊开的一页：哪张画面、多大。
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Leaf {
    pub slot: PageSlot,
    pub size: (f32, f32),
    pub face: Face,
}

/// 小图卡：第几页（从 0 数）和它的画面。
#[derive(Clone, Debug, PartialEq)]
struct Card {
    index: usize,
    /// 「第 12 页」；文字书写百分之几。
    words: String,
    leaf: Leaf,
}

/// 画面和控制要知道的。
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct StageView {
    /// 控制露着。
    controls: bool,
    can_full: bool,
    way: Way,
    pub(super) look: Look,
    /// 翻页方式或排版的单子开着。
    pub(super) menu: bool,
    /// 目录开着。
    pub(super) outline: bool,
    /// 文字书怎么排；别的书没有。
    pub(super) typing: Option<TypeView>,
    /// 现在这一章叫什么，是目录里的第几条。
    chapter: String,
    pub(super) at: Option<usize>,
    /// 文字书读到百分之几。
    percent: Option<u32>,
    /// 进度线从哪几页断开。
    ticks: Arc<Vec<usize>>,
    /// 舞台多高。
    pub(super) tall: f32,
    /// 眼前的几页，从左到右。连着往下读时是空的。
    leaves: Vec<Leaf>,
    /// 连着往下读时整列多宽多高。
    pub(super) column: Option<(f32, f32)>,
    /// 眼前是第几页到第几页，共几页。
    showing: (usize, usize),
    pub(super) count: usize,
    card: Option<Card>,
    note: String,
    /// 整本都还看不到。
    stuck: bool,
    retry: bool,
}

impl StageView {
    fn project(model: &ShellViewModel) -> Self {
        if !super::shown(model) {
            return Self::default();
        }
        let state = &model.read;
        let ready = state.ready();
        let strip = state.way.layout == Layout::Strip;
        let (note, stuck, retry) = note(model);
        let text = state.is_text();
        let open = model.image_view.menu_open();
        Self {
            controls: controls_visible(model),
            can_full: super::can_full(model),
            way: state.way,
            look: Look {
                paper: text.then(|| state.paper()),
                strip,
            },
            menu: open && !state.outline_open,
            outline: open && state.outline_open,
            typing: text.then(|| TypeView {
                ways: state.ways.text,
                full: state.full,
                own: state.has_font(),
            }),
            chapter: state.chapter(),
            at: outline::current(&state.outline(), state.showing().1),
            percent: (text && ready).then(|| state.read_percent()),
            ticks: Arc::new(state.ticks()),
            tall: state.stage().1,
            leaves: if ready && !strip {
                leaves(state)
            } else {
                Vec::new()
            },
            column: (ready && strip).then(|| strip::column_size(state)),
            showing: state.showing(),
            count: if ready { state.sizes().len() } else { 0 },
            card: pages::hovered(state)
                .filter(|_| ready)
                .map(|(index, slot, face)| Card {
                    index,
                    words: match state.book().and_then(super::Book::typeset) {
                        Some(set) => format!("{}%", percent(set.fraction(index))),
                        None => format!("第 {} 页", index + 1),
                    },
                    leaf: Leaf {
                        slot,
                        size: mini_size(state, slot),
                        face,
                    },
                }),
            note,
            stuck,
            retry,
        }
    }

    /// 「第 48、49 页，共 186 页」，前面写现在是哪一章；文字书的页数跟着字号变，写「全书 26%」。
    pub(super) fn words(&self) -> String {
        let (first, last) = (self.showing.0 + 1, self.showing.1 + 1);
        let place = match (self.count, self.percent) {
            (0, _) => return String::new(),
            (_, Some(percent)) => format!("全书 {percent}%"),
            (count, _) if first == last => format!("第 {first} 页，共 {count} 页"),
            (count, _) => format!("第 {first}、{last} 页，共 {count} 页"),
        };
        match self.chapter.is_empty() {
            true => place,
            false => format!("{}，{place}", self.chapter),
        }
    }

    /// 最后一页的下标。
    fn last(&self) -> usize {
        self.count.saturating_sub(1)
    }

    /// 读过多少，0 到 1。
    fn played(&self) -> f32 {
        match self.last() {
            0 => f32::from(u8::from(self.count > 0)),
            last => self.showing.1 as f32 / last as f32,
        }
    }

    /// 进度线上的位置和第几页互相换：从右往左读时线是反的。
    fn mirrored(&self, at: usize) -> usize {
        if self.way.leftward() {
            self.last().saturating_sub(at)
        } else {
            at
        }
    }
}

/// 小图放进卡里有多大。画面矮时缩小，卡不超出画面的顶。
fn mini_size(state: &ReadState, slot: PageSlot) -> (f32, f32) {
    let page = (slot.index, None);
    let tall = (state.stage().1 - CARD_ROOM).clamp(40.0, MINI.1);
    pages::fitted(state.sizes(), page, (MINI.0, tall), false)
        .first()
        .map_or(MINI, |(_, size)| *size)
}

/// 眼前的几页，照从左到右的次序。
fn leaves(state: &ReadState) -> Vec<Leaf> {
    let Some(book) = state.book() else {
        return Vec::new();
    };
    let (first, last) = state.showing();
    let second = (last != first).then_some(last);
    let mut all = pages::fitted(
        book.sizes(),
        (first, second),
        state.stage(),
        book.text.is_some(),
    )
    .into_iter()
    .map(|(index, size)| {
        let slot = pages::slot(book.serial, index);
        Leaf {
            slot,
            size,
            face: state.shelf.face(slot),
        }
    })
    .collect::<Vec<_>>();
    if state.way.leftward() {
        all.reverse();
    }
    all
}

/// 画面上的一句话，整本是不是都还看不到，能不能重试。
fn note(model: &ShellViewModel) -> (String, bool, bool) {
    let state = &model.read;
    let Some(book) = state.book() else {
        return Default::default();
    };
    match (&book.pages, &model.inspect.body) {
        (Some(Err(reason)), _) => return (reason.clone(), true, true),
        (_, PreviewBody::Failed(reason)) if book.asset_id.is_empty() => {
            return (reason.clone(), true, false);
        }
        _ if !state.ready() => return ("正在读取…".into(), true, false),
        _ => {}
    }
    let (first, last) = state.showing();
    let failed =
        (first..=last).find_map(
            |index| match state.shelf.face(pages::slot(book.serial, index)) {
                Face::Failed(reason) => Some(format!("第 {} 页看不了：{reason}", index + 1)),
                _ => None,
            },
        );
    let retry = failed.is_some();
    (failed.unwrap_or_default(), false, retry)
}

/// 画面和控制的常驻信号。
#[derive(Clone, Copy)]
pub(in crate::shell) struct ReadSignals {
    pub(super) stage: Signal<StageView>,
    pub(super) lines: Store<Vec<Line>>,
    /// 整本的目录，和页面上舞台下面的几章。
    marks: Signal<Arc<Vec<Mark>>>,
    pub(super) chapters: Signal<ChapterList>,
    full: bool,
}

impl ReadSignals {
    /// `full` 是全屏里的那一份。
    pub(in crate::shell) fn new(model: &ShellViewModel, full: bool) -> Self {
        // 看不见的那一份先空着，看得见时 `write` 会写上。
        let seen = model.image_view.is_full() == full;
        let (stage, lines, marks, chapters) = seen
            .then(|| {
                let shown = super::shown(model);
                let state = &model.read;
                (
                    StageView::project(model),
                    strip::lines(model),
                    shown.then(|| state.outline()).unwrap_or_default(),
                    shown
                        .then(|| ChapterList::project(state))
                        .unwrap_or_default(),
                )
            })
            .unwrap_or_default();
        Self {
            stage: signal(stage),
            lines: store(lines),
            marks: signal(marks),
            chapters: signal(chapters),
            full,
        }
    }

    /// 写入投影，只写变了的。两份里只有看得见的那一份跟着变，另一份停在原来的样子。
    pub(in crate::shell) fn write(&self, model: &ShellViewModel) {
        if model.image_view.is_full() != self.full {
            return;
        }
        self.stage.try_set_if_changed(StageView::project(model));
        sync_rows(self.lines, strip::id, strip::lines(model));
        if super::shown(model) {
            self.marks.try_set_if_changed(model.read.outline());
            let chapters = ChapterList::project(&model.read);
            self.chapters.try_set_if_changed(chapters);
        }
    }
}

/// 页面上的画面：占满左边一栏，窗口矮时不高过 `tallest`。
pub(super) fn framed(
    signals: ReadSignals,
    tallest: impl Fn() -> Option<f32> + Copy + Send + 'static,
) -> AnyView {
    let stage = signals.stage;
    let look = move || {
        Stack::column(0.0)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0))
            .grow(0.0)
            .shrink(0.0)
            .radius(RadiusTier::Xl)
            .with_layout(|layout| {
                layout.aspect_ratio = Some(RATIO);
                layout.max_height = tallest().map(LengthSpec::Px);
                layout.position = PositionSpec::Relative;
                layout.overflow_x = OverflowSpec::Hidden;
                layout.overflow_y = OverflowSpec::Hidden;
            })
            .node_style()
    };
    // 纸和页面的底色差不多，描一根细边分得开。画在最上面，不占页的地方。
    let mut edge = cover().radius(RadiusTier::Xl).node_style();
    edge.set_border(Some(SemanticColorRole::BorderSoft));
    tiers::border(Arc::make_mut(&mut edge.layout), 1);
    let edge = widget(Stack::column(0.0).style(edge))
        .visible(move || stage.with(|stage| stage.look.paper.is_some()));
    // 纸上的返回不垫圆底。
    let back = back(move || stage.with(|stage| stage.look.corner()));
    widget(Stack::column(0.0).style(untrack(look)))
        .prop::<NodeStyle, StyleField>(look)
        .theme_colors(move || stage.with(|stage| stage.look.colors()))
        .children((layers(signals, back, None), edge))
        .key(STAGE)
        .on_cx(sized(false))
        .into_any()
}

/// 舞台排版以后报它多大。
pub(super) fn sized(
    full: bool,
) -> impl FnMut(&mut Stack, &SizeChanged, &mut ViewContext<'_, Stack>) + Send + 'static {
    move |_, event, cx| {
        cx.dispatch_program_all(read_message(ReadMessage::Sized {
            full,
            width: event.width,
            height: event.height,
        }));
    }
}

/// 从下往上：能点的一层（里面是页），说明，控制。`screen` 给全屏钮，全屏打开时拿焦点。
pub(super) fn layers(
    signals: ReadSignals,
    top: AnyView,
    focus: Option<NodeRef>,
) -> (AnyView, AnyView, AnyView) {
    let stage = signals.stage;
    let scrolls = computed(move || stage.with(|stage| stage.way.layout == Layout::Strip));
    let canvas = dynamic(scrolls, move |scrolls: &bool| {
        if *scrolls {
            strip::view(signals, signals.full)
        } else {
            spread(stage)
        }
    })
    .css(fill_container());
    let look = move || {
        let desk = stage.with(|stage| stage.look.desk());
        cover()
            .hittable()
            .align(AlignSpec::Stretch)
            .with_layout(|layout| layout.paint_colors.background = Some(desk))
            .node_style()
    };
    let surface = widget(Stack::column(0.0).hittable().style(untrack(look)))
        .prop::<NodeStyle, StyleField>(look)
        .children((canvas,))
        .key(SURFACE)
        .into_any();
    let said = notice(
        move || stage.with(|stage| stage.look.note()),
        move || stage.with(|stage| stage.note.clone()),
        move || stage.with(|stage| stage.stuck),
        move || stage.with(|stage| stage.retry),
        || read_message(ReadMessage::Retry),
    );
    let controls = controls(
        move || stage.with(|stage| stage.controls),
        vec![top, controls_band(signals, focus)],
    );
    (surface, said, controls)
}

/// 摊开的一开，在画面正中。
fn spread(stage: Signal<StageView>) -> AnyView {
    let leaves = computed(move || stage.with(|stage| (stage.leaves.clone(), stage.look.blank())));
    let pages = dynamic(leaves, |(leaves, blank): &(Vec<Leaf>, PaintColor)| {
        let pages = leaves.iter().map(|page| leaf(page, *blank));
        let pages = pages.collect::<Vec<_>>();
        widget(Stack::row(0.0).align(AlignSpec::Center))
            .children(pages)
            .key("read-spread")
            .into_any()
    });
    widget(
        Stack::fill_column(0.0)
            .align(AlignSpec::Center)
            .justify(JustifySpec::Center),
    )
    .children((pages,))
    .into_any()
}

/// 一页：取到了画它，没取到先垫一块 `blank`。
pub(super) fn leaf(leaf: &Leaf, blank: PaintColor) -> AnyView {
    let (width, height) = leaf.size;
    let frame = |paper: Option<PaintColor>| {
        style::fixed(Stack::column(0.0), width, height)
            .with_layout(|layout| layout.paint_colors.background = paper)
    };
    match &leaf.face {
        // 一般只有一段；很长的条漫页一段接一段往下排，后一段压住前一段多带的那一行。
        Face::Texture(rows) => {
            let scale = height / (*rows).max(1) as f32;
            let parts = pages::pieces(*rows)
                .enumerate()
                .map(|(piece, (top, tall))| {
                    let place = style::fixed(Stack::column(0.0), width, tall as f32 * scale)
                        .with_layout(|layout| {
                            layout.position = PositionSpec::Absolute;
                            layout.offset_left = Some(LengthSpec::Px(0.0));
                            layout.offset_top = Some(LengthSpec::Px(top as f32 * scale));
                        });
                    let name = leaf.slot.piece(piece);
                    widget(place)
                        .children((widget(GpuTextureView::new(name)).css(fill_container()),))
                        .into_any()
                })
                .collect::<Vec<_>>();
            widget(frame(None).with_layout(|layout| layout.position = PositionSpec::Relative))
                .children(parts)
                .key(leaf.slot.name())
                .into_any()
        }
        Face::Pixels(pixels) => {
            let url = rgba_png_data_url(pixels.width, pixels.height, &pixels.rgba);
            if url.is_none() {
                eprintln!("Nana 书页编码失败：{}x{}", pixels.width, pixels.height);
            }
            let image = url.map(|url| nana_ui_core::BackgroundImage::Url {
                url,
                fit: nana_ui_core::BackgroundImageFit::Contain,
                size_width: None,
                size_height: None,
                position: nana_ui_core::BackgroundPosition::center(),
                repeat: nana_ui_core::BackgroundRepeat::NoRepeat,
                sampling: nana_ui_core::ImageSampling::Resample,
            });
            widget(frame(None).with_layout(|layout| layout.paint.content_image = image))
                .key(leaf.slot.name())
                .into_any()
        }
        Face::Blank | Face::Failed(_) => {
            widget(frame(Some(blank))).key(leaf.slot.name()).into_any()
        }
    }
}

/// 画面底下的深色带。
fn controls_band(signals: ReadSignals, focus: Option<NodeRef>) -> AnyView {
    let (stage, full) = (signals.stage, signals.full);
    let way = menu::menu(
        "read-way",
        "翻页方式",
        move || {
            stage.with(|stage| match (stage.count, stage.typing) {
                (0, _) | (_, Some(_)) => String::new(),
                _ => stage.way.words(),
            })
        },
        move || {
            stage.with(|stage| {
                let open = stage.menu && stage.typing.is_none();
                open.then(|| stage.way.sections())
            })
        },
        move |key| stage.with(|stage| pick_of(key).is_some_and(|pick| stage.way.picked(pick))),
        |key| pick_of(key).map(|pick| read_message(ReadMessage::Pick(pick))),
    );
    // 有目录时那行字是按钮，点开是目录；没有时只是一行字。
    let marks = signals.marks;
    let plain = widget(Stack::row(0.0).grow(0.0).shrink(0.0))
        .visible(move || marks.with(|marks| marks.is_empty()))
        .children((clock(move || stage.with(StageView::words)),));
    band(
        move || stage.with(|stage| stage.look.band()),
        progress(stage),
        vec![outline_menu::menu(stage, marks), plain.into_any()],
        vec![
            way,
            type_menu::menu(stage),
            screen(full, move || stage.with(|stage| stage.can_full), focus),
        ],
    )
}

/// 进度线，指针停在上面时有那一页的小图卡。松手才翻过去。
fn progress(stage: Signal<StageView>) -> AnyView {
    let drag: Signal<Option<usize>> = signal(None);
    // 指针按着线，不是按键。
    let held = signal(false);
    let width = signal(0.0_f32);
    let played = move || {
        stage.with(|stage| match drag.get() {
            Some(page) if stage.last() > 0 => page as f32 / stage.last() as f32,
            _ => stage.played(),
        })
    };
    let look = move || {
        let played = played();
        stage.with(|stage| {
            let last = stage.last().max(1) as f32;
            line_look(LineLook {
                marks: Default::default(),
                played,
                from_right: stage.way.leftward(),
                ticks: stage.ticks.iter().map(|page| *page as f32 / last).collect(),
                knob: false,
            })
        })
    };
    let mut range = RangeField::new(0.0, 0.0, 1.0, 1.0)
        .flush_track(true)
        .rail(LINE)
        .show_label(false)
        .show_value(false)
        .label("第几页")
        .page_step(10.0);
    range.style = untrack(look);
    let value = move || {
        stage.with(|stage| {
            let page = drag.get().unwrap_or(stage.showing.1);
            stage.mirrored(page) as f64
        })
    };
    let page_at = move |value: f64| {
        stage.with_untracked(|stage| stage.mirrored(value.max(0.0).round() as usize))
    };
    let line = widget(range)
        .prop::<NodeStyle, StyleField>(look)
        .prop::<(f64, bool), Limits>(move || {
            stage.with(|stage| (stage.last().max(1) as f64, stage.count < 2))
        })
        .prop::<f64, fields::slider::value>(value)
        .key("read-progress")
        .on_cx(move |_, event: &RangeInput, _| drag.set(Some(page_at(event.value))))
        .on_cx(move |_, event: &RangeChanged, cx| {
            drag.set(None);
            let page = page_at(event.value);
            // 双页时线停在这一开的后一页，按键往回一格还在这一开里，要翻到前一开。
            let (first, last) = stage.with_untracked(|stage| stage.showing);
            let back = !held.get_untracked() && 0 < first && first < last && page == first;
            let message = if back {
                ReadMessage::Step(-1)
            } else {
                ReadMessage::Go(page)
            };
            cx.dispatch_program_all(read_message(message));
        })
        .on_cx(move |_, event: &RangeDragging, _| {
            held.set(event.dragging);
            if !event.dragging {
                drag.set(None);
            }
        });
    let hover: Signal<Option<usize>> = signal(None);
    let point = move |page: Option<usize>| {
        (hover.get_untracked() != page).then(|| {
            hover.set(page);
            read_message(ReadMessage::Hover(page))
        })
    };
    widget(
        Stack::column(0.0)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0))
            .with_layout(|layout| layout.position = PositionSpec::Relative),
    )
    .children((line, card(stage, width)))
    .key("read-line")
    .on_cx(move |_, event: &SizeChanged, _| {
        width.set_if_changed(event.width);
    })
    .on_cx(move |_, event: &PointerMoved, cx| {
        let wide = width.get_untracked().max(1.0);
        let last = stage.with_untracked(StageView::last) as f32;
        let page = page_at(f64::from((event.x / wide).clamp(0.0, 1.0) * last));
        let some = stage.with_untracked(|stage| stage.count > 0);
        if let Some(message) = point(some.then_some(page)) {
            cx.dispatch_program_all(message);
        }
    })
    .on_cx(move |_, event: &PointerHoverChanged, cx| {
        if !event.hovered
            && let Some(message) = point(None)
        {
            cx.dispatch_program_all(message);
        }
    })
    .into_any()
}

/// 小图卡：在那一页的上方，底边落在进度线上面，不出画面。
fn card(stage: Signal<StageView>, width: Signal<f32>) -> AnyView {
    let shown = computed(move || stage.with(|stage| stage.card.clone()));
    let blank = move || stage.with_untracked(|stage| stage.look.blank());
    let content = dynamic(shown, move |card: &Option<Card>| {
        let Some(card) = card else {
            return ().into_any();
        };
        let words = style::text(
            card.words.clone(),
            12.0,
            TextWeight::Regular,
            SemanticColorRole::Text,
            12.0 * style::LINE_BODY,
        )
        .nowrap(true);
        widget(
            Stack::column(0.0)
                .gap_theme(SpacingStep::Xs)
                .align(AlignSpec::Center)
                .width(LengthSpec::Px(CARD)),
        )
        .children((
            leaf(&card.leaf, blank()),
            widget(words).key("read-card-words"),
        ))
        .into_any()
    });
    // 那一页在线上的位置。
    let at = move || {
        stage.with(|stage| {
            let page = stage.card.as_ref().map_or(0, |card| card.index);
            width.get() * stage.mirrored(page) as f32 / stage.last().max(1) as f32
        })
    };
    let look = move || {
        Stack::column(0.0)
            .radius(RadiusTier::Md)
            .with_layout(|layout| {
                layout.position = PositionSpec::Absolute;
                let left = (at() - CARD / 2.0).clamp(0.0, (width.get() - CARD).max(0.0));
                layout.offset_left = Some(LengthSpec::Px(left));
                layout.offset_bottom = Some(LengthSpec::Px(tiers::control_px(LINE_BOX) + CARD_GAP));
                layout.width = Some(LengthSpec::Px(CARD));
                layout.paint_colors.background = Some(menu::PANEL);
                tiers::padding(layout, &[Edge::Top, Edge::Bottom], SpacingStep::Sm);
            })
            .node_style()
    };
    widget(Stack::column(0.0).style(untrack(look)))
        .prop::<NodeStyle, StyleField>(look)
        .visible(move || shown.with(Option::is_some))
        .theme_colors(dark_colors())
        .children((content,))
        .key("read-card")
        .into_any()
}

/// 进度线占的高，见 `on_media::line_style`。
const LINE_BOX: nana_ui_core::ControlSize = nana_ui_core::ControlSize::Small;

/// 滑杆最后一页的下标和能不能拖。
struct Limits;

impl FieldWrite<RangeField, (f64, bool)> for Limits {
    const FIELD: &'static str = "RangeField.max+disabled";

    fn write(target: &mut RangeField, (max, disabled): (f64, bool)) {
        target.maximum = max;
        target.disabled = disabled;
    }

    fn differs(target: &RangeField, (max, disabled): &(f64, bool)) -> bool {
        target.maximum != *max || target.disabled != *disabled
    }
}
