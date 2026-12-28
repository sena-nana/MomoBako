//! 新的一代（KF8）：正文第一段流里，每个章节文件是一副骨架，后面跟着要插进去的碎片；其余的流是样式表和 SVG。

use super::{index, long_at, marked, Header, Images, NONE};
use crate::css::Sheet;
use crate::markup::{self, Source};
use crate::text::{Anchors, Heading, Room, Section, TextBook};

/// 一块碎片插在拼好的正文的哪里。
struct Fragment {
    /// 插在哪，从正文开头数。
    at: usize,
    length: usize,
}

pub fn read(
    header: &Header,
    text: &[u8],
    images: &Images,
    book: &mut TextBook,
) -> Result<(), String> {
    let flows = flows(header, text);
    let bad = || "KF8 的正文拼不起来，文件可能坏了".to_string();
    let main = flows.first().ok_or_else(bad)?;
    let table = |at: usize| match header.long(at) {
        NONE => Ok(Vec::new()),
        first => index::read(header, first as usize),
    };
    let fragments = table(248)?
        .iter()
        .map(|entry| {
            let at = std::str::from_utf8(&entry.key).ok()?.trim().parse().ok()?;
            let length = entry.value(6, 1)? as usize;
            Some(Fragment { at, length })
        })
        .collect::<Option<Vec<_>>>()
        .ok_or_else(bad)?;
    let files = files(main, &table(252)?, &fragments).ok_or_else(bad)?;

    let mut sheet = Sheet::default();
    for flow in flows.iter().skip(1) {
        let flow = header.decode(&flow[..flow.len().min(crate::css::MAX_BYTES)]);
        if !flow.trim_start().starts_with('<') {
            sheet.read(&flow, &|_| None);
        }
    }

    // 目录项写着第几块碎片的第几个字节，换成正文里的位置。
    let entries = header.contents();
    let places = entries
        .iter()
        .map(|entry| {
            let fragment = fragments.get(entry.value(6, 0)? as usize)?;
            Some(fragment.at + entry.value(6, 1)? as usize)
        })
        .collect::<Vec<_>>();
    let mut anchors = Anchors::new();
    let mut room = Room::default();
    for (start, file) in files {
        let inside = |place: &usize| (start..start + file.len()).contains(place);
        let near = places.iter().flatten().copied().filter(inside);
        let mut near = near.map(|place| place - start).collect::<Vec<_>>();
        let text = header.decode(&marked(&file, &mut near));
        book.sections.push(Section::default());
        markup::read(
            Source {
                text: &text,
                fb2: false,
                sheet: &sheet,
                room: &mut room,
            },
            &start.to_string(),
            &mut book.sections,
            &mut anchors,
            &mut |link| images.at(embedded(link)?),
        );
        for place in near {
            if let Some(found) = anchors.remove(&format!("{start}#at{place}")) {
                anchors.insert((start + place).to_string(), found);
            }
        }
    }
    room.check()?;
    book.outline = entries
        .iter()
        .zip(&places)
        .filter_map(|(entry, place)| {
            Some(Heading {
                title: entry.label.clone(),
                level: entry.first(4).unwrap_or(0).min(8) as u8 + 1,
                place: *anchors.get(&place.as_ref()?.to_string())?,
            })
        })
        .collect();
    Ok(())
}

/// 按 `FDST` 把正文切成几段流。没有这条记录时整个是一段。
fn flows<'a>(header: &Header, text: &'a [u8]) -> Vec<&'a [u8]> {
    let table = match header.long(192) {
        NONE => None,
        at => header.part(at as usize),
    };
    let table = table.filter(|table| table.starts_with(b"FDST"));
    let parts = table.and_then(|table| {
        let count = long_at(table, 8)? as usize;
        (0..count.min(100_000))
            .map(|at| {
                let from = long_at(table, 12 + at * 8)? as usize;
                let to = long_at(table, 16 + at * 8)? as usize;
                text.get(from..to.min(text.len()))
            })
            .collect::<Option<Vec<_>>>()
    });
    parts
        .filter(|parts| !parts.is_empty())
        .unwrap_or_else(|| vec![text])
}

/// 把骨架和碎片拼成一个个文件，连同它在整份正文里从哪儿开始。
///
/// 流里依次放着：骨架，它的碎片一块接一块，下一副骨架。碎片表里的位置是从拼好的正文开头数的，减去文件的开头
/// 就是插进骨架的地方；后面的碎片插进去时，前面的已经在里面了。
fn files(
    main: &[u8],
    skeletons: &[index::Entry],
    fragments: &[Fragment],
) -> Option<Vec<(usize, Vec<u8>)>> {
    if skeletons.is_empty() {
        return Some(vec![(0, main.to_vec())]);
    }
    let mut files = Vec::new();
    let mut total = 0;
    let mut fragments = fragments.iter();
    for skeleton in skeletons {
        let count = skeleton.first(1)? as usize;
        let (start, length) = (
            skeleton.value(6, 0)? as usize,
            skeleton.value(6, 1)? as usize,
        );
        let mut at = start.checked_add(length)?;
        // 坏文件的很多副骨架和碎片可以指着同一大块正文。
        total += length;
        if total > super::MAX_TEXT_BYTES {
            return None;
        }
        let mut file = main.get(start..at)?.to_vec();
        for fragment in fragments.by_ref().take(count) {
            let end = at.checked_add(fragment.length)?;
            let body = main.get(at..end)?;
            total += fragment.length;
            if total > super::MAX_TEXT_BYTES {
                return None;
            }
            let into = fragment.at.checked_sub(start)?.min(file.len());
            file.splice(into..into, body.iter().copied());
            at = end;
        }
        files.push((start, file));
    }
    Some(files)
}

/// `kindle:embed:000A?mime=image/jpg` 里的次序号，三十二进制。
fn embedded(link: &str) -> Option<usize> {
    let number = link.strip_prefix("kindle:embed:")?.split('?').next()?;
    usize::from_str_radix(number, 32).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 每副空骨架都配一块指着整份正文的碎片：加起来太多就当作拼不起来。
    #[test]
    fn overlapping_fragments_are_refused() {
        let main = vec![b'a'; 1024 * 1024];
        let skeletons = (0..1_000)
            .map(|_| index::Entry {
                key: Vec::new(),
                tags: [(1, vec![1]), (6, vec![0, 0])].into(),
                label: String::new(),
            })
            .collect::<Vec<_>>();
        let fragments = (0..1_000)
            .map(|_| Fragment {
                at: 0,
                length: main.len(),
            })
            .collect::<Vec<_>>();
        assert!(files(&main, &skeletons, &fragments).is_none());
        assert_eq!(
            files(&main, &skeletons[..3], &fragments).map(|all| all.len()),
            Some(3)
        );
    }
}
