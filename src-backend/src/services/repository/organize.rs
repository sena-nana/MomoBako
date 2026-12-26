//! 按模板批量整理文件：预览新位置、逐步执行、中断后继续或退回、整批退回。
//!
//! - `template`：解析模板，把字段值拼成安全的相对路径；
//! - `preview`：给一批文件分类，只读；
//! - `execute`：把确认的移动登记成一件操作去做，继续和退回；
//! - `disk`：目标文件夹里现在有什么。
//!
//! 一步步移动、断电恢复和退回都是 `operation` 的，整理计划就是其中一种操作。
//!
//! 只支持本地文件夹资源库：恢复要靠磁盘上的实际情况判断走到了哪一步，远端来源给不了这个保证。

use super::*;

mod disk;
mod execute;
mod preview;
mod template;

pub(super) use execute::{list_organize_plans, run_organize, run_organize_plan};
pub(super) use preview::preview_organize;

/// 打开一个可以整理的资源库。
fn open_organizable(
    state: &RepositoryState,
    repo_id: &str,
) -> Result<(RepositoryRecord, Connection), String> {
    let (repo, connection) = revision::open_repository(state, repo_id)?;
    if !repository_supports_local_write_access(&repo) {
        return Err("只有本地文件夹资源库能按模板整理".to_string());
    }
    Ok((repo, connection))
}

/// 整理过程里的日志，都带上资源库编号。
fn log_organize(
    level: &str,
    action: &str,
    message: &str,
    repo_id: &str,
    detail: serde_json::Value,
) {
    crate::app_log!(
        level,
        "repository.organize",
        action,
        message,
        serde_json::json!({ "repoId": repo_id, "detail": detail })
    );
}
