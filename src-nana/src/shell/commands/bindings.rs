//! 现在哪个键归哪条命令：默认按键加上用户改过的，和改键时的冲突。
//!
//! 设置文件只存改过的命令（编号 → 按键，空的是没有设）。[`bindings`] 每次现算：先放改过的，默认按键
//! 里已经被别的命令拿走的不再算数。所以把一个键换给别的命令只写一处，恢复原样时两条命令都回到默认。

use crate::settings::ApplicationSettings;

use super::super::admin::settings_changed;
use super::super::{ShellPage, ShellViewModel};
use super::keys::KeyCombo;
use super::table::{Command, Scope, TABLE};

/// 正在等新按键的一条命令。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Capture {
    pub command: Command,
    pub trouble: Option<Trouble>,
}

/// 按下的键不能直接换上的原因。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Trouble {
    /// 这个键已经是另一条命令的，再按一次就换过来。
    Taken(KeyCombo, Command),
    /// 这个键不能当快捷键。
    Refused(String),
}

impl Trouble {
    /// 写在命令名字下面的一句。
    pub(crate) fn text(&self) -> String {
        match self {
            Self::Taken(combo, holder) => {
                let label = holder.entry().label;
                format!("{combo} 是「{label}」，再按一次就换过来")
            }
            Self::Refused(reason) => reason.clone(),
        }
    }
}

/// 用户给这条命令设的按键；没改过、或者写了却一个都读不懂时为 `None`，用默认的。
fn chosen(settings: &ApplicationSettings, command: Command) -> Option<Vec<KeyCombo>> {
    let written = settings.shortcuts.get(command.entry().id)?;
    let keys = written.iter().filter_map(|key| KeyCombo::parse(key));
    let keys = keys.collect::<Vec<_>>();
    (written.is_empty() || !keys.is_empty()).then_some(keys)
}

/// 表里写的默认按键。
fn defaults(command: Command) -> Vec<KeyCombo> {
    let keys = command.entry().keys.iter();
    keys.filter_map(|key| KeyCombo::parse(key)).collect()
}

/// 每条命令现在的按键，和表一样的先后。同一个键只归一条命令：改过的先占，都改过时归表里靠前的。
pub(super) fn bindings(settings: &ApplicationSettings) -> Vec<(Command, Vec<KeyCombo>)> {
    let mut taken = Vec::<KeyCombo>::new();
    let mut claim = |keys: Vec<KeyCombo>| {
        let free = keys.into_iter().filter(|key| !taken.contains(key));
        let free = free.collect::<Vec<_>>();
        taken.extend(free.iter().cloned());
        free
    };
    let mut found = TABLE
        .iter()
        .map(|entry| {
            (
                entry.command,
                chosen(settings, entry.command).map(&mut claim),
            )
        })
        .collect::<Vec<_>>();
    for (command, keys) in &mut found {
        if keys.is_none() {
            *keys = Some(claim(defaults(*command)));
        }
    }
    found
        .into_iter()
        .map(|(command, keys)| (command, keys.unwrap_or_default()))
        .collect()
}

/// 这个键现在归哪条命令。
pub(super) fn command_for(settings: &ApplicationSettings, combo: &KeyCombo) -> Option<Command> {
    bindings(settings)
        .into_iter()
        .find(|(_, keys)| keys.contains(combo))
        .map(|(command, _)| command)
}

/// 写在菜单和命令面板上的按键；没有设时为空串。
pub(crate) fn key_text(settings: &ApplicationSettings, command: Command) -> String {
    bindings(settings)
        .into_iter()
        .find(|(found, _)| *found == command)
        .and_then(|(_, keys)| keys.first().map(ToString::to_string))
        .unwrap_or_default()
}

/// 现在要登记给系统的命令和按键。正在换键时都不登记，按下的键才到得了这一页。
pub(crate) fn global_keys_wanted(model: &ShellViewModel) -> Vec<(Command, KeyCombo)> {
    if capturing(model).is_some() || !crate::screenshot::SUPPORTED {
        return Vec::new();
    }
    bindings(&model.settings)
        .into_iter()
        .filter(|(command, _)| command.entry().scope == Scope::Global)
        .filter_map(|(command, keys)| Some((command, keys.into_iter().next()?)))
        .collect()
}

/// 记下没登记上的和原因，写在快捷键页那一行。
pub(crate) fn note_global_keys(model: &mut ShellViewModel, troubles: Vec<(Command, String)>) {
    if !troubles.is_empty() || !model.commands.global_troubles.is_empty() {
        model.commands.global_troubles = troubles;
        model.mark_surface_dirty();
    }
}

/// 在别的软件里按了用不了的原因；没有时为空串。
pub(super) fn global_trouble(model: &ShellViewModel, command: Command) -> String {
    if command == Command::Shoot && !crate::screenshot::SUPPORTED {
        return crate::screenshot::UNSUPPORTED.into();
    }
    let mut troubles = model.commands.global_troubles.iter();
    let found = troubles.find(|(found, _)| *found == command);
    found
        .map(|(_, trouble)| trouble.clone())
        .unwrap_or_default()
}

/// 改过几条命令的按键。
pub(super) fn changed(settings: &ApplicationSettings) -> usize {
    let differs = |entry: &&super::table::Entry| {
        chosen(settings, entry.command).is_some_and(|keys| keys != defaults(entry.command))
    };
    TABLE.iter().filter(differs).count()
}

