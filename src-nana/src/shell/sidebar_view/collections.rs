//! 侧栏里的合集：接在文件夹树后面的一列行，和文件夹行同一个样子，图标是两张叠着的方片。
//! 点一行打开它，三角开合里面的合集，右键、菜单键和 Shift+F10 打开菜单。

use nana_ui::Icon;
use nana_ui::icons_tabler::{PENCIL, PLUS, STAR, TRASH};
use nana_ui::runtime::view::{
    AnyView, IntoView, Item, Store, StoreList, StorePath, css, fields, node_ref, signal, widget,
};
use nana_ui::runtime::{Activate, ListItem, NodeStyle, SecondaryPress, SemanticColorRole};
use nana_ui_core::{SpacingStep, TextWeight};

use super::super::ShellViewModel;
use super::super::collections::heading::HeadingMessage;
use super::super::collections::look::Look;
use super::super::collections::{CollectionMenu, CollectionMessage, Place, collection_message};
use super::super::context_menu::{MenuAction, MenuChrome, MenuEntry, MenuView, context_menu};
use super::super::field_bind::{GlyphIcon, StyleField};
use super::super::player_view::key_part;
use super::super::pointer_gesture::{EntryKind, EntryNode, register_entry};
use super::super::view_part_overlay::session::Projected;
use super::super::view_part_sidebar::project::{
    CollectionRow, CollectionRowStoreFields, collection_key,
};
use super::parts;
use super::tree::{card_style, caret, row_line, tree_row};

/// 三角展开和收起时的无障碍名。
const CARET: (&str, &str) = ("收起合集", "展开合集");

type CollectionItem = Item<Store<Vec<CollectionRow>>, (String, u16, bool), CollectionRow>;

/// 全部合集，没有时不占位置。
pub(super) fn collection_tree(rows: Store<Vec<CollectionRow>>) -> AnyView {
    rows.keyed(collection_key)
        .each(collection_row)
        .css(css! { gap: theme(space-xxs); })
        .key("collection-tree")
        .visible(move || rows.with(|rows| !rows.is_empty()))
        .into_any()
}

/// 合集行卡片的键。
pub(crate) fn collection_row_key(collection_id: &str) -> String {
    format!("collection-row-{}", key_part(collection_id))
}

fn collection_row(item: CollectionItem) -> AnyView {
    let row = item.get_untracked();
    let id = row.collection_id;
    let toggle = row.has_children.then(|| {
        let toggle_id = id.clone();
        caret(
            move || item.expanded().get(),
            CARET,
            move || collection_message(CollectionMessage::Toggle(toggle_id.clone())),
        )
    });
    let mark = move || {
        let mark = item.try_with(|row| row.look.collection());
        mark.unwrap_or_else(|| Look::default().collection())
    };
    let content = widget(row_line(SpacingStep::Md)).children((
        widget(row_line(SpacingStep::Sm)).children((
            widget(row.look.collection().node(14.0))
                .prop::<Icon, GlyphIcon>(move || mark().icon)
                .prop::<NodeStyle, StyleField>(move || mark().style()),
            widget(parts::fill_text(row.name.clone(), 13.0, TextWeight::Medium))
                .prop::<String, fields::text::value>(item.name()),
        )),
        widget(parts::label_text(
            row.count.to_string(),
            11.0,
            TextWeight::Medium,
            Some(SemanticColorRole::Faint),
        ))
        .prop::<String, fields::text::value>(move || item.count().get().to_string()),
    ));
    let (open_id, menu_id) = (id.clone(), id.clone());
    let target = node_ref();
    register_entry(
        target,
        EntryNode {
            kind: EntryKind::Collection,
            path: id.clone(),
        },
    );
    let card = widget(
        ListItem::new(row.name)
            .selected(row.active)
            .style(card_style(row.drop_target)),
    )
    .prop::<String, fields::list_item::label>(move || item.name().get())
    .prop::<bool, fields::list_item::selected>(item.active())
    .prop::<NodeStyle, StyleField>(move || {
        card_style(item.try_with(|row| row.drop_target).unwrap_or(false))
    })
    .content(content)
    .key(collection_row_key(&id))
    .node_ref(target)
    .on_cx(move |_, _: &Activate, cx| {
        cx.dispatch_program_all(collection_message(CollectionMessage::Open(open_id.clone())))
    })
    .on_cx(move |_, event: &SecondaryPress, cx| {
        cx.dispatch_program_all(collection_message(CollectionMessage::OpenMenu(
            CollectionMenu {
                collection_id: menu_id.clone(),
                x: event.x,
                y: event.y,
            },
        )));
    });
    tree_row(row.depth, row.has_children, toggle, card.into_any())
}

const MENU: MenuChrome = MenuChrome {
    prefix: "collection",
    close: || collection_message(CollectionMessage::CloseMenu),
    branch: None,
    arm: None,
};

fn project(model: &ShellViewModel) -> Option<MenuView> {
    let menu = model.collections.menu.as_ref()?;
    let item = model.collections.get(&menu.collection_id)?;
    let id = item.collection_id.clone();
    let heading = |message| MenuAction::Collections(CollectionMessage::Heading(message));
    let entries = vec![
        MenuEntry::new("create", "在里面新建合集", Some(PLUS)).message(MenuAction::Collections(
            CollectionMessage::Create(Some(id.clone())),
        )),
        MenuEntry::new("rename", "改名", Some(PENCIL))
            .message(heading(HeadingMessage::Rename(id.clone()))),
        MenuEntry::new("look", "换图标和颜色", Some(STAR)).message(heading(HeadingMessage::Dress(
            Place::Collection(id.clone()),
        ))),
        MenuEntry::divider("before-delete"),
        MenuEntry::new("delete", "删掉这个合集", Some(TRASH))
            .danger()
            .message(MenuAction::Collections(CollectionMessage::Delete(id))),
        MenuEntry::detail("delete-note", &format!("里面 {} 项的文件不动", item.count)),
    ];
    Some(MenuView::new(entries, None))
}

/// 合集行的右键菜单，和别的右键菜单是同一份实现（`context_menu.rs`）。
pub(crate) fn collection_menu(model: &ShellViewModel) -> Option<AnyView> {
    let menu = model.collections.menu.clone()?;
    let view = signal(project(model)?);
    Projected::register(view, project);
    Some(context_menu(view, menu.x, menu.y, MENU))
}
