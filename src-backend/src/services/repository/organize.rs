//! 按模板批量整理文件：预览新位置、逐步执行、中断后继续或退回、整批退回。
//!
//! - `template`：解析模板，把字段值拼成安全的相对路径；
//! - `preview`：给一批文件分类，只读；
//! - `plan`：把确认的移动排成先后不打架的步骤；
//! - `store`：`organize_plans`、`organize_steps` 两张表；
//! - `execute`：照步骤移动、恢复和退回；
//! - `disk`：不覆盖的改名和磁盘上的实际情况。
//!
//! 只支持本地文件夹资源库：恢复要靠磁盘上的实际情况判断走到了哪一步，远端来源给不了这个保证。

use super::*;

mod disk;
mod execute;
mod plan;
mod preview;
mod store;
mod template;

pub(super) use execute::{run_organize, run_organize_plan, settle_interrupted_steps};
pub(super) use preview::preview_organize;
pub(super) use store::list_organize_plans;

/// 目标位置被占时的说法，预览和执行共用。
const TARGET_TAKEN: &str = "目标位置已有同名文件";
/// 源文件不见了时的说法。
const SOURCE_GONE: &str = "文件不在原处了";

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
