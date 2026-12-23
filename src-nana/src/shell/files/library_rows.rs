//! 库类型视图（专辑、时间线这些，见 `shell/library_views.rs`）给文件列表的行。
//!
//! 行放在 `category_rows`：分类视图和库类型视图不会同时显示，选择、菜单、批量编辑、缩略图的生成和解码
//! 都已经认这一份。封面视图里它是每组一行的代表文件，只为缩略图，不算列表里的条目。

use super::{FileContext, FileRow, FilesState};

/// 文件列表现在画的是不是库类型视图。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::shell) enum LibraryRows {
    /// 普通的文件夹、分类或智能文件夹。
    #[default]
    Off,
    /// 视图里的文件，就是列表的条目。
    Files,
    /// 视图画着别的东西（封面卡片、读取中），没有可选的条目。
    Hidden,
}

impl FilesState {
    pub(in crate::shell) fn set_library_rows(&mut self, rows: LibraryRows) {
        self.library_rows = rows;
    }

    /// 列表里不是当前文件夹自己的条目：文件夹重读、变更以后的快照都不能拿来改它。
    pub(in crate::shell) fn off_directory(&self, ctx: &FileContext) -> bool {
        ctx.category_virtual || self.library_rows != LibraryRows::Off
    }

    pub(in crate::shell) fn clear_library_rows(&mut self) {
        if !self.category_rows.is_empty() {
            self.category_rows.clear();
        }
    }

    /// 换上视图读回来的行，或者接在后面。已经能画的缩略图接着用。
    pub(in crate::shell) fn replace_library_rows(&mut self, mut rows: Vec<FileRow>, append: bool) {
        self.carry_thumbnails(&mut rows);
        if append {
            self.category_rows.append(&mut rows);
        } else {
            self.category_rows = rows.into();
        }
        self.prune_decode_requests();
    }

    /// 视图读完整了：选择里已经不在视图里的去掉。
    pub(in crate::shell) fn prune_library_selection(&mut self) {
        let rows = std::mem::take(&mut self.category_rows);
        self.prune_against(&rows);
        self.category_rows = rows;
    }
}
