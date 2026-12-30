//! 「重复的」路由（常驻）：标题和一句话不动，下面是一样的那份列表，或者看着像的并排比。
//!
//! 列表可能有几千组：信号里只放指针（[`Shared`]），每一行只在露出来时按组的编号现算；选留哪一份只写选择那一个
//! 信号，不动列表。句子的写法和文件页一样，能点的词、标点和话排在一行，放不下整句换行。

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use nana_ui::icons_tabler::{ALERT_CIRCLE, PHOTO, RELOAD};
use nana_ui::runtime::view::fields::{self, HiddenWhenEmpty};
use nana_ui::runtime::view::{
    AnyView, Computed, IntoView, Signal, callout, computed, css, dynamic, signal, widget,
};
use nana_ui::runtime::{
    ActionMenu, ActionMenuItem, Activate, AlignSpec, LengthSpec, PopoverAlignment, Spinner, Stack,
    Toolbar,
};
use nana_ui_core::{SpacingStep, StatusTone};

use super::super::ShellViewModel;
use super::super::files_view::style::{self, ButtonLook};
use super::super::files_view::{ItemChecked, PreviewLook, trigger_style, word_trigger};
use super::super::route_home::home_page;
use super::state::{NearList, Page, SameList, Together};
use super::{Drawn, DuplicateMessage, duplicate_message, near_view, same_view, words};
use crate::backend::services::repository::{Closeness, DuplicatePicture};
use crate::theme_map::tiers::{self, Edge};

/// 归约里的一份大东西。比指针，不逐项比。
pub(super) struct Shared<T>(pub Arc<T>);

impl<T> Clone for Shared<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<T> PartialEq for Shared<T> {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

type Entries = Shared<HashMap<String, String>>;
/// 解好的大图，解不出来的是空的。
type Large = Shared<HashMap<String, Option<Arc<str>>>>;

/// 列表以外的状态。
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Status {
    pub page: Page,
    pub closeness: Closeness,
    /// 看着像的那一页正在比哪一组。
    pub current: String,
    /// 刚才在比的那一组不在了。
    lost: bool,
    /// 刚记下的「都留着」「不是一回事」怎么说，没有可撤的时是空的。
    kept: String,
    /// 读这一页的列表失败的原因。
    error: String,
    /// 正在读，还没有东西可列。
    loading: bool,
    /// 有改动没做完，先不让点。
    busy: bool,
}

/// 「重复的」的常驻信号。
#[derive(Clone, Copy)]
pub(crate) struct DuplicateSignals {
    pub(super) status: Signal<Status>,
    pub(super) same: Signal<Option<Shared<SameList>>>,
    pub(super) near: Signal<Option<Shared<NearList>>>,
    pub(super) chosen: Signal<Entries>,
    pub(super) failures: Signal<Entries>,
    made: Signal<Entries>,
    pub(super) large: Signal<Large>,
    /// 已经有纹理的缩略图。
    ready: Signal<HashSet<String>>,
}

fn status(model: &ShellViewModel) -> Status {
    let state = &model.duplicates;
    let (error, loading) = match state.page {
        Page::Same => (state.same.error.clone(), state.same.first_reading()),
        Page::Near => (state.near.error.clone(), state.near.first_reading()),
    };
    Status {
        page: state.page,
        closeness: state.closeness,
        current: state.current.clone(),
        lost: state.lost(),
        kept: state
            .kept
            .as_ref()
            .map(|kept| kept.words.clone())
            .unwrap_or_default(),
        error,
        loading,
        busy: super::work::blocked(model),
    }
}

impl DuplicateSignals {
    pub(crate) fn new(model: &ShellViewModel) -> Self {
        let state = &model.duplicates;
        Self {
            status: signal(status(model)),
            same: signal(state.same.list.clone().map(Shared)),
            near: signal(state.near.list.clone().map(Shared)),
            chosen: signal(Shared(state.chosen.clone())),
            failures: signal(Shared(state.failures.clone())),
            made: signal(Shared(state.made.clone())),
            large: signal(Shared(state.large.ready.clone())),
            ready: signal(model.files.ready_covers()),
        }
    }

    pub(crate) fn write(&self, model: &ShellViewModel) {
        let state = &model.duplicates;
        self.status.try_set_if_changed(status(model));
        self.same
            .try_set_if_changed(state.same.list.clone().map(Shared));
        self.near
            .try_set_if_changed(state.near.list.clone().map(Shared));
        self.chosen.try_set_if_changed(Shared(state.chosen.clone()));
        self.failures
            .try_set_if_changed(Shared(state.failures.clone()));
        self.made.try_set_if_changed(Shared(state.made.clone()));
        self.large
            .try_set_if_changed(Shared(state.large.ready.clone()));
        self.ready.try_set_if_changed(model.files.ready_covers());
    }

