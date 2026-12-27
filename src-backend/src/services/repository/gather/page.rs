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
/// 最多读多少个标签。
const MAX_TAGS: usize = 20_000;
/// 比这还长的不是正经地址。
const MAX_ADDRESS_BYTES: usize = 8 * 1024;

/// 从 HTML 片段里认。
pub(crate) fn read_dropped_page(html: &str) -> DroppedPage {
    read_page(html, cfg!(windows))
}

/// Windows 剪贴板格式的头（以 `Version:` 开头）里写着网页的地址，用来补全相对地址。别的系统没有这个头，
/// 那里写着的是网页自己的话，不能信。
fn read_page(html: &str, on_windows: bool) -> DroppedPage {
    let mut end = html.len().min(MAX_BYTES);
    while !html.is_char_boundary(end) {
        end -= 1;
    }
    let html = &html[..end];
    let mut base = html
        .lines()
        .take_while(|_| on_windows && html.starts_with("Version:"))
        .take_while(|line| !line.trim_start().starts_with('<'))
        .find_map(|line| line.trim().strip_prefix("SourceURL:"))
        .filter(|url| url.len() <= MAX_ADDRESS_BYTES)
        .and_then(|url| Url::parse(url.trim()).ok());
    let mut page = DroppedPage {
        page_url: base.as_ref().map(Url::to_string),
        ..DroppedPage::default()
    };
    // 正在一个 `<picture>` 里时，目前最大的那张和它多大。
    let mut picture: Option<Option<Weighed>> = None;
    let mut rest = html;
    for _ in 0..MAX_TAGS {
        let Some((name, attributes, after)) = next_tag(rest) else {
            break;
        };
        rest = after;
        let value = |wanted: &str| {
            let found = attributes.iter().find(|(name, _)| name == wanted);
            found.map(|(_, value)| value.as_str())
        };
        match name.as_str() {
            // 里面是代码，不是标签。
            "script" | "style" => rest = after_code(rest, &name),
            "base" => {
                base = value("href")
                    .filter(|href| href.len() <= MAX_ADDRESS_BYTES)
                    .and_then(|href| Url::parse(href).ok())
                    .or(base)
            }
            "picture" => {
                // 上一个没有闭合，它的那张也要。
                let best = picture.replace(None).flatten();
                let best = best.as_ref().map(|(url, _)| url.as_str());
                push(&mut page.images, base.as_ref(), best);
            }
            "/picture" => {
                let best = picture.take().flatten();
                let best = best.as_ref().map(|(url, _)| url.as_str());
                push(&mut page.images, base.as_ref(), best);
            }
            "img" | "source" => {
                let best = value("srcset")
                    .and_then(largest)
                    .or(value("src").map(|url| (url, 1.0)));
                let title = value("alt").map(str::trim).filter(|alt| !alt.is_empty());
                page.title = page.title.take().or(title.map(str::to_string));
                match (&mut picture, best) {
                    // 几种格式、几种大小是同一张图，只要一张；一样大时要 `img`，它的格式最通用。
                    (Some(known), Some((url, size))) => {
                        let bigger = known.as_ref().is_none_or(|(_, known)| {
                            size > *known || (size == *known && name == "img")
                        });
                        if bigger {
                            *known = Some((url.to_string(), size));
                        }
                    }
                    (Some(_), None) => {}
                    (None, best) => {
                        push(&mut page.images, base.as_ref(), best.map(|(url, _)| url));
                    }
                }
            }
            "a" => push(&mut page.links, base.as_ref(), value("href")),
            _ => {}
        }
    }
    // 拖出来的一段可能到不了 `</picture>`。
    let best = picture.flatten();
    push(
        &mut page.images,
        base.as_ref(),
        best.as_ref().map(|(url, _)| url.as_str()),
    );
    page
}

/// 一张图的地址和 `srcset` 里说的大小。
type Weighed = (String, f64);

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

type Tag<'t> = (String, Attributes, &'t str);

/// 往后找下一个标签：名字（结束标签带着 `/`）、属性、后面剩下的。
///
/// 每个字只看一遍：注释、标签没有闭合就到头了，后面的都不看，不退回去从头再找。
fn next_tag(text: &str) -> Option<Tag<'_>> {
    let mut rest = text;
    loop {
        rest = &rest[rest.find('<')? + 1..];
        if let Some(comment) = rest.strip_prefix("!--") {
            rest = comment.split_once("-->")?.1;
        } else if rest.starts_with(|ch: char| ch.is_ascii_alphabetic()) {
            return read_tag(rest);
        } else if let Some(name) = rest.strip_prefix('/') {
            let end = name.find('>')?;
            let known = name[..end].trim().eq_ignore_ascii_case("picture");
            rest = &name[end..];
            if known {
                return Some(("/picture".to_string(), Vec::new(), rest));
            }
        }
    }
}

