//! 一个按键组合：从键盘事件读出来、写成字、从字读回来。
//!
//! 写法固定是「Ctrl+Alt+Shift+键」，设置文件、快捷键页、菜单和命令面板都写同一串字。Command 当成 Ctrl。
//! 加号键就是等号键：`Ctrl+Shift+=`、小键盘的 `Ctrl++` 都算 `Ctrl+=`，所以加号只做分隔符。

use std::fmt;

use nana_ui::KeyInput;

/// 单按下去不算一个键：修饰键，和系统没认出来的键。
const NOT_KEYS: [&str; 13] = [
    "Control",
    "Shift",
    "Alt",
    "AltGraph",
    "Meta",
    "Super",
    "Fn",
    "CapsLock",
    "NumLock",
    "ScrollLock",
    "Dead",
    "Process",
    "Unidentified",
];
/// 键盘事件里的名字和写出来的名字不一样的几个键。
const NAMES: [(&str, &str); 6] = [
    ("Escape", "Esc"),
    (" ", "Space"),
    ("ArrowUp", "Up"),
    ("ArrowDown", "Down"),
    ("ArrowLeft", "Left"),
    ("ArrowRight", "Right"),
];
/// 不配 Ctrl 或 Alt 时留给移动选择的键。
const MOVES: [&str; 6] = ["Up", "Down", "Left", "Right", "Home", "End"];

/// 一个按键组合。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyCombo {
    ctrl: bool,
    alt: bool,
    shift: bool,
    key: String,
}

impl KeyCombo {
    /// 键名归一：字母大写，几个长名字写短，加号当等号。
    fn new(ctrl: bool, alt: bool, shift: bool, key: &str) -> Self {
        let mut chars = key.chars();
        let single = chars.next().filter(|_| chars.next().is_none());
        let equals = matches!(key, "+" | "=");
        let named = NAMES.iter().find(|(name, _)| *name == key);
        let key = match (named, single) {
            _ if equals => "=".to_string(),
            (Some((_, short)), _) => short.to_string(),
            (None, Some(letter)) => letter.to_uppercase().to_string(),
            (None, None) => key.to_string(),
        };
        Self {
            ctrl,
            alt,
            shift: shift && !equals,
            key,
        }
    }

    /// 按下的键。只按着修饰键、或者系统没认出来时为 `None`。
    pub(crate) fn of(input: &KeyInput) -> Option<Self> {
        let (held, key) = (input.modifiers, input.logical.0.as_ref());
        (!key.is_empty() && !NOT_KEYS.contains(&key))
            .then(|| Self::new(held.control || held.meta, held.alt, held.shift, key))
    }

    /// 从写好的字读回来。读不懂时为 `None`。
    pub(crate) fn parse(text: &str) -> Option<Self> {
        let mut parts = text.split('+').map(str::trim).collect::<Vec<_>>();
        let key = parts.pop().filter(|key| !key.is_empty())?;
        let (mut ctrl, mut alt, mut shift) = (false, false, false);
        for part in parts {
            match part {
                "Ctrl" => ctrl = true,
                "Alt" => alt = true,
                "Shift" => shift = true,
                _ => return None,
            }
        }
        Some(Self::new(ctrl, alt, shift, key))
    }

    /// 不能拿来当快捷键的原因；能用时为 `None`。
    pub(crate) fn refusal(&self) -> Option<String> {
        if self.ctrl || self.alt {
            return None;
        }
        if MOVES.contains(&self.key.as_str()) {
            Some(format!("{self} 用来移动选择，要配上 Ctrl 或 Alt"))
        } else if self.key == "Space" || self.key.chars().count() == 1 {
            Some(format!("光按 {self} 和打字分不开，要配上 Ctrl 或 Alt"))
        } else {
            None
        }
    }

    /// 是 Tab：留给焦点走动，不收成快捷键。
    pub(crate) fn is_tab(&self) -> bool {
        self.key == "Tab"
    }

    /// 是 Esc：先关开着的一层，不收成快捷键。
    pub(crate) fn is_escape(&self) -> bool {
        self.key == "Esc"
    }

    /// 是回车，配不配修饰键都算。
    pub(crate) fn is_enter(&self) -> bool {
        self.key == "Enter"
    }

    /// 在输入框里也不会和打字、改字混在一起：配了 Ctrl 或 Alt，或者是 F1 这一排。
    pub(crate) fn safe_while_typing(&self) -> bool {
        let function_key = self
            .key
            .strip_prefix('F')
            .is_some_and(|number| number.parse::<u8>().is_ok());
        self.ctrl || self.alt || function_key
    }
}

impl fmt::Display for KeyCombo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (held, name) in [
            (self.ctrl, "Ctrl+"),
            (self.alt, "Alt+"),
            (self.shift, "Shift+"),
        ] {
            if held {
                f.write_str(name)?;
            }
        }
        f.write_str(&self.key)
    }
}
