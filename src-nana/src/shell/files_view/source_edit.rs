//! 多选时改来源网址的一栏，点了「改来源网址」换掉原来那几块：一句能改的话、改完的样子和按钮。
//! 画板 OrgSource；规则在 `files/source_edit.rs`。

use nana_ui::runtime::view::{
    AnyView, IntoView, Signal, computed, css, dynamic, each, fields, signal, untrack, widget,
};
use nana_ui::runtime::{
    ActionMenu, ActionMenuItem, Activate, AlignSpec, LengthSpec, PopoverAlignment, RadiusTier,
    SemanticColorRole, Stack, TextChanged, TextInput, TextSubmitted,
};
use nana_ui_core::{ControlSize, SpacingStep, TextWeight};

use super::super::files::FilesMessage;
use super::super::files::source_edit::{
    self, SourceEdit, SourceEditMessage, SourceField, SourceHow,
};
use super::super::tags::change_card::PRIMARY;
use super::super::{ShellMessage, ShellViewModel};
use super::bind::DraftField;
use super::cards::PreviewLook;
use super::toolbar::ItemChecked;
use super::words::{self, Words, spaced_trigger_style};
use super::{file_message, style, thumbnail_box};
use crate::backend::services::repository::LinkChangeSample;
use crate::theme_map::tiers::{self, Edge};

/// 缩略图多大、两个输入框多宽，画板给的尺寸。
const THUMB: f32 = 36.0;
const FROM_WIDTH: f32 = 150.0;
const TO_WIDTH: f32 = 170.0;
/// 最多列几项，别的说个数。
const ROWS: usize = 8;

/// 改完以后的网址：换进去的那段单独写，看得出改在哪。
#[derive(Clone, Debug, Default, PartialEq)]
struct Address {
    before: String,
    new: String,
    after: String,
}

#[derive(Clone, Debug, PartialEq)]
struct RowView {
    asset_id: String,
    name: String,
    look: PreviewLook,
    address: Address,
    /// 不改的、换不成的说原因；会改的说这一件还要改几个网址。
    note: String,
    refused: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct View {
    id: u64,
    /// 选了几项。
    count: usize,
    how: SourceHow,
    add_missing: bool,
    rows: Vec<RowView>,
    /// 没列出来的还有几项。
    rest: usize,
    changed: usize,
    ready: bool,
    error: String,
}

impl View {
    fn project(model: &ShellViewModel) -> Self {
        let Some(edit) = source_edit::current(model) else {
            return Self::default();
        };
        let samples = edit.preview.as_ref().map(|preview| {
            let total = preview.changed + preview.unchanged + preview.refused;
            (preview.samples.iter().take(ROWS), total)
        });
        let (rows, rest) = match samples {
            Some((samples, total)) => {
                let rows = samples
                    .map(|sample| row(model, edit, sample))
                    .collect::<Vec<_>>();
                let rest = total.saturating_sub(rows.len());
                (rows, rest)
            }
            None => (Vec::new(), 0),
        };
        Self {
            id: edit.id,
            count: model.files.selected_paths().len(),
            how: edit.how,
            add_missing: edit.add_missing,
            rows,
            rest,
            changed: edit.changed(),
            ready: edit.settled() && edit.changed() > 0 && !model.files.batch_busy(),
            error: edit.error.clone(),
        }
    }
}

fn row(model: &ShellViewModel, edit: &SourceEdit, sample: &LinkChangeSample) -> RowView {
    let mut rows = model.files.rows.iter();
    let found = rows.find(|row| row.asset_id.as_ref() == Some(&sample.asset_id));
    let (address, note) = match (&sample.error, &sample.before, &sample.after) {
        (Some(error), ..) => (Address::default(), error.clone()),
        (None, _, Some(after)) => {
            let note = match sample.more {
                0 => String::new(),
                more => format!("还改 {more} 个网址"),
            };
            (split(edit, after), note)
        }
        (None, None, None) => (Address::default(), "没有来源，不动".into()),
        (None, Some(_), None) if edit.how == SourceHow::Clear => {
            (Address::default(), "去掉来源".into())
        }
        (None, Some(_), None) => (Address::default(), "里面没有这一段，不动".into()),
    };
    RowView {
        asset_id: sample.asset_id.clone(),
        name: found.map(|row| row.display_title()).unwrap_or_default(),
        look: found.map(PreviewLook::of).unwrap_or_default(),
        address,
        note,
        refused: sample.error.is_some(),
    }
}

/// 去掉网址开头的 `https://`，给人看用不着。
fn without_scheme(address: &str) -> &str {
    address.split_once("://").map_or(address, |(_, rest)| rest)
}

/// 把改完的网址拆成换进去的那段和它前后的。
fn split(edit: &SourceEdit, after: &str) -> Address {
    let shown = without_scheme(after);
    if edit.how != SourceHow::Replace {
        return Address {
            new: shown.into(),
            ..Address::default()
        };
    }
    let new = without_scheme(edit.to.trim());
    match shown.find(new).filter(|_| !new.is_empty()) {
        Some(at) => Address {
            before: shown[..at].into(),
            new: new.into(),
            after: shown[at + new.len()..].into(),
        },
        None => Address {
            after: shown.into(),
            ..Address::default()
        },
    }
}

/// 这一栏的常驻信号。
#[derive(Clone, Copy)]
pub(super) struct SourceSignals {
    view: Signal<View>,
    from: DraftField,
    to: DraftField,
    address: DraftField,
}

/// 三个输入框里现在写的字。
fn texts(model: &ShellViewModel) -> [&str; 3] {
    source_edit::current(model).map_or([""; 3], |edit| [&edit.from, &edit.to, &edit.address])
}

impl SourceSignals {
    pub(super) fn new(model: &ShellViewModel) -> Self {
        let [from, to, address] = texts(model);
        Self {
            view: signal(View::project(model)),
            from: DraftField::new(from),
            to: DraftField::new(to),
            address: DraftField::new(address),
        }
    }

