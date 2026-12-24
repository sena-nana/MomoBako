//! 联网查信息的句子。字段名、服务名和次数都从插件清单来，不为某个服务写死。

use super::super::field_labels::field_label;
use crate::backend::services::repository::LookupProvider;

/// 「标题、艺术家和专辑」。
fn join(keys: &[String], last: &str) -> String {
    let labels = keys.iter().map(|key| field_label(key)).collect::<Vec<_>>();
    match labels.split_last() {
        None => String::new(),
        Some((only, [])) => only.to_string(),
        Some((tail, rest)) => format!("{}{last}{tail}", rest.join("、")),
    }
}

/// 按钮下面的说明：会发出去的字段，一个不少。
pub(super) fn notice(provider: &LookupProvider) -> String {
    format!(
        "会发送{}，不发送文件名和路径。",
        join(&provider.query_fields, "和")
    )
}

/// 查的时候为什么慢，和取消了会怎样。
pub(super) fn pace(provider: &LookupProvider) -> String {
    let rate = provider.requests_per_second;
    let limit = if rate < 1.0 {
        format!("每 {} 秒只让查一次", (1.0 / rate).ceil())
    } else if rate < 2.0 {
        "每秒只让查一次".to_string()
    } else {
        format!("每秒只让查 {} 次", rate.floor())
    };
    format!("{} {limit}。取消后，已经查到的会留着。", provider.label)
}

pub(super) fn not_found(provider: &LookupProvider) -> String {
    let noun = if provider.library_kinds.iter().any(|kind| kind == "audio") {
        "录音"
    } else {
        "结果"
    };
    let keys = &provider.query_fields[..provider.query_fields.len().min(2)];
    format!("没有找到匹配的{noun}。改一下{}再试。", join(keys, "或"))
}

/// 缺必填的字段。标题还是导入时的文件名也算没有。
pub(super) fn missing(provider: &LookupProvider) -> String {
    let keys = if provider.required_fields.is_empty() {
        &provider.query_fields
    } else {
        &provider.required_fields
    };
    format!("还没有填{}，不能查。文件名不会发出去。", join(keys, "和"))
}

pub(super) fn unreachable(provider: &LookupProvider) -> String {
    format!("连不上 {}。检查网络后重试。", provider.label)
}

pub(super) fn throttled(provider: &LookupProvider) -> String {
    format!("{} 暂时不让查。过一会儿再重试。", provider.label)
}

/// 「匹配 96%」。候选没写匹配度时是空的。
pub(super) fn matched(confidence: Option<f64>) -> String {
    confidence
        .map(|value| format!("匹配 {}%", (value.clamp(0.0, 1.0) * 100.0).round()))
        .unwrap_or_default()
}
