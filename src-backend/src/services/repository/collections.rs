//! 合集和手动次序。
//!
//! 合集是一组素材的名单，不动文件；次序是素材在一个合集或文件夹里排第几。两样都在 `placements` 里：合集的一行既是
//! 名单也是次序，文件夹的一行只是次序。改它们都从 [`Operation::change_records`] 走，才能撤销。

use super::*;

mod arrange;
mod edit;
mod gone;
mod list;
mod rank;
mod records;

pub(super) use self::arrange::{arrange, set_manual_order};
pub(super) use self::edit::{
    add_members, delete_collection, ensure_collection, save_collection, set_collection_members,
};
pub(super) use self::gone::TrashContents;
pub(super) use self::list::{asset_collections, list_collections, members, places};
pub(super) use self::records::{Container, ContainerKind, COLLECTION, PLACEMENT, PLACEMENT_ORDER};

use self::list::load_collections;
use self::records::{exists, refuse_parent, set_rank};
use super::operation::Touched;

/// 按手动排的次序看，这一项在排序里的写法。
pub(super) const MANUAL_SORT: &str = "manual";