    /// 先换字再换栏：换到另一次编辑时，新建的输入框一出来就是它自己的字。
    pub(super) fn write(&self, model: &ShellViewModel) {
        let [from, to, address] = texts(model);
        self.from.sync(from);
        self.to.sync(to);
        self.address.sync(address);
        self.view.try_set_if_changed(View::project(model));
    }
}

fn message(message: SourceEditMessage) -> ShellMessage {
    file_message(FilesMessage::SourceEdit(message))
}

/// 整栏。`id` 是哪一次编辑，换一次就整栏重建。
pub(super) fn panel(signals: SourceSignals, id: u64) -> AnyView {
    let view = signals.view;
    let title = move || view.with(|view| format!("选了 {} 项的来源", view.count));
    let rows = computed(move || view.with(|view| view.rows.clone()));
    let rows = each(
        rows,
        |row: &RowView| row.asset_id.clone(),
        move |row| sample_row(view, row.asset_id),
    )
    .css(css! { gap: theme(space-xl); })
    .visible(move || view.with(|view| !view.rows.is_empty()))
    .key("source-rows");
    widget(
        style::column(SpacingStep::Xxl)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0)),
    )
    .children((
        widget(style::heading(untrack(title)))
            .prop::<String, fields::text::value>(title)
            .key("source-title"),
        sentence(signals, id),
        rows,
        widget(style::small_muted(""))
            .visible(move || view.with(|view| view.rest > 0))
            .prop::<String, fields::text::value>(move || {
                view.with(|view| format!("还有 {} 项", view.rest))
            })
            .key("source-rest"),
        widget(style::wrapping(
            style::body("").color(SemanticColorRole::Danger),
        ))
        .visible(move || view.with(|view| !view.error.is_empty()))
        .prop::<String, fields::text::value>(move || view.with(|view| view.error.clone()))
        .key("source-error"),
        buttons(view, id),
        widget(style::body("改完能撤，Ctrl+Z 也行").color(SemanticColorRole::Muted)),
    ))
    .key("source-edit")
    .into_any()
}

