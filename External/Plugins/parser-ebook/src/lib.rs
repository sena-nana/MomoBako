//! 电子书解析器：从 EPUB 的包文档里读书名、作者、出版社、语言、ISBN、系列和出版日期，按路径交回元数据候选。

use std::fs::File;
use std::io::{BufReader, Read, Seek};
use std::path::Path;

use momobako_mutsuki_plugin_sdk::{
    candidates::{candidates_batch, put_text},
    export_mutsuki_momobako_plugin, PluginCallEnvelope,
};
use roxmltree::{Document, Node};
use serde_json::{json, Map, Value};
use zip::ZipArchive;

/// 候选的来源名。同一来源再读一次会换掉上一次的候选。
const SOURCE: &str = "电子书信息";
/// 包文档的上限。正常的只有几十 KB，再大多半是有意撑爆内存的文件。
const MAX_XML_BYTES: u64 = 8 * 1024 * 1024;
/// 标签最多套这么多层。解析库逐层递归，套得太深会用光栈，整个应用跟着退出。
const MAX_DEPTH: usize = 200;
/// 一个标签连同属性最长这么多字节。解析库查重名属性要两两比较，属性多到几十万个会卡住很多分钟。
const MAX_TAG_BYTES: usize = 64 * 1024;

export_mutsuki_momobako_plugin!(
    "momobako.parser.ebook",
    "0.1.0",
    protocols = ["metadata.candidates.batch"],
    requires = [],
    permissions = ["readRepository", "readMetadata", "writeCandidates"],
    handle_call
);

fn handle_call(request: PluginCallEnvelope) -> Result<Value, String> {
    candidates_batch(request, SOURCE, read_fields)
}

fn read_fields(path: &Path) -> Result<Map<String, Value>, String> {
    let file = File::open(path).map_err(|error| format!("读不出文件（{error}）"))?;
    let mut book = ZipArchive::new(BufReader::new(file))
        .map_err(|error| format!("不是能识别的 EPUB 文件（{error}）"))?;
    let container = entry_text(&mut book, "META-INF/container.xml")?;
    let container = checked(&container)?;
    let package = parse(&container)?
        .descendants()
        .find(|node| node.tag_name().name() == "rootfile")
        .and_then(|node| node.attribute("full-path"))
        .ok_or("EPUB 没有写包文档的位置")?
        .to_string();
    let package = entry_text(&mut book, &package)?;
    let package = checked(&package)?;
    Ok(package_fields(&parse(&package)?))
}

fn entry_text<R: Read + Seek>(book: &mut ZipArchive<R>, name: &str) -> Result<String, String> {
    let entry = book
        .by_name(name)
        .map_err(|error| format!("EPUB 缺少 {name}（{error}）"))?;
    let mut bytes = Vec::new();
    entry
        .take(MAX_XML_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("读不出 {name}（{error}）"))?;
    if bytes.len() as u64 > MAX_XML_BYTES {
        return Err(format!("{name} 太大"));
    }
    let text = String::from_utf8(bytes).map_err(|_| format!("{name} 不是 UTF-8"))?;
    Ok(text.trim_start_matches('\u{feff}').to_string())
}

/// 交给解析库以前先收拾一遍，挡住有意撑爆内存或栈的文件。
///
/// 旧书带的 DOCTYPE 删掉。里面自带实体定义的删不干净，解析库不认 DOCTYPE，会报错，所以实体展开不了。
/// 再从头扫一遍标签数层数：注释、CDATA 和处理指令里的不算，属性值里可以有 `>`。
fn checked(text: &str) -> Result<String, String> {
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

fn parse(text: &str) -> Result<Document<'_>, String> {
    Document::parse(text).map_err(|error| format!("XML 有错（{error}）"))
}

fn text_of(node: &Node) -> String {
    let text = node
        .descendants()
        .filter_map(|node| node.is_text().then(|| node.text()).flatten());
    let text = text.collect::<String>();
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// 从包文档的 `metadata` 取字段。系列先认 EPUB 3 的 `belongs-to-collection`，再认 calibre 的写法。
fn package_fields(document: &Document) -> Map<String, Value> {
    let mut fields = Map::new();
    let Some(metadata) = document
        .descendants()
        .find(|node| node.tag_name().name() == "metadata")
    else {
        return fields;
    };
    let all = |name: &'static str| {
        metadata
            .descendants()
            .filter(move |node| node.tag_name().name() == name)
            .map(|node| (node, text_of(&node)))
            .filter(|(_, text)| !text.is_empty())
    };
    let first = |name| all(name).next().map(|(_, text)| text);
    let property = |name: &str| {
        all("meta")
            .find(|(node, _)| node.attribute("property") == Some(name))
            .map(|(_, text)| text)
    };
    let named = |name: &str| {
        metadata
            .descendants()
            .find(|node| node.attribute("name") == Some(name))
            .and_then(|node| node.attribute("content"))
            .map(str::to_string)
    };
    let authors = all("creator").map(|(_, text)| text).collect::<Vec<_>>();
    let isbn = all("identifier").find_map(|(_, text)| isbn(&text));
    let texts = [
        ("title", first("title")),
        ("author", Some(authors.join("、"))),
        ("publisher", first("publisher")),
        ("language", first("language")),
        ("isbn", isbn),
        (
            "series",
            property("belongs-to-collection").or_else(|| named("calibre:series")),
        ),
        ("publishedAt", first("date").map(|text| day(&text))),
    ];
    for (key, value) in texts {
        put_text(&mut fields, key, &value.unwrap_or_default());
    }
    let volume = property("group-position").or_else(|| named("calibre:series_index"));
    if let Some(volume) = volume.and_then(|text| text.trim().parse::<f64>().ok()) {
        if volume > 0.0 && volume.fract() == 0.0 {
            fields.insert("volumeNumber".into(), json!(volume as u64));
        } else if volume > 0.0 && volume.is_finite() {
            fields.insert("volumeNumber".into(), json!(volume));
        }
    }
    fields
}

