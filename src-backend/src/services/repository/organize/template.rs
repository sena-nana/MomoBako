//! 整理模板：解析 `音乐/{artist}/{trackNumber} {title}`，按一个文件的字段拼出安全的相对路径。
//!
//! 字段值来自文件标签，什么字符都可能有。值里的分隔符当普通字符换掉，所以值再怎么写也多不出一层文件夹，
//! 更出不了资源库。

/// 一段名字最多多少字节。常见文件系统的上限是 255，留出改名时加后缀的余地。
const MAX_NAME_BYTES: usize = 240;
/// Windows 不让用的文件名，加了扩展名也不行。
const RESERVED: &[&str] = &["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"];

/// 模板里的一小段：照抄的文字，或者一个字段。
#[derive(Debug, Clone, PartialEq, Eq)]
enum Part {
    Text(String),
    Field(String),
}

/// 解析好的模板：每一层文件夹一段，最后一段是不带扩展名的文件名。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Template {
    segments: Vec<Vec<Part>>,
}

impl Template {
    /// 解析模板。`\` 也算分隔符；以分隔符结尾时保留原来的文件名。
    pub(super) fn parse(source: &str) -> Result<Self, String> {
        let mut segments = vec![Vec::new()];
        let mut text = String::new();
        let mut chars = source.trim().chars();
        while let Some(ch) = chars.next() {
            match ch {
                '{' => {
                    let mut field = String::new();
                    loop {
                        match chars.next() {
                            Some('}') => break,
                            None | Some('{') => return Err("花括号没有配对".to_string()),
                            Some(ch) => field.push(ch),
                        }
                    }
                    let field = field.trim().to_string();
                    if field.is_empty() {
                        return Err("花括号里没有写字段".to_string());
                    }
                    push_text(&mut segments, &mut text);
                    push_part(&mut segments, Part::Field(field));
                }
                '}' => return Err("花括号没有配对".to_string()),
                '/' | '\\' => {
                    push_text(&mut segments, &mut text);
                    segments.push(Vec::new());
                }
                ch => text.push(ch),
            }
        }
        push_text(&mut segments, &mut text);
        for segment in &segments {
            if let [Part::Text(text)] = segment.as_slice() {
                if matches!(text.trim(), "." | "..") {
                    return Err("新位置里不能用 . 或 .. 当文件夹".to_string());
                }
            }
        }
        let keeps_name = segments.last().is_some_and(Vec::is_empty);
        segments.retain(|segment| !segment.is_empty());
        if segments.is_empty() {
            return Err("还没有写新位置".to_string());
        }
        if keeps_name {
            segments.push(vec![Part::Field("name".to_string())]);
        }
        Ok(Self { segments })
    }

    /// 模板用到的字段，按先后，不重复。
    pub(super) fn fields(&self) -> Vec<&str> {
        let mut fields = Vec::new();
        for part in self.segments.iter().flatten() {
            if let Part::Field(field) = part {
                if !fields.contains(&field.as_str()) {
                    fields.push(field.as_str());
                }
            }
        }
        fields
    }

    /// 拼出新位置，返回每一层文件夹和带扩展名的文件名；缺字段时返回缺的那些。
    ///
    /// 算法：每个值先换掉不能用的字符，再按段拼好、去掉首尾空格和点、避开保留名、截到长度上限。
    /// 值清理完什么都不剩（例如 `..`）算没有值；整段都空了的文件夹跳过。
    pub(super) fn render(
        &self,
        lookup: impl Fn(&str) -> Option<String>,
        extension: Option<&str>,
    ) -> Result<Vec<String>, Vec<String>> {
        let mut missing = Vec::<String>::new();
        let mut names = Vec::new();
        for (index, segment) in self.segments.iter().enumerate() {
            let mut name = String::new();
            for part in segment {
                match part {
                    Part::Text(text) => name.push_str(&clean(text)),
                    Part::Field(field) => match lookup(field)
                        .map(|value| clean(&value))
                        .filter(|value| !trim_name(value).is_empty())
                    {
                        Some(value) => name.push_str(value.trim()),
                        None if missing.contains(field) => {}
                        None => missing.push(field.clone()),
                    },
                }
            }
            let last = index + 1 == self.segments.len();
            let extension = extension.filter(|_| last);
            let name = finish_name(&name, extension);
            match name {
                Some(name) => names.push(name),
                None if last && missing.is_empty() => missing.push("name".to_string()),
                None => {}
            }
        }
        if missing.is_empty() {
            Ok(names)
        } else {
            Err(missing)
        }
    }
}

fn push_text(segments: &mut [Vec<Part>], text: &mut String) {
    // 只有空白的一段（`a/ /b`）等于没写。
    if text.trim().is_empty() && segments.last().is_none_or(Vec::is_empty) {
        text.clear();
        return;
    }
    let text = std::mem::take(text);
    push_part(segments, Part::Text(text));
}

fn push_part(segments: &mut [Vec<Part>], part: Part) {
    if let Some(segment) = segments.last_mut() {
        segment.push(part);
    }
}

