//! 文件夹当一件素材：类型声明了 `wholeFolder`、主文件写着 `folderLevels` 时，这个文件代表它所在的整个文件夹。
//!
//! 和主类型一样在读取时算，不落库：改了 `folderLevels`、停用了那个类型，下一次读取就变回普通文件夹。

use super::*;

/// 主文件的元数据里写着这件东西从往上第几层文件夹开始，1 是文件所在的那层，用户改回普通文件夹以后是负数（或者 0）。
pub(super) const FOLDER_LEVELS_KEY: &str = "folderLevels";

/// 一次查多少个主文件的元数据。
const LEAD_BATCH: usize = 500;

/// 一个库里当成一件的文件夹。
#[derive(Debug, Default)]
pub(super) struct WholeFolders {
    /// 文件夹的路径和它的主文件。
    leads: BTreeMap<String, Lead>,
    /// 就算在某一件里面也单独列的文件：用户亲手放进合集的。
    apart: HashSet<String>,
}

#[derive(Debug, Clone)]
struct Lead {
    asset_id: String,
    path: String,
}

/// 一个文件在某个范围里算什么。
#[derive(Debug, PartialEq, Eq)]
enum Place<'a> {
    /// 普通文件。
    Plain,
    /// 代表这个文件夹。
    Lead(&'a str),
    /// 属于某件东西，在这个范围里不单独列出来。
    Within,
}

/// 直接放在一个文件夹里的：文件自己在那里，或者它代表的整个文件夹在那里。
pub(super) struct DirectlyIn<'w> {
    directory: &'w str,
    leads: HashSet<&'w str>,
}

impl DirectlyIn<'_> {
    pub(super) fn directory(&self) -> &str {
        self.directory
    }

    /// 代表整个文件夹的那些主文件。
    pub(super) fn leads(&self) -> impl Iterator<Item = &str> {
        self.leads.iter().copied()
    }

    pub(super) fn holds(&self, path: &str) -> bool {
        parent_of(path) == self.directory || self.leads.contains(path)
    }
}

/// 整个文件夹的合计。
pub(super) struct Totals {
    pub(super) size_bytes: i64,
    file_count: usize,
    pub(super) modified_at: Option<String>,
}