/// 那句话，浅底的一块。怎么改的词换了，后面跟着换。
fn sentence(signals: SourceSignals, id: u64) -> AnyView {
    let view = signals.view;
    let how = computed(move || view.with(|view| view.how));
    let lines = dynamic(how, move |how: &SourceHow| {
        let plain = |text: &'static str| widget(Words::CARD.plain(text)).into_any();
        let lines = match how {
            SourceHow::Replace => vec![
                line(vec![
                    plain("把网址里的"),
                    input(signals.from, id, SourceField::From, FROM_WIDTH),
                ]),
                line(vec![
                    how_word(view, id),
                    input(signals.to, id, SourceField::To, TO_WIDTH),
                ]),
                // 换一段只对有来源的有用，这里没有别的选法。
                line(vec![plain("没有来源的不动")]),
            ],
            SourceHow::Set => vec![
                line(vec![plain("把来源"), how_word(view, id)]),
                line(vec![input(
                    signals.address,
                    id,
                    SourceField::Address,
                    FROM_WIDTH + TO_WIDTH / 2.0,
                )]),
                line(vec![plain("没有来源的"), missing_word(view, id)]),
            ],
            SourceHow::Clear => vec![line(vec![plain("把来源"), how_word(view, id)])],
        };
        widget(style::column(SpacingStep::Xxs))
            .children(lines)
            .into_any()
    });
    widget(
        tiers::inset(Stack::column(0.0), SpacingStep::Xl)
            .width(LengthSpec::Fill)
            .surface(SemanticColorRole::Surface)
            .radius(RadiusTier::Xl),
    )
    .children((lines,))
    .key("source-sentence")
    .into_any()
}

fn line(parts: Vec<AnyView>) -> AnyView {
    widget(words::row().gap_step(SpacingStep::Xs))
        .children(parts)
        .into_any()
}

/// 句子里打字的一处：粗体，下面一条强调色的线。
fn input(draft: DraftField, id: u64, field: SourceField, width: f32) -> AnyView {
    let (label, key) = match field {
        SourceField::From => ("要换掉的那段", "source-from"),
        SourceField::To => ("换成什么", "source-to"),
        SourceField::Address => ("写成哪个网址", "source-address"),
    };
    let mut input = TextInput::new(draft.current())
        .label(label)
        .placeholder(label);
    style::bare_input(&mut input);
    input.size = ControlSize::Medium;
    let layout = std::sync::Arc::make_mut(&mut input.style.layout);
    crate::theme_map::control_weight(layout, TextWeight::Bold);
    // `.style` 才压得过主题给输入框的底色。
    let bare = input.style.clone();
    let input = input.style(bare);
    let mut look = words::word_look(true);
    look.set_background(None);
    let layout = std::sync::Arc::make_mut(&mut look.layout);
    layout.width = Some(LengthSpec::Px(width));
    let input = widget(input)
        .model(draft.signal())
        .key(key)
        .on_cx(move |_, event: &TextChanged, cx| {
            let text = event.value.to_string();
            cx.dispatch_program_all(message(SourceEditMessage::Type(id, field, text)));
        })
        .on_cx(move |_, _: &TextSubmitted, cx| {
            cx.dispatch_program_all(message(SourceEditMessage::Confirm(id)));
        });
    widget(Stack::row(0.0).style(look))
        .children((input,))
        .into_any()
}

/// 「换成」：换一段、都写成一个，或者都去掉。
fn how_word(view: Signal<View>, id: u64) -> AnyView {
    let label = move || {
        view.with(|view| match view.how {
            SourceHow::Replace => "换成",
            SourceHow::Set => "都写成",
            SourceHow::Clear => "都去掉",
        })
        .to_string()
    };
    let choice = |label: &'static str, how: SourceHow| {
        widget(ActionMenuItem::new(label))
            .prop::<bool, ItemChecked>(move || view.with(|view| view.how == how))
            .on_cx(move |_, _: &Activate, cx| {
                cx.dispatch_program_all(message(SourceEditMessage::SetHow(id, how)));
            })
    };
    widget(menu("怎么改"))
        .trigger(Words::CARD.word(label, || false))
        .children((
            choice("换掉一段", SourceHow::Replace),
            choice("都写成一个", SourceHow::Set),
            choice("都去掉", SourceHow::Clear),
        ))
        .key("source-how")
        .into_any()
}