/// 换掉文件名里不能有的字符：分隔符和 Windows 的非法字符换成下划线，换行这些控制字符换成空格。
fn clean(text: &str) -> String {
    text.chars()
        .map(|ch| match ch {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            ch if ch.is_control() => ' ',
            ch => ch,
        })
        .collect()
}

/// 首尾的空格和点：Windows 存的时候会丢掉，开头的点会变成隐藏文件。
fn trim_name(text: &str) -> &str {
    text.trim_matches(|ch: char| ch.is_whitespace() || ch == '.')
}

/// 收尾一段名字：去首尾、避开保留名、按字节截短，再接上扩展名。
fn finish_name(name: &str, extension: Option<&str>) -> Option<String> {
    let suffix = extension.map(|item| format!(".{item}")).unwrap_or_default();
    let mut name = trim_name(name).to_string();
    let stem_length = name.find('.').unwrap_or(name.len());
    if is_reserved(name[..stem_length].trim_end()) {
        name.insert(stem_length, '_');
    }
    let mut end = name
        .len()
        .min(MAX_NAME_BYTES.saturating_sub(suffix.len()).max(1));
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    let name = trim_name(&name[..end]);
    (!name.is_empty()).then(|| format!("{name}{suffix}"))
}

fn is_reserved(stem: &str) -> bool {
    let stem = stem.to_uppercase();
    RESERVED.contains(&stem.as_str())
        || ["COM", "LPT"].iter().any(|prefix| {
            stem.strip_prefix(prefix).is_some_and(|rest| {
                matches!(
                    rest,
                    "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            })
        })
}

/// 序号补到两位：`3`、`3/12` 都写成 `03`，`1.5` 写成 `01.5`，不是数字开头的照旧。
pub(super) fn pad_number(text: &str) -> String {
    let text = text.trim();
    let text = text.split('/').next().unwrap_or(text).trim();
    let text = text.strip_suffix(".0").unwrap_or(text);
    let digits = text.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 1 {
        format!("0{text}")
    } else {
        text.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(template: &str, values: &[(&str, &str)]) -> Result<String, Vec<String>> {
        Template::parse(template)
            .expect("模板")
            .render(
                |key| {
                    values
                        .iter()
                        .find(|(name, _)| *name == key)
                        .map(|(_, value)| value.to_string())
                },
                Some("flac"),
            )
            .map(|names| names.join("/"))
    }

    /// 字段值里的分隔符、`..`、非法字符、保留名、首尾空格和点都不能改变层级或写出坏名字。
    #[test]
    fn values_cannot_change_the_folder_structure() {
        let template = "音乐/{artist}/{title}";
        for (artist, title, expected) in [
            ("AC/DC", "T.N.T.", "音乐/AC_DC/T.N.T.flac"),
            (r"..\..\etc", "../../x", "音乐/_.._etc/_.._x.flac"),
            ("CON", "aux.live", "音乐/CON_/aux_.live.flac"),
            ("com1", "lpt¹", "音乐/com1_/lpt¹_.flac"),
            (" 林间. ", "..夜航 ", "音乐/林间/夜航.flac"),
            ("a:b*c", "第一行\n第二行", "音乐/a_b_c/第一行 第二行.flac"),
            (".momo", "x", "音乐/momo/x.flac"),
        ] {
            assert_eq!(
                render(template, &[("artist", artist), ("title", title)]),
                Ok(expected.to_string())
            );
        }
        assert_eq!(
            render(template, &[("artist", ".."), ("title", " . ")]),
            Err(vec!["artist".to_string(), "title".to_string()])
        );
    }

    #[test]
    fn long_names_are_cut_at_a_character_and_keep_the_extension() {
        let path = render("{title}", &[("title", &"夜".repeat(200))]).expect("名字");
        assert!(path.len() <= MAX_NAME_BYTES);
        assert!(path.ends_with("夜.flac"));
    }

    #[test]
    fn templates_explain_what_is_wrong() {
        for (template, message) in [
            ("", "还没有写新位置"),
            ("/", "还没有写新位置"),
            ("a/{title", "花括号没有配对"),
            ("a/title}", "花括号没有配对"),
            ("a/{}", "花括号里没有写字段"),
            ("../{title}", "新位置里不能用 . 或 .. 当文件夹"),
            (r"a\..\{title}", "新位置里不能用 . 或 .. 当文件夹"),
        ] {
            assert_eq!(
                Template::parse(template),
                Err(message.to_string()),
                "{template}"
            );
        }
        // 以分隔符结尾保留原文件名，多余的分隔符不算一层。
        let template = Template::parse("/音乐// {artist} /").expect("模板");
        assert_eq!(template.fields(), ["artist", "name"]);
        assert_eq!(
            template.render(|key| Some(format!("<{key}>")), None),
            Ok(vec!["音乐".into(), "_artist_".into(), "_name_".into()])
        );
    }

    #[test]
    fn sequence_numbers_are_padded() {
        for (text, padded) in [
            ("1", "01"),
            ("3/12", "03"),
            ("12", "12"),
            ("1.5", "01.5"),
            ("2.0", "02"),
            ("A1", "A1"),
            ("007", "007"),
        ] {
            assert_eq!(pad_number(text), padded);
        }
    }
}
