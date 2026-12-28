//! 一段怎么排：字体大小、缩进、对齐和上下留的空。
//!
//! 正文两端对齐，中文段首空两格；标题加粗放大，占整数行，下面的正文还落在原来的行上。

use std::sync::Arc;

use nana_ui::nana_text::font::LanguageTag;
use nana_ui::nana_text::{RubySpan, TextConstraints, TextSource, TextSpan, TextStyle};
use nana_ui_core::{
    LineHeightSpec, TextAlignSpec, TextAutospaceSpec, TextSpacingTrimSpec, TextWeight,
    TextWrapBreak,
};

use super::engine::{MONO, family};
use super::{Contents, Setting};
use crate::backend::services::mutsuki_host::{BlockAlign, BlockKind, TextBlock};
use crate::theme_map::page_weight;

/// 小字是正文的几成。
const SMALL: f32 = 0.8;

/// 排好样子、还没断行的一段。
pub(super) struct Composed {
    pub source: TextSource,
    pub style: TextStyle,
    pub constraints: TextConstraints,
    /// 段首补的空格占几个字节，换算第几个字时去掉。
    pub indent: usize,
    /// 离正文左边多远。
    pub left: f32,
    pub heading: Option<u8>,
}

/// 有东西可画。
pub(super) fn shows(block: &TextBlock) -> bool {
    match block.kind {
        BlockKind::Image => picture_size(block).is_some(),
        BlockKind::Rule => true,
        _ => block.spans.iter().any(|span| !span.text.trim().is_empty()),
    }
}

pub(super) fn picture_size(block: &TextBlock) -> Option<(f32, f32)> {
    let picture = block.picture.as_ref()?;
    (picture.width > 0 && picture.height > 0)
        .then_some((picture.width as f32, picture.height as f32))
}

/// 标题比正文大多少。
fn heading_size(size: f32, level: u8) -> f32 {
    match level {
        0..=2 => size + 8.0,
        3 => size + 4.0,
        _ => size + 1.0,
    }
}

pub(super) fn compose(
    contents: &Contents,
    block: &TextBlock,
    setting: &Setting,
    width: f32,
) -> Composed {
    let heading = (block.kind == BlockKind::Heading).then_some(block.level);
    let pre = block.kind == BlockKind::Pre;
    let (size, line) = match heading {
        Some(level) => {
            let size = heading_size(setting.size, level);
            (size, (size * 1.5).round())
        }
        None if pre => {
            let size = (setting.size * 0.875).round();
            (size, (size * 1.6).round())
        }
        None => (setting.size, setting.leading.line(setting.size)),
    };
    let language = if contents.cjk {
        // 中文书上写着英文的不少，那样会挑错字形。
        let written = contents.language.as_deref().filter(|tag| {
            let tag = tag.to_ascii_lowercase();
            tag.starts_with("zh") || tag.starts_with("ja")
        });
        LanguageTag::new(written.unwrap_or("zh-hans"))
    } else {
        contents.language.as_deref().and_then(LanguageTag::new)
    };
    let mut style = TextStyle {
        font_family: Some(if pre {
            Arc::from(MONO)
        } else {
            family(contents, setting.face)
        }),
        font_size_px: size,
        line_height: Some(LineHeightSpec::Absolute(line)),
        language,
        ..TextStyle::default()
    };
    let weight = match heading {
        Some(_) => TextWeight::Bold,
        None => TextWeight::Regular,
    };
    page_weight(&mut style, weight);
    let inset = match block.kind {
        BlockKind::Quote => setting.size * 2.0,
        BlockKind::Item => setting.size * f32::from(block.level.clamp(1, 4)),
        _ => 0.0,
    };
    let flush = matches!(block.kind, BlockKind::Paragraph | BlockKind::Quote)
        && block.align == BlockAlign::Start;
    let first = block.spans.first().map_or("", |span| span.text.as_str());
    let indent = match () {
        _ if !flush || first.starts_with('\u{3000}') => "",
        _ if contents.cjk => "\u{3000}\u{3000}",
        _ => "\u{2003}",
    };
    let (text, spans, rubies) = spans(block, indent, &style);
    let mut source = TextSource::new(text.as_str());
    source.set_spans(spans);
    source.set_rubies(rubies);
    let right = if block.kind == BlockKind::Quote {
        inset
    } else {
        0.0
    };
    let constraints = TextConstraints {
        max_width_px: Some((width - inset - right).max(size)),
        wrap: Some(if pre {
            TextWrapBreak::Glyph
        } else {
            TextWrapBreak::WordOrGlyph
        }),
        preserve_lines: true,
        align: match block.align {
            BlockAlign::Center => TextAlignSpec::Center,
            BlockAlign::End => TextAlignSpec::End,
            BlockAlign::Start if pre || heading.is_some() => TextAlignSpec::Start,
            BlockAlign::Start => TextAlignSpec::Justify,
        },
        spacing_trim: if contents.cjk {
            TextSpacingTrimSpec::Normal
        } else {
            TextSpacingTrimSpec::SpaceAll
        },
        autospace: if contents.cjk && !pre {
            TextAutospaceSpec::Normal
        } else {
            TextAutospaceSpec::NoAutospace
        },
        ..TextConstraints::default()
    };
    Composed {
        source,
        style,
        constraints,
        indent: indent.len(),
        left: inset,
        heading,
    }
}

/// 一段的全部字，和里面加粗、倾斜、变小、注音的几截。
fn spans(
    block: &TextBlock,
    indent: &str,
    base: &TextStyle,
) -> (String, Vec<TextSpan>, Vec<RubySpan>) {
    let mut text = indent.to_string();
    let (mut spans, mut rubies) = (Vec::new(), Vec::new());
    for span in &block.spans {
        let start = text.len();
        text.push_str(&span.text);
        let range = start..text.len();
        if range.is_empty() {
            continue;
        }
        if span.bold || span.italic || span.small {
            let mut style = base.clone();
            if span.bold {
                page_weight(&mut style, TextWeight::Bold);
            }
            style.italic = span.italic;
            if span.small {
                style.font_size_px = (base.font_size_px * SMALL).round();
            }
            spans.push(TextSpan {
                range: range.clone(),
                style,
                composition: None,
            });
        }
        if let Some(ruby) = span.ruby.as_deref().filter(|ruby| !ruby.is_empty()) {
            rubies.push(RubySpan {
                range,
                text: Arc::from(ruby),
            });
        }
    }
    (text, spans, rubies)
}
