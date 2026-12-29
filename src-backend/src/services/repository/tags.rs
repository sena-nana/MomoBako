//! 标签管理：一页看全、改名、合并、删掉。
//!
//! 素材的标签在它自己的元数据里，这里管的是把一个名字从所有写着它的地方一起改掉。
//!
//! - `query`：有哪些标签，一个标签用在哪；
//! - `rewrite`：每一处各自怎么改写，纯函数。

use super::*;

mod query;
mod rewrite;

pub(super) use query::{describe_tag, list_tags, preview_tag_change};
pub(super) use rewrite::{tag_key, Renames};
