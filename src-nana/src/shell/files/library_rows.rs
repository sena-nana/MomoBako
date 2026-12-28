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

    /// 在分类、智能文件夹或视图里改过文件，文件夹自己的行还是旧的，回到文件夹时要重读。
    pub(in crate::shell) fn note_rows_stale(&mut self) {
        self.rows_stale = true;
    }

    /// 旧的行又要露出来了就重读一次。已经换到别的文件夹时那次读取自己会带回新的，不用再读；
    /// 还在变更文件时先等着。
    pub(in crate::shell) fn reread_stale_rows(&mut self, ctx: &FileContext) {
        let hidden = ctx.trash || ctx.smart_folder || ctx.missing || self.off_directory(ctx);
        if !self.rows_stale || hidden || self.mutating {
            return;
        }
        self.rows_stale = false;
        let path = self.current_path.clone();
        if self.shows_directory(&path, false) {
            self.request_browse(ctx, &path);
        }
    }

    pub(in crate::shell) fn clear_library_rows(&mut self) {
        if !self.category_rows.is_empty() {
            self.category_rows.clear();
        }
    }

    /// 换上视图读回来的行，或者接在后面。已经能画的缩略图接着用。
    pub(in crate::shell) fn replace_library_rows(&mut self, mut rows: Vec<FileRow>, append: bool) {
        self.carry_thumbnails(&mut rows);
        self.follow_moved(&rows);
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
