//! 文件内容变了以后，把插件填的字段重读一遍；用户填的不动。
//!
//! 算法：
//! 1. 问插件以前先认出哪些文件要重读（[`RereadPlan`]）。大小和修改时间都没变的不看（刚收进来的带着算好的哈希，照样比）；变了的算一次内容哈希，
//!    真的不同才算换了内容，只碰过时间的不算。上次没等到答复的（`metadata.stale`）也在内，它们有部分索引，
//!    不用翻整张表。
//! 2. 要重读的文件当成第一次见到来问插件，它自己以前填的单独放着，用户和别的插件填的照样告诉它。
//! 3. 写素材的同一个事务里结算（[`settle`]）：答复里有的换上新值；读过却没有的删掉（不是这种文件、文件坏了也算
//!    读过）；说这次没读成的、整个没答上来的留着旧值、记成等着重读，下次同步再问那个插件。
//!    只读出一部分的（字段和没读成都报了），给了的先换上，全部仍记成等着重读（[`asset_store::owe_metadata`]）。
//!    以前的插件漏掉一个文件不说原因，旧值留着但不再问，不然每次同步都要重开一遍。
//! 4. 有实际变化才给素材升版本、写一条修订（[`Rereading::finish`]），连着几次重读并成一条。不进操作记录，
//!    搜索索引由触发器跟上。

use std::collections::BTreeSet;

use super::*;

/// 一个文件为什么要重读。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Reread {
    /// 内容变了，所有插件都要重问。
    Changed,
    /// 内容没变，只是这几个插件还欠着答复。
    Owed(BTreeSet<String>),
}

impl Reread {
    /// 这次要不要 `plugin_id` 从头读这个文件。
    pub(super) fn asks(&self, plugin_id: &str) -> bool {
        match self {
            Self::Changed => true,
            Self::Owed(plugins) => plugins.contains(plugin_id),
        }
    }
}

/// 这次同步要重读的文件。
#[derive(Default)]
pub(super) struct RereadPlan {
    files: BTreeMap<String, Reread>,
    /// 这些文件上每个字段是谁填的。
    origins: BTreeMap<String, Origins>,
    /// 为了比内容已经算过的哈希，写素材时接着用，不算第二遍。
    hashes: BTreeMap<String, String>,
    /// 现在能给默认值的插件。填过字段、后来卸掉或停用的不在里面。
    providers: BTreeSet<String>,
}

impl RereadPlan {
    pub(super) fn for_providers(service_root: &Path) -> Self {
        let providers = plugin_catalog(service_root).metadata_default_providers();
        Self {
            providers: providers.into_iter().map(|(plugin, _)| plugin).collect(),
            ..Self::default()
        }
    }

    /// 比较一个扫到的文件和库里的记录，认出内容变了的和还欠着答复（`owed`）的。会读文件，别在写事务里做。
    pub(super) fn look(
        &mut self,
        file: &DiscoveredFile,
        record: &ExistingAssetRecord,
        owed: Option<&BTreeSet<String>>,
    ) -> Result<(), rusqlite::Error> {
        let resized = record.size_bytes != file.size_bytes;
        let touched = resized || record.modified_at != file.modified_at;
        let known = record.hash.as_ref().filter(|hash| is_content_hash(hash));
        let mut changed = false;
        // 刚写进来的带着算好的哈希，大小和时间碰巧一样也比得出来。
        let told = file.known_hash.is_some() && file.known_hash != record.hash;
        if (touched || told || known.is_none()) && !file.is_virtual {
            let hash = discovered_file_content_hash(file, None)?;
            // 旧记录没有内容哈希时，只有大小不同才说得准。
            changed = match known {
                Some(known) => *known != hash,
                None => resized,
            };
            self.hashes.insert(file.relative_path.clone(), hash);
        }
        let reread = if changed {
            Some(Reread::Changed)
        } else {
            owed.cloned().map(Reread::Owed)
        };
        if let Some(reread) = reread {
            self.files.insert(file.relative_path.clone(), reread);
        }
        Ok(())
    }

    /// 读出要重读的文件上每个字段是谁填的。
    pub(super) fn load_origins(
        &mut self,
        tx: &Transaction<'_>,
        existing: &BTreeMap<String, ExistingAssetRecord>,
    ) -> Result<(), rusqlite::Error> {
        for path in self.files.keys() {
            if let Some(record) = existing.get(path) {
                let origins = load_origins(tx, &record.asset_id)?;
                self.origins.insert(path.clone(), origins);
            }
        }
        Ok(())
    }

