//! 标签页（常驻）：标题和一句话、一组一行的标签片，选着一个时右边说它用在哪，拖到别的标签上时浮出一张卡片。
//!
//! 整页是一份投影 [`PageView`]：标签片按名字做键，字、数和外观是绑定，改一个标签不重建别的。各块的视图在
//! `chips.rs`、`aside.rs`、`change_card.rs`。

use nana_ui::icons_tabler::{ALERT_CIRCLE, RELOAD};
use nana_ui::runtime::view::{
    AnyView, IntoView, Signal, callout, computed, dynamic, fields, signal, when, widget,
};
use nana_ui::runtime::{
    ActionMenu, ActionMenuItem, Activate, AlignSpec, EmptyState, LengthSpec, Popover,
    PopoverAlignment, PopoverToggled, PositionSpec, ScrollAxes, ScrollView, Stack, Text,
    TextChanged, TextInput, TextSubmitted,
};
use nana_ui_core::{SpacingStep, StatusTone};

use super::super::ShellViewModel;
use super::super::files_view::bind::{DraftField, fill_container};
use super::super::files_view::style::{self, ButtonLook};
use super::super::files_view::toolbar::{self, ItemChecked};
use super::super::route_home::home_page;
use super::super::sidebar_view::parts::PopoverOpen;
use super::aside::{self, AsideView, StuckView};
use super::change::{self, ChangeMessage, Left, change_message};
use super::change_card::{self, CardView};
use super::chips::{self, GroupView};
use super::old_name_view::OldNameView;
use super::{TagEditing, TagField, TagOrder, TagsMessage, tags_message};
use crate::theme_map::tiers;

/// 右边一列的宽度，和它离标签多远。画板给的尺寸，主题没有对应的档。
pub(super) const ASIDE_WIDTH: f32 = 284.0;
const ASIDE_GAP: f32 = 76.0;

/// 标题下面那句话。
#[derive(Clone, Debug, Default, PartialEq)]
struct SaysView {
    /// 「24 个，分 4 组，按」。
    counts: String,
    /// 「排。」后面接着说的：怎么拖，或者正在做什么。
    tail: String,
    /// 刚做成的那一件，后面跟着「撤销」。
    done: String,
    can_undo: bool,
}

/// 整页要显示的东西。
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct PageView {
    says: SaysView,
    order: Option<TagOrder>,
    error: String,
    /// 读完了，一个标签也没有。
    empty: bool,
    pub groups: Vec<GroupView>,
    pub aside: AsideView,
    pub stuck: Option<StuckView>,
    pub card: Option<CardView>,
    pub old_name: Option<OldNameView>,
    pub editing: Option<TagEditing>,
}

impl PageView {
    fn project(model: &ShellViewModel) -> Self {
        let state = &model.tags;
        let list = state.list();
        let count = list.map_or(0, |list| list.tags.len());
        Self {
            says: says(model),
            order: Some(state.order),
            error: state.error().to_string(),
            empty: list.is_some() && count == 0 && state.error().is_empty(),
            groups: chips::project(model),
            aside: aside::project(model),
            stuck: aside::project_stuck(model),
            card: change_card::project(model),
            old_name: OldNameView::project(model),
            editing: state.editing().cloned(),
        }
    }
}

