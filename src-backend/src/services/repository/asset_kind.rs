//! 素材的主类型：按启用插件的 `contributes.libraryKind` 逐个素材判定。
//!
//! 类型在读取时算，不落库：启停插件或改了元数据后下一次读取就生效，不需要迁移。
//! 用户或来源写进元数据 `libraryKind` 的值优先于规则。

use super::*;

/// 元数据里写明类型的键。
const STATED_KIND_KEY: &str = "libraryKind";
/// 父子类型筛选没有交集时的占位，不会有插件用这个编号。
const NO_SHARED_KIND: &str = "-";

/// `contributes.libraryKind.match[]` 里的一条规则。两个条件都写时要同时满足。
#[derive(Debug, Deserialize)]
struct MatchRule {
    /// 扩展名，不带点；不写表示不限。
    #[serde(default)]
    extensions: Vec<String>,
    /// 有任意一个字段有值就算满足；不写表示不看字段。
    #[serde(default)]
    fields: Vec<String>,
}

/// `contributes.libraryKind.coverFolder`：音频找封面时能一直看到哪个文件夹，两项都是元数据字段名。
#[derive(Clone, Debug, Default, Deserialize)]
pub(super) struct CoverFolder {
    /// 写着那个文件夹在资源库里的路径。
    #[serde(default)]
    path: Option<String>,
    /// 路径对不上（改名或移动过）时，文件夹名里带着这个字段的值的就是。
    #[serde(default)]
    name: Option<String>,
}

impl CoverFolder {
    fn parse(plugin_id: &str, raw: Option<&serde_json::Value>) -> Option<Self> {
        match serde_json::from_value::<Self>(raw?.clone()) {
            Ok(folder) if folder.path.is_none() && folder.name.is_none() => {
                report_bad_declaration(&format!(
                    "插件 {plugin_id} 的 libraryKind.coverFolder 没有写 path 或 name，忽略"
                ));
                None
            }
            Ok(folder) => Some(folder),
            Err(error) => {
                report_bad_declaration(&format!(
                    "插件 {plugin_id} 的 libraryKind.coverFolder 读不出来：{error}"
                ));
                None
            }
        }
    }
}

#[derive(Debug)]
pub(super) struct KindRules {
    pub(super) id: String,
    rules: Vec<MatchRule>,
    /// 这个类型怎么成组；没有声明时不成组。
    pub(super) group: Option<GroupRule>,
    cover_folder: Option<CoverFolder>,
    /// 这个类型的文件可以代表它所在的整个文件夹，见 `whole_folder`。
    pub(super) whole_folder: bool,
}

/// 启用的素材类型和它们的判定规则，按插件列表的先后排。
#[derive(Debug, Default)]
pub(super) struct AssetKinds {
    pub(super) kinds: Vec<KindRules>,
}

impl AssetKinds {
    /// 取当前插件目录对应的规则。
    pub(super) fn load(state: &RepositoryState) -> Arc<Self> {
        plugin_catalog(&state.root).asset_kinds
    }

