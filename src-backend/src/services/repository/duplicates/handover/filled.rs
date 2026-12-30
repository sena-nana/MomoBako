//! 用户填过、留下的那份还没有的字段：作者、系列、标题、自定义字段，哪个字段都算，不照固定的单子。
//!
//! 每个字段是谁填的记在 `metadata.filled_by`，空着的是用户填的（或者以前的库说不清）。插件读出来的、文件名顶上的都算
//! 没填过，用户写的可以换掉它。两边都是用户填的，留下的那份不动。

use super::*;
use crate::services::repository::metadata_origin::THUMBNAIL_PALETTE;
use crate::services::repository::progress::PROGRESS_KEYS;
use crate::services::repository::whole_folder::FOLDER_LEVELS_KEY;

const TITLE: &str = "title";

/// 说的是文件自己、它在哪、什么时候怎么进来的，不跟着走。以前写在这里的收听进度跟着进度表。
const ABOUT_THE_FILE: [&str; 19] = [
    "type",
    "width",
    "height",
    "originalSizeBytes",
    "fileCreatedAt",
    "color",
    "palette",
    THUMBNAIL_PALETTE,
    "durationMs",
    "trackDurationMs",
    "trackPath",
    "workRoot",
    "lyricStatus",
    "addedToLibraryAt",
    "collectedAt",
    "collectedBy",
    "listeningProgress",
    "lastListenedAt",
    FOLDER_LEVELS_KEY,
];

/// 另有规矩的，见 [`merged_metadata`]：标签和网址要并，评分取高的，说明有两个名字。
const MERGED_OTHERWISE: [&str; 9] = [
    TAGS,
    RATING,
    COMMENT,
    NOTE,
    LINK,
    gather::SOURCE_URL,
    gather::PAGE_URL,
    gather::MORE_SOURCE_URLS,
    MANUAL_GROUP_KEY,
];

/// 一份的字段和各是谁填的。
pub(in super::super) struct Filled {
    pub(in super::super) values: Metadata,
    pub(in super::super) origins: Origins,
    /// 文件名，标题和它一样的不算起过名字。
    pub(in super::super) filename: String,
}

impl Filled {
    /// 用户在这个字段里写了东西。
    fn has(&self, key: &str) -> bool {
        let Some(value) = self.values.get(key) else {
            return false;
        };
        !self.origins.contains_key(key) && !is_empty(value) && !self.is_filename(key, value)
    }

    /// 旧库里拿文件名顶上的标题没有记来源，认得出来。
    fn is_filename(&self, key: &str, value: &Value) -> bool {
        let stem = self.filename.rsplit_once('.').map(|(stem, _)| stem);
        key == TITLE
            && value
                .as_str()
                .is_some_and(|title| title == self.filename || Some(title) == stem)
    }
}

/// 空的，或者宿主给的初值。
fn is_empty(value: &Value) -> bool {
    match value {
        Value::Null | Value::Bool(false) => true,
        Value::Bool(true) => false,
        Value::Number(number) => number.as_f64() == Some(0.0),
        Value::String(text) => text.trim().is_empty(),
        Value::Array(items) => items.is_empty(),
        Value::Object(fields) => fields.is_empty(),
    }
}

/// 留下的那份要补上的字段。几份都填过的取排在前面的。
pub(in super::super) fn filled_by_user(mine: &Filled, theirs: &[Filled]) -> Metadata {
    let mut patch = Metadata::new();
    for other in theirs {
        for (key, value) in &other.values {
            let name = key.as_str();
            let elsewhere = ABOUT_THE_FILE.contains(&name)
                || MERGED_OTHERWISE.contains(&name)
                || PROGRESS_KEYS.contains(&name);
            if !elsewhere && !mine.has(name) && other.has(name) && !patch.contains_key(name) {
                patch.insert(key.clone(), value.clone());
            }
        }
    }
    patch
}
