//! 全库查重：内容一样的，和看着像的。
//!
//! - `duplicates/same.rs`：内容和大小都一样的分成组，挑出要留的那份；
//! - `duplicates/part_of.rs`：一份是不是成套东西里的、被谁用着，移走会不会缺东西；
//! - `duplicates/references.rs`：一个文件里写着用到哪些别的文件；
//! - `duplicates/fingerprint.rs`：一张图的指纹和两档门槛；
//! - `duplicates/analysis.rs`：在后台给每张图算指纹，存进 `analysis`；
//! - `duplicates/near.rs`：在十万张指纹里找像的，分成组；
//! - `duplicates/grouped.rs`：分好的组留着，变了才重分；
//! - `duplicates/similar.rs`：看着像的有哪几组、各差在哪；
//! - `duplicates/dismissed.rs`：定过「都留着」「不是一回事」的；
//! - `duplicates/combine.rs`：看着像的合成一组；
//! - `duplicates/merge.rs`：并成一份：核对内容，一组一组并，能停、能整件撤；
//! - `duplicates/handover.rs`：多的那几份有的东西怎么接到留下的那份上；
//! - `duplicates/records.rs`：播放集、快捷入口、进度和封面在操作记录里的样子；
//! - `duplicates/picture.rs`：组里每件素材给画面的那几样，和哪些素材的缩略图就是它自己的画面。

use super::*;

mod analysis;
#[cfg(test)]
mod bounds_tests;
mod combine;
#[cfg(test)]
mod coverage_tests;
mod dismissed;
mod fingerprint;
#[cfg(test)]
mod group_tests;
mod grouped;
mod handover;
#[cfg(test)]
mod library_tests;
mod merge;
#[cfg(test)]
mod merge_tests;
mod near;
mod part_of;
#[cfg(test)]
mod part_of_tests;
mod picture;
mod records;
#[cfg(test)]
mod reference_tests;
mod references;
mod same;
#[cfg(test)]
mod scale_tests;
mod similar;
#[cfg(test)]
mod similar_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod turn_tests;

pub(super) use self::dismissed::DISMISSED;
pub(super) use self::records::{COVER, PLAYLIST_ITEM, PROGRESS, SHORTCUT};