    /// 从清单里收集启用插件的规则，按插件编号的次序。
    pub(super) fn from_manifests<'a>(manifests: impl Iterator<Item = &'a PluginManifest>) -> Self {
        Self::declared_by(
            manifests
                .filter(|manifest| manifest.enabled)
                .filter_map(|manifest| {
                    let kind = manifest.contributes.get("libraryKind")?;
                    Some((manifest.plugin_id.as_str(), kind))
                }),
        )
    }

    /// `declarations` 是插件编号和它的 `contributes.libraryKind`。写坏的规则跳过并记日志。
    pub(super) fn declared_by<'a>(
        declarations: impl Iterator<Item = (&'a str, &'a serde_json::Value)>,
    ) -> Self {
        let mut kinds: Vec<KindRules> = Vec::new();
        for (plugin_id, kind) in declarations {
            let Some(id) = kind
                .get("id")
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|id| !id.is_empty())
            else {
                report_bad_declaration(&format!(
                    "插件 {plugin_id} 的 libraryKind 没有写 id，忽略这个类型"
                ));
                continue;
            };
            if kinds.iter().any(|known| known.id == id) {
                report_bad_declaration(&format!(
                    "插件 {plugin_id} 重复声明素材类型 {id}，保留先出现的一个"
                ));
                continue;
            }
            kinds.push(KindRules {
                id: id.to_string(),
                rules: parse_rules(plugin_id, kind.get("match")),
                group: GroupRule::parse(plugin_id, kind.get("group")),
                cover_folder: CoverFolder::parse(plugin_id, kind.get("coverFolder")),
                whole_folder: kind
                    .get("wholeFolder")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or_default(),
            });
        }
        Self { kinds }
    }

    /// 判定一个文件的主类型。没有类型认领时返回 `None`。
    ///
    /// 算法：元数据写明的类型只要还启用就直接用；否则在满足的规则里取看了字段、
    /// 且有值字段最多的一条，这样番剧的 mkv 不会落到视频；再没有就取只看扩展名的规则。
    /// 一样时取插件列表里靠前的。
    pub(super) fn resolve(
        &self,
        extension: &str,
        metadata: &BTreeMap<String, serde_json::Value>,
    ) -> Option<String> {
        let stated = metadata
            .get(STATED_KIND_KEY)
            .and_then(serde_json::Value::as_str);
        if let Some(kind) = self
            .kinds
            .iter()
            .find(|kind| Some(kind.id.as_str()) == stated)
        {
            return Some(kind.id.clone());
        }
        let extension = extension.trim_start_matches('.').to_lowercase();
        let mut best: Option<(usize, &str)> = None;
        for kind in &self.kinds {
            for rule in &kind.rules {
                let Some(score) = rule.score(&extension, metadata) else {
                    continue;
                };
                if best.is_none_or(|(top, _)| score > top) {
                    best = Some((score, &kind.id));
                }
            }
        }
        best.map(|(_, id)| id.to_string())
    }

    /// 这个文件的类型声明的封面文件夹：两个字段在它身上的值，`(路径, 名字)`。
    pub(super) fn cover_folder(
        &self,
        extension: &str,
        metadata: &BTreeMap<String, serde_json::Value>,
    ) -> (Option<String>, Option<String>) {
        let id = self.resolve(extension, metadata);
        let folder = self
            .kinds
            .iter()
            .find(|kind| Some(&kind.id) == id.as_ref())
            .and_then(|kind| kind.cover_folder.clone())
            .unwrap_or_default();
        let value = |key: Option<String>| {
            let text = metadata.get(&key?)?.as_str()?.trim();
            (!text.is_empty()).then(|| text.to_string())
        };
        (value(folder.path), value(folder.name))
    }

    /// 给文件浏览条目写上主类型。文件夹没有类型。
    pub(super) fn attach(&self, entries: &mut [FileBrowserEntry]) {
        for entry in entries.iter_mut().filter(|entry| entry.kind == "file") {
            entry.asset_kind = self.resolve(
                entry.extension.as_deref().unwrap_or_default(),
                &entry.metadata,
            );
        }
    }
}

impl MatchRule {
    /// 规则不满足时为空；满足时是有值的字段数，只看扩展名的规则是 0。
    fn score(
        &self,
        extension: &str,
        metadata: &BTreeMap<String, serde_json::Value>,
    ) -> Option<usize> {
        if !self.extensions.is_empty() && !self.extensions.iter().any(|item| item == extension) {
            return None;
        }
        if self.fields.is_empty() {
            return Some(0);
        }
        let present = self
            .fields
            .iter()
            .filter(|key| metadata.get(*key).is_some_and(has_value))
            .count();
        (present > 0).then_some(present)
    }
}

/// 空字符串、空列表和 null 都算没填。
fn has_value(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Null => false,
        serde_json::Value::String(text) => !text.trim().is_empty(),
        serde_json::Value::Array(items) => !items.is_empty(),
        serde_json::Value::Object(map) => !map.is_empty(),
        _ => true,
    }
}

/// 类型声明写坏时记进应用日志。
pub(super) fn report_bad_declaration(message: &str) {
    crate::app_log!("warn", "plugin", "libraryKind.invalid", message);
}

