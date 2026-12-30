//! 操作记录：做过的每一件事都先登记、再执行，断电以后能接着做或退回，也能整件撤销、重做。
//!
//! - `store`：`operations`、`operation_items` 两张表；
//! - `arrange`：把一批移动排成先后不打架的步骤；
//! - `contents`：放进来的文件夹里当时有什么，后来变过的怎么只收一部分；
//! - `place`：东西现在在哪、怎么搬、搬完怎么记进资源库；
//! - `run`：照步骤做、退回、断掉以后接着做；
//! - `step`：一份素材有的东西接给另一份、自己进回收站，算一组；
//! - `group`：同一组的几项要么都做、要么都不做；
//! - `edits`：改元数据和别的行，跟着登记写在一起；
//! - `metadata`：元数据的恢复；
//! - `records`：素材以外的行怎么登记和恢复；
//! - `undo`：撤销、重做；
//! - `summary`：「最近做过的事」怎么说；
//! - `recover`：上次断掉的怎么收拾；
//! - `lock`：同一个资源库同时只有一个进程在动；
//! - `turn`：做很久的事隔一会儿让出写锁；
//! - `disk`：不覆盖的改名和磁盘上的实际情况；
//! - `upgrade`：旧整理计划转成操作，补上后来加的列。
//!
//! # 怎么登记一件事
//!
//! 所有改动文件和元数据的地方都走 [`Operation`]，拿着资源库写锁调用。一件事不管动几项，只开一个：
//!
//! ```ignore
//! let origin = Origin::app("某个程序"); // 用户自己在界面里做的用 state.desktop_origin()
//! let mut operation = Operation::begin(state, repo_id, origin, OperationKind::Import, move |count| {
//!     format!("某个程序收进来 {count} 项")
//! })?;
//! // 1. 写文件以前先说要写到哪。都得是现在还没有的位置，文件夹整个算一项。
//! operation.expect(&[Expected::file("收集/a.png"), Expected::new("收集/b", true)])?;
//! // 2. 把文件写进去：先写临时文件，写完整了再改成正式名字。件数多的每写好一样报一声，之后用户改了它也认得出。
//! operation.placed("收集/a.png")?;
//! // 3. 同步索引以后核对哪些真的写成了，记下素材编号。
//! operation.settle()?;
//! // 4. 收尾。没有做成任何一项时不留记录，交回空的。
//! let operation_id = operation.finish(Some("来自 example.com".to_string()))?;
//! ```
//!
//! 移动、改名用 [`Operation::relocate`]，进出回收站用 [`Operation::trash`]、[`Operation::restore`]，改元数据用
//! [`Operation::change_metadata`]、[`Operation::patch_asset`]，都不用自己登记。哪一步出错返回都不要紧：放下
//! `Operation` 时照磁盘上的实际情况收尾，写成了的留在记录里能撤，没写成的划掉，不用记得先 `settle`。

use super::*;

mod arrange;
mod contents;
mod disk;
mod edits;
mod group;
mod handle;
mod lock;
mod metadata;
mod place;
mod records;
mod recover;
mod run;
mod slices;
mod step;
mod store;
mod summary;
mod turn;
mod undo;
mod upgrade;

pub(super) use self::arrange::{arrange, is_temporary, Relocation};
pub(super) use self::disk::{
    file_stamp, flush_folders, folded, occupied, rename_without_replacing, same_content,
};
pub(super) use self::group::Kept;
pub(super) use self::handle::{journeys, Expected, Operation};
pub(super) use self::metadata::latest_revision;
pub(super) use self::place::Site;
pub(super) use self::records::{RecordKind, Row, Touched, CHANGED_SINCE};
pub(super) use self::recover::{recover_operations, settle_interrupted_steps};
pub(super) use self::slices::Slices;
pub(super) use self::store::{
    find_headers, load_items, Header, Item, ItemState, Place, Stamp, What,
};
pub(super) use self::summary::{list_operations, peek_operation, Named};
#[cfg(test)]
pub(crate) use self::turn::{rest_at_every_step, Alone};
pub(crate) use self::turn::{Pace, WriteHold};
pub(super) use self::undo::{apply_operation, carry_on, load_asset_availability, progress};
pub(super) use self::upgrade::{add_group_parts, convert_organize_plans, has_group_parts};

use self::contents::{
    contents_of, is_system_file, load_contents, remove_bare_folder, save_contents,
    split_changed_folders, Contents,
};
use self::disk::occupied_as_spelled;
use self::group::insert_group;
use self::handle::counted;
use self::lock::OperationLock;
use self::place::{write_folder_record, Whereabouts};
pub(super) use self::run::set_durable;
pub(super) use self::run::Direction;
use self::run::{note_added, Rests, Runner};
use self::store::{
    assets_put_in_trash, delete_operation, insert_header, insert_item, keep_newest, load_header,
    load_unsettled_items, newest_sequence, next_position, next_undone_sequence, prune, put_last,
    save_header, save_item, save_record, visit_items,
};
use self::turn::Lent;

/// 目标位置被占时的说法，预览和执行共用。
pub(super) const TARGET_TAKEN: &str = "目标位置已有同名文件";
/// 源文件不见了时的说法。
pub(super) const SOURCE_GONE: &str = "文件不在原处了";
/// 回收站里也没有了。
const GONE_FOR_GOOD: &str = "已经彻底删掉，回不来";
/// 从回收站放回去过了，不归这件事管了。
const LEFT_TRASH: &str = "已经不在回收站里了";

/// 一件事是谁做的。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Origin {
    actor: String,
    /// 哪一次打开的程序；只有用户在界面里做的有，Ctrl+Z 靠它认。
    session_id: Option<String>,
}

impl Origin {
    /// 用户在界面里做的。
    const UI: &'static str = "ui";

    /// 浏览器扩展收进来的。
    pub(super) fn extension() -> Self {
        Self::outside("extension".to_string())
    }

    /// 别的程序做的。
    pub(super) fn app(name: &str) -> Self {
        Self::outside(format!("app:{name}"))
    }

    /// 是不是配过对的程序或扩展做的。
    pub(super) fn is_other_program(&self) -> bool {
        self.actor == "extension" || self.actor.starts_with("app:")
    }

    /// 监视文件夹自己收的。
    pub(super) fn watch() -> Self {
        Self::outside("watch".to_string())
    }

    fn outside(actor: String) -> Self {
        Self {
            actor,
            session_id: None,
        }
    }
}

impl RepositoryState {
    /// 用户在这个窗口里做的。
    pub(super) fn desktop_origin(&self) -> Origin {
        Origin {
            actor: Origin::UI.to_string(),
            session_id: Some(self.session_id.clone()),
        }
    }
}

/// 不会重复的编号。
pub(super) fn unique_suffix(seed: &str) -> String {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let count = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    sha256_hex(&[
        seed.as_bytes(),
        now_rfc3339().as_bytes(),
        &std::process::id().to_le_bytes(),
        &count.to_le_bytes(),
    ])
}

/// 路径最后那一段名字。
pub(super) fn entry_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// 操作记录的日志，都带上资源库编号。
fn log_operation(
    level: &str,
    action: &str,
    message: &str,
    repo_id: &str,
    detail: serde_json::Value,
) {
    crate::app_log!(
        level,
        "repository.operation",
        action,
        message,
        serde_json::json!({ "repoId": repo_id, "detail": detail })
    );
}
