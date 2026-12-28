//! 把一个文件的某个字段收成可以比较、可以计数的取值，供分面、分组和精确筛选共用。

use super::*;

/// 一个取值：`key` 用来比较（去掉首尾空白、不分大小写），`label` 是原样的文字。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct FieldValue {
    pub key: String,
    pub label: String,
}

impl FieldValue {
    pub(super) fn of(label: &str) -> Option<Self> {
        let label = label.trim();
        (!label.is_empty()).then(|| Self {
            key: label.to_lowercase(),
            label: label.to_string(),
        })
    }
}

/// 拆开字段写法里的归并方式：`shotAt:month` 是键 `shotAt` 按月。
pub(super) fn split_field(field: &str) -> (&str, Option<&str>) {
    match field.rsplit_once(':') {
        Some((key, bucket @ ("year" | "month"))) => (key, Some(bucket)),
        _ => (field, None),
    }
}

/// 清单里写的 `extension` 就是条件里的 `asset.extension`。
pub(super) fn canonical_field(field: &str) -> &str {
    match field {
        "extension" => "asset.extension",
        field => field,
    }
}

/// 一个文件这个字段的全部取值，去掉重复。列表字段每一项算一个值；没有值时是空的。
pub(super) fn field_values(
    asset: &AssetSummary,
    metadata: &BTreeMap<String, serde_json::Value>,
    field: &str,
) -> Vec<FieldValue> {
    let (key, bucket) = split_field(field.trim());
    let mut texts = Vec::new();
    match (canonical_field(key), metadata.get(key)) {
        ("asset.extension", _) => texts.push(asset.extension.clone()),
        ("tags", _) => texts.extend(asset.tags.iter().cloned()),
        (_, Some(value)) => push_texts(value, &mut texts),
        (_, None) => {}
    }
    let mut values = Vec::<FieldValue>::new();
    for text in texts {
        let text = match bucket {
            Some(bucket) => match date_bucket(&text, bucket) {
                Some(text) => text,
                None => continue,
            },
            None => text,
        };
        if let Some(value) = FieldValue::of(&text) {
            if !values.iter().any(|item| item.key == value.key) {
                values.push(value);
            }
        }
    }
    values
}

/// 标量按显示的文字收，列表展开一层；对象不算取值。
fn push_texts(value: &serde_json::Value, texts: &mut Vec<String>) {
    match value {
        serde_json::Value::Array(items) => {
            for item in items.iter().filter(|item| !item.is_array()) {
                push_texts(item, texts);
            }
        }
        serde_json::Value::String(text) => texts.push(text.clone()),
        serde_json::Value::Number(number) => texts.push(number.to_string()),
        serde_json::Value::Bool(flag) => texts.push(flag.to_string()),
        serde_json::Value::Null | serde_json::Value::Object(_) => {}
    }
}

/// 日期文字归并到年（`2026`）或月（`2026-10`）。认 `2026-10-18…`、`2026/10/18…`、`2026:10:18…`。
pub fn date_bucket(text: &str, bucket: &str) -> Option<String> {
    let text = text.trim();
    let year = text
        .get(..4)
        .filter(|year| year.bytes().all(|byte| byte.is_ascii_digit()) && *year != "0000")?;
    if bucket == "year" {
        return Some(year.to_string());
    }
    if !matches!(text.as_bytes().get(4), Some(b'-' | b'/' | b':' | b'.')) {
        return None;
    }
    let digits = text[5..]
        .bytes()
        .take_while(u8::is_ascii_digit)
        .take(2)
        .count();
    let month = text[5..5 + digits].parse::<u8>().ok()?;
    (1..=12)
        .contains(&month)
        .then(|| format!("{year}-{month:02}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn date_buckets_accept_common_separators_and_reject_noise() {
        assert_eq!(
            date_bucket("2026/12/01 10:20", "month").as_deref(),
            Some("2026-12")
        );
        assert_eq!(date_bucket("2026-7-1", "month").as_deref(), Some("2026-07"));
        assert_eq!(date_bucket("2026:07:01", "year").as_deref(), Some("2026"));
        assert_eq!(date_bucket("2026", "year").as_deref(), Some("2026"));
        for noise in [
            "2026",
            "2026-13-01",
            "2026年7月",
            "去年夏天",
            "0000:00:00",
            "",
        ] {
            assert_eq!(date_bucket(noise, "month"), None, "{noise}");
        }
        assert_eq!(split_field("shotAt:month"), ("shotAt", Some("month")));
        assert_eq!(split_field("a:b"), ("a:b", None));
    }
}
