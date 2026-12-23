//! 目录列表的排序：把请求里的 `sort` 收成固定的字段和方向，再排目录条目。
//!
//! 排序在分页以前做，同一个目录各页才接得上。普通目录和回收站的条目类型不同，共用同一套比较规则。

use std::cmp::Ordering;

use super::*;

/// 能排的字段。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SortField {
    Name,
    ModifiedAt,
    SizeBytes,
    Extension,
}

/// 校验过的目录排序。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct DirectorySort {
    field: SortField,
    descending: bool,
}

impl DirectorySort {
    /// 解析请求里的排序。字段或方向不认识时报错，不悄悄换成默认顺序。
    pub(super) fn parse(sort: &SearchSort) -> Result<Self, String> {
        let field = match sort.field.trim() {
            "name" => SortField::Name,
            "modifiedAt" => SortField::ModifiedAt,
            "sizeBytes" => SortField::SizeBytes,
            "extension" => SortField::Extension,
            other => return Err(format!("unsupported file browser sort field: {other}")),
        };
        let descending = match sort.direction.trim() {
            "asc" => false,
            "desc" => true,
            other => return Err(format!("unsupported file browser sort direction: {other}")),
        };
        Ok(Self { field, descending })
    }
}

/// 排序要读的几项。
pub(super) trait SortableEntry {
    fn is_directory(&self) -> bool;
    fn name(&self) -> &str;
    fn path(&self) -> &str;
    fn modified_at(&self) -> Option<&str>;
    fn size_bytes(&self) -> Option<i64>;
    fn extension(&self) -> Option<&str>;
}

macro_rules! sortable_entry {
    ($entry:ty, $directory:expr) => {
        impl SortableEntry for $entry {
            fn is_directory(&self) -> bool {
                $directory(self)
            }

            fn name(&self) -> &str {
                &self.name
            }

            fn path(&self) -> &str {
                &self.path
            }

            fn modified_at(&self) -> Option<&str> {
                self.modified_at.as_deref()
            }

            fn size_bytes(&self) -> Option<i64> {
                self.size_bytes
            }

            fn extension(&self) -> Option<&str> {
                self.extension.as_deref()
            }
        }
    };
}

sortable_entry!(FileSystemEntry, |entry: &FileSystemEntry| matches!(
    entry.kind,
    FileSystemEntryKind::Directory
));
sortable_entry!(FileBrowserEntry, |entry: &FileBrowserEntry| entry.kind
    == "directory");

/// 按 `sort` 排目录条目；没有排序时保持原来的顺序。
///
/// 比较分三步：文件夹始终在文件前面；再比所选字段，方向只作用在这一步，没有值的两个方向都排在最后；
/// 分不出先后的按名称、再按路径，保证每一页的切分稳定。
pub(super) fn sort_directory_entries<T: SortableEntry>(
    entries: &mut [T],
    sort: Option<DirectorySort>,
) {
    let Some(sort) = sort else {
        return;
    };
    let mut order = |left: &T, right: &T| {
        right
            .is_directory()
            .cmp(&left.is_directory())
            .then_with(|| compare_field(left, right, sort))
            .then_with(|| folded(left.name()).cmp(&folded(right.name())))
            .then_with(|| left.path().cmp(right.path()))
    };
    entries.sort_by(&mut order);
}

/// 没有指定排序时一页内的默认次序：文件夹在前，再按路径。
pub(super) fn sort_page_by_path(entries: &mut [FileSystemEntry]) {
    entries.sort_by(|left, right| {
        right
            .is_directory()
            .cmp(&left.is_directory())
            .then_with(|| folded(&left.path).cmp(&folded(&right.path)))
    });
}

fn compare_field<T: SortableEntry>(left: &T, right: &T, sort: DirectorySort) -> Ordering {
    match sort.field {
        SortField::Name => directed(
            Some(folded(left.name())),
            Some(folded(right.name())),
            sort.descending,
        ),
        SortField::ModifiedAt => directed(
            left.modified_at().and_then(parse_rfc3339_timestamp),
            right.modified_at().and_then(parse_rfc3339_timestamp),
            sort.descending,
        ),
        SortField::SizeBytes => directed(left.size_bytes(), right.size_bytes(), sort.descending),
        SortField::Extension => directed(
            left.extension().map(folded),
            right.extension().map(folded),
            sort.descending,
        ),
    }
}

/// 有值的按方向比，没有值的总在后面。
fn directed<K: Ord>(left: Option<K>, right: Option<K>, descending: bool) -> Ordering {
    match (left, right) {
        (Some(left), Some(right)) if descending => right.cmp(&left),
        (Some(left), Some(right)) => left.cmp(&right),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

fn folded(text: &str) -> String {
    text.to_lowercase()
}