/// 那句话接着说什么：正在改的、停下没改完的排在前面，都没有时说怎么拖。
fn says(model: &ShellViewModel) -> SaysView {
    let state = &model.tags;
    let Some(list) = state.list() else {
        return SaysView::default();
    };
    let counts = match list.groups.len() {
        0 => format!("{} 个，按", list.tags.len()),
        groups => format!("{} 个，分 {groups} 组，按", list.tags.len()),
    };
    let done = state.done().map(|done| format!("{}，", done.says));
    let stopped = state
        .unfinished()
        .iter()
        .find(|change| change::standing(model, change) == change::Standing::Stopped);
    let stopped = stopped.map(|change| {
        let from = change.from.join("、");
        let left = match change::left(model, change) {
            Left::Assets(count) => format!("还差 {count} 项"),
            Left::Records => format!("还差{}", change::records(change)),
            Left::Rules(count) => format!("还差 {count} 条监视规则"),
            Left::Rest => "还没做完".to_string(),
        };
        match &change.into {
            Some(into) => format!("「{from}」正并进「{into}」，{left}"),
            None => format!("「{from}」正在删，{left}"),
        }
    });
    let tail = change::progress(model).or(stopped);
    let tail = tail.unwrap_or_else(|| match &done {
        Some(_) => String::new(),
        None => "拖到组名上换组，拖到另一个标签上就并过去。".into(),
    });
    // 后面还要接着说刚做成的那一件时，前一句先停住。
    let stop = !tail.is_empty() && done.is_some();
    SaysView {
        counts,
        tail: if stop { format!("{tail}。") } else { tail },
        can_undo: state.done().is_some_and(|done| done.operation_id.is_some()),
        done: done.unwrap_or_default(),
    }
}

/// 页面的常驻信号。
#[derive(Clone, Copy)]
pub(crate) struct TagsSignals {
    pub(super) view: Signal<PageView>,
    /// 正在改的那一处的字；一次只改一处，共用一份。
    pub(super) draft: DraftField,
}

/// 正在改的那一处该写什么。
fn draft(model: &ShellViewModel) -> String {
    let editing = model.tags.editing();
    editing
        .map(|editing| super::draft(model, editing.field, &editing.of))
        .unwrap_or_default()
}

impl TagsSignals {
    pub(crate) fn new(model: &ShellViewModel) -> Self {
        Self {
            view: signal(PageView::project(model)),
            draft: DraftField::new(&draft(model)),
        }
    }

    pub(crate) fn write(&self, model: &ShellViewModel) {
        // 先换字再开浮层：浮层里的输入框一建出来就是对的。
        self.draft.sync(&draft(model));
        self.view.try_set_if_changed(PageView::project(model));
    }
}

/// 路由的分支：标题不动，标签和右边各自滚。
pub(in crate::shell) fn view(signals: TagsSignals) -> AnyView {
    let view = signals.view;
    let body = scroll(
        "tags-scroll",
        widget(style::column(SpacingStep::Xl).width(LengthSpec::Fill))
            .children((error_line(view), empty(view), chips::groups(signals)))
            .key("tags-content")
            .into_any(),
    );
    let main = widget(
        Stack::fill_column(0.0)
            .gap_theme(SpacingStep::Page)
            .min_width(LengthSpec::Px(0.0))
            .min_height(LengthSpec::Px(0.0))
            .grow(1.0)
            .shrink(1.0),
    )
    .children((header(signals), body))
    .key("tags-main");
    // 换了标签整块重建：里面的词都写死是哪个标签的，不会改错。
    let shown = computed(move || {
        view.with(|view| {
            let stuck = view.stuck.as_ref().map(|stuck| stuck.change_id.clone());
            let name = view.aside.name.clone();
            let any = view.card.is_none() && (stuck.is_some() || !name.is_empty());
            any.then_some((stuck, name))
        })
    });
    let any = move || shown.with(Option::is_some);
    let content = dynamic(shown, move |shown: &Option<(Option<String>, String)>| {
        let Some((stuck, name)) = shown else {
            return ().into_any();
        };
        let content = match stuck {
            Some(_) => aside::stuck(signals),
            None => aside::detail(signals, name.clone()),
        };
        scroll("tags-aside-scroll", content)
    })
    .css(fill_container());
    let aside = widget(
        Stack::fill_column(0.0)
            .width(LengthSpec::Px(ASIDE_WIDTH))
            .min_height(LengthSpec::Px(0.0))
            .grow(0.0)
            .shrink(0.0),
    )
    .visible(any)
    .children((content,))
    .key("tags-aside");
    let gap = widget(style::fixed(Stack::row(0.0), ASIDE_GAP, 0.0)).visible(any);
    home_page(
        widget(
            tiers::pad_xy(Stack::fill_row(0.0), SpacingStep::Md, SpacingStep::Sm)
                .min_height(LengthSpec::Px(0.0))
                .with_layout(|layout| layout.position = PositionSpec::Relative),
        )
        .children((main, gap, aside, change_card::card(view)))
        .key("tags-page")
        .into_any(),
    )
}

