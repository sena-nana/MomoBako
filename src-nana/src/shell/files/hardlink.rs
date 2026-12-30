//! 已经建好的硬链接在列表和详情里怎么写。

/// 列表和详情里硬链接状态的文案。没有状态或状态未知时为空串。
pub(crate) fn hardlink_label(state: Option<&str>) -> &'static str {
    match state.unwrap_or("") {
        "primary" => "主归属",
        "linked" => "硬链接关联",
        "copied" | "copiedFallback" => "普通复制",
        "broken" => "关联异常",
        "missing" => "关联缺失",
        _ => "",
    }
}
