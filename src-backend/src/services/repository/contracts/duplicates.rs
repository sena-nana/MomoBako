//! 查重的请求和结果，合同见 `docs/api-design.md` 的「Duplicates API」。

use super::*;

/// 组里的一件素材，给出画面上要写的那几样。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DuplicatePicture {
    pub asset_id: String,
    pub path: String,
    pub filename: String,
    pub size_bytes: i64,
    pub extension: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height: Option<f64>,
    pub tags: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thumbnail_path: Option<String>,
    /// 列出来时的内容，动它们时原样交回，好认出后来换过的。
    pub content_key: String,
    /// 它在哪一套东西里、被哪个文件用着，移走以后那边可能缺文件。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub part_of: Option<PartOf>,
}

/// 内容一样的几份里的一份。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SameCopy {
    #[serde(flatten)]
    pub picture: DuplicatePicture,
    /// 磁盘上是组里的第几个文件，从 0 数。编号一样的是同一个文件的几个名字（硬链接），少一个不省空间。
    pub disk_file: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub added_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rating: Option<f64>,
    /// 在哪几个合集里。
    pub collections: Vec<CollectionName>,
}

/// 移走一份会缺文件的那一套，或者用着它的那个素材。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PartOf {
    pub id: String,
    pub name: String,
    pub link: PartLink,
}

/// 是怎么知道的，画面上说得多肯定跟着它。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum PartLink {
    /// 是那一套里的：当一件素材的文件夹、自动成的组。
    Member,
    /// 那个文件里写着用到它。
    Uses,
    /// 那个文件放在附近，会用到旁边的文件，读不出用没用到它。
    Beside,
}

/// 一个合集的编号和名字。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CollectionName {
    pub collection_id: String,
    pub name: String,
}

/// 内容一样的一组。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SameGroup {
    pub key: String,
    /// 每份的大小。
    pub size_bytes: i64,
    /// 要留的那份：最早收的，一样早的取路径最短的。
    pub kept: String,
    /// 要留的那份确实比别的都早收。一样早、说不准什么时候收的为假。
    pub kept_is_earliest: bool,
    /// 要留的排第一。
    pub copies: Vec<SameCopy>,
}

impl SameGroup {
    /// 只留 `keep` 时会拆散哪一套。有的话不跟着「全部并好」一起并，由用户定。
    pub fn torn_from(&self, keep: &str) -> Option<&PartOf> {
        let mut gone = self
            .copies
            .iter()
            .filter(|copy| copy.picture.asset_id != keep);
        gone.find_map(|copy| copy.picture.part_of.as_ref())
    }
}

/// 一句话里最多写一个文件名的这么多个字，再长会把后面要紧的话挤出去。
const SHORT_NAME: usize = 24;

/// 太长的文件名缩短：中间省略，开头、结尾几个字和扩展名留着。
pub fn short_name(name: &str) -> String {
    let count = name.chars().count();
    if count <= SHORT_NAME {
        return name.to_string();
    }
    let extension = name
        .rsplit_once('.')
        .map_or(0, |(_, end)| end.chars().count() + 1);
    // 点后面很长的不是扩展名。
    let extension = if extension > 10 { 0 } else { extension };
    let end = (extension + 3).max(10);
    let front = name.chars().take(SHORT_NAME - 1 - end);
    let end = name.chars().skip(count - end);
    front.chain(['…']).chain(end).collect()
}

