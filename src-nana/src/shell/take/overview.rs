//! 选中的东西合起来看：一共哪些、大概多大、哪些转不了、用什么打开。
//!
//! 详情每次刷新都要写这些，一次能选几万项，所以记着上一次算的：选的、列表里的行和用到的设置都没变就接着用。

use std::borrow::Cow;
use std::sync::{Arc, Mutex};

use super::super::ShellViewModel;
use super::super::files::{FileContext, ListedVersion};
use super::Scope;
use crate::backend::services::repository::{ChosenGroups, GroupsSummary};

/// 选的是哪些、照的是哪一版列表。
#[derive(Clone, Debug, PartialEq)]
pub(super) struct ScopeKey<'a> {
    listed: ListedVersion,
    /// 对话框里定下的，或者预览页正看着的。没有时是列表里选中的。
    fixed: Option<Cow<'a, [String]>>,
    selected: Cow<'a, [String]>,
    /// 选的是整组时是哪几组，和后端数出来的。
    groups: Option<(Arc<ChosenGroups>, Option<Arc<GroupsSummary>>)>,
}

impl<'a> ScopeKey<'a> {
    pub(super) fn of(model: &'a ShellViewModel, fixed: Option<Cow<'a, [String]>>) -> Self {
        Self {
            listed: model.files.listed_version(&FileContext::from_model(model)),
            selected: match fixed {
                Some(_) => Cow::Borrowed(&[]),
                None => Cow::Borrowed(model.files.selected_paths()),
            },
            fixed,
            groups: None,
        }
    }

    /// 整组的。
    pub(super) fn groups(model: &'a ShellViewModel, groups: &Arc<ChosenGroups>) -> Self {
        let summary = model.library_views.summary_of(groups).cloned();
        Self {
            groups: Some((groups.clone(), summary)),
            ..Self::of(model, Some(Cow::Borrowed(&[])))
        }
    }

    /// 对话框里定下的。
    pub(super) fn dialog(model: &'a ShellViewModel, scope: &'a Scope) -> Self {
        match scope {
            Scope::Paths(paths) => Self::of(model, Some(paths.into())),
            Scope::Groups(groups) => Self::groups(model, groups),
        }
    }

    pub(super) fn into_owned(self) -> ScopeKey<'static> {
        ScopeKey {
            listed: self.listed,
            fixed: self.fixed.map(|paths| Cow::Owned(paths.into_owned())),
            selected: Cow::Owned(self.selected.into_owned()),
            groups: self.groups,
        }
    }
}

/// 记着上一次的键和算出来的。
#[derive(Debug)]
pub(super) struct Memo<T>(Mutex<Option<(ScopeKey<'static>, String, Arc<T>)>>);

impl<T> Default for Memo<T> {
    fn default() -> Self {
        Self(Mutex::new(None))
    }
}

/// 复制一份状态时不带，下次用到再算。
impl<T> Clone for Memo<T> {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl<T> Memo<T> {
    /// `options` 是别的会影响结果的东西，写成一串。
    pub(super) fn get(
        &self,
        key: ScopeKey<'_>,
        options: String,
        compute: impl FnOnce() -> T,
    ) -> Arc<T> {
        // 里面只有缓存，别处 panic 过也不妨碍接着用。
        let mut slot = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some((known, with, value)) = slot.as_ref()
            && *known == key
            && *with == options
        {
            return value.clone();
        }
        let value = Arc::new(compute());
        *slot = Some((key.into_owned(), options, value.clone()));
        value
    }
}