/// 「不动」：没有来源的要不要也写上。
fn missing_word(view: Signal<View>, id: u64) -> AnyView {
    let adds = move || view.with(|view| view.add_missing);
    let label = move || if adds() { "也写上" } else { "不动" }.to_string();
    let choice = |label: &'static str, add: bool| {
        widget(ActionMenuItem::new(label))
            .prop::<bool, ItemChecked>(move || adds() == add)
            .on_cx(move |_, _: &Activate, cx| {
                cx.dispatch_program_all(message(SourceEditMessage::SetMissing(id, add)));
            })
    };
    widget(menu("没有来源的怎么办"))
        .trigger(Words::CARD.word(label, || false))
        .children((choice("不动", false), choice("也写上", true)))
        .key("source-missing")
        .into_any()
}

fn menu(name: &'static str) -> ActionMenu {
    let mut menu = ActionMenu::new()
        .trigger(name)
        .bare_trigger(true)
        .width(160.0)
        .trigger_style(spaced_trigger_style(&[Edge::Right]));
    menu.popover.alignment = PopoverAlignment::Start;
    menu
}

/// 一项改完的样子。
fn sample_row(view: Signal<View>, asset_id: String) -> AnyView {
    let key = format!("source-row-{}", style::key_part(&asset_id));
    let find = move || {
        view.with(|view| {
            let mut rows = view.rows.iter();
            rows.find(|row| row.asset_id == asset_id).cloned()
        })
    };
    let part = |pick: fn(&RowView) -> &str| {
        let find = find.clone();
        move || find().map(|row| pick(&row).to_string()).unwrap_or_default()
    };
    let shown = |pick: fn(&RowView) -> &str| {
        let text = part(pick);
        move || !text().is_empty()
    };
    let piece = |pick: fn(&RowView) -> &str, new: bool| {
        let (weight, role) = match new {
            true => (TextWeight::Bold, SemanticColorRole::Accent),
            false => (TextWeight::Regular, SemanticColorRole::Muted),
        };
        widget(style::text("", 12.0, weight, role, 12.0 * style::LINE_BODY).nowrap(true))
            .visible(shown(pick))
            .prop::<String, fields::text::value>(part(pick))
    };
    let look = {
        let find = find.clone();
        move || find().map(|row| row.look).unwrap_or_default()
    };
    let refused = {
        let find = find.clone();
        move || find().is_some_and(|row| row.refused)
    };
    let fine = {
        let refused = refused.clone();
        let noted = shown(|row| &row.note);
        move || noted() && !refused()
    };
    let words = widget(
        Stack::column(0.0)
            .min_width(LengthSpec::Px(0.0))
            .grow(1.0)
            .shrink(1.0),
    )
    .children((
        widget(style::body("").truncating())
            .prop::<String, fields::text::value>(part(|row| &row.name)),
        widget(Stack::row(0.0).min_width(LengthSpec::Px(0.0))).children((
            piece(|row| &row.address.before, false),
            piece(|row| &row.address.new, true),
            piece(|row| &row.address.after, false),
        )),
        widget(style::wrapping(style::small_muted("")))
            .visible(fine)
            .prop::<String, fields::text::value>(part(|row| &row.note)),
        widget(style::wrapping(
            style::small_muted("").color(SemanticColorRole::Danger),
        ))
        .visible(refused)
        .prop::<String, fields::text::value>(part(|row| &row.note)),
    ));
    let thumb = thumbnail_box(look, THUMB, THUMB, RadiusTier::Md, &format!("{key}-thumb"));
    widget(style::row(SpacingStep::Lg).align(AlignSpec::Center))
        .children((thumb, words))
        .key(key)
        .into_any()
}

fn buttons(view: Signal<View>, id: u64) -> AnyView {
    let label = move || view.with(|view| format!("改 {} 项", view.changed));
    let idle = move || view.with(|view| !view.ready);
    let confirm =
        widget(style::styled_button(untrack(label), None, PRIMARY).disabled(untrack(idle)))
            .prop::<String, fields::button::label>(label)
            .prop::<bool, fields::button::disabled>(idle)
            .key("source-confirm")
            .on_cx(move |_, _: &Activate, cx| {
                cx.dispatch_program_all(message(SourceEditMessage::Confirm(id)));
            });
    let cancel = style::text_action(
        "source-cancel",
        || "取消".into(),
        SemanticColorRole::Muted,
        || Some(true),
        move || Some(message(SourceEditMessage::Cancel(id))),
    );
    widget(style::row(SpacingStep::Xl).align(AlignSpec::Center))
        .children((confirm, cancel))
        .into_any()
}
