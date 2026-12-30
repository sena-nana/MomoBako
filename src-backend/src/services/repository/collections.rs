//! 合集和手动次序。
//!
//! 合集是一组素材的名单，不动文件；次序是素材在一个合集或文件夹里排第几。两样都在 `placements` 里：合集的一行既是
//! 名单也是次序，文件夹的一行只是次序。改它们都从 [`Operation::change_records`] 走，才能撤销。

use super::*;

mod arrange;
mod edit;
mod gone;
mod list;
mod nudge;
mod plan;
mod rank;
mod records;
mod spot;
mod steps;

#[cfg(test)]
pub(super) use self::arrange::always_slice;
pub(crate) use self::arrange::OrderTask;
pub(super) use self::edit::{
    add_members, delete_collection, ensure_collection, save_collection, set_collection_members,
};
pub(super) use self::gone::{settle_purges, TrashContents};
pub(super) use self::list::{asset_collections, list_collections, members, places, OrderPlace};
pub(super) use self::records::{
    Container, ContainerKind, COLLECTION, COLLECTION_MEMBERS, PLACEMENT, PLACEMENT_ORDER,
};

pub(super) use self::steps::{
    order_steps, rank_in_motion, settled_placement, taken_out_during, touch_leaving,
    write_order_step, Rerank,
};

use self::list::load_collections;
use self::records::{exists, refuse_parent, replace_rank, set_rank};
use self::steps::last_rank;
use super::operation::{Site, Touched};
use super::whole_folder::DirectlyIn;

const NOT_HERE: &str = "要排的素材已经不在这里了";
const SPOT_GONE: &str = "排到的那个位置已经不在这里了";

/// 按手动排的次序看，这一项在排序里的写法。
pub(super) const MANUAL_SORT: &str = "manual";
