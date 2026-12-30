//! 认出同步时不用写的文件。
//!
//! 同步先把判断要用的几样一次读出来（[`Known`]），再逐个文件比（[`Known::need`]），不为每个文件查库：
//!
//! 1. 素材行里随文件走的内容、来源报的标签和封面、来源镜像的字段、硬链接成员的状态，全都和库里一样。
//!    换了内容但大小没变的，靠修改时间（或者调用方已经算好的哈希）认，和写入时用的是同一个判断。
//! 2. 没有字段等着重读（`metadata.stale`）。
//! 3. 默认元数据补齐过：`assets.defaults_from` 里宿主和每个现有插件都在。它和默认值在同一个事务里写，
//!    写到一半的、插件没答上来的、插件换了版本的都对不上，只拿这些文件再去问缺的插件。
//! 4. 同一个文件夹里没有增减过别的文件，或者没有插件看旁边，见 `sync_neighbours.rs`。

use std::borrow::Cow;
use std::collections::BTreeSet;

use super::tags::Renames;
use super::*;

/// 宿主自己的默认值种好了。宿主种的东西多了时加版本号，旧素材会再走一遍。
const HOST_DEFAULTS: &str = "host@1";

/// 看旁边的插件（清单 `metadataDefaults.sameFolder`）的标记都以它结尾。标记里写着，才认得出现在停用着的
/// 插件；清单改了声明时标记也跟着变，那个插件会拿旧素材重新问一遍。
const SAME_FOLDER: &str = "+sameFolder";

/// 宿主给每个素材都种的字段，见 [`ensure_default_metadata`]。
const HOST_DEFAULT_KEYS: [&str; 8] = [
    "title",
    "favorite",
    "type",
    "rating",
    "comment",
    "link",
    "tagGroups",
    "addedToLibraryAt",
];

/// 现在能给默认值的插件，各记成什么。
pub(super) struct DefaultSources {
    /// 插件编号到 `编号@版本:方法`，看旁边的后面还有 [`SAME_FOLDER`]。
    marks: BTreeMap<String, String>,
    /// 全都给过时那一列的样子，绝大多数素材直接比它。
    complete: String,
}

impl DefaultSources {
    pub(super) fn load(service_root: &Path) -> Self {
        let catalog = plugin_catalog(service_root);
        let mark = |(plugin_id, action): (String, String)| {
            let manifest = catalog.manifest(&plugin_id);
            let version = manifest.map_or("", |manifest| manifest.version.as_str());
            // 写错类型的读清单时就拒绝了，到不了这里。
            let beside = manifest
                .is_some_and(|manifest| defaults_need_same_folder(manifest).unwrap_or_default());
            let beside = if beside { SAME_FOLDER } else { "" };
            let mark = format!("{plugin_id}@{version}:{action}{beside}");
            (plugin_id, mark)
        };
        let providers = catalog.metadata_default_providers().into_iter();
        let marks = providers.map(mark).collect::<BTreeMap<_, _>>();
        let mut sources = Self {
            marks,
            complete: String::new(),
        };
        sources.complete = sources.stamp(None, |_| true);
        sources
    }

    /// 写进 `defaults_from` 的一份：以前记着、现在还有的，加上这次给过的。宿主的总在里面。
    pub(super) fn stamp(&self, before: Option<&str>, gave: impl Fn(&str) -> bool) -> String {
        let before = marks_in(before);
        let kept = self
            .marks
            .iter()
            .filter(|(plugin_id, mark)| gave(plugin_id) || before.contains(*mark))
            .map(|(_, mark)| mark.as_str());
        let marks = kept.chain([HOST_DEFAULTS]).collect::<BTreeSet<_>>();
        serde_json::json!(marks).to_string()
    }

    /// 默认值是不是都补齐过。
    fn all_in(&self, recorded: Option<&str>) -> bool {
        let Some(recorded) = recorded else {
            return false;
        };
        if recorded == self.complete {
            return true;
        }
        let marks = marks_in(Some(recorded));
        marks.contains(HOST_DEFAULTS) && self.marks.values().all(|mark| marks.contains(mark))
    }

    /// 已经给过、不用再问的插件。
    fn settled(&self, recorded: Option<&str>) -> BTreeSet<String> {
        let marks = marks_in(recorded);
        let settled = self.marks.iter().filter(|(_, mark)| marks.contains(*mark));
        settled.map(|(plugin_id, _)| plugin_id.clone()).collect()
    }
}

fn marks_in(recorded: Option<&str>) -> BTreeSet<String> {
    recorded
        .and_then(|recorded| serde_json::from_str(recorded).ok())
        .unwrap_or_default()
}

