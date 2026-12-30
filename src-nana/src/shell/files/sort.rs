//! 文件列表的排序：选中的字段和方向、它的持久化文案、请求里的 `sort`，以及换排序以后的重读。
//!
//! 排序由后端在分页以前做（`docs/api-design.md` 的 `sort`），这里不重排已经读回的行。默认顺序（名称升序）
//! 不带 `sort`，和一直以来的请求一样。按来源顺序分页的资源库不能排，见 `FileContext::sortable`。

use std::collections::HashMap;

use crate::backend::services::repository::{FileBrowserSnapshot, SearchSort};

use super::super::collections::{Place, Unrecorded};
use super::super::field_labels::field_label;
use super::browse::{BrowsePending, INITIAL_PAGE_SIZE};
use super::{DisplayMode, FileContext, FileRow, FilesEffect, FilesState};

/// 请求里元数据字段的前缀。
const METADATA_PREFIX: &str = "metadata.";

/// 能排的字段。
#[derive(Clone, Debug, Default, Eq, Hash, PartialEq)]
pub enum SortField {
    #[default]
    Name,
    ModifiedAt,
    SizeBytes,
    Extension,
    /// 收进来的时间、评分、位置和随机只有按条件看的结果能用。
    AddedAt,
    Rating,
    Path,
    Random,
    /// 用户自己排的先后，只有合集和文件夹里有（`collections/order.rs`）。
    Manual,
    /// 元数据里的一个键，由资源库类型插件声明（`shell/library_fields.rs`）。
    Metadata(String),
}

impl SortField {
    /// 每个目录都有的字段。
    pub const ALL: [Self; 4] = [
        Self::Name,
        Self::ModifiedAt,
        Self::SizeBytes,
        Self::Extension,
    ];

    /// 按条件看的结果能用的字段。
    pub const FOUND: [Self; 8] = [
        Self::AddedAt,
        Self::Name,
        Self::ModifiedAt,
        Self::SizeBytes,
        Self::Extension,
        Self::Rating,
        Self::Path,
        Self::Random,
    ];

    pub fn label(&self) -> &str {
        match self {
            Self::Name => "名称",
            Self::ModifiedAt => "修改时间",
            Self::SizeBytes => "大小",
            Self::Extension => "类型",
            Self::AddedAt => "添加时间",
            Self::Rating => "评分",
            Self::Path => "位置",
            Self::Random => "随机",
            Self::Manual => "我排的顺序",
            Self::Metadata(key) => field_label(key),
        }
    }

    /// 请求和偏好文件里的写法。
    pub fn value(&self) -> String {
        match self {
            Self::Name => "name".into(),
            Self::ModifiedAt => "modifiedAt".into(),
            Self::SizeBytes => "sizeBytes".into(),
            Self::Extension => "extension".into(),
            Self::AddedAt => "asset.addedAt".into(),
            Self::Rating => "rating".into(),
            Self::Path => "path".into(),
            Self::Random => "random".into(),
            Self::Manual => "manual".into(),
            Self::Metadata(key) => format!("{METADATA_PREFIX}{key}"),
        }
    }

    fn parse(raw: &str) -> Option<Self> {
        match raw.strip_prefix(METADATA_PREFIX) {
            Some("") => None,
            Some(key) => Some(Self::Metadata(key.to_string())),
            None => {
                let mut fields = Self::FOUND.into_iter().chain([Self::Manual]);
                fields.find(|field| field.value() == raw)
            }
        }
    }
}

/// 文件列表的排序。默认名称升序。
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct FileSort {
    pub field: SortField,
    pub descending: bool,
}

impl FileSort {
    pub fn direction(&self) -> &'static str {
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

    /// 点了 `field` 的列头以后的排序：已经按它排就换方向，否则按它升序排。
    pub fn toggled(&self, field: SortField) -> Self {
        Self {
            descending: self.field == field && !self.descending,
            field,
        }
    }