    /// 这条路径要不要重读。
    pub(super) fn reread(&self, path: &str) -> Option<&Reread> {
        self.files.get(path)
    }

    /// 要重读的文件上每个字段是谁填的，不用重读的是空的。
    pub(super) fn origins(&self, path: &str) -> Origins {
        self.origins.get(path).cloned().unwrap_or_default()
    }

    /// 写这个文件的素材时要用的：插件的答复、算好的哈希、怎么重读。颜色和补齐到哪里由调用方填上。
    pub(super) fn update_of<'a>(
        &'a self,
        path: &str,
        defaults: &'a BTreeMap<String, FileDefaults>,
    ) -> FileUpdate<'a> {
        FileUpdate {
            answer: defaults.get(path),
            hash: self.hashes.get(path).map(String::as_str),
            reread: self.files.get(path),
            providers: &self.providers,
            palette: &[],
            stamp: "",
        }
    }
}

/// 还欠着答复的素材，和欠着的插件。
pub(super) fn load_owed(
    tx: &Transaction<'_>,
) -> Result<HashMap<String, BTreeSet<String>>, rusqlite::Error> {
    let mut statement = tx.prepare_cached(
        "SELECT asset_id, filled_by FROM metadata WHERE stale = 1 AND filled_by IS NOT NULL",
    )?;
    let mut rows = statement.query([])?;
    let mut owed = HashMap::<String, BTreeSet<String>>::new();
    while let Some(row) = rows.next()? {
        owed.entry(row.get(0)?).or_default().insert(row.get(1)?);
    }
    Ok(owed)
}

/// 写一个文件的素材时，同步先准备好的东西。
#[derive(Clone, Copy)]
pub(super) struct FileUpdate<'a> {
    pub(super) answer: Option<&'a FileDefaults>,
    pub(super) hash: Option<&'a str>,
    pub(super) reread: Option<&'a Reread>,
    providers: &'a BTreeSet<String>,
    /// 宿主自己从画面里取的颜色。
    pub(super) palette: &'a [String],
    /// 默认元数据这次以后算补齐到哪里。
    pub(super) stamp: &'a str,
}

impl FileUpdate<'_> {
    pub(super) fn changed(&self) -> bool {
        self.reread == Some(&Reread::Changed)
    }

    /// 宿主自己从画面里取的颜色要不要重算，要的话算出来。
    pub(super) fn take_palette(&self, file: &DiscoveredFile) -> Vec<String> {
        if !self.reread.is_some_and(|reread| reread.asks(HOST_ORIGIN)) {
            return Vec::new();
        }
        palette_of(file)
    }
}

/// 本地文件画面里的颜色，不是图的没有。
pub(super) fn palette_of(file: &DiscoveredFile) -> Vec<String> {
    file.absolute_path
        .as_deref()
        .filter(|_| !file.is_virtual)
        .map(|path| extract_image_palette(path, &file.extension))
        .unwrap_or_default()
}

/// 一个素材正在重读：记着重读以前的样子。
pub(super) struct Rereading<'a> {
    repo_id: &'a LibraryKey,
    asset_id: &'a str,
    before: MetadataState,
}

impl<'a> Rereading<'a> {
    /// 开始重读并把字段换好。内容变了时先把插件填的都记成等着重读，再按答复结算。
    /// `mirror` 是资源库的来源插件，它镜像的字段每次同步都会重写，不在这里管。
    pub(super) fn begin(
        tx: &Transaction<'_>,
        repo_id: &'a LibraryKey,
        asset_id: &'a str,
        mirror: &str,
        update: &FileUpdate<'_>,
        palette: &[String],
        now: &str,
    ) -> Result<Self, rusqlite::Error> {
        let before = MetadataState::load(tx, asset_id)?;
        if update.changed() {
            asset_store::mark_metadata_stale(tx, asset_id, mirror)?;
        }
        settle(tx, asset_id, update, palette, now)?;
        Ok(Self {
            repo_id,
            asset_id,
            before,
        })
    }