/// 占满剩下的高度，自己滚。
fn scroll(key: &'static str, content: AnyView) -> AnyView {
    widget(ScrollView::new(ScrollAxes::Vertical).with_layout(|layout| {
        layout.flex_grow = Some(1.0);
        layout.flex_shrink = Some(1.0);
        layout.flex_basis = Some(LengthSpec::Px(0.0));
        layout.min_height = Some(LengthSpec::Px(0.0));
    }))
    .children((content,))
    .key(key)
    .into_any()
}

/// 标题和一句话。
fn header(signals: TagsSignals) -> AnyView {
    let view = signals.view;
    let read =
        move |pick: fn(&SaysView) -> &String| move || view.with(|view| pick(&view.says).clone());
    let done = widget(Stack::row(0.0).align(AlignSpec::Center))
        .visible(move || view.with(|view| !view.says.done.is_empty()))
        .children((
            widget(style::sentence(""))
                .prop::<String, fields::text::value>(read(|says| &says.done))
                .key("tags-done"),
            style::word_action(
                "tags-undo",
                "撤销",
                move || view.with(|view| view.says.can_undo).then_some(true),
                || Some(change_message(ChangeMessage::UndoDone)),
            ),
        ));
    let line = widget(
        style::row(SpacingStep::Xs)
            .wrap(true)
            .align(AlignSpec::Center),
    )
    .visible(move || view.with(|view| !view.says.counts.is_empty()))
    .children((
        widget(style::sentence(""))
            .prop::<String, fields::text::value>(read(|says| &says.counts))
            .key("tags-counts"),
        order_word(view),
        widget(style::sentence("排。")),
        widget(style::sentence(""))
            .visible(move || view.with(|view| !view.says.tail.is_empty()))
            .prop::<String, fields::text::value>(read(|says| &says.tail))
            .key("tags-tail"),
        done,
    ))
    .key("tags-says");
    widget(style::column(SpacingStep::Xs).shrink(0.0))
        .children((widget(style::page_title("标签")).key("tags-title"), line))
        .key("tags-header")
        .into_any()
}

/// 「用得多少」：一组里怎么排。
fn order_word(view: Signal<PageView>) -> AnyView {
    let mut menu = ActionMenu::new()
        .trigger("怎么排")
        .bare_trigger(true)
        .width(160.0)
        .trigger_style(toolbar::trigger_style());
    menu.popover.alignment = PopoverAlignment::Start;
    let choice = |label: &'static str, order: TagOrder| {
        widget(ActionMenuItem::new(label))
            .prop::<bool, ItemChecked>(move || view.with(|view| view.order == Some(order)))
            .on_cx(move |_, _: &Activate, cx| {
                cx.dispatch_program_all(tags_message(TagsMessage::SetOrder(order)));
            })
    };
    let label = move || match view.with(|view| view.order) {
        Some(TagOrder::Name) => "名字".to_string(),
        _ => "用得多少".to_string(),
    };
    widget(menu)
        .trigger(toolbar::word_trigger("tags-order-word", label))
        .children((
            choice("用得多少", TagOrder::Used),
            choice("名字", TagOrder::Name),
        ))
        .key("tags-order")
        .into_any()
}

/// 读取失败：写原因，后面给「重试」。已经列着的留着。
fn error_line(view: Signal<PageView>) -> AnyView {
    let retry = widget(style::styled_button(
        "重试",
        Some(RELOAD),
        ButtonLook::QUIET,
    ))
    .key("tags-retry")
    .on_cx(|_, _: &Activate, cx| {
        cx.dispatch_program_all(tags_message(TagsMessage::Reload));
    });
    widget(Stack::column(0.0).width(LengthSpec::Fill).shrink(0.0))
        .visible(move || view.with(|view| !view.error.is_empty()))
        .children((callout(ALERT_CIRCLE, StatusTone::Danger, move || {
            view.with(|view| format!("读不出标签：{}", view.error))
        })
        .trailing(retry),))
        .key("tags-error")
        .into_any()
}