    /// 条件里写的顺序。没写时后端按位置排。
    pub fn of_query(sort: &[SearchSort]) -> Self {
        let by_path = Self {
            field: SortField::Path,
            descending: false,
        };
        let Some(sort) = sort.first() else {
            return by_path;
        };
        let Some(field) = SortField::parse(&sort.field) else {
            eprintln!("Nana 条件里的顺序认不出，按位置写：{}", sort.field);
            return by_path;
        };
        Self {
            field,
            descending: sort.direction == "desc",
        }
    }

    /// 写进条件里。
    pub fn query(&self) -> SearchSort {
        SearchSort {
            field: self.field.value(),
            direction: self.direction().into(),
        }
    }

    /// 方向在句子里怎么说：「从高到低」。
    pub fn direction_text(&self) -> &'static str {
        match (&self.field, self.descending) {
            (SortField::Random | SortField::Manual, _) => "",
            (SortField::Rating, true) => "从高到低",
            (SortField::Rating, false) => "从低到高",
            (SortField::SizeBytes, true) => "从大到小",
            (SortField::SizeBytes, false) => "从小到大",
            (SortField::AddedAt | SortField::ModifiedAt, true) => "从新到旧",
            (SortField::AddedAt | SortField::ModifiedAt, false) => "从旧到新",
            (_, true) => "倒序",
            (_, false) => "",
        }
    }

    /// 请求里的 `sort`；默认顺序不带。
    pub fn request(&self) -> Option<SearchSort> {
        (*self != Self::default()).then(|| self.query())
    }
}

impl FilesState {
    /// 正在看的目录实际用的排序，见 [`Self::order_at`]。
    pub(in crate::shell) fn order(&self) -> FileSort {
        self.order_at(&self.current_path, self.trash)
    }

    /// 读 `path` 用的排序。段落按收集时间倒序分段，不看用户选的排序，换回别的展示方式时照旧；手动排过的文件夹
    /// 照自己的次序，别的都用同一个。
    pub(in crate::shell) fn order_at(&self, path: &str, trash: bool) -> FileSort {
        if self.display_mode == DisplayMode::Timeline {
            FileSort {
                field: SortField::Metadata("addedToLibraryAt".into()),
                descending: true,
            }
        } else if !trash && self.manual_folders.contains(path) {
            FileSort {
                field: SortField::Manual,
                descending: false,
            }
        } else {
            self.sort.clone()
        }
    }

