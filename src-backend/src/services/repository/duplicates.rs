//! 全库查重：内容一样的，和看着像的。
//!
//! - `duplicates/same.rs`：内容和大小都一样的分成组，挑出要留的那份；
//! - `duplicates/fingerprint.rs`：一张图的指纹和两档门槛；
//! - `duplicates/near.rs`：在十万张指纹里找像的，分成组；
//! - `duplicates/picture.rs`：组里每件素材给画面的那几样，和哪些素材的缩略图就是它自己的画面。

use super::*;

mod fingerprint;
#[cfg(test)]
mod library_tests;
mod near;
mod picture;
mod same;
#[cfg(test)]
mod tests;
