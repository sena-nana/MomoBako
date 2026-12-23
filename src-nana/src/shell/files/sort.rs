//! 文件列表的排序：选中的字段和方向、它的持久化文案、请求里的 `sort`，以及换排序以后的重读。
//!
//! 排序由后端在分页以前做（`docs/api-design.md` 的 `sort`），这里不重排已经读回的行。默认顺序（名称升序）
//! 不带 `sort`，和一直以来的请求一样。按来源顺序分页的资源库不能排，见 `FileContext::sortable`。

use crate::backend::services::repository::{FileBrowserSnapshot, SearchSort};

use super::browse::{BrowsePending, INITIAL_PAGE_SIZE};
use super::{FileContext, FilesEffect, FilesState};

/// 能排的字段。
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum SortField {
    #[default]
    Name,
    ModifiedAt,
    SizeBytes,
    Extension,
}

impl SortField {
    pub const ALL: [Self; 4] = [
        Self::Name,
        Self::ModifiedAt,
        Self::SizeBytes,
        Self::Extension,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Name => "名称",
            Self::ModifiedAt => "修改时间",
            Self::SizeBytes => "大小",
            Self::Extension => "类型",
        }
    }

    /// 请求和偏好文件里的写法。
    pub fn value(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::ModifiedAt => "modifiedAt",
            Self::SizeBytes => "sizeBytes",
            Self::Extension => "extension",
        }
    }

    fn parse(raw: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|field| field.value() == raw)
    }
}

/// 文件列表的排序。默认名称升序。
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct FileSort {
    pub field: SortField,
    pub descending: bool,
}

impl FileSort {
    pub fn direction(self) -> &'static str {
        if self.descending { "desc" } else { "asc" }
    }

    /// 从偏好文件的两个值读。值不认识时用默认顺序并记日志。
    pub fn parse(field: &str, direction: &str) -> Self {
        let descending = match direction {
            "asc" => Some(false),
            "desc" => Some(true),
            _ => None,
        };
        match (SortField::parse(field), descending) {
            (Some(field), Some(descending)) => Self { field, descending },
            _ => {
                eprintln!("Nana 未知的文件排序，改用名称升序：{field} {direction}");
                Self::default()
            }
        }
    }

    /// 请求里的 `sort`；默认顺序不带。
    pub fn request(self) -> Option<SearchSort> {
        (self != Self::default()).then(|| SearchSort {
            field: self.field.value().into(),
            direction: self.direction().into(),
        })
    }
}

impl FilesState {
    /// 换排序：记下并存盘，再静默重读当前目录。变更进行中或这个视图不能排时不换。
    pub(in crate::shell) fn set_sort(&mut self, ctx: &FileContext, sort: FileSort) -> bool {
        if !self.can_sort(ctx) {
            eprintln!("Nana 当前视图不能换排序");
            return false;
        }
        if self.sort == sort {
            return false;
        }
        self.sort = sort;
        self.effects.push(FilesEffect::PersistDisplayMode);
        self.reload_sorted(ctx)
    }

    /// 普通目录和回收站能排；分类视图、智能文件夹有自己的顺序。
    pub(in crate::shell) fn can_sort(&self, ctx: &FileContext) -> bool {
        ctx.sortable && ctx.repo_id.is_some() && !ctx.missing && !ctx.is_virtual() && !self.mutating
    }

    /// 按现在的排序重读。还在读别的目录时改读那个目录，不把用户拉回来；读到一半的下一页作废。
    pub(super) fn reload_sorted(&mut self, ctx: &FileContext) -> bool {
        let Some(repo_id) = ctx.repo_id.clone() else {
            eprintln!("Nana 换排序时没有活动仓库");
            return false;
        };
        let replaced = self.pending.take().filter(|pending| !pending.append);
        let (path, select_after) = match replaced {
            Some(pending) => (pending.path, pending.select_after),
            None => (self.current_path.clone(), None),
        };
        let trash = ctx.trash;
        let limit = if self.shows_directory(&path, trash) {
            INITIAL_PAGE_SIZE.max(self.rows.len())
        } else {
            INITIAL_PAGE_SIZE
        };
        self.loading_more = false;
        self.pending = Some(BrowsePending {
            repo_id: repo_id.clone(),
            path: path.clone(),
            trash,
            append: false,
            silent: !self.loading,
            select_after,
        });
        self.effects.push(FilesEffect::Browse {
            repo_id,
            path,
            trash,
            offset: 0,
            limit,
            append: false,
        });
        true
    }

    /// 快照是不是换排序以前请求的。
    ///
    /// 换排序总会重读，所以过期的那一份丢掉就行，在途的读取照旧等着。不能排的资源库没有顺序可比，
    /// 从不过期。
    pub(in crate::shell) fn stale_order(
        &self,
        ctx: &FileContext,
        snapshot: &FileBrowserSnapshot,
    ) -> bool {
        ctx.sortable && !ctx.is_virtual() && snapshot.sort != self.sort.request()
    }
}