/// 去掉看旁边的插件的标记。
fn without_same_folder(recorded: &str) -> Cow<'_, str> {
    if !recorded.contains(SAME_FOLDER) {
        return Cow::Borrowed(recorded);
    }
    let mut marks = marks_in(Some(recorded));
    marks.retain(|mark| !mark.ends_with(SAME_FOLDER));
    Cow::Owned(serde_json::json!(marks).to_string())
}

/// 同步用的两列和一张表是不是都在。每次打开库都问一次，只看表结构。
pub(super) fn has_sync_columns(connection: &Connection) -> Result<bool, rusqlite::Error> {
    connection
        .prepare_cached(
            "SELECT EXISTS (SELECT 1 FROM pragma_table_info('assets') WHERE name = 'defaults_from')
                AND EXISTS (SELECT 1 FROM pragma_table_info('repositories')
                            WHERE name = 'first_synced_at')
                AND EXISTS (SELECT 1 FROM sqlite_master
                            WHERE type = 'table' AND name = 'folders_to_reask')",
        )?
        .query_row([], |row| row.get(0))
}

/// 给旧库补上这些，已经有的不动。默认元数据补齐到哪里不知道，下次同步都看一遍；以前的同步要么整个写进去、
/// 要么什么都没有，文件夹和素材都有记录的就是做完过。
pub(super) fn add_sync_columns(connection: &Connection) -> Result<(), rusqlite::Error> {
    connection.execute_batch(FOLDERS_TO_REASK_SQL)?;
    for (table, column) in [
        ("assets", "defaults_from"),
        ("repositories", "first_synced_at"),
    ] {
        let known: bool = connection
            .prepare("SELECT EXISTS (SELECT 1 FROM pragma_table_info(?1) WHERE name = ?2)")?
            .query_row([table, column], |row| row.get(0))?;
        if known {
            continue;
        }
        connection.execute(&format!("ALTER TABLE {table} ADD COLUMN {column} TEXT"), [])?;
        if column == "first_synced_at" {
            connection.execute(
                "UPDATE repositories SET first_synced_at =
                   (SELECT MAX(updated_at) FROM directories
                    WHERE directories.repo_id = repositories.repo_id)
                 WHERE EXISTS (SELECT 1 FROM assets WHERE assets.repo_id = repositories.repo_id)",
                [],
            )?;
        }
    }
    Ok(())
}

/// 宿主种的默认值一样不缺的素材。
pub(super) fn load_host_seeded(
    tx: &Transaction<'_>,
    asset_ids: &[String],
) -> Result<HashSet<String>, rusqlite::Error> {
    let mut statement = tx.prepare_cached(
        "SELECT asset_id FROM metadata
         WHERE asset_id IN (SELECT value FROM json_each(?1))
           AND key IN (SELECT value FROM json_each(?2))
         GROUP BY asset_id HAVING COUNT(*) = ?3",
    )?;
    let ids = serde_json::json!(asset_ids).to_string();
    let keys = serde_json::json!(HOST_DEFAULT_KEYS).to_string();
    let rows = statement.query_map(params![ids, keys, HOST_DEFAULT_KEYS.len() as i64], |row| {
        row.get(0)
    })?;
    rows.collect()
}

/// 一个文件这次要做什么。
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Need {
    /// 和上次一样，什么也不写。
    Nothing,
    /// 文件没变，只是有插件还没答过，或者有字段等着重读：问完再看有没有要写的。里面是不用再问的插件。
    Ask(BTreeSet<String>),
    /// 新的，或者有变化。
    Write,
}

/// 硬链接成员在库里的样子。
struct Member {
    path: String,
    content_hash: String,
    state: String,
}

/// 同步开始时库里的样子，比较和写入以前核对都用它。
pub(super) struct Known {
    pub(super) existing: BTreeMap<String, ExistingAssetRecord>,
    /// 还欠着答复的素材和插件。
    pub(super) owed: HashMap<String, BTreeSet<String>>,
    members: HashMap<String, Member>,
    /// 来源会报标签的资源库才读；别的资源库的标签是用户的，同步不碰。
    tags: Option<HashMap<String, BTreeSet<String>>>,
    /// 并过、改过名的标签，来源里可能还是旧名字。
    renames: Renames,
    /// 来源镜像的字段：值和是谁填的。
    mirrored: HashMap<String, BTreeMap<String, (serde_json::Value, Option<String>)>>,
    mirror: String,
    mirror_keys: Vec<String>,
    /// 来源报过、或者用户自己换过（为真）封面的文件。
    covers: HashMap<String, bool>,
    /// 增减过文件、里面的都要拿去再问看旁边的插件的文件夹，和记号。只有整库同步读。
    pub(super) reask: HashMap<String, String>,
}

