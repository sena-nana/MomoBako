//! 从拖进来的网页片段和文字里认出图片和链接的地址。
//!
//! 片段来自任意网页，只当字符看：逐个找标签，读 `src`、`srcset`、`href` 几个属性，不建文档、不执行、不渲染，
//! 也不取里面的任何东西。认出来的只是候选，真正下载时按 `net` 的规矩再查。

use super::*;
use reqwest::Url;

/// 一段里最多认多少个地址，多的不要。
const MAX_ADDRESSES: usize = 200;
/// 只看这么长，网页再大也不多看。
const MAX_BYTES: usize = 4 * 1024 * 1024;

/// 从 HTML 片段里认。Windows 剪贴板格式开头写着的网页地址用来补全相对地址。
pub(crate) fn read_dropped_page(html: &str) -> DroppedPage {
    let mut end = html.len().min(MAX_BYTES);
    while !html.is_char_boundary(end) {
        end -= 1;
    }
    let html = &html[..end];
    let mut base = html
        .lines()
        .take_while(|line| !line.trim_start().starts_with('<'))
        .find_map(|line| line.trim().strip_prefix("SourceURL:"))
        .and_then(|url| Url::parse(url.trim()).ok());
    let mut page = DroppedPage {
        page_url: base.as_ref().map(Url::to_string),
        ..DroppedPage::default()
    };
    let mut rest = html;
    while let Some(at) = rest.find('<') {
        rest = &rest[at + 1..];
        if let Some(comment) = rest.strip_prefix("!--") {
            rest = comment.split_once("-->").map_or("", |(_, rest)| rest);
            continue;
        }
        let Some((name, attributes, after)) = read_tag(rest) else {
            continue;
        };
        rest = after;
        let value = |wanted: &str| {
            let found = attributes.iter().find(|(name, _)| name == wanted);
            found.map(|(_, value)| value.as_str())
        };
        match name.as_str() {
            // 里面是代码，不是标签。
            "script" | "style" => {
                let end = rest.to_ascii_lowercase().find(&format!("</{name}"));
                rest = end.map_or("", |end| &rest[end..]);
            }
            "base" => {
                base = value("href")
                    .and_then(|href| Url::parse(href).ok())
                    .or(base)
            }
            "img" | "source" => {
                let best = value("srcset").and_then(largest).or(value("src"));
                push(&mut page.images, base.as_ref(), best);
                page.title = page.title.take().or_else(|| {
                    let alt = value("alt").map(str::trim).filter(|alt| !alt.is_empty());
                    alt.map(str::to_string)
                });
            }
            "a" => push(&mut page.links, base.as_ref(), value("href")),
            _ => {}
        }
    }
    page
}

/// 从文字里认：一行一个网址，按扩展名分成图片和链接。`text/uri-list` 里 `#` 开头的是注释。
pub(crate) fn read_dropped_text(text: &str) -> DroppedPage {
    let mut page = DroppedPage::default();
    for line in text.lines().map(str::trim).take(MAX_ADDRESSES) {
        if line.contains(char::is_whitespace) || !net::is_web_address(line) {
            continue;
        }
        let name = naming::name_from_url(line).unwrap_or_default();
        let extension = Path::new(&name)
            .extension()
            .map(|extension| extension.to_string_lossy().to_lowercase());
        let is_image = extension.is_some_and(|extension| {
            preview_media_type_for_extension(&extension).starts_with("image/")
        });
        let list = match is_image {
            true => &mut page.images,
            false => &mut page.links,
        };
        push(list, None, Some(line));
    }
    page
}

type Attributes = Vec<(String, String)>;

/// 读一个开始标签：名字、属性、后面剩下的。结束标签和不成样子的交回空的。
fn read_tag(text: &str) -> Option<(String, Attributes, &str)> {
    let end = text.find(|ch: char| !ch.is_ascii_alphanumeric())?;
    let name = text[..end].to_ascii_lowercase();
    if name.is_empty() {
        return None;
    }
    let mut rest = &text[end..];
    let mut attributes = Vec::new();
    loop {
        rest = rest.trim_start_matches(|ch: char| ch.is_whitespace() || ch == '/');
        if let Some(after) = rest.strip_prefix('>') {
            return Some((name, attributes, after));
        }
        let end = rest.find(|ch: char| ch.is_whitespace() || matches!(ch, '=' | '>' | '/'))?;
        // `=` 打头的不是名字，跳过它，免得原地打转。
        let key = rest[..end].to_ascii_lowercase();
        rest = rest[end..].trim_start();
        let Some(after) = rest.strip_prefix('=') else {
            attributes.push((key, String::new()));
            continue;
        };
        let after = after.trim_start();
        let (value, after) = match after.chars().next()? {
            quote @ ('"' | '\'') => after[1..].split_once(quote)?,
            _ => {
                let end = after.find(|ch: char| ch.is_whitespace() || ch == '>')?;
                after.split_at(end)
            }
        };
        attributes.push((key, decode_entities(value)));
        rest = after;
    }
}