fn empty(view: Signal<PageView>) -> AnyView {
    widget(EmptyState::new("还没有标签"))
        .visible(move || view.with(|view| view.empty))
        .key("tags-empty")
        .into_any()
}

/// 能点的词，下面一条细线。`look` 是字的样子。
pub(super) fn word(look: Text, label: impl Fn() -> String + Send + Clone + 'static) -> AnyView {
    widget(style::underlined())
        .children((widget(look.nowrap(true)).prop::<String, fields::text::value>(label),))
        .into_any()
}

/// 点了在下面打开浮层改的一处。`trigger` 是页面上看得见的样子，`panel` 每次打开时现建。
/// 收起不丢字：打到一半的留在草稿里，再点开还在。
pub(super) fn anchored(
    signals: TagsSignals,
    key: impl Into<String>,
    name: &'static str,
    width: f32,
    editing: TagEditing,
    trigger: AnyView,
    panel: impl Fn() -> AnyView + Send + 'static,
) -> AnyView {
    let view = signals.view;
    let open = {
        let editing = editing.clone();
        move || view.with(|view| view.editing.as_ref() == Some(&editing))
    };
    let mut look = toolbar::trigger_style();
    // 比正文大的字自己有多高就多高。
    {
        let layout = std::sync::Arc::make_mut(&mut look.layout);
        layout.height = Some(LengthSpec::Shrink);
        layout.theme.height = None;
    }
    let popover = Popover::new()
        .trigger(name)
        .bare_trigger(true)
        .alignment(PopoverAlignment::Start)
        .gap(tiers::space_px(SpacingStep::Sm))
        .padding(tiers::space_px(SpacingStep::Md))
        .trigger_style(look)
        .width(width);
    widget(popover)
        .prop::<bool, PopoverOpen>(open.clone())
        .trigger(trigger)
        .children((when(open, panel),))
        .key(key.into())
        .on_cx(move |_, toggled: &PopoverToggled, cx| {
            let TagEditing { field, of } = editing.clone();
            cx.dispatch_program_all(tags_message(if toggled.open {
                TagsMessage::Edit(field, of)
            } else {
                TagsMessage::CloseEdit(field, of)
            }));
        })
        .into_any()
}

/// 浮层里打字的一行，回车就算打好。
pub(super) fn typing(
    signals: TagsSignals,
    editing: &TagEditing,
    label: &'static str,
    placeholder: &'static str,
) -> AnyView {
    let mut input = TextInput::new(signals.draft.current())
        .label(label)
        .placeholder(placeholder);
    style::bare_input(&mut input);
    // `.style` 才压得过主题给输入框的底色。
    let look = input.style.clone();
    let input = input.style(look);
    let (typed, done) = (editing.clone(), editing.clone());
    widget(tiers::pad_xy(
        style::underlined().width(LengthSpec::Fill),
        SpacingStep::Sm,
        SpacingStep::Xs,
    ))
    .children((widget(input)
        .model(signals.draft.signal())
        .auto_focus_select()
        .key("tags-typing")
        .on_cx(move |_, event: &TextChanged, cx| {
            let TagEditing { field, of } = typed.clone();
            let message = TagsMessage::SetDraft(field, of, event.value.to_string());
            cx.dispatch_program_all(tags_message(message));
        })
        .on_cx(move |_, _: &TextSubmitted, cx| {
            let TagEditing { field, of } = done.clone();
            cx.dispatch_program_all(tags_message(TagsMessage::Commit(field, of)));
        }),))
    .into_any()
}

/// 在哪一处改，拼浮层用。
pub(super) fn editing(field: TagField, of: &str) -> TagEditing {
    TagEditing {
        field,
        of: of.to_string(),
    }
}