/// 父子智能文件夹的类型筛选取交集，子级只能收窄。没有交集时用不存在的类型表示「没有结果」，
/// 不能留空，留空等于没有筛选。
pub(super) fn intersect_kinds(
    parent: Option<Vec<String>>,
    child: Option<Vec<String>>,
) -> Option<Vec<String>> {
    match (parent, child) {
        (Some(parent), Some(child)) => {
            let shared = child
                .into_iter()
                .filter(|kind| asset_kind_in(Some(kind.trim()), &parent))
                .collect::<Vec<_>>();
            Some(if shared.is_empty() {
                vec![NO_SHARED_KIND.to_string()]
            } else {
                shared
            })
        }
        (parent, child) => parent.or(child),
    }
}

fn parse_rules(plugin_id: &str, raw: Option<&serde_json::Value>) -> Vec<MatchRule> {
    let Some(raw) = raw else {
        return Vec::new();
    };
    let Some(items) = raw.as_array() else {
        report_bad_declaration(&format!(
            "插件 {plugin_id} 的 libraryKind.match 不是数组，忽略"
        ));
        return Vec::new();
    };
    items
        .iter()
        .filter_map(
            |item| match serde_json::from_value::<MatchRule>(item.clone()) {
                Ok(rule) if rule.extensions.is_empty() && rule.fields.is_empty() => {
                    report_bad_declaration(&format!(
                        "插件 {plugin_id} 的 libraryKind.match 有一条空规则，忽略"
                    ));
                    None
                }
                Ok(mut rule) => {
                    for extension in &mut rule.extensions {
                        *extension = extension.trim_start_matches('.').to_lowercase();
                    }
                    Some(rule)
                }
                Err(error) => {
                    report_bad_declaration(&format!(
                        "插件 {plugin_id} 的 libraryKind.match 有一条规则读不出来：{error}"
                    ));
                    None
                }
            },
        )
        .collect()
}

/// 素材的主类型是否在给定的类型里。没有类型的素材不属于任何一个。
pub(super) fn asset_kind_in(asset_kind: Option<&str>, kinds: &[String]) -> bool {
    asset_kind.is_some_and(|kind| {
        kinds
            .iter()
            .any(|item| item.trim().eq_ignore_ascii_case(kind))
    })
}

