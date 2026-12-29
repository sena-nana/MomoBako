//! 请求里说的能排次序的那个地方：一个合集，或者一个文件夹。查它的编号、照不照手动的看、现在列着哪些。

use super::list::OrderPlace;
use super::*;

/// 请求里说的那个地方，换成了编号。
pub(super) struct Spot {
    pub(super) kind: ContainerKind,
    /// 合集或文件夹的编号，最外层是空的。
    id: String,
    /// 文件夹的路径，合集的是空的。
    path: String,
    pub(super) name: String,
}

impl Spot {
    pub(super) fn find(
        state: &RepositoryState,
        repo_id: &str,
        container: &OrderContainer,
    ) -> Result<Self, String> {
        let (repo, connection) = open_repository(state, repo_id)?;
        let library = &repo.library;
        match container {
            OrderContainer::Collection(id) => {
                let name = connection
                    .query_row(
                        "SELECT name FROM collections WHERE repo_id = ?1 AND collection_id = ?2",
                        params![library, id],
                        |row| row.get(0),
                    )
                    .optional()
                    .map_err(db_error)?;
                Ok(Self {
                    kind: ContainerKind::Collection,
                    id: id.clone(),
                    path: String::new(),
                    name: name.ok_or("合集已经不在了")?,
                })
            }
            OrderContainer::Folder(path) => {
                let path = normalize_directory_path(path)?;
                Ok(Self {
                    kind: ContainerKind::Folder,
                    id: folder_info::folder_id_for(&connection, library, &path)?,
                    name: match operation::entry_name(&path) {
                        "" => repo.summary.name.clone(),
                        name => name.to_string(),
                    },
                    path,
                })
            }
        }
    }

    pub(super) fn container(&self) -> Container<'_> {
        Container {
            kind: self.kind,
            id: &self.id,
        }
    }

    pub(super) fn order_place<'p>(&'p self, whole: &'p WholeFolders) -> OrderPlace<'p> {
        match self.kind {
            ContainerKind::Collection => OrderPlace::collection(&self.id),
            ContainerKind::Folder => OrderPlace::folder(&self.id, &self.path, whole),
        }
    }

    /// 现在是不是按手动次序看。
    pub(super) fn is_manual(
        &self,
        connection: &Connection,
        library: &LibraryKey,
    ) -> Result<bool, String> {
        let table = match self.kind {
            ContainerKind::Collection => ("collections", "collection_id"),
            ContainerKind::Folder => ("folder_info", "folder_id"),
        };
        exists(
            connection,
            &format!(
                "SELECT 1 FROM {} WHERE repo_id = ?1 AND {} = ?2 AND manual_order != 0",
                table.0, table.1
            ),
            &[&library, &self.id],
        )
    }

    pub(super) fn set_manual(
        &self,
        tx: &Transaction<'_>,
        touched: &mut Touched<'_>,
        on: bool,
    ) -> Result<(), String> {
        let library = touched.site().library();
        match self.kind {
            ContainerKind::Collection => {
                touched.touch(tx, &COLLECTION, &self.id)?;
                tx.execute(
                    "UPDATE collections SET manual_order = ?3, updated_at = ?4
                     WHERE repo_id = ?1 AND collection_id = ?2 AND manual_order != ?3",
                    params![library, self.id, on, now_rfc3339()],
                )
                .map(|_| ())
                .map_err(db_error)
            }
            ContainerKind::Folder => folder_info::set_manual(tx, touched, &self.id, on),
        }
    }

    /// 按 `sort` 列出这里的全部素材，和界面看到的次序一样，不管界面上有没有筛选。
    pub(super) fn listed(
        &self,
        connection: &Connection,
        repo: &RepositoryRecord,
        kinds: &Arc<AssetKinds>,
        place: &OrderPlace<'_>,
        sort: Vec<SearchSort>,
        seed: Option<u64>,
    ) -> Result<Vec<String>, String> {
        let is_folder = self.kind == ContainerKind::Folder;
        let within = Condition::field("asset.folder", "within", self.path.as_str());
        let query = EntryQuery {
            sort,
            collection_id: (!is_folder).then(|| self.id.clone()),
            ..EntryQuery::of(if is_folder {
                within
            } else {
                Condition::default()
            })
        };
        let list = entry_list::list_entries(connection, repo, kinds, &query, seed)?;
        let rows = list.rows.into_iter();
        let rows = rows.filter(|row| place.holds(&row.path));
        Ok(rows.map(|row| row.asset_id).collect())
    }
}