    pub(super) fn busy(self) -> bool {
        self.status.with(|status| status.busy)
    }

    /// 这一张的缩略图文件：列出来时就有的，或者后来做好的。
    fn cover(self, picture: &DuplicatePicture) -> Option<String> {
        let made = || self.made.with(|made| made.0.get(&picture.path).cloned());
        picture.thumbnail_path.clone().or_else(made)
    }

    /// 这一张的缩略图盒，还没画好时是图片图标。
    pub(super) fn look(self, picture: &DuplicatePicture) -> PreviewLook {
        let slot = self.cover(picture);
        let shown = |path: &String| self.ready.with(|ready| ready.contains(path));
        PreviewLook {
            texture: slot.clone().filter(shown),
            slot,
            icon: Some(PHOTO),
            ..PreviewLook::default()
        }
    }
}

/// 「全部并好」管哪些组，跟着选的走。
fn together(signals: DuplicateSignals) -> Computed<Together> {
    computed(move || {
        signals.chosen.with(|chosen| {
            signals.same.with(|same| {
                let same = same.as_ref();
                same.map(|same| same.0.together(&chosen.0))
                    .unwrap_or_default()
            })
        })
    })
}

/// 句子里的词。`state` 是空的时不出现，否则是能不能点。
pub(super) fn word(
    key: &'static str,
    label: impl Fn() -> String + Send + Clone + 'static,
    state: impl Fn() -> Option<bool> + Send + Clone + 'static,
    message: DuplicateMessage,
) -> AnyView {
    style::counted_action(key, label, state, move || {
        Some(duplicate_message(message.clone()))
    })
}

/// 句子里对着画出来的那几张做的词：点的时候才取画着的是哪几张。
fn drawn_word(
    signals: DuplicateSignals,
    key: &'static str,
    label: &'static str,
    state: impl Fn() -> Option<bool> + Send + Clone + 'static,
    message: fn(Drawn) -> DuplicateMessage,
) -> AnyView {
    style::counted_action(
        key,
        move || label.into(),
        state,
        move || {
            let current = signals
                .status
                .with_untracked(|status| status.current.clone());
            let drawn = signals.near.with_untracked(|near| {
                let group = near.as_ref()?.0.group(&current)?;
                Some(Drawn::of(group))
            });
            drawn.map(|drawn| duplicate_message(message(drawn)))
        },
    )
}

/// 句子里不能点的话，空的不占位。
pub(super) fn told(
    key: &'static str,
    words: impl Fn() -> String + Send + Copy + 'static,
) -> AnyView {
    widget(style::sentence(""))
        .prop::<String, HiddenWhenEmpty<fields::text::value>>(words)
        .key(key)
        .into_any()
}

/// 同 [`told`]，一整句话：比这一页还宽时在里面折行，不伸到外面去。
fn spoken(key: &'static str, words: impl Fn() -> String + Send + Copy + 'static) -> AnyView {
    let mut text = style::sentence("").nowrap(false);
    let layout = std::sync::Arc::make_mut(&mut text.style.layout);
    layout.max_width = Some(LengthSpec::Percent(100.0));
    layout.min_width = Some(LengthSpec::Px(0.0));
    widget(text)
        .prop::<String, HiddenWhenEmpty<fields::text::value>>(words)
        .key(key)
        .into_any()
}

/// 同 [`told`]，挨着能点的词的那几边留一点空。
fn beside(
    key: &'static str,
    edges: &'static [Edge],
    words: impl Fn() -> String + Send + Copy + 'static,
) -> AnyView {
    let mut text = style::sentence("");
    let layout = std::sync::Arc::make_mut(&mut text.style.layout);
    tiers::margin(layout, edges, SpacingStep::Xs);
    widget(text)
        .prop::<String, HiddenWhenEmpty<fields::text::value>>(words)
        .key(key)
        .into_any()
}

/// 路由的分支。
pub(in crate::shell) fn view(signals: DuplicateSignals) -> AnyView {
    let status = signals.status;
    let title = move || match status.with(|status| status.page) {
        Page::Same => signals
            .same
            .with(|same| words::same_title(same.as_ref().map(|list| &*list.0))),
        Page::Near => signals.near.with(|near| {
            let list = near.as_ref().map(|list| &list.0.pictures);
            words::near_title(list)
        }),
    };
    let title = widget(style::page_title("").truncating())
        .prop::<String, fields::text::value>(title)
        .key("duplicate-title");
    // 词和字之间的空隙放在字的外边距上（[`beside`]），藏起来的那一页不会留下一截空。
    let row = Stack::row(0.0)
        .wrap(true)
        .align(AlignSpec::Center)
        .width(LengthSpec::Fill)
        .min_width(LengthSpec::Px(0.0))
        .with_layout(|layout| tiers::row_gap(layout, SpacingStep::Xs));
    // 读屏把这一句里能点的词念成一组。
    let line = widget(
        Toolbar::new()
            .chrome(false)
            .label("怎么处理")
            .style(row.node_style()),
    )
    .children((
        kept_words(signals),
        same_words(signals),
        near_words(signals),
    ))
    .key("duplicate-sentence");
    let head = widget(
        style::column(SpacingStep::Xs)
            .width(LengthSpec::Fill)
            .grow(0.0)
            .shrink(0.0),
    )
    .children((title, line));
    let page = computed(move || status.with(|status| status.page));
    let body = dynamic(page, move |page: &Page| match page {
        Page::Same => same_view::list(signals),
        Page::Near => near_view::compare(signals),
    })
    .key("duplicate-page")
    .css(css! {
        height: 100%; min-height: 0; flex-grow: 1; flex-shrink: 1;
    });
    home_page(
        widget(
            tiers::pad_xy(
                Stack::fill_column(0.0).gap_theme(SpacingStep::Md),
                SpacingStep::Md,
                SpacingStep::Sm,
            )
            .min_height(LengthSpec::Px(0.0)),
        )
        .children((head, error_line(signals), loading_line(signals), body))
        .key("duplicate-view")
        .into_any(),
    )
}

/// 「一样的」那一页的一句。
fn same_words(signals: DuplicateSignals) -> AnyView {
    let here = move || signals.status.with(|status| status.page == Page::Same);
    let together = together(signals);
    let same = move |pick: fn(&SameList) -> String| {
        let list = signals.same.with(Clone::clone).filter(|_| here());
        list.map(|list| pick(&list.0)).unwrap_or_default()
    };
    let about = move || {
        let list = signals.same.with(Clone::clone).filter(|_| here());
        list.map(|list| together.with(|together| words::same_about(&list.0, together)))
            .unwrap_or_default()
    };
    let managed = move || {
        let list = signals.same.with(Clone::clone);
        list.is_some_and(|list| list.0.files.managed_by.is_some())
    };
    let reading = move || {
        let list = signals.same.with(Clone::clone);
        list.is_some_and(|list| list.0.files.reading)
    };
    let unseen = move || {
        let list = signals.same.with(Clone::clone)?;
        list.0.files.unseen.clone()
    };
    let mergeable = move || {
        let any = together.with(|together| together.groups > 0);
        (here() && !managed() && !reading() && any).then(|| !signals.busy())
    };
    let apart = move || match here() && !managed() {
        true if reading() => words::READING.into(),
        true => match unseen() {
            Some(files) => words::unseen(&files),
            None => together.with(words::apart_groups),
        },
        false => String::new(),
    };
    let link = move || {
        signals
            .same
            .with(|same| words::near_link(same.as_ref().map(|list| &*list.0)))
    };
    (
        spoken("duplicate-about", about),
        style::tight(
            word(
                "duplicate-merge-all",
                || "全部并好".into(),
                mergeable,
                DuplicateMessage::MergeAll,
            ),
            told("duplicate-undoable", move || match mergeable().is_some() {
                true => "，能撤。".into(),
                false => String::new(),
            }),
        ),
        spoken("duplicate-apart-groups", apart),
        beside("duplicate-near-lead", &[Edge::Right], move || {
            match here() {
                true => "另有".into(),
                false => String::new(),
            }
        }),
        style::tight(
            word(
                "duplicate-show-near",
                link,
                move || here().then_some(true),
                DuplicateMessage::ShowNear,
            ),
            told("duplicate-near-pending", move || {
                same(|list| words::near_pending(Some(list)))
            }),
        ),
    )
        .into_any()
}

/// 刚记下的「都留着」「不是一回事」，后面接「撤销」。写在整句前面，做完一眼看得到。
fn kept_words(signals: DuplicateSignals) -> impl IntoView {
    let kept = move || signals.status.with(|status| !status.kept.is_empty());
    let undo = word(
        "duplicate-undo-kept",
        || "撤销".into(),
        move || kept().then(|| !signals.busy()),
        DuplicateMessage::UndoKept,
    );
    let end = beside("duplicate-kept-end", &[Edge::Right], move || match kept() {
        true => "。".into(),
        false => String::new(),
    });
    (
        beside("duplicate-kept", &[Edge::Right], move || {
            signals.status.with(|status| status.kept.clone())
        }),
        style::tight(undo, end),
    )
}

/// 「看着像的」那一页的一句。
fn near_words(signals: DuplicateSignals) -> AnyView {
    let here = move || signals.status.with(|status| status.page == Page::Near);
    let said = move |words: &'static str| {
        move || match here() {
            true => words.to_string(),
            false => String::new(),
        }
    };
    let list = move || signals.near.with(Clone::clone).filter(|_| here());
    let looked = move || {
        list()
            .map(|list| words::looked(&list.0.pictures))
            .unwrap_or_default()
    };
    let compared = move |part: usize| {
        move || {
            let (current, closeness) = signals
                .status
                .with(|status| (status.current.clone(), status.closeness));
            let list = list();
            let words = list.as_ref().and_then(|list| {
                let group = list.0.group(&current)?;
                let managed = list.0.pictures.managed_by.as_deref();
                let mut words =
                    words::compared(group, closeness, managed, &words::doubt(&list.0.pictures));
                Some(std::mem::take(&mut words[part]))
            });
            words.unwrap_or_default()
        }
    };
    let comparing = move || {
        let current = signals.status.with(|status| status.current.clone());
        let any = list().is_some_and(|list| list.0.group(&current).is_some());
        any.then(|| !signals.busy())
    };
    let link = move || {
        signals
            .same
            .with(|same| words::same_link(same.as_ref().map(|list| &*list.0)))
    };
    let menu = widget(Stack::row(0.0).grow(0.0).shrink(0.0))
        .visible(here)
        .children((closeness_menu(signals),));
    (
        beside("duplicate-only", &[Edge::Right], said("只列")),
        menu,
        beside("duplicate-only-end", &Edge::X, said("的，另有")),
        style::tight(
            word(
                "duplicate-show-same",
                link,
                move || here().then_some(true),
                DuplicateMessage::ShowSame,
            ),
            told("duplicate-same-end", said("。")),
        ),
        spoken("duplicate-looked", looked),
        spoken("duplicate-lost", move || {
            match here() && signals.status.with(|status| status.lost) {
                true => words::LOST.into(),
                false => String::new(),
            }
        }),
        spoken("duplicate-compared-0", compared(0)),
        spoken("duplicate-compared-1", compared(1)),
        beside("duplicate-compared-2", &[Edge::Right], compared(2)),
        style::tight(
            drawn_word(
                signals,
                "duplicate-combine",
                "合成一组",
                comparing,
                DuplicateMessage::Combine,
            ),
            told("duplicate-combine-or", move || {
                match comparing().is_some() {
                    true => "、".into(),
                    false => String::new(),
                }
            }),
        ),
        drawn_word(
            signals,
            "duplicate-not-same",
            "不是一回事",
            comparing,
            DuplicateMessage::Apart,
        ),
    )
        .into_any()
}