/// 设置文件读进来以后，把用不上的写进日志：认不出的编号和按键、两条命令写了同一个键。
/// 原文都留着不动，可能是新一点的版本写的。
pub(crate) fn report_problems(settings: &ApplicationSettings) {
    for (id, keys) in &settings.shortcuts {
        if !TABLE.iter().any(|entry| entry.id == id) {
            eprintln!("Nana 设置里的快捷键编号 {id} 不认识，留着不用");
        }
        for key in keys.iter().filter(|key| KeyCombo::parse(key).is_none()) {
            eprintln!("Nana 设置里 {id} 的按键「{key}」读不懂，不用它");
        }
    }
    for (key, winner, loser) in clashes(settings) {
        let (winner, loser) = (winner.entry().id, loser.entry().id);
        eprintln!("Nana 设置里 {winner} 和 {loser} 都写了 {key}，归 {winner}");
    }
}

/// 两条改过的命令写了同一个键：这个键、归到它的命令、没归到的命令。
pub(super) fn clashes(settings: &ApplicationSettings) -> Vec<(KeyCombo, Command, Command)> {
    let mut owners = Vec::<(KeyCombo, Command)>::new();
    let mut found = Vec::new();
    for entry in &TABLE {
        for key in chosen(settings, entry.command).unwrap_or_default() {
            match owners.iter().find(|(taken, _)| *taken == key) {
                Some((_, owner)) if *owner == entry.command => {}
                Some((_, owner)) => found.push((key, *owner, entry.command)),
                None => owners.push((key, entry.command)),
            }
        }
    }
    found
}

/// 正在换哪条命令的按键。只在快捷键页上算数。
pub(crate) fn capturing(model: &ShellViewModel) -> Option<&Capture> {
    let capture = model.commands.capture.as_ref();
    capture.filter(|_| model.page == ShellPage::Keys)
}

/// 等着的时候按 Esc 是不是不换了。默认就用 Esc 的命令把它收成新的键，不然换掉以后换不回来。
pub(crate) fn escape_cancels(model: &ShellViewModel) -> bool {
    capturing(model)
        .is_some_and(|capture| !defaults(capture.command).iter().any(KeyCombo::is_escape))
}

/// 不换了。
pub(crate) fn cancel_capture(model: &mut ShellViewModel) {
    model.commands.capture = None;
}

/// 等着按新的键。已经在等这一条时不动：用回车点的按钮，这一下回车也会当成新的键送来。
pub(super) fn begin_capture(model: &mut ShellViewModel, command: Command) {
    if capturing(model).is_some_and(|capture| capture.command == command) {
        return;
    }
    model.commands.capture = Some(Capture {
        command,
        trouble: None,
    });
}

/// 按下了一个键：能用就换上；归别的命令时先说是哪一条，同一个键再按一次才换过来。
pub(super) fn take_key(model: &mut ShellViewModel, combo: KeyCombo) {
    let Some(capture) = capturing(model).cloned() else {
        eprintln!("Nana 没有在等新的按键，忽略 {combo}");
        return;
    };
    let holder = command_for(&model.settings, &combo).filter(|holder| *holder != capture.command);
    let global = capture.command.entry().scope == Scope::Global;
    let refusal = combo.refusal();
    let refusal = refusal.or_else(|| combo.global_refusal().filter(|_| global));
    let trouble = if let Some(reason) = refusal {
        Some(Trouble::Refused(reason))
    } else {
        holder
            .map(|holder| Trouble::Taken(combo.clone(), holder))
            .filter(|taken| capture.trouble.as_ref() != Some(taken))
    };
    if trouble.is_some() {
        model.commands.capture = Some(Capture { trouble, ..capture });
        return;
    }
    cancel_capture(model);
    let before = model.settings.shortcuts.clone();
    if let Some(holder) = holder {
        release(&mut model.settings, holder, &combo);
    }
    assign(&mut model.settings, capture.command, combo);
    if model.settings.shortcuts != before {
        settings_changed(model);
    }
}

/// 从用户给 `holder` 设的按键里去掉这个键。`holder` 没改过时不用写：默认按键被占了自然不算数。
fn release(settings: &mut ApplicationSettings, holder: Command, combo: &KeyCombo) {
    let Some(mut keys) = chosen(settings, holder) else {
        return;
    };
    keys.retain(|key| key != combo);
    write(settings, holder, keys);
}

/// 把这条命令的按键换成 `combo`。换回第一个默认按键就是恢复原样，别名也一起回来。
fn assign(settings: &mut ApplicationSettings, command: Command, combo: KeyCombo) {
    let defaults = defaults(command);
    let keys = if defaults.first() == Some(&combo) {
        defaults
    } else {
        vec![combo]
    };
    write(settings, command, keys);
}

/// 写进设置，和默认一样时不留。原来读不懂的写法接在后面，不丢；只剩它们时照样用默认的。
fn write(settings: &mut ApplicationSettings, command: Command, keys: Vec<KeyCombo>) {
    let id = command.entry().id;
    let restored = keys == defaults(command);
    let mut unread = settings.shortcuts.remove(id).unwrap_or_default();
    unread.retain(|key| KeyCombo::parse(key).is_none());
    let mut written = Vec::new();
    if !restored {
        written.extend(keys.iter().map(ToString::to_string));
    }
    written.append(&mut unread);
    if !restored || !written.is_empty() {
        settings.shortcuts.insert(id.to_string(), written);
    }
}

/// 全部恢复原样。认不出的编号和写法不动。
pub(super) fn restore(model: &mut ShellViewModel) {
    cancel_capture(model);
    if changed(&model.settings) == 0 {
        return;
    }
    for entry in &TABLE {
        write(&mut model.settings, entry.command, defaults(entry.command));
    }
    settings_changed(model);
}