impl Known {
    pub(super) fn load(
        tx: &Transaction<'_>,
        repo: &RepositoryRecord,
        mirror_keys: &[String],
    ) -> Result<Self, rusqlite::Error> {
        let reports_tags = repo.backend_record.plugin_id != LOCAL_FILESYSTEM_PLUGIN_ID;
        Ok(Self {
            existing: load_existing_asset_records(tx, &repo.library)?,
            owed: load_owed(tx)?,
            members: load_members(tx, &repo.library)?,
            tags: reports_tags.then(|| load_tags(tx)).transpose()?,
            renames: tags::pointers(tx, &repo.library)?,
            mirrored: load_mirrored(tx, mirror_keys)?,
            mirror: repo.backend_record.plugin_id.clone(),
            mirror_keys: mirror_keys.to_vec(),
            covers: load_covers(tx, &repo.library)?,
            reask: HashMap::new(),
        })
    }

    /// 它的 `defaults_from` 里还算数的：文件夹里增减过别的文件的，看旁边的插件以前答的不算了。
    pub(super) fn standing<'a>(
        &self,
        file: &DiscoveredFile,
        record: &'a ExistingAssetRecord,
    ) -> Option<Cow<'a, str>> {
        let recorded = record.defaults_from.as_deref()?;
        let disturbed = !file.is_virtual && self.reask.contains_key(folder_of(&file.relative_path));
        Some(if disturbed {
            without_same_folder(recorded)
        } else {
            Cow::Borrowed(recorded)
        })
    }

    /// 这个文件要不要写。`moved` 是刚认出搬了家的。
    pub(super) fn need(
        &self,
        file: &DiscoveredFile,
        moved: bool,
        sources: &DefaultSources,
    ) -> Need {
        let Some(record) = self.existing.get(&file.relative_path) else {
            return Need::Write;
        };
        if moved || !self.same_as_recorded(file, record) {
            return Need::Write;
        }
        if self.owed.contains_key(&record.asset_id) {
            // 欠着答复的照老规矩把插件都问一遍，同名的字段才知道听谁的。
            return Need::Ask(BTreeSet::new());
        }
        let standing = self.standing(file, record);
        let standing = standing.as_deref();
        // 去掉的可能只是停用着的插件：没有要问的，也得记下它的不算数了，不然启用以后不会补问。
        if sources.all_in(standing) && standing == record.defaults_from.as_deref() {
            Need::Nothing
        } else {
            Need::Ask(sources.settled(standing))
        }
    }

    /// 文件和来源报的都和库里一样。
    fn same_as_recorded(&self, file: &DiscoveredFile, record: &ExistingAssetRecord) -> bool {
        let hashed = file.is_virtual || record.hash.as_deref().is_some_and(is_content_hash);
        let told = file.known_hash.is_some() && file.known_hash != record.hash;
        let payload = merged_discovered_source_payload(file, Some(record));
        record.status == file.status.as_deref().unwrap_or("synced")
            && record.missing_since.is_none()
            && hashed
            && !told
            && record.size_bytes == file.size_bytes
            && record.modified_at == file.modified_at
            && record.filename == file.filename
            && record.extension == file.extension
            && record.is_virtual == file.is_virtual
            && record.provider_id == file.provider_id
            && record.provider_item_id == file.provider_item_id
            && record.local_absolute_path == file.local_absolute_path
            && record.source_payload == payload
            && self.same_cover(file, record)
            && self.same_tags(file, record)
            && self.same_mirror(record, payload.as_ref())
            && self.same_member(file, record)
    }

    /// 用户自己换过的不管来源报什么。来源以前报过、现在不报了的要清掉。
    fn same_cover(&self, file: &DiscoveredFile, record: &ExistingAssetRecord) -> bool {
        let known = self.covers.get(&file.relative_path);
        if !source_manages_thumbnail(file) || known == Some(&true) {
            return true;
        }
        match &file.thumbnail_local_absolute_path {
            Some(cover) => record.thumbnail_path.as_ref() == Some(cover),
            None => known.is_none(),
        }
    }

    fn same_tags(&self, file: &DiscoveredFile, record: &ExistingAssetRecord) -> bool {
        let Some(tags) = &file.tags else {
            return true;
        };
        let Some(known) = &self.tags else {
            return false;
        };
        let renamed = self.renames.tags(tags);
        let tags = renamed.as_ref().unwrap_or(tags);
        let known = known.get(&record.asset_id);
        tags.iter()
            .all(|tag| known.is_some_and(|known| known.contains(tag)))
            && known.map_or(0, BTreeSet::len) == tags.iter().collect::<BTreeSet<_>>().len()
    }

    fn same_mirror(
        &self,
        record: &ExistingAssetRecord,
        payload: Option<&serde_json::Value>,
    ) -> bool {
        let known = self.mirrored.get(&record.asset_id);
        self.mirror_keys.iter().all(|key| {
            let Some(value) = payload.and_then(|payload| payload.get(key)) else {
                return true;
            };
            known
                .and_then(|known| known.get(key))
                .is_some_and(|(kept, by)| kept == value && by.as_deref() == Some(&self.mirror))
        })
    }

    /// 硬链接成员再核对一遍也还是现在这个样子。
    fn same_member(&self, file: &DiscoveredFile, record: &ExistingAssetRecord) -> bool {
        let hash = record.hash.as_deref().unwrap_or_default();
        self.members.get(&record.asset_id).is_none_or(|member| {
            file.is_virtual
                || (member.path == file.relative_path
                    && member.state
                        == verified_member_state(&member.content_hash, hash, &member.state))
        })
    }
}

