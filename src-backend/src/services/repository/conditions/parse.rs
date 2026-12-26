//! 搜索框里打的字变成条件树。
//!
//! 空格隔开的词都要有；`-` 开头的不能有；引号里的连空格一起找；`OR` 或 `|` 两边有一个就行，
//! 圆括号可以分组。`红 OR 橙 海报` 是「红或橙，并且海报」，和常见的搜索一样 `OR` 结合得更紧。

use super::*;

#[derive(Clone, Debug, PartialEq)]
enum Token {
    Word(String),
    Not,
    Or,
    Open,
    Close,
}

/// 解析搜索框的文字，怎么打都有结果：多出来的符号和没写完的括号照常略过。
pub fn parse_query(text: &str) -> Condition {
    let tokens = tokenize(text);
    let mut items = Vec::new();
    let mut at = 0;
    while at < tokens.len() {
        items.extend(parse_group(&tokens, &mut at));
        // 停在多出来的右括号上，跳过它。
        at += 1;
    }
    Condition::all(items)
}

/// 一直读到右括号或末尾。返回要同时满足的条件。
fn parse_group(tokens: &[Token], at: &mut usize) -> Vec<Condition> {
    let mut items = Vec::<Condition>::new();
    let mut joining = false;
    while let Some(token) = tokens.get(*at) {
        if *token == Token::Close {
            break;
        }
        if *token == Token::Or {
            joining = !items.is_empty();
            *at += 1;
            continue;
        }
        let Some(item) = parse_item(tokens, at) else {
            continue;
        };
        match items.pop() {
            Some(last) if joining => items.push(either(last, item)),
            last => items.extend(last.into_iter().chain([item])),
        }
        joining = false;
    }
    items
}

fn parse_item(tokens: &[Token], at: &mut usize) -> Option<Condition> {
    let token = tokens.get(*at)?;
    *at += 1;
    match token {
        Token::Word(word) => Some(Condition::field("asset.text", "contains", word.as_str())),
        Token::Not => {
            if matches!(tokens.get(*at), None | Some(Token::Or | Token::Close)) {
                return None;
            }
            parse_item(tokens, at).map(|item| Condition::none([item]))
        }
        Token::Open => {
            let mut items = parse_group(tokens, at);
            *at += 1;
            match items.len() {
                0 => None,
                1 => items.pop(),
                _ => Some(Condition::all(items)),
            }
        }
        Token::Or | Token::Close => None,
    }
}

fn either(left: Condition, right: Condition) -> Condition {
    match left {
        Condition::Any(AnyOf { mut any }) => {
            any.push(right);
            Condition::any(any)
        }
        left => Condition::any([left, right]),
    }
}

fn tokenize(text: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(first) = chars.next() {
        match first {
            '(' | '（' => tokens.push(Token::Open),
            ')' | '）' => tokens.push(Token::Close),
            '|' => tokens.push(Token::Or),
            '-' if chars.peek().is_some_and(|next| !next.is_whitespace()) => {
                tokens.push(Token::Not)
            }
            '"' | '“' | '”' => {
                let quoted = chars
                    .by_ref()
                    .take_while(|next| !matches!(next, '"' | '“' | '”'))
                    .collect::<String>();
                push_word(&mut tokens, quoted.trim());
            }
            first if first.is_whitespace() => {}
            first => {
                let mut word = first.to_string();
                while let Some(next) = chars.next_if(|next| {
                    !next.is_whitespace()
                        && !matches!(next, '(' | ')' | '（' | '）' | '"' | '“' | '”' | '|')
                }) {
                    word.push(next);
                }
                if word == "OR" {
                    tokens.push(Token::Or);
                } else {
                    push_word(&mut tokens, &word);
                }
            }
        }
    }
    tokens
}

fn push_word(tokens: &mut Vec<Token>, word: &str) {
    if !word.is_empty() {
        tokens.push(Token::Word(word.to_string()));
    }
}
