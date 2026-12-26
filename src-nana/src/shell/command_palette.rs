//! 命令面板：NanaUI `CommandPalette`，列出现在能用的命令（`commands.rs`）和可以切换的资源库。
//!
//! 条目在打开时定下。输入过滤、上下选择和关闭手势归框架；选中一条先关面板，焦点回到打开前的位置，
//! 再发这条命令的消息，命令打开的对话框据此记得关上以后还到哪。

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use nana_ui::runtime::view::{AnyView, EntityRef, IntoView, entity_ref, widget};
use nana_ui::runtime::{AppContext, CommandPalette, OverlayClosing, OverlayHost};
use nana_ui_core::{CommandPaletteEvent, CommandPaletteItem};

use super::commands::{Command, CommandMessage, TABLE, key_text};
use super::view_part_overlay::session::{OverlaySession, register};
use super::{ShellMessage, ShellViewModel};

/// 一条可选的条目：画出来的样子和选中以后发的消息。
pub(super) struct Entry {
    pub item: CommandPaletteItem,
    pub messages: Vec<ShellMessage>,
}

/// 现在能用的命令，后面接别的资源库。打开面板这条自己不列。
pub(super) fn entries(model: &ShellViewModel) -> Vec<Entry> {
    let commands = TABLE
        .iter()
        .filter(|entry| entry.command != Command::Palette)
        .filter_map(|entry| {
            let messages = entry.command.messages(model)?;
            // 框架按名字、分类和条目编号过滤，编号不画出来：别的叫法接在编号后面，搜得到也看不见。
            let action = format!("{} {}", entry.id, entry.aliases);
            let mut item = CommandPaletteItem::new(action, entry.command.label(model))
                .category(entry.section.label());
            let shortcut = key_text(&model.settings, entry.command);
            if !shortcut.is_empty() {
                item = item.shortcut(shortcut);
            }
            Some(Entry { item, messages })
        });
    let active = model.workspace.active_repo_id.as_deref();
    let repositories = model
        .workspace
        .repositories
        .iter()
        .filter(|repository| Some(repository.repo_id.as_str()) != active)
        .map(|repository| Entry {
            item: CommandPaletteItem::new(
                format!("repository:{}", repository.repo_id),
                format!("切换到资源库「{}」", repository.name),
            )
            .category("资源库"),
            messages: vec![ShellMessage::SelectWorkspaceRepository(
                repository.repo_id.clone(),
            )],
        });
    commands.chain(repositories).collect()
}

/// 浮层块的内容。
pub(super) fn command_palette(model: &ShellViewModel) -> Option<AnyView> {
    if !model.commands.palette_open {
        return None;
    }
    let mut entries = entries(model);
    let items = entries
        .iter()
        .map(|entry| entry.item.clone())
        .collect::<Vec<_>>();
    let host = entity_ref::<OverlayHost>();
    let palette = entity_ref::<CommandPalette>();
    let retired = Arc::new(AtomicBool::new(false));
    register(PalettePresence {
        host,
        palette,
        activated: false,
        retired: retired.clone(),
    });
    let leaving = retired.clone();
    let surface = widget(
        CommandPalette::new("命令面板", items)
            .placeholder("输入命令或资源库名称")
            .empty_label("没有匹配的命令"),
    )
    .entity_ref(palette)
    .key("command-palette")
    .on_cx(move |_, event: &CommandPaletteEvent, cx| {
        // 换下这一块时框架收起面板也会发事件，那时 ViewModel 已经关了。
        if retired.load(Ordering::Relaxed) {
            return;
        }
        let close = ShellMessage::Command(CommandMessage::ClosePalette);
        match event {
            CommandPaletteEvent::Select(id) => {
                cx.dispatch_program_all(close);
                let Some(entry) = entries.iter_mut().find(|entry| &entry.item.action == id) else {
                    eprintln!("Nana 命令面板选中了没有登记的条目：{id}");
                    return;
                };
                for message in std::mem::take(&mut entry.messages) {
                    cx.dispatch_program_all(message);
                }
            }
            CommandPaletteEvent::Dismiss => cx.dispatch_program_all(close),
            CommandPaletteEvent::Search(_) | CommandPaletteEvent::Navigate(_) => {}
        }
    });
    // Escape 由框架直接经宿主收起，面板自己不发事件；点面板外面时面板发 `Dismiss`。
    let closing = widget(OverlayHost::new())
        .entity_ref(host)
        .children((surface,))
        .key("command-palette-layer")
        .on_cx(move |_, _: &OverlayClosing, cx| {
            if !leaving.load(Ordering::Relaxed) {
                cx.dispatch_program_all(ShellMessage::Command(CommandMessage::ClosePalette));
            }
        });
    Some(closing.into_any())
}

/// 面板的开合会话：放好以后经宿主激活，换下时经宿主收起，焦点还回打开前的位置。
struct PalettePresence {
    host: EntityRef<OverlayHost>,
    palette: EntityRef<CommandPalette>,
    /// 已经激活过。框架收起以后不再激活：关闭消息正在路上。
    activated: bool,
    /// 换下了：之后框架发的收起不再变成关闭消息。
    retired: Arc<AtomicBool>,
}

impl OverlaySession for PalettePresence {
    fn show(&mut self, context: &mut AppContext) {
        if self.activated {
            return;
        }
        let (Some(host), Some(palette)) = (self.host.get(), self.palette.get()) else {
            eprintln!("Nana 命令面板还没有挂好，等下一帧再打开");
            return;
        };
        self.activated = true;
        if let Err(error) = context.activate_overlay(host, palette) {
            eprintln!("Nana 打开命令面板失败：{error}");
        }
    }

    fn hide(&mut self, context: &mut AppContext) -> bool {
        self.retired.store(true, Ordering::Relaxed);
        if let Some(host) = self.host.get()
            && let Err(error) = context.dismiss_overlay(host)
        {
            eprintln!("Nana 收起命令面板失败：{error}");
        }
        false
    }
}
