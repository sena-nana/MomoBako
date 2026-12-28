//! 排序字段的写法与 JSON 值的转换。

use super::*;

pub(in super::super) fn metadata_sort_field_key(field: &str) -> Option<&str> {
    const PREFIX: &str = "metadata.";
    if field.len() > PREFIX.len() && field[..PREFIX.len()].eq_ignore_ascii_case(PREFIX) {
        Some(&field[PREFIX.len()..])
    } else {
        None
    }
}

pub(in super::super) fn json_value_to_f64(value: &serde_json::Value) -> Option<f64> {
    value.as_f64().or_else(|| {
        value
            .as_str()
            .map(str::trim)
            .and_then(|value| value.parse::<f64>().ok())
    })
}

pub(in super::super) fn json_value_to_timestamp(
    value: &serde_json::Value,
) -> Option<OffsetDateTime> {
    value
        .as_str()
        .map(str::trim)
        .and_then(parse_rfc3339_timestamp)
}

pub(in super::super) fn parse_rfc3339_timestamp(value: &str) -> Option<OffsetDateTime> {
    OffsetDateTime::parse(value, &Rfc3339).ok()
}

pub(in super::super) fn json_value_to_search_text(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::String(value) => value.clone(),
        _ => value.to_string(),
    }
}

pub(in super::super) fn infer_value_type(value: &serde_json::Value) -> &'static str {
    match value {
        serde_json::Value::String(_) => "string",
        serde_json::Value::Number(_) => "number",
        serde_json::Value::Bool(_) => "boolean",
        _ => "json",
    }
}

pub(in super::super) fn parse_json_column(
    value_json: &str,
) -> Result<serde_json::Value, rusqlite::Error> {
    serde_json::from_str(value_json)
        .map_err(|error| rusqlite::Error::FromSqlConversionFailure(0, Type::Text, Box::new(error)))
}

pub(in super::super) fn parse_json_column_optional(
    value_json: Option<String>,
) -> Result<serde_json::Value, rusqlite::Error> {
    match value_json {
        Some(value) => parse_json_column(&value),
        None => Ok(serde_json::json!({})),
    }
}

pub(in super::super) fn parse_json_column_nullable(
    value_json: Option<String>,
) -> Result<Option<serde_json::Value>, rusqlite::Error> {
    match value_json {
        Some(value) => Ok(Some(parse_json_column(&value)?)),
        None => Ok(None),
    }
}
