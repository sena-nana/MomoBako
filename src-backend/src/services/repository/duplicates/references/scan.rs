//! 读一个文件，挑出里面的引用。大的一段一段读，断开的那几段凡是可能写着路径的地方都看（[`extract::loose`]），宁可多挑。
//!
//! 一个文件最多留 [`MOST_NAMES`] 个名字、[`MOST_REFERENCES`] 字节的引用。名字太多就不记名字，要找的换了会重读；
//! 引用太多的算没看全。

use std::collections::HashSet;
use std::io::{Error, ErrorKind, Read as Source};
use std::path::Path;

use super::kept::{hash_of, Looked};
use super::pool::weight;
use super::{decode, extract, Reading, Reference, ReferenceSyntax};

/// 一次读这么多，更大的分几段。
const PIECE: usize = 8 << 20;
/// 两段叠着这么多，断在中间的引用总有一段里是完整的。
const OVERLAP: usize = 16 << 10;
/// 比这还大的不看，算没看全。
const MOST_BYTES: u64 = 512 << 20;
/// 一个文件最多记这么多个名字，占 4 MiB。
const MOST_NAMES: usize = 1 << 19;
/// 一个文件里指着找过的名字的引用最多占这么多。
const MOST_REFERENCES: usize = 8 << 20;

/// 一个文件里读到的。
pub(super) struct Read {
    /// 指着找过的名字的。
    pub(super) references: Vec<Reference>,
    /// 有认不出的名字，或者没读到底，不知道指着谁。
    pub(super) unsure: bool,
    /// 写到的全部文件名的散列，从小到大。太多了的没有。
    pub(super) names: Option<Box<[u64]>>,
}

/// 为什么没读到。
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Unread {
    /// 文件不在了，或者那里不是一个文件。没有它，也就没有谁用着别的。
    Gone(String),
    /// 打不开、读到一半出错。
    Closed(String),
    /// 太大，或者写着的引用太多。
    TooLarge,
    /// 叫停了，没读完的不记。
    Stopped,
}

impl From<Error> for Unread {
    fn from(error: Error) -> Self {
        match error.kind() {
            ErrorKind::NotFound => Self::Gone(error.to_string()),
            _ => Self::Closed(error.to_string()),
        }
    }
}

/// 读一个文件里的引用。
pub(super) fn read(
    file: &Path,
    reading: &Reading,
    looked: &Looked,
    stopped: &dyn Fn() -> bool,
) -> Result<Read, Unread> {
    let info = std::fs::metadata(file)?;
    if !info.is_file() {
        return Err(Unread::Gone("不是普通文件".to_string()));
    }
    if info.len() > MOST_BYTES && !reads_only_the_head(reading) {
        return Err(Unread::TooLarge);
    }
    let file = std::fs::File::open(file)?;
    scan(file, reading, PIECE, looked, stopped)
}

/// 按行写的格式把引用写在最前面，后面全是顶点，只看开头一段。
fn reads_only_the_head(reading: &Reading) -> bool {
    let Reading::Declared(syntax) = reading else {
        return false;
    };
    matches!(**syntax, ReferenceSyntax::LineWords(_))
}

/// 一段一段读到底，每段 `piece` 字节。
fn scan(
    mut source: impl Source,
    reading: &Reading,
    piece: usize,
    looked: &Looked,
    stopped: &dyn Fn() -> bool,
) -> Result<Read, Unread> {
    let head = reads_only_the_head(reading);
    let (mut script, mut sifted) = (None, Sifted::new(looked));
    let (mut held, mut total) = (Vec::new(), 0);
    loop {
        if stopped() {
            return Err(Unread::Stopped);
        }
        let room = (piece - held.len()) as u64;
        total += source.by_ref().take(room).read_to_end(&mut held)? as u64;
        // 边读边长大的也有读完的时候。
        if total > MOST_BYTES {
            return Err(Unread::TooLarge);
        }
        let last = held.len() < piece;
        let whole = last && script.is_none();
        let script = script.get_or_insert_with(|| {
            let script = decode::Script::of(&held);
            held.drain(..script.mark());
            script
        });
        if !whole && !head && script.is_one_piece() {
            return Err(Unread::TooLarge);
        }
        let end = match last {
            true => held.len(),
            false => gap_before(&held, held.len()),
        };
        let (texts, doubtful) = script.readings(&held[..end]);
        sifted.unsure |= doubtful || (head && !last);
        for text in &texts {
            sift(text, reading, whole || head, &mut sifted);
        }
        drop(texts);
        if sifted.weight > MOST_REFERENCES {
            return Err(Unread::TooLarge);
        }
        if last || head {
            return Ok(sifted.done());
        }
        let next = gap_before(&held, end - OVERLAP);
        held.drain(..next);
    }
}