    /// 照手动次序看的文件夹换成这些。变了返回真。
    /// 每条消息归约完都来问，先比再抄。`folders` 要排好先后。
    pub(in crate::shell) fn set_manual_folders<'a>(
        &mut self,
        folders: impl Iterator<Item = &'a String> + Clone,
    ) -> bool {
        let changed = !self.manual_folders.iter().eq(folders.clone());
        if changed {
            self.manual_folders = folders.cloned().collect();
        }
        changed
    }

    /// 眼前的列表当场排好了，后端还在记：这一处先不重读，在途的读取也不用。别处没记好的照样挡着，
    /// 各自定下来才放开（[`Self::release_order`]）。
    pub(in crate::shell) fn hold_order(&mut self, at: Unrecorded) {
        self.order_held.insert(at);
        self.shown_sort = self.order().request();
        self.pending = None;
        self.loading_more = false;
    }

    /// 这一处定下来了，不管现在看着哪里都不再挡。
    pub(in crate::shell) fn release_order(&mut self, at: &Unrecorded) {
        self.order_held.remove(at);
    }

    /// 这个文件夹的次序还没记好，静默读回来的不全。回收站没有自己的次序；眼前列着的不是照手动排的（换成了
    /// 时间线、刚换回来）时没有要护着的，照常读。
    pub(super) fn holds_order(&self, repo_id: Option<&str>, path: &str, trash: bool) -> bool {
        let order = self.order_at(path, trash);
        !trash
            && order.field == SortField::Manual
            && self.shown_sort == order.request()
            && self.order_held.iter().any(|held| {
                repo_id == Some(held.repo_id.as_str())
                    && matches!(&held.place, Place::Folder(folder) if folder == path)
            })
    }

    /// `place` 的次序变了，眼前看的不是它：列着的正是这个文件夹的，露出来时要重读。
    pub(in crate::shell) fn note_order_changed(&mut self, place: &Place) {
        if matches!(place, Place::Folder(folder) if *folder == self.current_path) {
            self.note_rows_stale();
        }
    }

    /// 眼前的列表里把 `moved` 照给的先后挪到 `before` 前面；没有 `before` 时排到最后一个 `ours` 后面。
    ///
    /// 每行最多挪两次：先取出要挪的、别的往前靠，再整段插进去。十万行时也只走一遍。
    pub(in crate::shell) fn rearrange(
        &mut self,
        ctx: &FileContext,
        moved: &[String],
        before: Option<&str>,
        ours: impl Fn(&FileRow) -> bool,
    ) {
        let ranks = moved.iter().enumerate();
        let ranks = ranks
            .map(|(rank, id)| (id.as_str(), rank))
            .collect::<HashMap<_, _>>();
        let rows: &mut Vec<FileRow> = if ctx.is_virtual() {
            &mut self.virtual_rows
        } else {
            &mut self.rows
        };
        let mut taken = Vec::with_capacity(moved.len());
        rows.retain_mut(|row| {
            let rank = row.asset_id.as_deref().and_then(|id| ranks.get(id));
            if let Some(rank) = rank {
                taken.push((*rank, std::mem::take(row)));
            }
            rank.is_none()
        });
        taken.sort_by_key(|(rank, _)| *rank);
        let at = match before {
            Some(id) => rows
                .iter()
                .position(|row| row.asset_id.as_deref() == Some(id)),
            None => rows.iter().rposition(ours).map(|last| last + 1),
        };
        let at = at.unwrap_or(rows.len());
        rows.splice(at..at, taken.into_iter().map(|(_, row)| row));
    }

    /// 只记下选了什么排序并存盘，列表先不动。
    pub(in crate::shell) fn keep_sort(&mut self, sort: FileSort) {
        self.sort = sort;
        self.effects.push(FilesEffect::PersistDisplayMode);
    }

    /// 换展示方式并存盘。进出段落时排序跟着变，重读当前目录。
    pub(super) fn set_display_mode(&mut self, ctx: &FileContext, mode: DisplayMode) {
        let before = self.order();
        self.display_mode = mode;
        self.leave_view();
        self.effects.push(FilesEffect::PersistDisplayMode);
        self.complete_groups(ctx);
        if self.order() != before && self.can_reorder(ctx) {
            self.reload_sorted(ctx);
        }
    }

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

    /// 普通目录和回收站能排；分类视图、智能文件夹和段落布局有自己的顺序。
    pub(in crate::shell) fn can_sort(&self, ctx: &FileContext) -> bool {
        self.display_mode != DisplayMode::Timeline && self.can_reorder(ctx)
    }

    /// 这个视图的顺序由请求决定，现在能重读。
    fn can_reorder(&self, ctx: &FileContext) -> bool {
        ctx.sortable && ctx.repo_id.is_some() && !ctx.missing && !ctx.is_virtual() && !self.mutating
    }

    /// 列着的目录不是按现在的排序读的就重读：变更快照总是默认顺序，在分类视图里换过布局后
    /// 回到目录也会对不上。正在读时不动，读回来的那份自然是新的。
    pub(in crate::shell) fn restore_order(&mut self, ctx: &FileContext) {
        if self.can_reorder(ctx)
            && self.pending.is_none()
            && self.trash == ctx.trash
            && self.shown_sort != self.order().request()
        {
            self.reload_sorted(ctx);
        }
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
    /// 换排序总会重读，次序记好以后也会，所以过期的那一份丢掉就行，在途的读取照旧等着。不能排的资源库没有顺序可比，
    /// 从不过期。次序没记好的那一处也不用静默读回来的；离开以后又打开它时列表空着，先看读到的。
    pub(in crate::shell) fn stale_order(
        &self,
        ctx: &FileContext,
        snapshot: &FileBrowserSnapshot,
    ) -> bool {
        let order = self.order_at(&snapshot.current_path, ctx.trash);
        let held = !self.loading
            && self.holds_order(Some(&snapshot.repo_id), &snapshot.current_path, ctx.trash);
        ctx.sortable && !ctx.is_virtual() && (held || snapshot.sort != order.request())
    }
}