impl WholeFolders {
    /// 读出当前算成一件的文件夹。
    ///
    /// 算法：只看写着 `folderLevels` 的文件。按路径排好以后同一个文件夹先到先得，再去掉外面还有一件的，
    /// 这样一件里面不会再套一件。会把整个资源库算成一件的不认。
    pub(super) fn load(
        connection: &Connection,
        repo_id: &LibraryKey,
        kinds: &AssetKinds,
    ) -> Result<Self, rusqlite::Error> {
        if !kinds.kinds.iter().any(|kind| kind.whole_folder) {
            return Ok(Self::default());
        }
        let mut statement = connection.prepare_cached(
            r#"
            SELECT a.asset_id, a.path, a.extension, m.value_json
            FROM metadata m
            JOIN assets a ON a.asset_id = m.asset_id
            WHERE m.key = ?2 AND a.repo_id = ?1 AND a.status != 'deleted'
            ORDER BY a.path
            "#,
        )?;
        let stated = statement
            .query_map(params![repo_id, FOLDER_LEVELS_KEY], |row| {
                let levels: String = row.get(3)?;
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    parse_json_column(&levels)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let stated = stated
            .into_iter()
            .filter_map(|(asset_id, path, extension, levels)| {
                let folder = folder_above(&path, levels.as_u64()?)?.to_string();
                Some((folder, Lead { asset_id, path }, extension))
            })
            .collect::<Vec<_>>();
        let mut leads = BTreeMap::new();
        for batch in stated.chunks(LEAD_BATCH) {
            let ids = batch.iter().map(|(_, lead, _)| lead.asset_id.clone());
            let metadata = load_metadata_maps_for_assets(connection, &ids.collect::<Vec<_>>())?;
            for (folder, lead, extension) in batch {
                let whole = metadata.get(&lead.asset_id).is_some_and(|metadata| {
                    let kind = kinds.resolve(extension, metadata);
                    let mut declared = kinds.kinds.iter();
                    declared.any(|rules| rules.whole_folder && Some(&rules.id) == kind.as_ref())
                });
                if whole {
                    leads.entry(folder.clone()).or_insert_with(|| lead.clone());
                }
            }
        }
        let folders = leads.keys().cloned().collect::<HashSet<_>>();
        leads.retain(|folder, _| !ancestors(folder).any(|above| folders.contains(above)));
        Ok(Self {
            leads,
            apart: HashSet::new(),
        })
    }

    /// 这几个文件单独列，不藏在哪一件里面。
    pub(super) fn set_apart(&mut self, paths: impl IntoIterator<Item = String>) {
        if !self.is_empty() {
            self.apart = paths.into_iter().collect();
        }
    }

    /// 各件主文件的编号。它们对外的名字和大小是整个文件夹的，和自己的那行不一样。
    pub(super) fn lead_ids(&self) -> impl Iterator<Item = &String> {
        self.leads.values().map(|lead| &lead.asset_id)
    }

    pub(super) fn is_empty(&self) -> bool {
        self.leads.is_empty()
    }

    /// 把这条路径包在里面的那一件，路径就是那个文件夹时也算。
    pub(super) fn holding(&self, path: &str) -> Option<&str> {
        std::iter::once(path)
            .chain(ancestors(path))
            .find_map(|at| self.leads.get_key_value(at))
            .map(|(folder, _)| folder.as_str())
    }

    /// `scope` 是正在看的文件夹，空的是整个库。人已经走进那个文件夹时，里面的文件照常一个个列。
    fn place(&self, path: &str, scope: &str) -> Place<'_> {
        let Some(folder) = self.holding(path) else {
            return Place::Plain;
        };
        if scope == folder || is_below(scope, folder) {
            Place::Plain
        } else if self.leads[folder].path == path {
            Place::Lead(folder)
        } else if self.apart.contains(path) {
            Place::Plain
        } else {
            Place::Within
        }
    }

    /// 站在 `scope` 看，这个文件是不是藏在某一件里面。
    pub(super) fn hides(&self, path: &str, scope: &str) -> bool {
        self.place(path, scope) == Place::Within
    }

    /// 直接放在这个文件夹里的有哪些。
    pub(super) fn directly_in<'w>(&'w self, directory: &'w str) -> DirectlyIn<'w> {
        DirectlyIn {
            directory,
            leads: self.leads_in(directory),
        }
    }

    /// 直接放在这个目录里的那些件的主文件。
    pub(super) fn leads_in(&self, directory: &str) -> HashSet<&str> {
        let leads = self.leads.iter();
        leads
            .filter(|(folder, _)| parent_of(folder) == directory)
            .map(|(_, lead)| lead.path.as_str())
            .collect()
    }

    /// 给素材写上它代表的文件夹；藏在里面的只作标记，要不要留由调用方定。
    pub(super) fn mark_assets(
        &self,
        connection: &Connection,
        repo_id: &LibraryKey,
        scope: &str,
        assets: &mut [AssetSummary],
    ) -> Result<(), rusqlite::Error> {
        if self.is_empty() {
            return Ok(());
        }
        for asset in assets {
            match self.place(&asset.path, scope) {
                Place::Plain => {}
                Place::Within => asset.within_work = true,
                Place::Lead(folder) => {
                    let totals = totals_of(connection, repo_id, folder)?;
                    asset.filename = name_of(folder).to_string();
                    asset.size_bytes = totals.size_bytes;
                    asset.size_label = format_size_label(totals.size_bytes);
                    if let Some(modified_at) = totals.modified_at {
                        asset.modified_at = modified_at;
                    }
                    asset.work_folder = Some(WorkFolder {
                        path: folder.to_string(),
                        file_count: totals.file_count,
                    });
                }
            }
        }
        Ok(())
    }

    /// 只写上它代表的文件夹，名字和大小仍是文件自己的。
    pub(super) fn state_folder(
        &self,
        connection: &Connection,
        repo_id: &LibraryKey,
        asset: &mut AssetSummary,
    ) -> Result<(), rusqlite::Error> {
        match self.place(&asset.path, "") {
            Place::Plain => {}
            Place::Within => asset.within_work = true,
            Place::Lead(folder) => {
                asset.work_folder = Some(WorkFolder {
                    path: folder.to_string(),
                    file_count: totals_of(connection, repo_id, folder)?.file_count,
                });
            }
        }
        Ok(())
    }

    /// 这个文件代表的整个文件夹的名字和合计。
    pub(super) fn name_and_totals(
        &self,
        connection: &Connection,
        repo_id: &LibraryKey,
        path: &str,
    ) -> Result<Option<(String, Totals)>, rusqlite::Error> {
        let Place::Lead(folder) = self.place(path, "") else {
            return Ok(None);
        };
        let totals = totals_of(connection, repo_id, folder)?;
        Ok(Some((name_of(folder).to_string(), totals)))
    }

    /// 目录列表里把当成一件的子文件夹换成它的主文件。要在排序和分页之前调用。
    pub(super) fn fold_directories(
        &self,
        connection: &Connection,
        repo_id: &LibraryKey,
        entries: &mut [FileSystemEntry],
    ) -> Result<(), rusqlite::Error> {
        for entry in entries {
            if !matches!(entry.kind, FileSystemEntryKind::Directory) {
                continue;
            }
            let Some(lead) = self.leads.get(&entry.path) else {
                continue;
            };
            let Some(asset) = load_asset_summary(connection, repo_id, &lead.asset_id)? else {
                continue;
            };
            let totals = totals_of(connection, repo_id, &entry.path)?;
            entry.kind = FileSystemEntryKind::File;
            entry.path = asset.path;
            entry.extension = Some(asset.extension);
            entry.size_bytes = Some(totals.size_bytes);
            entry.modified_at = totals.modified_at.or(Some(asset.modified_at));
        }
        Ok(())
    }

    /// 给目录列表里换过来的条目写上它代表的文件夹。
    pub(super) fn mark_entries(
        &self,
        connection: &Connection,
        repo_id: &LibraryKey,
        scope: &str,
        entries: &mut [FileBrowserEntry],
    ) -> Result<(), rusqlite::Error> {
        for entry in entries.iter_mut().filter(|entry| entry.kind == "file") {
            if let Place::Lead(folder) = self.place(&entry.path, scope) {
                entry.work_folder = Some(WorkFolder {
                    path: folder.to_string(),
                    file_count: totals_of(connection, repo_id, folder)?.file_count,
                });
            }
        }
        Ok(())
    }

    /// 文件夹树里收起当成一件的文件夹，在上一层的数量里算一个。
    pub(super) fn trim_tree(
        &self,
        records: &mut Vec<DirectoryRecord>,
        file_counts: &mut BTreeMap<String, usize>,
    ) {
        records.retain(|record| self.holding(&record.path).is_none());
        for folder in self.leads.keys() {
            *file_counts
                .entry(parent_of(folder).to_string())
                .or_default() += 1;
        }
    }
}

/// 全部素材，代表整个文件夹的和藏在里面的都标好。
pub(super) fn marked_assets(
    connection: &Connection,
    repo_id: &LibraryKey,
    kinds: &AssetKinds,
) -> Result<Vec<AssetSummary>, rusqlite::Error> {
    let whole = WholeFolders::load(connection, repo_id, kinds)?;
    mark_all(connection, repo_id, &whole, "", None)
}

/// 一个范围里能单独看到的素材，`only` 是只看这些编号：藏在某一件里面的不在里面，代表整个文件夹的用文件夹的名字和大小。
pub(super) fn load_scope_assets(
    connection: &Connection,
    repo_id: &LibraryKey,
    whole: &WholeFolders,
    scope: &str,
    only: Option<&[String]>,
) -> Result<Vec<AssetSummary>, rusqlite::Error> {
    let mut assets = mark_all(connection, repo_id, whole, scope, only)?;
    assets.retain(|asset| !asset.within_work);
    Ok(assets)
}

fn mark_all(
    connection: &Connection,
    repo_id: &LibraryKey,
    whole: &WholeFolders,
    scope: &str,
    only: Option<&[String]>,
) -> Result<Vec<AssetSummary>, rusqlite::Error> {
    let mut assets = load_assets(connection, repo_id, only)?;
    whole.mark_assets(connection, repo_id, scope, &mut assets)?;
    Ok(assets)
}

/// 素材换了位置以后，它还代不代表原来那个文件夹。`moved` 是这次整个动了的那个文件或文件夹。
///
/// `folderLevels` 只说往上几层，主文件单独离开以后会把新的位置认成一件，所以离开了就忘掉它；
/// 修改记录里的也一起去掉，撤销别的字段时才不会带回来。整个文件夹一起动、在里面改名时留着。
pub(super) fn forget_left_folder(
    tx: &Transaction<'_>,
    asset_id: &str,
    old_path: &str,
    new_path: &str,
    moved: &str,
) -> Result<(), rusqlite::Error> {
    let levels = tx
        .query_row(
            "SELECT value_json FROM metadata WHERE asset_id = ?1 AND key = ?2",
            params![asset_id, FOLDER_LEVELS_KEY],
            |row| row.get::<_, String>(0),
        )
        .optional()?;
    let Some(levels) = levels else {
        return Ok(());
    };
    // 用户改回普通文件夹的写成负数，绝对值才是层数。
    let levels = parse_json_column(&levels)?.as_i64().map(i64::unsigned_abs);
    let above = |path| levels.and_then(|levels| folder_above(path, levels));
    let old = above(old_path);
    let along = old.is_some_and(|folder| folder == moved || is_below(folder, moved));
    if along || (old.is_some() && old == above(new_path)) {
        return Ok(());
    }
    asset_store::remove_metadata(tx, asset_id, FOLDER_LEVELS_KEY)?;
    tx.execute(
        r#"
        UPDATE revisions
        SET before_json = json_remove(before_json, '$.folderLevels'),
            after_json = json_remove(after_json, '$.folderLevels')
        WHERE asset_id = ?1
        "#,
        [asset_id],
    )?;
    Ok(())
}

/// 从文件往上数第几层的文件夹。数到资源库最外层或更外面时没有。
fn folder_above(path: &str, levels: u64) -> Option<&str> {
    let above = usize::try_from(levels).ok()?.checked_sub(1)?;
    ancestors(path).nth(above)
}

/// 从里到外的上级文件夹，不含资源库最外层。
pub(super) fn ancestors(path: &str) -> impl Iterator<Item = &str> {
    std::iter::successors(path.rsplit_once('/').map(|(above, _)| above), |at| {
        at.rsplit_once('/').map(|(above, _)| above)
    })
}

fn is_below(path: &str, folder: &str) -> bool {
    path.strip_prefix(folder)
        .is_some_and(|rest| rest.starts_with('/'))
}

fn parent_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(parent, _)| parent)
}

pub(super) fn name_of(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// 文件夹里全部文件的大小、个数和最近一次改动。`0` 是 `/` 后面的那个字符，路径在两者之间的都在文件夹里。
fn totals_of(
    connection: &Connection,
    repo_id: &LibraryKey,
    folder: &str,
) -> Result<Totals, rusqlite::Error> {
    connection
        .prepare_cached(
            r#"
            SELECT COALESCE(SUM(size_bytes), 0), COUNT(*), MAX(modified_at)
            FROM assets
            WHERE repo_id = ?1 AND path >= ?2 AND path < ?3 AND status != 'deleted'
            "#,
        )?
        .query_row(
            params![repo_id, format!("{folder}/"), format!("{folder}0")],
            |row| {
                Ok(Totals {
                    size_bytes: row.get(0)?,
                    file_count: usize::try_from(row.get::<_, i64>(1)?).unwrap_or_default(),
                    modified_at: row.get(2)?,
                })
            },
        )
}