/// `2026-12-01T00:00:00+00:00` 只留日期，免得界面按时区换算到前一天。
fn day(text: &str) -> String {
    text.split('T').next().unwrap_or(text).to_string()
}

/// 是 ISBN 的话去掉前缀和连字符交回。标识符里还会有 UUID 和书店编号，靠长度和校验位分辨。
fn isbn(text: &str) -> Option<String> {
    let text = text.to_uppercase();
    let text = text.trim_start_matches("URN:").trim_start_matches("ISBN");
    let text = text.trim_start_matches(':').replace(['-', ' '], "");
    let digits = text
        .chars()
        .enumerate()
        .map(|(index, c)| match c {
            'X' if index == 9 => Some(10),
            _ => c.to_digit(10),
        })
        .collect::<Option<Vec<_>>>()?;
    let valid = match digits.len() {
        10 => {
            let sum = digits.iter().zip((1..=10).rev()).map(|(d, w)| d * w);
            sum.sum::<u32>() % 11 == 0
        }
        13 => {
            let sum = digits.iter().zip([1, 3].into_iter().cycle());
            let book = text.starts_with("978") || text.starts_with("979");
            book && sum.map(|(d, w)| d * w).sum::<u32>() % 10 == 0
        }
        _ => false,
    };
    valid.then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use momobako_mutsuki_plugin_sdk::candidates::batch_request;
    use std::io::Write;

    const CONTAINER: &str = r#"<?xml version="1.0"?>
<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles>
<rootfile full-path="OPS/book.opf" media-type="application/oebps-package+xml"/>
</rootfiles></container>"#;
    const PACKAGE: &str = r#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
<dc:identifier>urn:uuid:12345678-1234-1234-1234-123456789012</dc:identifier>
<dc:identifier>urn:isbn:978-7-02-000220-7</dc:identifier>
<dc:title>红楼梦
  上册</dc:title><dc:creator>曹雪芹</dc:creator><dc:creator>高鹗</dc:creator>
<dc:language>zh-CN</dc:language><dc:date>2008-07-01T00:00:00+00:00</dc:date>
<meta name="calibre:series" content="四大名著"/><meta name="calibre:series_index" content="1.0"/>
</metadata></package>"#;

    fn epub(path: &Path, entries: &[(&str, &str)]) {
        let mut writer = zip::ZipWriter::new(File::create(path).expect("epub"));
        for (name, text) in entries {
            writer
                .start_file(*name, zip::write::SimpleFileOptions::default())
                .expect("entry");
            writer.write_all(text.as_bytes()).expect("entry body");
        }
        writer.finish().expect("epub");
    }

    #[test]
    fn reads_the_package_document_and_reports_broken_books() {
        let root = std::env::temp_dir().join(format!("momobako-ebook-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("temp dir");
        let files = ["a.epub", "b.epub", "c.epub"].map(|name| root.join(name));
        let entries = [
            ("META-INF/container.xml", CONTAINER),
            ("OPS/book.opf", PACKAGE),
        ];
        epub(&files[0], &entries);
        epub(&files[1], &entries[..1]);
        std::fs::write(&files[2], b"not a book").expect("bad file");
        let request = batch_request(
            ["a", "b", "c"]
                .into_iter()
                .zip(files.iter().map(|file| file.as_path())),
        );
        let answer = handle_call(request).expect("batch");
        assert_eq!(
            answer["candidatesByPath"]["a"]["fields"],
            json!({
                "title": "红楼梦 上册", "author": "曹雪芹、高鹗", "language": "zh-CN",
                "isbn": "9787020002207", "series": "四大名著", "volumeNumber": 1,
                "publishedAt": "2008-07-01",
            })
        );
        assert!(answer["errorsByPath"]["b"].is_string());
        assert!(answer["errorsByPath"]["c"].is_string());
        let _ = std::fs::remove_dir_all(root);
    }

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

    #[test]
    fn isbn_needs_a_valid_check_digit() {
        assert_eq!(isbn("0-8044-2957-X").as_deref(), Some("080442957X"));
        assert_eq!(isbn("ISBN:9787020002207").as_deref(), Some("9787020002207"));
        assert_eq!(isbn("9787020002208"), None);
        assert_eq!(isbn("1234567890123"), None);
    }
}
