//! EagleLibrary 导入计划的数据结构，和读取时写下的提醒。

use super::super::*;
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Debug, Clone)]
pub(super) struct FolderNode {
    /// Eagle 的文件夹编号和原来的名字，路径里的名字可能为了合法改过。
    pub(super) id: String,
    pub(super) name: String,
    pub(super) note: Option<String>,
    pub(super) icon: Option<String>,
    pub(super) color: Option<String>,
    pub(super) path: String,
    pub(super) protected: bool,
    pub(super) password_tip: Option<String>,
    pub(super) children: Vec<FolderNode>,
}

#[derive(Debug, Clone)]
pub(super) struct AssetMembership {
    /// Eagle 的文件夹编号，放在最外层的是空的。
    pub(super) folder_id: String,
    pub(super) target_relative_path: String,
    pub(super) target_relative_dir: String,
    pub(super) target_filename: String,
    pub(super) role: String,
}

#[derive(Debug, Clone)]
pub(super) struct AssetPlan {
    pub(super) eagle_asset_id: String,
    pub(super) source_info_dir: PathBuf,
    pub(super) source_file: PathBuf,
    /// 想叫什么，还没管重名。
    pub(super) filename: String,
    pub(super) source_thumbnail: Option<PathBuf>,
    pub(super) memberships: Vec<AssetMembership>,
    pub(super) display_title: String,
    /// 标题是 Eagle 里的名字，算用户的；为假时那边没有名字，拿文件名顶上。
    pub(super) named: bool,
    pub(super) extension: String,
    pub(super) tags: Vec<String>,
    pub(super) note: Option<String>,
    pub(super) palette: Vec<String>,
    pub(super) is_deleted: bool,
    pub(super) preserved_metadata: BTreeMap<String, Value>,
}

#[derive(Debug, Clone)]
pub(super) struct RepositoryShortcutPlan {
    pub(super) shortcut_id: String,
    pub(super) label: String,
    pub(super) target_kind: String,
    pub(super) target_path: Option<String>,
    pub(super) target_id: Option<String>,
    pub(super) sort_order: i64,
}

#[derive(Debug, Clone)]
pub(super) struct RepositoryActionStepPlan {
    pub(super) step_id: String,
    pub(super) step_kind: String,
    pub(super) label: String,
    pub(super) status: String,
    pub(super) config: Value,
    pub(super) raw: Value,
    pub(super) unsupported_reason: Option<String>,
    pub(super) sort_order: i64,
}

#[derive(Debug, Clone)]
pub(super) struct RepositoryActionPlan {
    pub(super) action_id: String,
    pub(super) source_action_id: Option<String>,
    pub(super) name: String,
    pub(super) status: String,
    pub(super) enabled: bool,
    pub(super) raw: Value,
    pub(super) unsupported_reason: Option<String>,
    pub(super) sort_order: i64,
    pub(super) steps: Vec<RepositoryActionStepPlan>,
}

#[derive(Debug, Clone)]
pub(super) struct TagGroupPlan {
    pub(super) tag_group_id: String,
    pub(super) name: String,
    pub(super) tags: Vec<String>,
    pub(super) sort_order: i64,
}

#[derive(Debug, Clone)]
pub(super) struct SmartFolderPlan {
    pub(super) smart_folder_id: String,
    pub(super) source_id: String,
    pub(super) name: String,
    pub(super) query: EntryQuery,
    pub(super) parent_id: Option<String>,
    pub(super) inherits: bool,
    pub(super) detached_by_upgrade: bool,
    pub(super) sort_order: i64,
}

#[derive(Debug, Clone)]
pub(super) struct ConversionPlan {
    pub(super) assets: Vec<AssetPlan>,
    pub(super) folder_nodes: Vec<FolderNode>,
    pub(super) quick_access: Vec<RepositoryShortcutPlan>,
    pub(super) repository_actions: Vec<RepositoryActionPlan>,
    pub(super) tag_groups: Vec<TagGroupPlan>,
    pub(super) smart_folders: Vec<SmartFolderPlan>,
    pub(super) warnings: Vec<EagleLibraryImportWarning>,
}

pub(super) fn flatten_folder_nodes(nodes: &[FolderNode]) -> Vec<FolderNode> {
    let mut flattened = Vec::new();
    for node in nodes {
        flattened.push(node.clone());
        flattened.extend(flatten_folder_nodes(&node.children));
    }
    flattened
}

pub(super) fn warning(kind: &str) -> EagleLibraryImportWarningBuilder {
    EagleLibraryImportWarningBuilder {
        warning: EagleLibraryImportWarning {
            warning_type: kind.to_string(),
            ..EagleLibraryImportWarning::default()
        },
    }
}

pub(super) struct EagleLibraryImportWarningBuilder {
    warning: EagleLibraryImportWarning,
}

impl EagleLibraryImportWarningBuilder {
    pub(super) fn with_asset_id(mut self, value: &str) -> Self {
        self.warning.asset_id = Some(value.to_string());
        self
    }

    pub(super) fn with_field(mut self, value: &str) -> Self {
        self.warning.field = Some(value.to_string());
        self
    }

    pub(super) fn with_folder_id(mut self, value: &str) -> Self {
        self.warning.folder_id = Some(value.to_string());
        self
    }

    pub(super) fn with_index(mut self, value: usize) -> Self {
        self.warning.index = Some(value);
        self
    }

    pub(super) fn with_reason(mut self, value: &str) -> Self {
        self.warning.reason = Some(value.to_string());
        self
    }

    pub(super) fn with_details(mut self, value: Value) -> Self {
        self.warning.details = Some(value);
        self
    }
}

impl From<EagleLibraryImportWarningBuilder> for EagleLibraryImportWarning {
    fn from(value: EagleLibraryImportWarningBuilder) -> Self {
        value.warning
    }
}
