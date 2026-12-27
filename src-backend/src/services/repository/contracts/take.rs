//! 取用：把素材交到资源库外面。复制、拖出、用别的软件打开和导出都用这一份描述。

use super::*;

/// 要什么、改不改格式、交到哪。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TakeRequest {
    pub repo_id: String,
    /// 按用户看到的次序。
    #[serde(default)]
    pub items: Vec<TakeItem>,
    /// 整组取的，排在 `items` 后面。
    #[serde(default)]
    pub groups: Option<ChosenGroups>,
    #[serde(default)]
    pub convert: Option<TakeConvert>,
    /// 只有一项时，另外做一张 PNG 给剪贴板。
    #[serde(default)]
    pub picture: bool,
    pub target: TakeTarget,
    /// 有人正等着：拖着不放，或者等软件打开。备文件时不排在复制后面。
    #[serde(default)]
    pub urgent: bool,
}

/// 一项：文件、文件夹、压缩包里的文件，空路径是整个资源库。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TakeItem {
    pub path: String,
    /// 调用方以为它是哪一件，对不上就不带上它；没有编号的（文件夹、压缩包里的）不写。
    #[serde(default)]
    pub asset_id: Option<String>,
    /// 在线条目怎么取到本机。
    #[serde(default)]
    pub download: Option<TakeDownload>,
}

/// 来源插件自己的下载动作，去处由宿主填。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TakeDownload {
    pub plugin_id: String,
    pub method: String,
    pub payload: serde_json::Value,
}

/// 转成什么格式、改成多大。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TakeConvert {
    /// 不写就照原来的格式，只改大小。
    #[serde(default)]
    pub format: Option<String>,
    /// 写了就是这个插件的格式。
    #[serde(default)]
    pub plugin_id: Option<String>,
    #[serde(default)]
    pub max_edge: Option<u32>,
    #[serde(default)]
    pub quality: Option<u8>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind"
)]
pub enum TakeTarget {
    /// 备好交给剪贴板、拖放或别的软件。
    Staging,
    Folder {
        path: String,
        #[serde(default)]
        naming: TakeNaming,
        #[serde(default)]
        metadata: bool,
    },
    Archive {
        path: String,
        #[serde(default)]
        naming: TakeNaming,
        #[serde(default)]
        metadata: bool,
    },
}

/// 导出的文件叫什么。编号数的是选中的项，选中的文件夹里面不编。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TakeNaming {
    #[default]
    Original,
    Numbered,
    NumberedOriginal,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TakeResponse {
    /// 写好的文件夹或压缩包。
    #[serde(default)]
    pub output: Option<String>,
    pub files: Vec<TakenFile>,
    pub failed: Vec<TakeFailure>,
    pub bytes: u64,
    /// 给剪贴板的 PNG。
    #[serde(default)]
    pub picture: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TakenFile {
    /// 在资源库里的路径。
    pub source: String,
    /// 交出去的文件；在压缩包里的是包里的路径。
    pub path: String,
    pub converted: bool,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TakeFailure {
    pub path: String,
    pub reason: String,
}

/// 做到哪了，只供界面显示。字段名照任务快照的约定（`TaskProgressSnapshot`）。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TakeProgress {
    /// `stage` 是备给别的软件，`export` 是导出。
    pub phase: String,
    /// 正在做的文件叫什么。
    pub label: String,
    /// 做完了几个。
    pub current: usize,
    pub total: usize,
    /// 只有一个文件时不知道做了多少，不写。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub percent: Option<f32>,
}
