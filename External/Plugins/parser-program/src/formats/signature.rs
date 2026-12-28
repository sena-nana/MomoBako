//! 签名里的签名人和签名时间。只读出来给人看，不验证证书。
//!
//! 签名是一份 PKCS#7：里面有几张证书和一条签名记录，记录里写着用的是哪张证书（颁发者加序号）。

use crate::source::find;

const COMMON_NAME: [u8; 3] = [0x55, 4, 3];
const ORGANIZATION: [u8; 3] = [0x55, 4, 10];
/// `signingTime` 属性的编号，外面再包一层集合。
const SIGNING_TIME: [u8; 11] = [6, 9, 0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 1, 9, 5];
const MAX_CERTIFICATES: usize = 64;

#[derive(Clone, Debug, PartialEq)]
pub struct Signature {
    pub name: String,
    /// 签名那天。
    pub at: Option<String>,
}

/// DER 的一项：标记和内容。
type Item<'a> = (u8, &'a [u8]);

/// 取下一项，`bytes` 往后移。
fn next<'a>(bytes: &mut &'a [u8]) -> Option<Item<'a>> {
    let (tag, first) = (*bytes.first()?, usize::from(*bytes.get(1)?));
    let (len, head) = match first {
        0..=0x7F => (first, 2),
        0x81..=0x84 => {
            let count = first - 0x80;
            let digits = bytes.get(2..2 + count)?;
            let len = digits
                .iter()
                .fold(0, |len, digit| len << 8 | usize::from(*digit));
            (len, 2 + count)
        }
        _ => return None,
    };
    let content = bytes.get(head..head.checked_add(len)?)?;
    *bytes = &bytes[head + len..];
    Some((tag, content))
}

/// 里面头一项的内容，标记要对。
fn inside(bytes: &[u8], tag: u8) -> Option<&[u8]> {
    let mut bytes = bytes;
    next(&mut bytes)
        .filter(|item| item.0 == tag)
        .map(|item| item.1)
}

pub fn read(bytes: &[u8]) -> Option<Signature> {
    const SEQUENCE: u8 = 0x30;
    let mut content = inside(bytes, SEQUENCE)?;
    next(&mut content)?;
    let mut signed = inside(inside(content, 0xA0)?, SEQUENCE)?;
    // 版本、摘要算法、签的内容。
    for _ in 0..3 {
        next(&mut signed)?;
    }
    let mut certificates = next(&mut signed).filter(|item| item.0 == 0xA0)?.1;
    let mut record = next(&mut signed)?;
    if record.0 == 0xA1 {
        record = next(&mut signed)?;
    }
    let mut record = inside(record.1, SEQUENCE)?;
    next(&mut record)?;
    let mut used = next(&mut record)?.1;
    let (issuer, serial) = (next(&mut used)?.1, next(&mut used)?.1);
    let mut left = MAX_CERTIFICATES;
    while let Some((_, certificate)) = next(&mut certificates).filter(|_| left > 0) {
        left -= 1;
        if let Some(name) = subject(certificate, issuer, serial) {
            let at = signing_time(bytes);
            return Some(Signature { name, at });
        }
    }
    None
}

/// 证书是给谁的；不是签名用的那张时没有。
fn subject(certificate: &[u8], issuer: &[u8], serial: &[u8]) -> Option<String> {
    let mut body = inside(certificate, 0x30)?;
    let mut item = next(&mut body)?;
    if item.0 == 0xA0 {
        item = next(&mut body)?;
    }
    if item.1 != serial {
        return None;
    }
    next(&mut body)?;
    if next(&mut body)?.1 != issuer {
        return None;
    }
    next(&mut body)?;
    let subject = next(&mut body)?.1;
    name_part(subject, &COMMON_NAME).or_else(|| name_part(subject, &ORGANIZATION))
}

fn name_part(name: &[u8], wanted: &[u8]) -> Option<String> {
    let mut name = name;
    while let Some((_, set)) = next(&mut name) {
        let mut pair = inside(set, 0x30)?;
        if next(&mut pair)?.1 != wanted {
            continue;
        }
        let (tag, text) = next(&mut pair)?;
        let text = match tag {
            // BMPString，大端的两字节一个字。
            0x1E => encoding_rs::UTF_16BE.decode(text).0.into_owned(),
            _ => String::from_utf8_lossy(text).into_owned(),
        };
        let text = crate::text::short(&text, 120);
        return Some(text).filter(|text| !text.is_empty());
    }
    None
}

/// 签名时间，只要日期。
fn signing_time(bytes: &[u8]) -> Option<String> {
    let at = find(bytes, &SIGNING_TIME)? + SIGNING_TIME.len();
    let mut set = inside(bytes.get(at..)?, 0x31)?;
    let (tag, text) = next(&mut set)?;
    let text = std::str::from_utf8(text).ok()?;
    let digits = text.chars().take_while(char::is_ascii_digit).count();
    let (year, rest) = match tag {
        0x17 if digits >= 6 => {
            let short: u32 = text[..2].parse().ok()?;
            (
                if short < 50 {
                    2000 + short
                } else {
                    1900 + short
                },
                &text[2..],
            )
        }
        0x18 if digits >= 8 => (text[..4].parse().ok()?, &text[4..]),
        _ => return None,
    };
    let (month, day) = (&rest[..2], &rest[2..4]);
    let valid = ("01"..="12").contains(&month) && ("01"..="31").contains(&day);
    valid.then(|| format!("{year:04}-{month}-{day}"))
}
