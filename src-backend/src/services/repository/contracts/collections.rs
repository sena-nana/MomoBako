//! 合集、手动次序和文件夹说明的契约，见 `docs/api-design.md` 的「Collections And Order API」。

use super::*;

/// 一个合集。
#[derive(Debug, Serialize, Deserialize, Clone, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Collection {
    pub collection_id: String,
    /// 在哪个合集里面，最外层的没有。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// 按手动排的次序看。
    pub manual_order: bool,
    pub sort_order: i64,
    /// 自己有几件，回收站里的和里面合集的不算。
    pub count: usize,
    /// 最多三件成员的缩略图。
    pub samples: Vec<String>,
}

/// 新建（没有 `collection_id`）或修改一个合集，只改给了的几项。
#[derive(Debug, Serialize, Deserialize, Clone, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct CollectionSaveRequest {
    pub repo_id: String,
    pub collection_id: Option<String>,
    /// 放到哪个合集里面，空文本是最外层。
    pub parent_id: Option<String>,
    pub name: Option<String>,
    /// 空文本是去掉，下面两项一样。
    pub icon: Option<String>,
    pub color: Option<String>,
    pub note: Option<String>,
    /// 在同一层里排第几，从 0 开始。
    pub position: Option<usize>,
}

/// 放进、拿出一批素材。
#[derive(Debug, Serialize, Deserialize, Clone, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct CollectionMembersRequest {
    pub repo_id: String,
    pub collection_id: String,
    pub add: Vec<String>,
    pub remove: Vec<String>,
}

/// 真的放进、拿出了几件；本来就在里面、本来就不在的不算。
#[derive(Debug, Serialize, Deserialize, Clone, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CollectionMembersResponse {
    pub added: usize,
    pub removed: usize,
}

/// 问一批素材各在哪几个合集里。
#[derive(Debug, Serialize, Deserialize, Clone, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct AssetCollectionsRequest {
    pub repo_id: String,
    pub asset_ids: Vec<String>,
}

/// 一个合集里有这批素材中的几件。
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AssetCollection {
    pub collection_id: String,
    pub count: usize,
}

/// 能手动排次序的地方。
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(tag = "kind", content = "id", rename_all = "camelCase")]
pub enum OrderContainer {
    /// 合集编号。
    Collection(String),
    /// 文件夹在资源库里的路径，最外层是空的。只管直接在它里面的。
    Folder(String),
}

/// 把 `move_ids` 排到 `before` 前面，没有 `before` 就是最后面。
#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ArrangeRequest {
    pub repo_id: String,
    pub container: OrderContainer,
    /// 按这个先后挨着放。代表一组的卡片把成员都列出来。
    #[serde(rename = "move")]
    pub move_ids: Vec<String>,
    #[serde(default)]
    pub before: Option<String>,
    /// 挪以前屏幕上是按什么排的，随机的带上 `seed`。空着是这个地方现在的次序。
    #[serde(default)]
    pub sort: Vec<SearchSort>,
    #[serde(default)]
    pub seed: Option<u64>,
}

/// 按不按手动排的次序看。`sort` 用来给还没排过的补上次序。
#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ManualOrderRequest {
    pub repo_id: String,
    pub container: OrderContainer,
    pub on: bool,
    #[serde(default)]
    pub sort: Vec<SearchSort>,
    #[serde(default)]
    pub seed: Option<u64>,
}

/// 改一个地方的次序：挪几件，或者换照不照手动排的看。
#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(tag = "change", rename_all = "camelCase")]
pub enum OrderChange {
    Arrange(ArrangeRequest),
    SetManual(ManualOrderRequest),
}

/// 文件夹的说明、图标和颜色，用户写的已经盖在来源给的上面。
#[derive(Debug, Serialize, Deserialize, Clone, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FolderInfo {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    pub manual_order: bool,
}

/// 来源给一个文件夹的说明、图标和颜色，和它在来源里的编号。
#[derive(Debug, Serialize, Deserialize, Clone, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct SourceFolderInfo {
    /// 来源自己的编号，来源里改了名、挪了位置靠它认；没有的只认路径。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
}

/// 改一个文件夹的说明、图标、颜色，只改给了的几项；空文本是去掉。
#[derive(Debug, Serialize, Deserialize, Clone, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct FolderInfoRequest {
    pub repo_id: String,
    /// 空的是资源库最外层。
    pub path: String,
    pub note: Option<String>,
    pub icon: Option<String>,
    pub color: Option<String>,
}