/// 只列多像的：词上写着现在的一档，点开换。
fn closeness_menu(signals: DuplicateSignals) -> AnyView {
    let status = signals.status;
    let items = [
        (Closeness::Very, "duplicate-very"),
        (Closeness::Somewhat, "duplicate-somewhat"),
    ]
    .into_iter()
    .map(|(closeness, key)| {
        widget(ActionMenuItem::new(words::closeness(closeness)))
            .prop::<bool, ItemChecked>(move || status.with(|status| status.closeness == closeness))
            .key(key)
            .on_cx(move |_, _: &Activate, cx| {
                cx.dispatch_program_all(duplicate_message(DuplicateMessage::Closeness(closeness)));
            })
            .into_any()
    })
    .collect::<Vec<_>>();
    let mut menu = ActionMenu::new()
        .trigger("只列多像的")
        .bare_trigger(true)
        .width(140.0)
        .trigger_style(trigger_style());
    menu.popover.alignment = PopoverAlignment::Start;
    widget(menu)
        .trigger(word_trigger("duplicate-closeness-trigger", move || {
            words::closeness(status.with(|status| status.closeness)).into()
        }))
        .children((items,))
        .key("duplicate-closeness")
        .into_any()
}

/// 读取失败：原因，后面是「重试」。已经列着的留着。
fn error_line(signals: DuplicateSignals) -> AnyView {
    let status = signals.status;
    let retry = widget(style::styled_button(
        "重试",
        Some(RELOAD),
        ButtonLook::QUIET,
    ))
    .key("duplicate-retry")
    .on_cx(|_, _: &Activate, cx| {
        cx.dispatch_program_all(duplicate_message(DuplicateMessage::Reload));
    });
    widget(Stack::column(0.0).width(LengthSpec::Fill).shrink(0.0))
        .visible(move || status.with(|status| !status.error.is_empty()))
        .children((callout(ALERT_CIRCLE, StatusTone::Danger, move || {
            status.with(|status| format!("读不出重复的：{}", status.error))
        })
        .trailing(retry),))
        .key("duplicate-error")
        .into_any()
}

/// 第一次读取。
fn loading_line(signals: DuplicateSignals) -> AnyView {
    let loading = move || signals.status.with(|status| status.loading);
    widget(style::row(SpacingStep::Md).align(AlignSpec::Center))
        .visible(loading)
        .children((widget(Spinner::new("正在比对文件").size(16.0)).visible(loading),))
        .key("duplicate-loading")
        .into_any()
}
