//! Discovered file models and repository identifier helpers.

use super::*;

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct DiscoveredFile {
    pub(super) absolute_path: Option<PathBuf>,
    pub(super) relative_path: String,
    pub(super) filename: String,
    pub(super) extension: String,
    pub(super) size_bytes: i64,
    pub(super) created_at: Option<String>,
    pub(super) modified_at: String,
    #[serde(default)]
    pub(super) is_virtual: bool,
    #[serde(default)]
    pub(super) provider_id: Option<String>,
    #[serde(default)]
    pub(super) provider_item_id: Option<String>,
    #[serde(default)]
    pub(super) source_payload: Option<serde_json::Value>,
    #[serde(default)]
    pub(super) local_absolute_path: Option<String>,
    #[serde(default)]
    pub(super) status: Option<String>,
    #[serde(default)]
    pub(super) shared_asset_id: Option<String>,
    #[serde(default)]
    pub(super) tags: Option<Vec<String>>,
    #[serde(default)]
    pub(super) thumbnail_local_absolute_path: Option<String>,
    /// 内容哈希已经算过、文件没再变时带着，不用再读一遍。只有刚收进来的有。
    #[serde(skip)]
    pub(super) known_hash: Option<String>,
}

/// 刚写进库的一个文件的内容：写的时候算好的哈希，和那时的大小、修改时间。
#[derive(Debug, Clone)]
pub(super) struct KnownContent {
    pub(super) size_bytes: i64,
    pub(super) modified_at: String,
    pub(super) hash: String,
}

impl DiscoveredFile {
    /// 还是写进来时那个样子的，记下算好的哈希。
    pub(super) fn trust(&mut self, known: Option<&KnownContent>) {
        let same = known.filter(|known| {
            (known.size_bytes, &known.modified_at) == (self.size_bytes, &self.modified_at)
        });
        self.known_hash = same.map(|known| known.hash.clone());
    }

    /// 内容哈希，没算过的现在从头读。
    pub(super) fn content_hash(&self) -> Result<String, String> {
        if let Some(hash) = &self.known_hash {
            return Ok(hash.clone());
        }
        let path = self.absolute_path.as_deref();
        file_sha256_hash(path.ok_or("missing absolute path for non-virtual file")?)
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct BackendDiscoveredFile {
    pub(super) absolute_path: Option<PathBuf>,
    pub(super) relative_path: String,
    pub(super) filename: String,
    pub(super) extension: String,
    pub(super) size_bytes: i64,
    pub(super) created_at: Option<String>,
    pub(super) modified_at: String,
    #[serde(default)]
    pub(super) is_virtual: bool,
    #[serde(default)]
    pub(super) provider_id: Option<String>,
    #[serde(default)]
    pub(super) provider_item_id: Option<String>,
    #[serde(default)]
    pub(super) source_payload: Option<serde_json::Value>,
    #[serde(default)]
    pub(super) local_absolute_path: Option<String>,
    #[serde(default)]
    pub(super) status: Option<String>,
    #[serde(default)]
    pub(super) shared_asset_id: Option<String>,
    #[serde(default)]
    pub(super) tags: Option<Vec<String>>,
    #[serde(default)]
    pub(super) thumbnail_local_absolute_path: Option<String>,
}

impl BackendDiscoveredFile {
    pub(super) fn into_discovered_file(self, repo_root: &Path) -> Result<DiscoveredFile, String> {
        let relative_path = normalize_entry_path(&self.relative_path)?;
        let absolute_path =
            if self.is_virtual {
                self.absolute_path
            } else {
                Some(self.absolute_path.map(Ok).unwrap_or_else(|| {
                    resolve_repository_relative_path(repo_root, &relative_path)
                })?)
            };
        Ok(DiscoveredFile {
            absolute_path,
            relative_path,
            filename: self.filename,
            extension: self.extension,
            size_bytes: self.size_bytes,
            created_at: self.created_at,
            modified_at: self.modified_at,
            is_virtual: self.is_virtual,
            provider_id: self.provider_id,
            provider_item_id: self.provider_item_id,
            source_payload: self.source_payload,
            local_absolute_path: self.local_absolute_path,
            status: self.status,
            shared_asset_id: self.shared_asset_id,
            tags: self.tags,
            thumbnail_local_absolute_path: self.thumbnail_local_absolute_path,
            known_hash: None,
        })
    }
}

impl FileSystemEntry {
    /// 将按路径补查得到的文件条目转换为同步引擎可复用的发现结果。
    pub(super) fn into_discovered_file(self, repo_root: &Path) -> Result<DiscoveredFile, String> {
        let relative_path = normalize_entry_path(&self.path)?;
        let absolute_path = if self.is_virtual {
            None
        } else {
            Some(resolve_repository_relative_path(repo_root, &relative_path)?)
        };
        Ok(DiscoveredFile {
            absolute_path,
            relative_path,
            filename: self.name,
            extension: self.extension.unwrap_or_default(),
            size_bytes: self.size_bytes.unwrap_or(0),
            created_at: None,
            modified_at: self.modified_at.unwrap_or_else(now_rfc3339),
            is_virtual: self.is_virtual,
            provider_id: self.provider_id,
            provider_item_id: self.provider_item_id,
            source_payload: self.source_payload,
            local_absolute_path: self.local_absolute_path,
            status: self.status,
            shared_asset_id: self.shared_asset_id,
            tags: self.tags,
            thumbnail_local_absolute_path: self.thumbnail_local_absolute_path,
            known_hash: None,
        })
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct MetadataDefaultsBatchEntry {
    pub(super) path: String,
    /// 本地文件的绝对路径，读文件的解析器要用；在线条目没有。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) absolute_path: Option<String>,
    pub(super) name: String,
    pub(super) extension: String,
    pub(super) kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) provider_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) provider_item_id: Option<String>,
    /// 来源元数据必须由宿主按 Source 清单白名单投影，禁止透传原始载荷。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) source_metadata: Option<BTreeMap<String, serde_json::Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) metadata: Option<BTreeMap<String, serde_json::Value>>,
    /// 文件内容变过或者上次没读到，要重读。
    #[serde(skip)]
    pub(super) reread: Option<Reread>,
    /// 要重读的文件上每个字段是谁填的。
    #[serde(skip)]
    pub(super) origins: Origins,
    /// 已经问过、不用再问的插件。
    #[serde(skip)]
    pub(super) settled: std::collections::BTreeSet<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct MetadataDefaultsBatchResponse {
    #[serde(default)]
    pub(super) defaults_by_path: BTreeMap<String, BTreeMap<String, serde_json::Value>>,
    /// 这次没读成、下次还要问的文件。以前的插件没有这一项。
    #[serde(default)]
    pub(super) unread_paths: Option<std::collections::BTreeSet<String>>,
}

pub(super) fn slugify_repo_id(name: &str, path: &str) -> String {
    slugify_ascii_component(&format!("{name}-{path}"))
}

pub(super) fn normalized_netease_account_id(value: &serde_json::Value) -> Option<String> {
    value
        .as_str()
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .map(ToOwned::to_owned)
        .or_else(|| value.as_i64().map(|item| item.to_string()))
        .or_else(|| value.as_u64().map(|item| item.to_string()))
}

pub(crate) fn asset_id_for_path(repo_id: &LibraryKey, relative_path: &str) -> String {
    format!(
        "asset-{}",
        sha256_hex(&[repo_id.as_bytes(), relative_path.as_bytes()])
    )
}

pub(super) fn slugify_ascii_component(value: &str) -> String {
    let slug = value
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() {
                ch.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect::<String>();
    slug.trim_matches('-').to_string()
}