/// 去掉空项后的类型筛选；全空等于没有筛选。
pub(super) fn active_kinds(kinds: Option<&Vec<String>>) -> Option<&Vec<String>> {
    kinds.filter(|items| items.iter().any(|item| !item.trim().is_empty()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn meta(pairs: &[(&str, serde_json::Value)]) -> BTreeMap<String, serde_json::Value> {
        pairs
            .iter()
            .map(|(key, value)| (key.to_string(), value.clone()))
            .collect()
    }

    fn kinds() -> AssetKinds {
        let video = json!({ "id": "video", "match": [{ "extensions": ["MKV", ".mp4"] }] });
        let anime = json!({ "id": "anime", "match": [
            { "extensions": ["mkv", "mp4"], "fields": ["episodeNumber", "bangumiId"] }
        ] });
        let broken = json!({ "id": "broken", "match": [{}, { "extensions": 3 }] });
        AssetKinds::declared_by(
            [("video", &video), ("anime", &anime), ("broken", &broken)].into_iter(),
        )
    }

    #[test]
    fn filled_fields_beat_a_bare_extension() {
        let kinds = kinds();
        assert_eq!(kinds.resolve("mkv", &meta(&[])).as_deref(), Some("video"));
        assert_eq!(kinds.resolve("MP4", &meta(&[])).as_deref(), Some("video"));
        let episode = meta(&[("episodeNumber", json!(3))]);
        assert_eq!(kinds.resolve("mkv", &episode).as_deref(), Some("anime"));
        let blank = meta(&[("episodeNumber", json!(""))]);
        assert_eq!(kinds.resolve("mkv", &blank).as_deref(), Some("video"));
        assert_eq!(kinds.resolve("txt", &episode), None);
    }

    #[test]
    fn a_child_filter_only_narrows_the_parent() {
        let list = |items: &[&str]| Some(items.iter().map(|item| item.to_string()).collect());
        assert_eq!(
            intersect_kinds(list(&["image", "video"]), list(&["image"])),
            list(&["image"])
        );
        assert_eq!(intersect_kinds(list(&["image"]), None), list(&["image"]));
        let none = intersect_kinds(list(&["video"]), list(&["audio"])).unwrap();
        assert!(
            active_kinds(Some(&none)).is_some(),
            "没有交集不能变成没有筛选"
        );
        assert!(!asset_kind_in(Some("video"), &none) && !asset_kind_in(Some("audio"), &none));
    }

    #[test]
    fn a_stated_kind_wins_only_while_it_is_enabled() {
        let kinds = kinds();
        let stated = |kind: &str| meta(&[("libraryKind", json!(kind)), ("bangumiId", json!(1))]);
        assert_eq!(
            kinds.resolve("mkv", &stated("video")).as_deref(),
            Some("video")
        );
        assert_eq!(
            kinds.resolve("txt", &stated("anime")).as_deref(),
            Some("anime")
        );
        assert_eq!(
            kinds.resolve("mkv", &stated("gone")).as_deref(),
            Some("anime")
        );
    }

    /// 内置插件的规则不能互相抢：常见扩展名各归一类，多类共用的扩展名靠字段区分。
    #[test]
    fn bundled_plugins_claim_common_files() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../External/Plugins");
        let mut declared = Vec::new();
        for entry in fs::read_dir(root).unwrap() {
            let path = entry.unwrap().path().join("manifest.json");
            let Ok(raw) = fs::read_to_string(&path) else {
                continue;
            };
            let manifest: serde_json::Value = serde_json::from_str(&raw).unwrap();
            if let Some(kind) = manifest["contributes"].get("libraryKind") {
                assert!(kind["match"].is_array(), "{} 没有 match", path.display());
                declared.push((
                    manifest["pluginId"].as_str().unwrap().to_string(),
                    kind.clone(),
                ));
            }
        }
        declared.sort_by(|left, right| left.0.cmp(&right.0));
        let kinds = AssetKinds::declared_by(declared.iter().map(|(id, kind)| (id.as_str(), kind)));
        for (extension, expected) in [
            ("png", "image"),
            ("flac", "audio"),
            ("mkv", "video"),
            ("epub", "ebook"),
            ("cbz", "manga"),
            ("ttf", "font"),
            ("glb", "model3d"),
            ("psd", "design"),
            ("zip", "archive"),
            ("msi", "software"),
            ("nes", "game"),
            ("sln", "project"),
        ] {
            assert_eq!(
                kinds.resolve(extension, &meta(&[])).as_deref(),
                Some(expected),
                "{extension}"
            );
        }
        // 每个扩展名只能被一条只看扩展名的规则认领，否则结果取决于插件先后。
        let mut owners = BTreeMap::new();
        for kind in &kinds.kinds {
            for rule in kind.rules.iter().filter(|rule| rule.fields.is_empty()) {
                for extension in &rule.extensions {
                    let taken = owners.insert(extension.clone(), kind.id.clone());
                    assert_eq!(taken, None, "{extension} 被两种类型认领");
                }
            }
        }
        let episode = meta(&[("episodeNumber", json!(3))]);
        assert_eq!(
            kinds.resolve("mkv", &episode).as_deref(),
            Some("video"),
            "普通剧集不是番剧"
        );
        let anime = meta(&[("episodeNumber", json!(3)), ("bangumiId", json!(1))]);
        assert_eq!(kinds.resolve("mkv", &anime).as_deref(), Some("anime"));
        let page = meta(&[("chapterNumber", json!(1))]);
        assert_eq!(kinds.resolve("jpg", &page).as_deref(), Some("manga"));
    }

    /// 封面文件夹取自己类型声明的两个字段；没有声明、写坏了或没有类型的都是空的。
    #[test]
    fn cover_folder_follows_the_kind_of_the_file() {
        let book = json!({ "id": "drama", "match": [{ "extensions": ["mp3"], "fields": ["dramaId"] }],
            "coverFolder": { "path": "dramaFolder", "name": "dramaId" } });
        let song = json!({ "id": "song", "match": [{ "extensions": ["mp3"] }], "coverFolder": {} });
        let kinds = AssetKinds::declared_by([("a", &book), ("b", &song)].into_iter());
        let values = [("dramaId", json!("D1")), ("dramaFolder", json!("剧/D1"))];
        assert_eq!(
            kinds.cover_folder("mp3", &meta(&values)),
            (Some("剧/D1".into()), Some("D1".into()))
        );
        assert_eq!(kinds.cover_folder("mp3", &meta(&values[1..])), (None, None));
        assert_eq!(kinds.cover_folder("txt", &meta(&values)), (None, None));
    }
}