    /// 素材都写好以后：真的变了才升版本、写一条修订。
    pub(super) fn finish(self, tx: &Transaction<'_>, now: &str) -> Result<(), rusqlite::Error> {
        let after = MetadataState::load(tx, self.asset_id)?;
        if after.values == self.before.values {
            return Ok(());
        }
        let revision = NewRevision {
            repo_id: self.repo_id,
            asset_id: self.asset_id,
            version: asset_store::bump_asset_version(tx, self.asset_id, now)?,
            at: now,
            operation: "metadata.reread",
            source: "sync",
        };
        if extend_last_revision(tx, &revision, &after)? {
            return Ok(());
        }
        record_revision(tx, &revision, self.before, after)
    }
}

/// 按答复处理一个素材等着重读的字段。新出现的字段由后面的默认值补上。
///
/// 填它的插件答过：有新值就换，没有就删。填它的插件没答上来就不动，哪怕别的插件给了同名的值，不然它答上来时
/// 已经轮不到它。填它的插件已经不在了的，内容变了而且别的插件读出了东西才照样处理；内容没变时旧值没有错，留着。
fn settle(
    tx: &Transaction<'_>,
    asset_id: &str,
    update: &FileUpdate<'_>,
    palette: &[String],
    now: &str,
) -> Result<(), rusqlite::Error> {
    let stale = tx
        .prepare_cached("SELECT key, filled_by FROM metadata WHERE asset_id = ?1 AND stale = 1")?
        .query_map([asset_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let mut answer = update.answer.cloned().unwrap_or_default();
    if update.reread.is_some_and(|reread| reread.asks(HOST_ORIGIN)) {
        // 画面解不开时主色和色板留着旧的，内容不变就不再试。
        if palette.is_empty() {
            answer.silent.insert(HOST_ORIGIN.to_string());
        } else {
            answer.answered.insert(HOST_ORIGIN.to_string());
        }
        if let Some(primary) = palette.first() {
            for (key, value) in [
                ("color", serde_json::json!(primary)),
                ("palette", serde_json::json!(palette)),
            ] {
                let by = HOST_ORIGIN.to_string();
                let host = FilledField { value, by };
                answer.fields.entry(key.to_string()).or_insert(host);
            }
        }
    }
    let read = update.changed() && !answer.fields.is_empty();
    let mut kept = Vec::new();
    for (key, owner) in stale {
        let owner = owner.unwrap_or_default();
        if answer.silent.contains(&owner) {
            asset_store::keep_stale_metadata(tx, asset_id, &key)?;
            continue;
        }
        let known = owner == HOST_ORIGIN || update.providers.contains(&owner);
        let settled = answer.answered.contains(&owner) || (!known && read);
        let partial = answer.partial.contains(&owner);
        match answer.fields.get(&key) {
            Some(filled) if partial && filled.by == owner => {
                asset_store::fill_metadata(tx, asset_id, &key, &filled.value, owner.as_str(), now)?
            }
            // 插件已经不在的没有可等的，不用每次同步都提醒。
            _ if !settled && !known => {}
            _ if !settled => kept.push(key),
            Some(filled) => asset_store::fill_metadata(
                tx,
                asset_id,
                &key,
                &filled.value,
                filled.by.as_str(),
                now,
            )?,
            None => asset_store::remove_metadata(tx, asset_id, &key)?,
        }
    }
    // 还欠着的以后每次同步都会再问，只在内容刚变的这次提醒。
    if update.changed() && !kept.is_empty() {
        crate::app_log!(
            "warn",
            "repository.sync",
            "rereadPending",
            "文件内容变了，有插件这次没答上来，它填的字段先留着旧值，下次同步再读。",
            serde_json::json!({ "assetId": asset_id, "fields": kept })
        );
    }
    Ok(())
}

/// 内容变了的文件去掉生成的缩略图，下次看到时重画；用户自己换的留着。
pub(super) fn drop_generated_thumbnail(
    tx: &Transaction<'_>,
    repo_id: &LibraryKey,
    asset_id: &str,
    path: &str,
) -> Result<(), rusqlite::Error> {
    let custom =
        load_entry_thumbnail_record(tx, repo_id, path, "file")?.is_some_and(|record| record.custom);
    if custom {
        return Ok(());
    }
    remove_entry_thumbnail_record(tx, repo_id, path, "file")?;
    asset_store::set_asset_thumbnail(tx, asset_id, None)?;
    asset_store::remove_metadata(tx, asset_id, THUMBNAIL_PALETTE)
}