/// `<script>`、`<style>` 后面那段代码结束的地方，大小写都认。没有结束就到头。
fn after_code<'t>(text: &'t str, name: &str) -> &'t str {
    let mut rest = text;
    while let Some(at) = rest.find("</") {
        rest = &rest[at..];
        let closing = rest.get(2..2 + name.len());
        if closing.is_some_and(|closing| closing.eq_ignore_ascii_case(name)) {
            return rest;
        }
        rest = &rest[2..];
    }
    ""
}

/// 读一个开始标签。没有闭合的是空的。
fn read_tag(text: &str) -> Option<Tag<'_>> {
    let end = text.find(|ch: char| ch.is_whitespace() || matches!(ch, '/' | '>'))?;
    let name = text[..end].to_ascii_lowercase();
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
        let near = rest.bytes().take(11);
        let entity = near.into_iter().position(|byte| byte == b';');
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

/// `srcset` 里最大的那张，和它多大。
fn largest(srcset: &str) -> Option<(&str, f64)> {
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
    best
}

/// 补全以后是网址的才要，一样的只要一次。
fn push(list: &mut Vec<String>, base: Option<&Url>, value: Option<&str>) {
    let value = value.map(str::trim);
    let Some(value) = value.filter(|value| !value.is_empty() && value.len() <= MAX_ADDRESS_BYTES)
    else {
        return;
    };
    if list.len() >= MAX_ADDRESSES {
        return;
    }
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
    if !list.contains(&url) {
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
            read_page(html, true),
            DroppedPage {
                images: vec!["https://site.test/gallery/big.jpg".into()],
                links: vec!["https://site.test/work/2?a=1&b=2".into()],
                title: Some("夏天".into()),
                page_url: Some("https://site.test/gallery/1".into()),
            }
        );
    }

    /// 不是 Windows 剪贴板给的头，网页自己写的地址不算。
    #[test]
    fn only_the_windows_header_names_the_page() {
        let header = "Version:0.9\r\nSourceURL:https://site.test/1\r\n<img src=a.png>";
        let bare = "SourceURL:https://site.test/1\r\n<img src=a.png>";
        for (html, on_windows, known) in [
            (header, true, true),
            (header, false, false),
            (bare, true, false),
        ] {
            let page = read_page(html, on_windows);
            assert_eq!(page.page_url.is_some(), known, "{html}");
            assert_eq!(page.images.len(), usize::from(known), "{html}");
        }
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
            assert_eq!(read_page(html, true).images, Vec::<String>::new(), "{html}");
        }
    }

    /// 一张图的几种格式只收一张，一样大时要 `img` 的那张。
    #[test]
    fn a_picture_gives_one_address() {
        let html = concat!(
            "<picture><source srcset='https://a.test/a.avif'><source srcset='https://a.test/a.webp'>",
            "<img src='https://a.test/a.jpg'></PICTURE><img src='https://a.test/b.jpg'>",
            "<picture><source srcset='https://a.test/s.webp 320w, https://a.test/l.webp 1280w'>",
            "<img src='https://a.test/s.jpg'>",
        );
        assert_eq!(
            read_page(html, true).images,
            [
                "https://a.test/a.jpg",
                "https://a.test/b.jpg",
                "https://a.test/l.webp"
            ]
        );
    }

    #[test]
    fn custom_tags_and_unclosed_pictures_are_told_apart() {
        let html = concat!(
            "<picture-frame src='https://a.test/x.jpg'></picture-frame>",
            "<a-b href='https://a.test/x'></a-b><img-zoom src='https://a.test/x.jpg'>",
            "<picture><source srcset='https://a.test/a.webp'>",
            "<picture><img src='https://a.test/b.jpg'>",
        );
        let page = read_page(html, true);
        assert_eq!(
            page.images,
            ["https://a.test/a.webp", "https://a.test/b.jpg"]
        );
        assert!(page.links.is_empty());
    }

    /// 写来拖垮人的 4 MB 片段，几种都很快读完。
    #[test]
    fn hostile_fragments_are_read_in_time() {
        let filled = |start: &str, part: &str| {
            let mut html = start.to_string();
            while html.len() < MAX_BYTES {
                html.push_str(part);
            }
            html
        };
        let long = "x".repeat(MAX_BYTES / 4);
        for (name, html) in [
            ("没闭合的引号", filled("", "<a href='")),
            ("没闭合的标签", filled("", "<a ")),
            ("没闭合的注释", filled("<!--", "<!-- ")),
            ("一串脚本", filled("", "<script></SCRIPT>")),
            ("没闭合的脚本", filled("", "<script></")),
            ("一串小于号", filled("", "<")),
            ("没完的转义", filled("<a href='", "&")),
            (
                "很长的底址",
                filled(
                    &format!("<base href='https://a.test/{long}'>"),
                    "<img src=a>",
                ),
            ),
            (
                "很多地址",
                filled("<base href='https://a.test/'>", "<img src=a><a href=b>"),
            ),
            ("很多属性", filled("<img ", "a=b ")),
            ("很多大小", filled("<img srcset='", "a 1w, ")),
        ] {
            let started = std::time::Instant::now();
            read_page(&html, true);
            let took = started.elapsed();
            assert!(took < std::time::Duration::from_secs(3), "{name}：{took:?}");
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
