//! 插件调用失败时的错误码和原因。
//!
//! 界面调用把 [`PluginCallError`] 原样交给宿主；普通插件调用沿用文字错误，由 `Display` 转成
//! `插件调用失败（{code}）：{message}`。插件自己写的原因不加前缀，界面能直接显示。

use serde::Serialize;

/// 插件处理函数自己交回的错误，和插件 SDK 的 `PLUGIN_CALL_FAILED` 一致。
pub const PLUGIN_CALL_FAILED: &str = "momobako.plugin_call_failed";
pub const PLUGIN_UNAVAILABLE: &str = "momobako.plugin_unavailable";
pub const PERMISSION_DENIED: &str = "momobako.permission_denied";

pub const PROCESS_EXITED: &str = "momobako.process_exited";
pub const PROCESS_TIMEOUT: &str = "momobako.process_timeout";
pub const PROCESS_INVALID_RESPONSE: &str = "momobako.process_invalid_response";
pub const PROCESS_QUEUE_ABORTED: &str = "momobako.process_queue_aborted";
pub const PROCESS_BACKOFF: &str = "momobako.process_backoff";
pub const PROCESS_UNAVAILABLE: &str = "momobako.process_unavailable";
pub const RESPONSE_TOO_LARGE: &str = "momobako.response_too_large";

pub const UI_INVALID_REQUEST: &str = "momobako.ui_invalid_request";
pub const UI_UNSUPPORTED: &str = "momobako.ui_unsupported";
pub const UI_UNTRUSTED: &str = "momobako.ui_untrusted";
pub const UI_ASSET_NOT_FOUND: &str = "momobako.ui_asset_not_found";
/// 资源库的存储缺失、损坏或版本旧。界面调用只读，不在这里重建或升级。
pub const UI_REPOSITORY_UNAVAILABLE: &str = "momobako.ui_repository_unavailable";
pub const UI_TIMEOUT: &str = "momobako.ui_timeout";
pub const UI_CANCELLED: &str = "momobako.ui_cancelled";
pub const UI_BUSY: &str = "momobako.ui_busy";
pub const UI_STALE_RESPONSE: &str = "momobako.ui_stale_response";
pub const UI_INVALID_RESPONSE: &str = "momobako.ui_invalid_response";

/// 一次插件调用失败的原因。`code` 是上面的错误码，合同见 `docs/api-design.md`。
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PluginCallError {
    pub code: String,
    pub message: String,
}

impl PluginCallError {
    pub(crate) fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.to_string(),
            message: message.into(),
        }
    }
}

impl std::fmt::Display for PluginCallError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.code == PLUGIN_CALL_FAILED {
            formatter.write_str(&self.message)
        } else {
            write!(formatter, "插件调用失败（{}）：{}", self.code, self.message)
        }
    }
}

/// 文字错误是不是宿主因为缺权限拒绝的，只认宿主自己的前缀，插件写的原因里带错误码不算。
pub(crate) fn is_permission_denied(error: &str) -> bool {
    error.starts_with(&format!("插件调用失败（{PERMISSION_DENIED}）"))
}

/// 文字错误是不是「这次调用没有发给插件，过一会儿可以再发」：刚失败过还不能重启，或者排队时进程失效。
pub(crate) fn was_not_sent(error: &str) -> bool {
    is_process_backoff(error)
        || error.starts_with(&format!("插件调用失败（{PROCESS_QUEUE_ABORTED}）"))
}

/// 文字错误是不是「这次调用让插件进程结束了」：自己退出、超时，或者响应读不懂被宿主结束。
pub(crate) fn ends_process(error: &str) -> bool {
    [PROCESS_EXITED, PROCESS_TIMEOUT, PROCESS_INVALID_RESPONSE]
        .iter()
        .any(|code| error.starts_with(&format!("插件调用失败（{code}）")))
}

/// 文字错误是不是宿主写的。插件处理函数自己交回的原因不加前缀。
pub(crate) fn is_host_error(error: &str) -> bool {
    error.starts_with("插件调用失败（")
}

/// 文字错误是不是「刚失败过，还不能重新启动」，等一会儿再调用就行。同样只认宿主的前缀。
pub(crate) fn is_process_backoff(error: &str) -> bool {
    error.starts_with(&format!("插件调用失败（{PROCESS_BACKOFF}）"))
}

impl From<PluginCallError> for String {
    fn from(error: PluginCallError) -> Self {
        error.to_string()
    }
}
