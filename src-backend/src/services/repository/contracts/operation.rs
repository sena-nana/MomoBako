//! 操作记录的契约：做过什么、撤销和重做、结果里哪几件没撤成。

use super::*;

/// 做的是哪一类事，界面按它选图标。
#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Hash)]
#[serde(rename_all = "camelCase")]
pub enum OperationKind {
    Move,
    Rename,
    /// 放进回收站。
    Trash,
    /// 从回收站放回去。
    Restore,
    /// 在程序里新建文件或文件夹。
    Create,
    /// 从外面收进来。
    Import,
    /// 在资源库里复制一份。
    Copy,
    /// 改元数据：评分、标签、分组等。
    Metadata,
    /// 按模板整理。
    Organize,
    /// 用户确认过的插件改动，可能既改元数据也动文件。
    Plugin,
    /// 合集自己和它里面有哪些素材。
    Collection,
    /// 手动排的次序。
    Arrange,
    /// 文件夹的说明、图标和颜色。
    FolderInfo,
    /// 标签改名、合并、删除、分组和颜色。
    Tag,
    /// 重复的合成一份，或者说好都留着。
    Duplicate,
}

/// 一件事走到哪了。
#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Hash)]
#[serde(rename_all = "camelCase")]
pub enum OperationState {
    /// 正在做，或者做到一半断了。
    Running,
    /// 做完了；撤销以后还有没退回的也停在这里。
    Done,
    /// 正在撤销，或者撤到一半断了。
    Undoing,
    /// 全部撤销了。
    Undone,
}

/// 列表里用来画缩略图的一件。
#[derive(Debug, Serialize, Deserialize, Clone, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OperationSample {
    /// 现在在资源库里的相对路径；在回收站里的给原来的路径。
    pub path: String,
    pub is_folder: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail_path: Option<String>,
}

/// 「最近做过的事」里的一行。
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OperationSummary {
    pub repo_id: String,
    pub operation_id: String,
    pub kind: OperationKind,
    /// 谁做的：`ui`、`extension`、`watch`，或者 `app:名字`。
    pub actor: String,
    /// 是不是这个窗口的用户自己做的，Ctrl+Z 只管这些。
    pub own: bool,
    /// 一句话，如「把 12 项移到「角色与人物」」。
    pub summary: String,
    /// 第二行：补充，或者哪些回不来、上次为什么没退回。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    pub state: OperationState,
    /// 还有能撤的。
    pub can_undo: bool,
    /// 动了几项。
    pub total: usize,
    /// 最多三件。
    pub samples: Vec<OperationSample>,
    pub created_at: String,
}

#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum OperationAction {
    Undo,
    Redo,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OperationRequest {
    pub repo_id: String,
    pub action: OperationAction,
    /// 哪一件；不给就是这个窗口自己做的上一件（重做时是刚撤的那一件）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation_id: Option<String>,
}

/// 没撤成或没重做成的一件。
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OperationFailure {
    /// 文件或文件夹现在的路径。
    pub path: String,
    pub error: String,
}

/// 撤销或重做的结果。
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OperationOutcome {
    pub repo_id: String,
    /// 动的是哪一件；没有能撤或能重做的时为空，其余字段也都是空的。
    pub operation: Option<OperationSummary>,
    /// 做成了几项。
    pub changed: usize,
    /// 文件搬了家的，旧路径和新路径；进出回收站的不在里面。
    pub moved: Vec<FileRenamed>,
    /// 改了元数据的素材。
    pub asset_ids: Vec<String>,
    /// 文件或文件夹有变动，目录要重读。
    pub files_changed: bool,
    /// 改了库里哪几类记录（`collection`、`placement`、`folderInfo`……），显示着它们的要重读。
    pub record_kinds: Vec<String>,
    pub failures: Vec<OperationFailure>,
}

/// 整理、撤销和重做进行中报的进度。
#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct OperationProgress {
    pub phase: String,
    pub label: String,
    pub current: usize,
    pub total: usize,
    pub percent: f32,
}
