//! 包里的 `ComicInfo.xml`：漫画软件写的信息，比名字可靠。

use std::collections::BTreeSet;
use std::io::Read;

use serde_json::{json, Map, Value};

use crate::container::Container;
use crate::names::Name;

/// 信息文件最多这么大。
const MAX_BYTES: u64 = 1024 * 1024;

/// 读信息文件，没有或读不懂时为空。
pub fn read(container: &Container) -> Option<Info> {
    let index = container
        .items
        .iter()
        .enumerate()
        .filter(|(_, item)| {
            let file = item.name.rsplit('/').next().unwrap_or_default();
            file.eq_ignore_ascii_case("ComicInfo.xml") && item.size <= MAX_BYTES
        })
        .min_by_key(|(_, item)| item.name.matches('/').count())?
        .0;
    let mut text = Vec::new();
    let read = container.visit(&BTreeSet::from([index]), &mut |_, reader| {
        if let Ok(reader) = reader {
            let _ = reader.take(MAX_BYTES).read_to_end(&mut text);
        }
        false
    });
    if let Err(error) = read {
        eprintln!("ComicInfo.xml not read: {error}");
        return None;
    }
    let text = String::from_utf8_lossy(&text);
    match roxmltree::Document::parse(text.trim_start_matches('\u{feff}')) {
        Ok(document) => Some(Info::of(&document)),
        Err(error) => {
            eprintln!("ComicInfo.xml not understood: {error}");
            None
        }
    }
}

/// 信息文件里用得上的。
#[derive(Debug, Default)]
pub struct Info(Map<String, Value>);

impl Info {
    fn of(document: &roxmltree::Document) -> Self {
        let text = |tag: &str| {
            document
                .root_element()
                .children()
                .find(|node| node.tag_name().name().eq_ignore_ascii_case(tag))
                .and_then(|node| node.text())
                .map(str::trim)
                .filter(|text| !text.is_empty())
        };
        let mut fields = Map::new();
        for (tag, key) in [
            ("Series", "title"),
            ("LocalizedSeries", "originalTitle"),
            ("Writer", "author"),
            ("Publisher", "publisher"),
            ("Translator", "scanlationGroup"),
            ("Title", "chapterTitle"),
        ] {
            if let Some(text) = text(tag) {
                fields.insert(key.into(), json!(text));
            }
        }
        // 西方漫画的卷号常写成年份，不当卷号。
        let number = |tag| {
            text(tag)?
                .parse::<f64>()
                .ok()
                .filter(|n| (0.0..1900.0).contains(n))
        };
        if let Some(volume) = number("Volume").filter(|volume| *volume > 0.0) {
            fields.insert("volumeNumber".into(), numeral(volume));
        }
        if let Some(chapter) = number("Number") {
            fields.insert("chapterNumber".into(), numeral(chapter));
        }
        let direction = match text("Manga").map(str::to_ascii_lowercase).as_deref() {
            Some("yesandrighttoleft") => Some("rtl"),
            Some("no") => Some("ltr"),
            _ => None,
        };
        if let Some(direction) = direction {
            fields.insert("readingDirection".into(), json!(direction));
        }
        let day = |tag, most| number(tag).filter(|n| (1.0..=most).contains(n));
        if let Some(year) = text("Year").and_then(|year| year.parse::<u32>().ok()) {
            if (1900..2100).contains(&year) {
                let date = match (day("Month", 12.0), day("Day", 31.0)) {
                    (Some(month), Some(day)) => format!("{year}-{month:02}-{day:02}"),
                    (Some(month), None) => format!("{year}-{month:02}"),
                    _ => year.to_string(),
                };
                fields.insert("releaseDate".into(), json!(date));
            }
        }
        Self(fields)
    }

    /// 和名字里认出来的合在一起，信息文件写了的听它的。
    ///
    /// 单行本常把卷号写在 `Number` 里：名字说这是第几卷、没说第几话，而两个数一样时，它是卷号。
    pub fn over(mut self, name: &Name) -> Map<String, Value> {
        let volume = name.volume.map(numeral);
        if name.chapter.is_none()
            && volume.is_some()
            && self.0.get("chapterNumber") == volume.as_ref()
        {
            self.0.remove("chapterNumber");
        }
        let mut fields = named(name);
        if self.0.contains_key("chapterNumber") {
            // 话号换了，名字里的标题说的就不一定是这一话。
            fields.remove("chapterTitle");
        }
        fields.extend(self.0);
        fields
    }
}

/// 名字里认出来的字段。
pub fn named(name: &Name) -> Map<String, Value> {
    let texts = [
        ("title", Some(&name.title).filter(|title| !title.is_empty())),
        ("author", name.author.as_ref()),
        ("scanlationGroup", name.group.as_ref()),
        ("chapterTitle", name.chapter_title.as_ref()),
    ];
    let numbers = [
        ("volumeNumber", name.volume),
        ("chapterNumber", name.chapter),
    ];
    let texts = texts
        .into_iter()
        .filter_map(|(key, text)| Some((key.to_string(), json!(text?))));
    let numbers = numbers
        .into_iter()
        .filter_map(|(key, number)| Some((key.to_string(), numeral(number?))));
    texts.chain(numbers).collect()
}

/// 整数写成整数，「12.5 话」照写。
fn numeral(number: f64) -> Value {
    if number.fract() == 0.0 {
        json!(number as i64)
    } else {
        json!(number)
    }
}
