//! 条件树：字段目录、逐条判断、搜索框写法的解析，以及旧筛选的转换。
//!
//! 每个条件的结果是「是、不是、不知道」三种。认不出的字段和比较算「不知道」，一直往上传，
//! 放在 `none` 里也不会变成「全部通过」；只有明确为「是」的才列出来。

mod evaluate;
mod fields;
mod legacy;
mod parse;

pub(super) use self::evaluate::{
    evaluate, is_blank, time_value, unread_conditions, Moment, Subject, Test, Verdict,
};
pub(super) use self::fields::{field_type, FieldType, HOST_FIELDS};
pub(super) use self::legacy::{
    convert_filter, convert_folders, read_smart_folders, LegacyFilter, LegacyFolder,
};
pub use self::parse::parse_query;

use super::*;

#[cfg(test)]
mod legacy_tests;
#[cfg(test)]
mod tests;
