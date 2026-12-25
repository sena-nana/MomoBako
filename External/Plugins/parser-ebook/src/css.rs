//! 书里样式表的一小部分：哪些标签和类是粗体、斜体、居中，哪些不显示，正文用哪个自带的字体。
//!
//! 很多书把标题和着重写成带类名的段落，只看标签会丢掉这些。别的样式由宿主统一定，都不认。选择器只认标签、类和
//! `标签.类`，带空格、大于号这些组合的整条跳过。

use std::collections::HashMap;

use crate::text::Align;

/// 样式表最多读这么多字节。
pub const MAX_BYTES: usize = 2 * 1024 * 1024;

/// 一条规则改了什么，没写的不动。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rule {
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub align: Option<Align>,
    pub hidden: Option<bool>,
    family: Option<String>,
}

/// 书里所有样式表合在一起。
#[derive(Debug, Default)]
pub struct Sheet {
    /// 选择器到规则：`p`、`.title`、`p.title`。
    rules: HashMap<String, Rule>,
    /// 自带字体：名字到文件，正常体排在前面。
    faces: Vec<(String, String)>,
}

impl Sheet {
    /// 读一张样式表。`locate` 把里面写的相对路径换成包里的路径。
    pub fn read(&mut self, text: &str, locate: &dyn Fn(&str) -> Option<String>) {
        let text = without_comments(&text[..floor(text, MAX_BYTES)]);
        let mut rest = text.as_str();
        while let Some((selector, after)) = rest.split_once('{') {
            let selector = selector.rsplit([';', '}']).next().unwrap_or("").trim();
            // `@media` 里面还有一层：是给屏幕看的就进去接着读里面的规则，给打印和 Kindle 旧机器的整块跳过。
            if selector.starts_with('@') && !selector.eq_ignore_ascii_case("@font-face") {
                rest = match for_screen(selector) {
                    true => after,
                    false => after_block(after),
                };
                continue;
            }
            let (body, after) = after.split_once('}').unwrap_or((after, ""));
            rest = after;
            if selector.starts_with('@') {
                self.face(body, locate);
                continue;
            }
            let rule = rule(body);
            if rule == Rule::default() {
                continue;
            }
            for selector in selector.split(',').map(str::trim) {
                let simple = !selector.is_empty()
                    && !selector.contains([' ', '>', '+', '~', '#', ':', '[', '*']);
                if simple {
                    let selector = match selector.split_once('.') {
                        Some((tag, class)) => format!("{}.{class}", tag.to_ascii_lowercase()),
                        None => selector.to_ascii_lowercase(),
                    };
                    self.rules.entry(selector).or_default().over(&rule);
                }
            }
        }
    }

    fn face(&mut self, body: &str, locate: &dyn Fn(&str) -> Option<String>) {
        let mut face = (None, None, true);
        for (name, value) in declarations(body) {
            match name.as_str() {
                "font-family" => face.0 = Some(unquoted(value)),
                "font-weight" => face.2 &= !is_bold(value).unwrap_or(false),
                "font-style" => face.2 &= value.starts_with("normal"),
                "src" => {
                    let url = value
                        .split_once("url(")
                        .and_then(|(_, rest)| rest.split_once(')'));
                    face.1 = url.and_then(|(url, _)| locate(&unquoted(url)));
                }
                _ => {}
            }
        }
        if let (Some(family), Some(file), true) = face {
            self.faces.push((family, file));
        }
    }

    /// 一个标签带着这些类时的样式，标签在先、类在后，后写的盖过先写的。
    pub fn of(&self, tag: &str, classes: &str) -> Rule {
        let mut rule = Rule::default();
        let mut add = |selector: &str| {
            if let Some(found) = self.rules.get(selector) {
                rule.over(found);
            }
        };
        add(tag);
        for class in classes.split_whitespace() {
            add(&format!(".{class}"));
            add(&format!("{tag}.{class}"));
        }
        rule
    }

    /// 写在标签上的样式。
    pub fn inline(text: &str) -> Rule {
        rule(text)
    }

