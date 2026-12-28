//! 带版本的文件行。
//!
//! 一个文件夹、一次查询或库类型视图里可能有几万行，每次写投影都从头比一遍太慢。这里记下行变过没有：
//! 随便改（`DerefMut`）就换一个新版本，读的一方整份重算；用 [`RowList::edit_where`] 只改几行时版本不变，
//! 改过的下标记在 `edits`，读的一方只重算这几行。版本号全程序不重复，两份列表不会认混。
//!
//! 缩略图陆续回来时一直在改行，可是取用的说明、大小这些用不着缩略图。它们看 [`RowList::facts`]：改到了它们用的
//! 东西才换。

use std::collections::HashMap;
use std::ops::{Deref, DerefMut};
use std::sync::atomic::{AtomicU64, Ordering};

use super::FileRow;
use crate::shell::media_formats::is_picture;

static VERSIONS: AtomicU64 = AtomicU64::new(1);

fn next_version() -> u64 {
    VERSIONS.fetch_add(1, Ordering::Relaxed)
}

#[derive(Clone, Debug)]
pub(in crate::shell) struct RowList {
    rows: Vec<FileRow>,
    version: u64,
    edits: Vec<usize>,
    facts: u64,
}

/// 补缩略图时可能跟着变、又不是缩略图的：图片的宽高（估导出大小用），和来源网址。
fn facts(row: &FileRow) -> (Option<(u32, u32)>, Option<String>) {
    let extension = row.extension.as_deref().unwrap_or_default();
    let extension = extension.trim_start_matches('.').to_lowercase();
    let pixels = is_picture(&extension).then_some((row.pixel_width, row.pixel_height));
    let url = row.metadata.get("sourceUrl").and_then(|url| url.as_str());
    (pixels, url.map(str::to_string))
}

impl Default for RowList {
    fn default() -> Self {
        Vec::new().into()
    }
}

impl From<Vec<FileRow>> for RowList {
    fn from(rows: Vec<FileRow>) -> Self {
        let version = next_version();
        Self {
            rows,
            version,
            edits: Vec::new(),
            facts: version,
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
        self.facts = self.version;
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

/// 现在画出来的那些行是第几版，只换了缩略图的不算，见 `FilesState::listed_version`。
#[derive(Clone, Debug, PartialEq)]
pub(in crate::shell) struct ListedVersion {
    pub(super) facts: u64,
    pub(super) hidden: bool,
    /// 视图只列一部分时，是哪个视图照第几份查询结果定的。
    pub(super) view: Option<(String, u64)>,
}

impl RowList {
    pub(in crate::shell) fn version(&self) -> u64 {
        self.version
    }

    /// 缩略图以外的内容是第几版。
    pub(super) fn facts(&self) -> u64 {
        self.facts
    }

    /// 这个版本里改过的下标，按先后，可能重复。
    pub(in crate::shell) fn edits(&self) -> &[usize] {
        &self.edits
    }

    /// 补上取回来的内容，行和次序都不变，只记下改了哪几行。`found` 按素材编号，用掉的取走。
    pub(super) fn fill(&mut self, found: &mut HashMap<String, FileRow>) {
        self.trim_edits();
        for (index, row) in self.rows.iter_mut().enumerate() {
            let content = row.asset_id.as_deref().and_then(|id| found.remove(id));
            if let Some(content) = content {
                row.take_content(content);
                self.edits.push(index);
            }
        }
        self.facts = next_version();
    }

    /// 记的比行还多时不如整份重算。
    fn trim_edits(&mut self) {
        if self.edits.len() > self.rows.len() {
            self.edits.clear();
            self.version = next_version();
        }
    }

    /// 改了符合的行的标签、元数据这些内容，别的行不变。
    pub(super) fn edit_content(
        &mut self,
        matches: impl Fn(&FileRow) -> bool,
        edit: impl FnMut(&mut FileRow),
    ) {
        if self.edit_where(matches, edit) > 0 {
            self.facts = next_version();
        }
    }

    /// 只改符合的行，返回改了几行。给补缩略图这类只动缩略图、宽高和元数据的改动用，动了别的要整份重算。
    pub(in crate::shell) fn edit_where(
        &mut self,
        matches: impl Fn(&FileRow) -> bool,
        mut edit: impl FnMut(&mut FileRow),
    ) -> usize {
        self.trim_edits();
        let before = self.edits.len();
        let mut same = true;
        for (index, row) in self.rows.iter_mut().enumerate() {
            if matches(row) {
                let old = facts(row);
                edit(row);
                same &= old == facts(row);
                self.edits.push(index);
            }
        }
        if !same {
            self.facts = next_version();
        }
        self.edits.len() - before
    }
}
