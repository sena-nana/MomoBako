//! 标签管理：一页看全、改名、合并、删掉。
//!
//! 素材的标签在它自己的元数据里，这里管的是把一个名字从所有写着它的地方一起改掉。
//!
//! - `query`：有哪些标签，一个标签用在哪；
//! - `rewrite`：每一处各自怎么改写，纯函数；
//! - `records`：标签、标签组、条件、文件夹标签、动作和监视规则在操作记录里的样子；
//! - `step`：撤销、重做时一处标签怎么走一步；
//! - `follow`：撤销、重做改名时，标签组照用户后来放的走；
//! - `names`：并过的旧名字指向谁，没改完的名字先不让动；
//! - `manage`：颜色、分组；
//! - `change`：改名、合并、删除的长任务。

use super::*;

mod change;
mod follow;
mod manage;
mod names;
mod query;
mod records;
mod rewrite;
mod step;

pub(crate) use change::TagChange;
#[cfg(test)]
pub(super) use manage::new_group_id;
pub(super) use manage::{delete_tag_group, save_tag, save_tag_group};
pub(super) use names::{forget_change_of, keep_tag, pointers, resolve_tag};
pub(super) use query::{describe_tag, list_tags, preview_tag_change, valid_tag};
pub(super) use records::{
    kept_in_source, write_back, ACTION, FOLDER_TAGS, SMART_FOLDER, TAG_GROUP, TAG_GROUP_MEMBER,
    TAG_INFO, WATCH_TAGS,
};
pub use rewrite::tag_key;
pub(super) use rewrite::Renames;
pub(super) use step::{step_record, TagStep};