    /// 正文用的自带字体的文件：先看 `body`、`p` 指名的，都没指名而只带了一种时就是它。
    pub fn body_font(&self) -> Option<&str> {
        let named = ["body", "p", "html"]
            .iter()
            .filter_map(|tag| self.rules.get(*tag)?.family.as_ref());
        let families = named.flat_map(|list| list.split(',')).map(unquoted);
        let find = |family: String| {
            let mut faces = self.faces.iter();
            faces.find(|(name, _)| name.eq_ignore_ascii_case(&family))
        };
        let found = families
            .into_iter()
            .find_map(find)
            .or(match &self.faces[..] {
                [only] => Some(only),
                _ => None,
            });
        found.map(|(_, file)| file.as_str())
    }
}

impl Rule {
    pub fn over(&mut self, other: &Rule) {
        self.bold = other.bold.or(self.bold);
        self.italic = other.italic.or(self.italic);
        self.align = other.align.or(self.align);
        self.hidden = other.hidden.or(self.hidden);
        if other.family.is_some() {
            self.family.clone_from(&other.family);
        }
    }
}

fn rule(body: &str) -> Rule {
    let mut rule = Rule::default();
    for (name, value) in declarations(body) {
        match name.as_str() {
            "font-weight" => rule.bold = is_bold(value),
            "font-style" => rule.italic = Some(!value.starts_with("normal")),
            "text-align" => {
                rule.align = match value.split_whitespace().next().unwrap_or("") {
                    "center" => Some(Align::Center),
                    "right" | "end" => Some(Align::End),
                    _ => Some(Align::Start),
                }
            }
            "display" => rule.hidden = Some(value.starts_with("none")),
            "font-family" => rule.family = Some(value.to_string()),
            _ => {}
        }
    }
    rule
}

/// `@media` 的条件里有没有一条说的是屏幕。别的 `@` 块都算。
fn for_screen(selector: &str) -> bool {
    let selector = selector.to_ascii_lowercase();
    let Some(queries) = selector.strip_prefix("@media") else {
        return true;
    };
    queries.split(',').any(|query| {
        let mut words = query.split_whitespace().peekable();
        let negated = words.next_if_eq(&"not").is_some();
        let kind = words.find(|word| *word != "only").unwrap_or("all");
        let other = matches!(kind, "print" | "speech") || kind.starts_with("amzn-");
        other == negated
    })
}

/// 跳过一整块，`text` 从左花括号后面开始。
fn after_block(text: &str) -> &str {
    let mut depth = 1;
    for (at, byte) in text.bytes().enumerate() {
        match byte {
            b'{' => depth += 1,
            b'}' => depth -= 1,
            _ => {}
        }
        if depth == 0 {
            return &text[at + 1..];
        }
    }
    ""
}

fn declarations(body: &str) -> impl Iterator<Item = (String, &str)> {
    body.split(';').filter_map(|line| {
        let (name, value) = line.split_once(':')?;
        Some((name.trim().to_ascii_lowercase(), value.trim()))
    })
}

fn is_bold(value: &str) -> Option<bool> {
    let value = value.split_whitespace().next()?;
    match value.parse::<u32>() {
        Ok(weight) => Some(weight >= 600),
        Err(_) => match value.to_ascii_lowercase().as_str() {
            "bold" | "bolder" => Some(true),
            "normal" | "lighter" => Some(false),
            _ => None,
        },
    }
}

fn unquoted(text: &str) -> String {
    text.trim().trim_matches(['"', '\'']).trim().to_string()
}

fn without_comments(text: &str) -> String {
    let mut kept = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, after)) = rest.split_once("/*") {
        kept.push_str(before);
        rest = after.split_once("*/").map_or("", |(_, after)| after);
    }
    kept + rest
}

/// 不超过 `at` 的最近一个字的边界。
fn floor(text: &str, at: usize) -> usize {
    (0..=at.min(text.len()))
        .rev()
        .find(|at| text.is_char_boundary(*at))
        .unwrap_or(0)
}
