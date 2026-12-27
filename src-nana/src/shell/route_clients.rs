//! 「连着的程序」一页（常驻）：标题和一句话，开着配对码时一张浮起的卡片，下面一个程序一行。
//!
//! 页面在进入路由时建一次，之后同步只写 [`ClientSignals`]：行按编号做键，字和码是绑定。状态和动作在
//! `clients.rs`。

use nana_ui::icons_tabler::PLUG;
use nana_ui::runtime::view::{
    AnyView, IntoView, Item, Signal, Store, StoreList, StorePath, fields, signal, store, widget,
};
use nana_ui::runtime::{
    Activate, AlignSpec, JustifySpec, LengthSpec, RadiusTier, SemanticColorRole, Stack, Text,
};
use nana_ui_core::{ControlPadding, ControlSize, ElevationRole, SpacingStep, TextWeight, TypeRole};

use super::ShellViewModel;
use super::admin::style::{glyph, mono_lh};
use super::clients::{ClientRow, ClientsMessage, clients_message};
use super::files_view::style::{self, ButtonLook, Height, Inset};
use super::route_home::{home_page, home_scroll};
use super::row_sync::sync_rows;
use crate::theme_map::tiers::{self, Edge, Elevated, Hairline};

/// 标题和文件页的一样大：26px，行高 34px。主题没有这一档，照写像素。
const TITLE_SIZE: f32 = 26.0;
const TITLE_LINE: f32 = 34.0;
/// 内容最宽。
const CONTENT_WIDTH: f32 = 900.0;
/// 卡片和行里图标的方块边长。图块尺寸不是间距，照写像素。
const CARD_TILE: f32 = 48.0;
const ROW_TILE: f32 = 40.0;
/// 一行的高度。
const ROW_HEIGHT: f32 = 76.0;
/// 名字、码和说明的行高倍数。
const LINE: f32 = 1.7;

/// 「复制」：主色按钮。
const COPY: ButtonLook = ButtonLook {
    height: Height::Control(ControlSize::Large),
    padding_x: Inset::Control(ControlPadding::Roomy),
    foreground: SemanticColorRole::AccentText,
    background: Some(SemanticColorRole::Accent),
    hover: Some(SemanticColorRole::AccentStrong),
    ..ButtonLook::TOOLBAR
};

/// 页面的常驻信号。
#[derive(Clone, Copy)]
pub(crate) struct ClientSignals {
    /// 正开着的配对码，没有时是空的。
    code: Signal<String>,
    copied: Signal<bool>,
    /// 标题下面那句话。
    says: Signal<&'static str>,
    /// 这个窗口现在能不能连新的。
    can_pair: Signal<bool>,
    rows: Store<Vec<ClientRow>>,
}

fn row_id(row: &ClientRow) -> String {
    row.client_id.clone()
}

impl ClientSignals {
    pub(crate) fn new(model: &ShellViewModel) -> Self {
        Self {
            code: signal(code(model)),
            copied: signal(model.clients.copied()),
            says: signal(model.clients.says()),
            can_pair: signal(model.clients.blocked().is_none()),
            rows: store(rows(model)),
        }
    }

    pub(crate) fn write(&self, model: &ShellViewModel) {
        self.code.try_set_if_changed(code(model));
        self.copied.try_set_if_changed(model.clients.copied());
        self.says.try_set_if_changed(model.clients.says());
        self.can_pair
            .try_set_if_changed(model.clients.blocked().is_none());
        sync_rows(self.rows, row_id, rows(model));
    }
}

fn code(model: &ShellViewModel) -> String {
    model.clients.code().unwrap_or_default().to_string()
}

fn rows(model: &ShellViewModel) -> Vec<ClientRow> {
    model.clients.rows(model.continues.now())
}

/// 整页：标题、配对码、名单，窗口矮了整页滚动。
pub(super) fn view(signals: ClientSignals) -> AnyView {
    let list = signals
        .rows
        .keyed(row_id)
        .each(client_row)
        .container(widget(Stack::column(0.0).width(LengthSpec::Fill)).key("clients-rows"));
    let content = widget(
        tiers::pad(
            tiers::pad(
                style::column(SpacingStep::Xxl).width(LengthSpec::Fill),
                &Edge::X,
                SpacingStep::Md,
            ),
            &[Edge::Top],
            SpacingStep::Md,
        )
        .with_layout(|layout| layout.max_width = Some(LengthSpec::Px(CONTENT_WIDTH + 16.0))),
    )
    .children((
        header(signals.says, signals.can_pair),
        code_card(signals.code, signals.copied),
        list,
    ))
    .key("clients-page")
    .into_any();
    home_page(home_scroll("workspace-page-scroll-Clients", content))
}

/// 标题和一句话，「连一个新的」写在话的末尾，连不了新的时不给它。
fn header(says: Signal<&'static str>, can_pair: Signal<bool>) -> AnyView {
    let title = style::text(
        "连着的程序",
        TITLE_SIZE,
        TextWeight::Bold,
        SemanticColorRole::Text,
        TITLE_LINE,
    );
    let line = widget(Stack::row(0.0).wrap(true).align(AlignSpec::Center)).children((
        widget(muted("", 14.0))
            .prop::<String, fields::text::value>(move || says.get().into())
            .key("clients-says"),
        style::word_action(
            "clients-pair",
            "连一个新的",
            move || can_pair.get().then_some(true),
            || Some(clients_message(ClientsMessage::BeginPairing)),
        ),
    ));
    widget(tiers::pad(
        style::column(SpacingStep::Xs),
        &[Edge::Bottom],
        SpacingStep::Md,
    ))
    .children((widget(title).key("clients-title"), line))
    .key("clients-header")
    .into_any()
}

