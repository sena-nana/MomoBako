//! 合集和手动次序。
//!
//! 合集是一组素材的名单，不动文件；次序是素材在一个合集或文件夹里排第几。两样都在 `placements` 里：合集的一行既是
//! 名单也是次序，文件夹的一行只是次序。改它们都从 [`Operation::change_records`] 走，才能撤销。

use super::*;

mod records;

pub(super) use self::records::{COLLECTION, PLACEMENT, PLACEMENT_ORDER};
