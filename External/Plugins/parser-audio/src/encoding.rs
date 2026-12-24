//! 老标签的文字编码。ID3 只标得了 Latin-1 和 Unicode，中文老歌常把 GBK 的字节原样写进去、标成 Latin-1，
//! 照标的读出来是 `Ò¹º½` 这样的乱码。

use encoding_rs::GBK;

/// 把一个文件里几段标签文字读对；认不准的那段去掉，免得乱码自动写进素材。
///
/// 算法：只看全部字符都在 Latin-1 范围里、又带高位字节的那几段。西文的带音标字母大多单个出现，汉字每个占两个
/// 高位字节，所以只要有一段连着四个以上，就认为整个文件的标签都是汉字，按 GBK 重解；成对的规律有一处对不上
/// 就不重解。不重解时，带控制字符的，和连着三个以上高位字节的，都不是西文，去掉。
pub(crate) fn repair(texts: Vec<(&'static str, String)>) -> Vec<(&'static str, String)> {
    let raw: Vec<Option<Vec<u8>>> = texts.iter().map(|(_, text)| latin_bytes(text)).collect();
    let suspects = || raw.iter().flatten();
    let chinese =
        suspects().any(|bytes| longest_run(bytes) >= 4) && suspects().all(|bytes| paired(bytes));
    texts
        .into_iter()
        .zip(&raw)
        .filter_map(|((key, text), bytes)| {
            let Some(bytes) = bytes else {
                return Some((key, text));
            };
            if chinese {
                let decoded = GBK.decode_without_bom_handling_and_without_replacement(bytes)?;
                return Some((key, decoded.into_owned()));
            }
            let control = bytes.iter().any(|byte| (0x80..0xA0).contains(byte));
            (!control && longest_run(bytes) < 3).then_some((key, text))
        })
        .collect()
}

/// 全在 Latin-1 范围里、又有高位字节时交回原来的字节。
fn latin_bytes(text: &str) -> Option<Vec<u8>> {
    let bytes: Vec<u8> = text
        .chars()
        .map(|letter| u8::try_from(u32::from(letter)).ok())
        .collect::<Option<_>>()?;
    (!bytes.is_ascii()).then_some(bytes)
}

fn high_runs(bytes: &[u8]) -> impl Iterator<Item = &[u8]> {
    bytes.split(u8::is_ascii).filter(|run| !run.is_empty())
}

fn longest_run(bytes: &[u8]) -> usize {
    high_runs(bytes).map(<[u8]>::len).max().unwrap_or(0)
}

/// 高位字节是不是都成对，而且落在常用汉字和标点的区里。
fn paired(bytes: &[u8]) -> bool {
    high_runs(bytes).all(|run| {
        run.len() % 2 == 0
            && run
                .chunks(2)
                .all(|pair| (0xA1..=0xF7).contains(&pair[0]) && pair[1] >= 0xA1)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 按 Latin-1 读一段字节，就是标签库对标错编码的文字做的事。
    fn misread(bytes: &[u8]) -> String {
        bytes.iter().copied().map(char::from).collect()
    }

    fn gbk(text: &str) -> String {
        misread(&GBK.encode(text).0)
    }

    fn repaired<const N: usize>(texts: [String; N]) -> Vec<String> {
        let texts = texts.into_iter().map(|text| ("title", text)).collect();
        repair(texts).into_iter().map(|(_, text)| text).collect()
    }

    /// 汉字读对，短的跟着长的走；西文和本来就对的不动；别的编码认不准就去掉。
    #[test]
    fn chinese_is_read_right_and_western_text_is_left_alone() {
        assert_eq!(
            repaired([gbk("夜航 (Live)"), gbk("谭"), "Pop".into()]),
            ["夜航 (Live)", "谭", "Pop"]
        );
        let western = ["Björk", "Ação", "Café del Mar", "夜航", "ÆØ"];
        assert_eq!(repaired(western.map(str::to_string)), western);
        // 日文 Shift_JIS 的「夜航」。
        assert_eq!(
            repaired([misread(b"\x96\xE9\x8D\x71"), "Pop".into()]),
            ["Pop"]
        );
    }
}