fn muted(text: &str, size: f32) -> Text {
    style::text(
        text,
        size,
        TextWeight::Regular,
        SemanticColorRole::Muted,
        size * style::LINE_BODY,
    )
}

/// 插头图标垫一块浅底：页面和卡片都是页底色，图块比它们深一档。
fn tile(size: f32, role: SemanticColorRole, icon: TypeRole) -> AnyView {
    widget(
        style::fixed(Stack::row(0.0), size, size)
            .align(AlignSpec::Center)
            .justify(JustifySpec::Center)
            .surface(SemanticColorRole::Surface)
            .radius(RadiusTier::Lg),
    )
    .children((widget(glyph(PLUG, icon, role)),))
    .into_any()
}

/// 中间那几行字，占满剩下的宽度。
fn words() -> Stack {
    Stack::column(0.0)
        .min_width(LengthSpec::Px(0.0))
        .grow(1.0)
        .shrink(1.0)
}

/// 配对码：开着的时候才有。用掉、过期都由后端通知，卡片自己收起。
fn code_card(code: Signal<String>, copied: Signal<bool>) -> AnyView {
    const RADIUS: RadiusTier = RadiusTier::Xxl;
    let card = tiers::pad_xy(
        style::row(SpacingStep::Xxxl).align(AlignSpec::Center),
        SpacingStep::Page,
        SpacingStep::Page,
    )
    .width(LengthSpec::Fill)
    .surface(SemanticColorRole::Background)
    .hairline(SemanticColorRole::BorderSoft)
    .radius(RADIUS)
    .painter(Elevated::rounded(ElevationRole::Surface, RADIUS));
    let copy = widget(style::styled_button("复制", None, COPY))
        .prop::<String, fields::button::label>(move || {
            if copied.get() { "已复制" } else { "复制" }.into()
        })
        .key("clients-copy")
        .on_cx(|_, _: &Activate, cx| {
            cx.dispatch_program_all(clients_message(ClientsMessage::CopyCode));
        });
    widget(card)
        .visible(move || code.with(|code| !code.is_empty()))
        .children((
            tile(CARD_TILE, SemanticColorRole::Text, TypeRole::Display),
            widget(words()).children((
                widget(style::text(
                    "把这串码贴进浏览器扩展",
                    16.0,
                    TextWeight::Bold,
                    SemanticColorRole::Text,
                    16.0 * LINE,
                )),
                widget(style::wrapping(mono_lh(
                    "",
                    TypeRole::CardTitle,
                    TextWeight::Regular,
                    SemanticColorRole::Text,
                    LINE,
                )))
                .prop::<String, fields::text::value>(move || code.get())
                .key("clients-code"),
                widget(style::wrapping(muted(
                    "连上以后它只能往库里收东西，看不到也改不了已有的。十分钟内有效",
                    13.0,
                ))),
            )),
            copy,
        ))
        .key("clients-code-card")
        .into_any()
}

type RowItem = Item<Store<Vec<ClientRow>>, String, ClientRow>;

/// 行内一段文字：行已经删掉时读空值。
fn row_text(item: RowItem, pick: fn(&ClientRow) -> &String) -> impl Fn() -> String + Send {
    move || item.try_with(|row| pick(row).clone()).unwrap_or_default()
}

/// 一个程序：图标、名字、能做什么和上次什么时候用，右边是「断开」。
fn client_row(item: RowItem) -> AnyView {
    let id = item.get_untracked().client_id;
    let name = style::text(
        "",
        15.0,
        TextWeight::Bold,
        SemanticColorRole::Text,
        15.0 * LINE,
    )
    .truncating();
    let can = style::text(
        "",
        13.0,
        TextWeight::Semibold,
        SemanticColorRole::Text,
        13.0 * style::LINE_BODY,
    );
    let says = widget(Stack::row(0.0).align(AlignSpec::Center).wrap(true)).children((
        widget(muted("能", 13.0)),
        widget(can)
            .prop::<String, fields::text::value>(row_text(item, |row| &row.can))
            .key(format!("client-can-{id}")),
        widget(muted("", 13.0))
            .prop::<String, fields::text::value>(row_text(item, |row| &row.used))
            .key(format!("client-used-{id}")),
    ));
    let gone = id.clone();
    let frame = style::bottom_rule(
        style::row(SpacingStep::Xxxl)
            .align(AlignSpec::Center)
            .width(LengthSpec::Fill)
            .min_height(LengthSpec::Px(ROW_HEIGHT)),
    );
    widget(frame)
        .children((
            tile(ROW_TILE, SemanticColorRole::Muted, TypeRole::Title),
            widget(words()).children((
                widget(name)
                    .prop::<String, fields::text::value>(row_text(item, |row| &row.name))
                    .key(format!("client-name-{id}")),
                says,
            )),
            style::text_action(
                format!("client-disconnect-{id}"),
                || "断开".into(),
                SemanticColorRole::Accent,
                || Some(true),
                move || Some(clients_message(ClientsMessage::Disconnect(gone.clone()))),
            ),
        ))
        .key(format!("client-{id}"))
        .into_any()
}