/// `at` 前面不远、断开了不会切碎一个字的地方。没有时就在 `at`。
fn gap_before(bytes: &[u8], at: usize) -> usize {
    let near = at.saturating_sub(OVERLAP);
    let gap = |byte: &u8| {
        matches!(
            byte,
            b' ' | b'\n' | b'\r' | b'\t' | b'"' | b'\'' | b'<' | b'>'
        )
    };
    let gap = bytes[near..at].iter().rposition(gap);
    gap.map_or(at, |gap| near + gap + 1)
}

/// 一段一段挑出来的，不重复。
struct Sifted<'a> {
    looked: &'a Looked,
    references: HashSet<Reference>,
    /// `references` 占多少。
    weight: usize,
    names: Vec<u64>,
    /// 名字太多，不记了。
    crowded: bool,
    unsure: bool,
}

impl<'a> Sifted<'a> {
    fn new(looked: &'a Looked) -> Self {
        Self {
            looked,
            references: HashSet::new(),
            weight: 0,
            names: Vec::new(),
            crowded: false,
            unsure: false,
        }
    }

    /// 名字都记下，完整的只留指着找过的名字的。
    fn add(&mut self, mut reference: Reference) {
        let garbled = |text: &str| text.contains(char::REPLACEMENT_CHARACTER);
        for one in &reference {
            self.unsure |=
                garbled(one.written.text()) || one.names.iter().any(|name| garbled(name));
            if !self.crowded {
                self.names.extend(one.names.iter().map(hash_of));
            }
        }
        if self.names.len() > 2 * MOST_NAMES {
            self.tidy();
        }
        let looked = self.looked;
        reference.retain(|one| one.names.iter().any(|name| looked.has(name)));
        // 太多了的反正不留，不再往里放。
        if !reference.is_empty() && self.weight <= MOST_REFERENCES {
            let weight = weight(&reference);
            if self.references.insert(reference) {
                self.weight += weight;
            }
        }
    }

    fn tidy(&mut self) {
        self.names.sort_unstable();
        self.names.dedup();
        if self.names.len() > MOST_NAMES {
            (self.names, self.crowded) = (Vec::new(), true);
        }
    }

    fn done(mut self) -> Read {
        self.tidy();
        Read {
            references: self.references.into_iter().collect(),
            unsure: self.unsure,
            names: (!self.crowded).then(|| self.names.into()),
        }
    }
}

/// 从一段文字里挑出引用。`whole` 是整个文件都在这一段里。
fn sift(text: &str, reading: &Reading, whole: bool, sifted: &mut Sifted<'_>) {
    let mut broken = false;
    let found = &mut |reference| sifted.add(reference);
    match reading {
        Reading::Page => extract::page(text, found),
        Reading::Style => extract::style(text, found),
        Reading::Markdown => extract::markdown(text, found),
        // 断开的 JSON 解不开。
        Reading::Declared(syntax) if whole => {
            broken = extract::declared(text, syntax, found).is_err();
        }
        Reading::Declared(_) | Reading::Guess => {}
    }
    if !whole || broken {
        extract::loose(text, found);
    }
    sifted.unsure |= broken;
}

/// 读一段文字，给别处的测试用。
#[cfg(test)]
pub(super) fn read_page(text: &str, looked: &Looked) -> Read {
    let read = scan(text.as_bytes(), &Reading::Page, PIECE, looked, &|| false);
    read.expect("读得完")
}

#[cfg(test)]
mod tests;
