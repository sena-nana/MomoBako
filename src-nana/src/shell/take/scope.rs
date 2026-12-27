//! 要取的是哪些：列表里的几项，或者整组。

use std::sync::Arc;

use super::super::ShellViewModel;
use super::{chosen_groups, chosen_paths};
use crate::backend::services::repository::ChosenGroups;

#[derive(Clone, Debug, PartialEq)]
pub(in crate::shell) enum Scope {
    /// 整个资源库是一个空路径。
    Paths(Vec<String>),
    /// 只有组的标识，里面的文件由后端现查。
    Groups(Arc<ChosenGroups>),
}

impl Scope {
    /// 整个资源库。
    pub(super) fn library() -> Self {
        Self::Paths(vec![String::new()])
    }

    pub(super) fn is_library(&self) -> bool {
        matches!(self, Self::Paths(paths) if matches!(paths.as_slice(), [path] if path.is_empty()))
    }

    /// 现在选着的，或者预览页正看着的。
    pub(super) fn chosen(model: &ShellViewModel) -> Self {
        match chosen_groups(model) {
            Some(groups) => Self::Groups(groups.clone()),
            None => Self::Paths(chosen_paths(model)),
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        matches!(self, Self::Paths(paths) if paths.is_empty())
    }
}
