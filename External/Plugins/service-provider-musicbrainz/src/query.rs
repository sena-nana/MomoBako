//! 录音搜索式。用户的文字只当文字，不能变成搜索语法。

use crate::Terms;

/// 一个字段最多用这么多个字，元数据再长也不会撑爆网址。
const MAX_CHARS: usize = 200;

/// 标题和艺术家必须对上，专辑只加分：专辑名写法不一时仍能搜到，由匹配度排先后。没有标题时返回空。
pub(crate) fn recording_query(terms: &Terms) -> Option<String> {
    let title = phrase(&terms.title)?;
    let mut query = format!("+recording:{title}");
    if let Some(artist) = phrase(&terms.artist) {
        query.push_str(&format!(" +artist:{artist}"));
    }
    if let Some(album) = phrase(&terms.album) {
        query.push_str(&format!(" release:{album}"));
    }
    Some(query)
}

/// 写成带引号的短语，里面的 Lucene 特殊字符逐个转义，控制字符换成空格。没有字母和数字时返回空。
fn phrase(text: &str) -> Option<String> {
    let text = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(MAX_CHARS)
        .collect::<String>();
    let text = text.trim();
    if !text.chars().any(char::is_alphanumeric) {
        return None;
    }
    let mut escaped = String::from("\"");
    for c in text.chars() {
        if r#"+-&|!(){}[]^"~*?:\/"#.contains(c) {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    escaped.push('"');
    Some(escaped)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn terms(title: &str, artist: &str, album: &str) -> Terms {
        Terms {
            title: title.into(),
            artist: artist.into(),
            album: album.into(),
        }
    }

    #[test]
    fn the_query_requires_title_and_artist_and_prefers_the_album() {
        assert_eq!(
            recording_query(&terms("夜航", "林间", "夜航")).as_deref(),
            Some("+recording:\"夜航\" +artist:\"林间\" release:\"夜航\"")
        );
        assert_eq!(
            recording_query(&terms("夜航", " ", "")).as_deref(),
            Some("+recording:\"夜航\"")
        );
        assert_eq!(recording_query(&terms("", "林间", "夜航")), None);
        assert_eq!(recording_query(&terms("???", "", "")), None);
    }

    #[test]
    fn lucene_syntax_in_metadata_stays_text() {
        assert_eq!(
            recording_query(&terms("a\" OR artist:*\\\n(b)", "AC/DC", "")).as_deref(),
            Some("+recording:\"a\\\" OR artist\\:\\*\\\\ \\(b\\)\" +artist:\"AC\\/DC\"")
        );
        let long = recording_query(&terms(&"长".repeat(5000), "", "")).expect("query");
        assert!(long.chars().count() < 250);
    }
}
