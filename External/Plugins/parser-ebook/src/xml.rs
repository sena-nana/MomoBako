//! 读 XML：认编码，挡住有意撑爆内存或栈的文件，再交给解析库。

use roxmltree::{Document, Node};

/// 标签最多套这么多层。解析库逐层递归，套得太深会用光栈。
const MAX_DEPTH: usize = 200;
/// 一个标签连同属性最长这么多字节。解析库查重名属性要两两比较，属性多到几十万个会卡住很多分钟。
const MAX_TAG_BYTES: usize = 64 * 1024;

/// 按文件头和 XML 声明认编码，都没写时当 UTF-8。
pub fn decode(bytes: &[u8]) -> String {
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(200)]);
    let declared = head
        .split_once("encoding=")
        .and_then(|(_, rest)| rest.get(1..)?.split(['"', '\'']).next().map(str::to_string));
    let encoding = declared
        .and_then(|name| encoding_rs::Encoding::for_label(name.as_bytes()))
        .unwrap_or(encoding_rs::UTF_8);
    // 有 BOM 时以它为准，顺便去掉。
    encoding.decode(bytes).0.into_owned()
}

/// 交给解析库以前先收拾一遍。
///
/// 旧书带的 DOCTYPE 删掉。里面自带实体定义的删不干净，解析库不认 DOCTYPE，会报错，所以实体展开不了。
/// 再从头扫一遍标签数层数：注释、CDATA 和处理指令里的不算，属性值里可以有 `>`。
pub fn checked(text: &str) -> Result<String, String> {
    let mut text = text.to_string();
    if let Some(start) = text.find("<!DOCTYPE") {
        if let Some(length) = text[start..].find('>') {
            text.replace_range(start..=start + length, "");
        }
    }
    let mut depth = 0_usize;
    let mut rest = text.as_str();
    while let Some(start) = rest.find('<') {
        rest = &rest[start..];
        let skipped = [("<!--", "-->"), ("<![CDATA[", "]]>"), ("<?", "?>")]
            .into_iter()
            .find(|(open, _)| rest.starts_with(open));
        if let Some((open, close)) = skipped {
            let Some(end) = rest[open.len()..].find(close) else {
                break;
            };
            rest = &rest[open.len() + end + close.len()..];
            continue;
        }
        let mut quote = None;
        let end = rest.bytes().position(|byte| match quote {
            Some(open) => {
                if byte == open {
                    quote = None;
                }
                false
            }
            None => {
                if matches!(byte, b'"' | b'\'') {
                    quote = Some(byte);
                }
                byte == b'>'
            }
        });
        let Some(end) = end else {
            break;
        };
        if end > MAX_TAG_BYTES {
            return Err("XML 里有特别长的标签".into());
        }
        if rest.starts_with("</") {
            depth = depth.saturating_sub(1);
        } else if !rest[..end].ends_with('/') {
            depth += 1;
        }
        if depth > MAX_DEPTH {
            return Err("XML 套得太深".into());
        }
        rest = &rest[end + 1..];
    }
    Ok(text)
}

pub fn parse(text: &str) -> Result<Document<'_>, String> {
    Document::parse(text).map_err(|error| format!("XML 有错（{error}）"))
}

pub fn text_of(node: &Node) -> String {
    let text = node
        .descendants()
        .filter_map(|node| node.is_text().then(|| node.text()).flatten());
    let text = text.collect::<String>();
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 套得太深和自带实体的都报错；带普通 DOCTYPE 的照常读。
    #[test]
    fn hostile_xml_is_refused_before_parsing() {
        let read = |text: &str| checked(text).and_then(|text| parse(&text).map(|_| ()));
        assert!(read(&"<a>".repeat(500_000)).is_err());
        let deep = format!("{}{}", "<a b='/>'>".repeat(300), "</a>".repeat(300));
        assert!(read(&deep).is_err_and(|error| error.contains("太深")));
        let hidden = format!("<r><!-- {} -->{}</r>", "</a>".repeat(300), &deep);
        assert!(read(&hidden).is_err_and(|error| error.contains("太深")));
        assert!(read("<!DOCTYPE a [<!ENTITY e \"x\">]><a>&e;</a>").is_err());
        assert!(read("<!DOCTYPE a [<!ELEMENT a \"<!--\">]><a/>").is_err());
        assert!(read("<!DOCTYPE package PUBLIC \"x\" \"y\"><package/>").is_ok());
        let attributes = (0..50_000)
            .map(|at| format!(" a{at}=\"\""))
            .collect::<String>();
        assert!(read(&format!("<r{attributes}/>")).is_err_and(|error| error.contains("特别长")));
        let flat = format!("<r>{}</r>", "<a/><b>1</b>".repeat(1000));
        assert!(read(&flat).is_ok());
    }
}