/// 能读引用的格式里没看全的：打不开、大得看不完，或者太多了记不下。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UnseenFiles {
    pub count: usize,
    /// 其中一个的文件名。
    pub name: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SameFiles {
    pub groups: Vec<SameGroup>,
    /// 全部并好、清空回收站以后省下的字节数。会拆散别的东西的几组不算在内。
    pub freeable: i64,
    /// 看着像的（很像的那一档）有几组，按现在看过的算。一张图都还没看过时没有。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub similar_count: Option<usize>,
    /// 还有几张图没看过，`similar_count` 里没有它们。
    pub similar_pending: usize,
    /// 引用还没读完，有的 `part_of` 还说不出来，过一会儿再问。
    pub reading: bool,
    /// 能读引用却没看全的文件。有的话不知道它们用没用着列出来的，不能全部并好。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unseen: Option<UnseenFiles>,
    /// 文件归来源自己管时，来源的名字：能看、能说都留着，不能并。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub managed_by: Option<String>,
}

/// 是哪一种重复。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DuplicateKind {
    /// 内容一样。
    Same,
    /// 看着像。
    Similar,
}

/// 要多像才算。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Closeness {
    /// 很像。
    Very,
    /// 有点像。
    Somewhat,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SimilarRequest {
    pub repo_id: String,
    pub closeness: Closeness,
}

/// 看着像的一组，最大的排第一，其余的都和它够像。定过、合过的两张不会同时在里面。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SimilarGroup {
    pub key: String,
    pub members: Vec<DuplicatePicture>,
    pub facts: SimilarFacts,
}

/// 一组里读得到的异同，读不到的没有。
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SimilarFacts {
    /// 宽和高都一样。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub same_pixels: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub same_ratio: Option<bool>,
    pub same_format: bool,
    /// 都有拍摄时间时，最早和最晚差几秒。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seconds_apart: Option<i64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SimilarPictures {
    pub groups: Vec<SimilarGroup>,
    /// 还没看的有几张，正在后台看。
    pub pending: usize,
    /// 一共有几张能比的图。
    pub total: usize,
    /// 引用还没读完，有的 `part_of` 还说不出来，过一会儿再问。
    pub reading: bool,
    /// 能读引用却没看全的文件。有的话不知道它们用没用着列出来的，不能全部并好。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unseen: Option<UnseenFiles>,
    /// 文件归来源自己管时，来源的名字：能看、能说都留着，不能并。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub managed_by: Option<String>,
}

/// 「都留着」「不是一回事」。
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeepAllRequest {
    pub repo_id: String,
    pub kind: DuplicateKind,
    /// 用户看到的那几件，和列出来时各自的 `contentKey`。有一件对不上就都不记。
    pub seen: BTreeMap<String, String>,
}

/// 看着像的合成一组。
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CombineRequest {
    pub repo_id: String,
    /// 新的一组叫什么。里面有几件已经在同一组里时并进那一组，名字不变；分在几组里时不做。
    pub title: String,
    /// 同 [`KeepAllRequest::seen`]。
    pub seen: BTreeMap<String, String>,
}

/// 并成一份。
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DuplicateMergeRequest {
    pub repo_id: String,
    pub groups: Vec<DuplicateMergeGroup>,
    /// 知道会让别的东西缺文件也并。没说时，两组以上的一批里有这样的、或者还没看完有没有，就整批不做。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub even_if_needed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DuplicateMergeGroup {
    /// 留下的那份。
    pub keep: String,
    /// 并过去、进回收站的。
    pub drop: Vec<String>,
    /// 看着像的才有：列出来时每张的 `contentKey`。没有时是内容一样的，要一个字节不差。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen: Option<BTreeMap<String, String>>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DuplicateMergeResponse {
    pub repo_id: String,
    /// 并好了几组。
    pub merged: usize,
    /// 进回收站几件。
    pub trashed: usize,
    /// 没并成的组，它们一样东西都没动。
    pub failures: Vec<DuplicateMergeFailure>,
    /// 中途停下，后面的组没有动。
    pub cancelled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DuplicateMergeFailure {
    pub keep: String,
    pub error: String,
}

/// 并到哪一步了。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DuplicateMergeProgress {
    /// `check` 是重新核对内容，`merge` 是合并。
    pub phase: String,
    pub label: String,
    pub current: usize,
    pub total: usize,
    pub percent: f32,
}
