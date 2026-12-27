//! 带版本的文件行。
//!
//! 一个文件夹、一次查询或库类型视图里可能有几万行，每次写投影都从头比一遍太慢。这里记下行变过没有：
//! 随便改（`DerefMut`）就换一个新版本，读的一方整份重算；用 [`RowList::edit_where`] 只改几行时版本不变，
//! 改过的下标记在 `edits`，读的一方只重算这几行。版本号全程序不重复，两份列表不会认混。

use std::ops::{Deref, DerefMut};
use std::sync::atomic::{AtomicU64, Ordering};

use super::FileRow;

static VERSIONS: AtomicU64 = AtomicU64::new(1);

fn next_version() -> u64 {
    VERSIONS.fetch_add(1, Ordering::Relaxed)
}

#[derive(Clone, Debug)]
pub(in crate::shell) struct RowList {
    rows: Vec<FileRow>,
    version: u64,
    edits: Vec<usize>,
}

impl Default for RowList {
    fn default() -> Self {
        Vec::new().into()
    }
}

impl From<Vec<FileRow>> for RowList {
    fn from(rows: Vec<FileRow>) -> Self {
        Self {
            rows,
            version: next_version(),
            edits: Vec::new(),
        }
    }
}

impl FromIterator<FileRow> for RowList {
    fn from_iter<T: IntoIterator<Item = FileRow>>(rows: T) -> Self {
        rows.into_iter().collect::<Vec<_>>().into()
    }
}

impl IntoIterator for RowList {
    type Item = FileRow;
    type IntoIter = std::vec::IntoIter<FileRow>;

    fn into_iter(self) -> Self::IntoIter {
        self.rows.into_iter()
    }
}

impl Deref for RowList {
    type Target = Vec<FileRow>;

    fn deref(&self) -> &Self::Target {
        &self.rows
    }
}

impl DerefMut for RowList {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.version = next_version();
        self.edits.clear();
        &mut self.rows
    }
}

impl<'a> IntoIterator for &'a RowList {
    type Item = &'a FileRow;
    type IntoIter = std::slice::Iter<'a, FileRow>;

    fn into_iter(self) -> Self::IntoIter {
        self.rows.iter()
    }
}

impl<'a> IntoIterator for &'a mut RowList {
    type Item = &'a mut FileRow;
    type IntoIter = std::slice::IterMut<'a, FileRow>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter_mut()
    }
}

/// 现在画出来的那些行的版本，见 `FilesState::listed_version`。
#[derive(Clone, Debug, PartialEq)]
pub(in crate::shell) struct ListedVersion {
    pub(super) rows: u64,
    pub(super) edits: usize,
    pub(super) hidden: bool,
    /// 视图只列一部分时，是哪个视图照第几份查询结果定的。
    pub(super) view: Option<(String, u64)>,
}

impl RowList {
    pub(in crate::shell) fn version(&self) -> u64 {
        self.version
    }

    /// 这个版本里改过的下标，按先后，可能重复。
    pub(in crate::shell) fn edits(&self) -> &[usize] {
        &self.edits
    }

    /// 只改符合的行，返回改了几行。
    pub(in crate::shell) fn edit_where(
        &mut self,
        matches: impl Fn(&FileRow) -> bool,
        mut edit: impl FnMut(&mut FileRow),
    ) -> usize {
        // 记的比行还多时不如整份重算。
        if self.edits.len() > self.rows.len() {
            self.edits.clear();
            self.version = next_version();
        }
        let before = self.edits.len();
        for (index, row) in self.rows.iter_mut().enumerate() {
            if matches(row) {
                edit(row);
                self.edits.push(index);
            }
        }
        self.edits.len() - before
    }
}
