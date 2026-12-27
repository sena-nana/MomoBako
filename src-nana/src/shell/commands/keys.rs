//! 一个按键组合：从键盘事件读出来、写成字、从字读回来。
//!
//! 写法固定是「Ctrl+Alt+Shift+键」，设置文件、快捷键页、菜单和命令面板都写同一串字。Command 当成 Ctrl。
//! 加号键就是等号键：`Ctrl+Shift+=`、小键盘的 `Ctrl++` 都算 `Ctrl+=`，所以加号只做分隔符。
//!
//! 写的是键，不是打出来的字：按着 Shift 或 Option 时系统给的是「!」「å」，记成 `Ctrl+Shift+1`、
//! `Alt+A`，换了键盘布局还认得。见 [`key_name`]。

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
/// 字母和数字以外会打出字的键：物理键名和不按修饰键时的字。
const SYMBOLS: [(&str, &str); 12] = [
    ("Minus", "-"),
    ("Equal", "="),
    ("BracketLeft", "["),
    ("BracketRight", "]"),
    ("Backslash", "\\"),
    ("Semicolon", ";"),
    ("Quote", "'"),
    ("Backquote", "`"),
    ("Comma", ","),
    ("Period", "."),
    ("Slash", "/"),
    ("Space", " "),
];
/// 不配 Ctrl 或 Alt 时留给移动选择的键。
const MOVES: [&str; 6] = ["Up", "Down", "Left", "Right", "Home", "End"];

/// 物理键上的字，按标准键盘算；不是打字的键时为 `None`。
fn physical_name(physical: &str) -> Option<&str> {
    physical
        .strip_prefix("Key")
        .filter(|letter| letter.len() == 1)
        .or_else(|| {
            let symbol = SYMBOLS.iter().find(|(name, _)| *name == physical);
            symbol.map(|(_, key)| *key)
        })
}

/// 按下的是哪个键，尽量不受修饰键和键盘布局影响：
///
/// 1. 主键盘的数字键一律写数字，按没按 Shift、法语布局要不要按 Shift 都一样。
/// 2. 打出拉丁字母的写那个字母，跟着用户的布局走。
/// 3. 没按 Shift 和 Alt 时打出来的符号就是这个键；加号总归等号键。
/// 4. 剩下的是修饰键改过的字、死键和别的文字，退回物理键；认不出物理键时照系统给的写。
fn key_name(input: &KeyInput) -> &str {
    let (physical, logical) = (input.physical.0.as_ref(), input.logical.0.as_ref());
    if let Some(digit) = physical.strip_prefix("Digit") {
        return digit;
    }
    let mut chars = logical.chars();
    let typed = chars.next().filter(|_| chars.next().is_none());
    let held = input.modifiers.shift || input.modifiers.alt;
    let settled = match typed {
        Some(typed) => typed.is_ascii_alphabetic() || typed == '+' || (typed.is_ascii() && !held),
        None => logical != "Dead",
    };
    if settled {
        logical
    } else {
        physical_name(physical).unwrap_or(logical)
    }
}

/// 字母、数字和 F1 这一排以外的键在 Windows 上的虚拟键码。
const VIRTUAL_KEYS: [(&str, u32); 24] = [
    ("Space", 0x20),
    ("PageUp", 0x21),
    ("PageDown", 0x22),
    ("End", 0x23),
    ("Home", 0x24),
    ("Left", 0x25),
    ("Up", 0x26),
    ("Right", 0x27),
    ("Down", 0x28),
    ("PrintScreen", 0x2c),
    ("Insert", 0x2d),
    ("Delete", 0x2e),
    ("Pause", 0x13),
    (";", 0xba),
    ("=", 0xbb),
    (",", 0xbc),
    ("-", 0xbd),
    (".", 0xbe),
    ("/", 0xbf),
    ("`", 0xc0),
    ("[", 0xdb),
    ("\\", 0xdc),
    ("]", 0xdd),
    ("'", 0xde),
];

/// 按着哪些修饰键。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) struct Held {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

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
        let (held, key) = (input.modifiers, key_name(input));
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

    /// 登记给系统时用的修饰键和虚拟键码。系统不认的键为 `None`。
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) fn system_key(&self) -> Option<(Held, u32)> {
        let mut chars = self.key.chars();
        let single = chars.next().filter(|_| chars.next().is_none());
        let function = self.key.strip_prefix('F').and_then(|number| {
            let number = number.parse::<u32>().ok()?;
            (1..=24).contains(&number).then_some(0x6f + number)
        });
        let named = VIRTUAL_KEYS.iter().find(|(name, _)| *name == self.key);
        let key = match single {
            Some(letter) if letter.is_ascii_uppercase() || letter.is_ascii_digit() => letter as u32,
            _ => named.map(|(_, code)| *code).or(function)?,
        };
        let held = Held {
            ctrl: self.ctrl,
            alt: self.alt,
            shift: self.shift,
        };
        Some((held, key))
    }

    /// 不能登记给系统的原因：别的软件里也会按到的键不能抢。
    pub(crate) fn global_refusal(&self) -> Option<String> {
        if self.system_key().is_none() {
            Some(format!("{self} 在别的软件里用不了，换一个"))
        } else if self.key != "PrintScreen" && !self.ctrl && !self.alt {
            Some(format!(
                "光按 {self} 会抢走别的软件的键，要配上 Ctrl 或 Alt"
            ))
        } else {
            None
        }
    }

    /// 是 Tab：留给焦点走动，不收成快捷键。
    pub(crate) fn is_tab(&self) -> bool {
        self.key == "Tab"
    }

    /// 是 Esc：先关开着的一层，只有默认就用它的命令能收成快捷键。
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