/// 问过插件以后，没变的文件有没有要写进元数据的。
///
/// `known` 是它现有的元数据，`owed` 是欠着答复的插件。欠着的这次还是没答上来就先不动，下次再问。
pub(super) fn answer_adds(
    file: &DiscoveredFile,
    known: Option<&BTreeMap<String, serde_json::Value>>,
    owed: Option<&BTreeSet<String>>,
    answer: Option<&FileDefaults>,
) -> bool {
    let lacks = |key: &str| known.is_none_or(|known| !known.contains_key(key));
    if file.created_at.is_some() && lacks("fileCreatedAt") {
        return true;
    }
    let came = |plugin_id: &String| {
        plugin_id == HOST_ORIGIN
            || answer.is_some_and(|answer| {
                [&answer.answered, &answer.partial, &answer.silent]
                    .iter()
                    .any(|plugins| plugins.contains(plugin_id))
            })
    };
    owed.is_some_and(|owed| owed.iter().any(came))
        || answer.is_some_and(|answer| {
            !answer.partial.is_empty() || answer.fields.keys().any(|key| lacks(key))
        })
}

fn load_covers(
    tx: &Transaction<'_>,
    repo_id: &LibraryKey,
) -> Result<HashMap<String, bool>, rusqlite::Error> {
    tx.prepare_cached(
        "SELECT path, custom != 0 FROM entry_thumbnails WHERE repo_id = ?1 AND kind = 'file'",
    )?
    .query_map([repo_id], |row| Ok((row.get(0)?, row.get(1)?)))?
    .collect()
}

fn load_members(
    tx: &Transaction<'_>,
    repo_id: &LibraryKey,
) -> Result<HashMap<String, Member>, rusqlite::Error> {
    tx.prepare_cached(
        r#"
        SELECT hm.asset_id, hm.path, hg.content_hash, hm.link_state
        FROM hardlink_members hm
        JOIN hardlink_groups hg ON hg.group_id = hm.group_id
        WHERE hm.repo_id = ?1
        "#,
    )?
    .query_map([repo_id], |row| {
        Ok((
            row.get(0)?,
            Member {
                path: row.get(1)?,
                content_hash: row.get(2)?,
                state: row.get(3)?,
            },
        ))
    })?
    .collect()
}

fn load_tags(tx: &Transaction<'_>) -> Result<HashMap<String, BTreeSet<String>>, rusqlite::Error> {
    let mut statement = tx.prepare_cached("SELECT asset_id, tag FROM tags")?;
    let mut rows = statement.query([])?;
    let mut tags = HashMap::<String, BTreeSet<String>>::new();
    while let Some(row) = rows.next()? {
        tags.entry(row.get(0)?).or_default().insert(row.get(1)?);
    }
    Ok(tags)
}

#[allow(clippy::type_complexity)]
fn load_mirrored(
    tx: &Transaction<'_>,
    keys: &[String],
) -> Result<HashMap<String, BTreeMap<String, (serde_json::Value, Option<String>)>>, rusqlite::Error>
{
    let mut mirrored = HashMap::<String, BTreeMap<_, _>>::new();
    if keys.is_empty() {
        return Ok(mirrored);
    }
    let mut statement = tx.prepare_cached(
        "SELECT asset_id, key, value_json, filled_by FROM metadata
         WHERE key IN (SELECT value FROM json_each(?1))",
    )?;
    let mut rows = statement.query([serde_json::json!(keys).to_string()])?;
    while let Some(row) = rows.next()? {
        let value = parse_json_column(&row.get::<_, String>(2)?)?;
        let fields = mirrored.entry(row.get(0)?).or_default();
        fields.insert(row.get(1)?, (value, row.get(3)?));
    }
    Ok(mirrored)
}