/// 网址里会出现的几种转义。
fn decode_entities(value: &str) -> String {
    let mut output = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(at) = rest.find('&') {
        output.push_str(&rest[..at]);
        rest = &rest[at..];
        let entity = rest.find(';').filter(|end| *end <= 10);
        let decoded = entity.and_then(|end| {
            let known = match &rest[1..end] {
                "amp" => '&',
                "quot" => '"',
                "apos" => '\'',
                "lt" => '<',
                "gt" => '>',
                code => {
                    let code = code.strip_prefix('#')?;
                    let code = match code.strip_prefix(['x', 'X']) {
                        Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                        None => code.parse().ok()?,
                    };
                    char::from_u32(code)?
                }
            };
            Some((known, end))
        });
        match decoded {
            Some((known, end)) => {
                output.push(known);
                rest = &rest[end + 1..];
            }
            None => {
                output.push('&');
                rest = &rest[1..];
            }
        }
    }
    output.push_str(rest);
    output
}

/// `srcset` 里最大的那张。
fn largest(srcset: &str) -> Option<&str> {
    let mut best: Option<(&str, f64)> = None;
    for candidate in srcset.split(", ").map(str::trim) {
        let mut parts = candidate.split_whitespace();
        let Some(url) = parts.next().map(|url| url.trim_end_matches(',')) else {
            continue;
        };
        let size = parts
            .next()
            .and_then(|size| size.trim_end_matches(['w', 'x', ',']).parse().ok())
            .unwrap_or(1.0);
        if !url.is_empty() && best.is_none_or(|(_, known)| size > known) {
            best = Some((url, size));
        }
    }
    best.map(|(url, _)| url)
}

/// 补全以后是网址的才要，一样的只要一次。
fn push(list: &mut Vec<String>, base: Option<&Url>, value: Option<&str>) {
    let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) else {
        return;
    };
    let url = match base {
        Some(base) => base.join(value),
        None => Url::parse(value),
    };
    let Some(url) = url
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https"))
    else {
        return;
    };
    let url = url.to_string();
    if list.len() < MAX_ADDRESSES && !list.contains(&url) {
        list.push(url);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dropped_fragment_gives_only_addresses() {
        let html = concat!(
            "Version:0.9\r\nSourceURL:https://site.test/gallery/1\r\n<html><body>",
            "<!-- <img src='https://no.test/comment.png'> -->",
            "<script>document.write('<img src=\"https://no.test/script.png\">')</script>",
            "<a href='/work/2?a=1&amp;b=2'><IMG alt=' 夏天 ' onerror=\"steal()\" ",
            "src=small.jpg srcset='mid.jpg 640w, big.jpg 1280w'></a>",
            "<img src=\"data:image/png;base64,AAAA\"><a href='javascript:alert(1)'>x</a>",
            "<img src='file:///etc/passwd'><a href=\"https://site.test/work/2?a=1&#38;b=2\">y</a>",
        );
        assert_eq!(
            read_dropped_page(html),
            DroppedPage {
                images: vec!["https://site.test/gallery/big.jpg".into()],
                links: vec!["https://site.test/work/2?a=1&b=2".into()],
                title: Some("夏天".into()),
                page_url: Some("https://site.test/gallery/1".into()),
            }
        );
    }

    #[test]
    fn broken_fragments_do_not_hang_or_panic() {
        for html in [
            "<",
            "<a",
            "<a href",
            "<a href=",
            "<a href='x",
            "<a =x>",
            "<a ==>",
            "<img / / src",
            "&",
            "<a href='&#xffffffff;&#99999999;&猫;'>",
            "<script>",
            "<!--",
            "<猫 猫='猫'>",
        ] {
            assert_eq!(
                read_dropped_page(html).images,
                Vec::<String>::new(),
                "{html}"
            );
        }
    }

    #[test]
    fn text_is_sorted_into_pictures_and_links() {
        let page = read_dropped_text(
            "# 说明\r\nhttps://a.test/x.PNG?w=1\r\nhttps://a.test/page\r\n随便一句 https://a.test/b.png\nfile:///c.png",
        );
        assert_eq!(page.images, ["https://a.test/x.PNG?w=1"]);
        assert_eq!(page.links, ["https://a.test/page"]);
    }
}
