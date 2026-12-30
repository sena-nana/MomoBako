//! 组里每件素材给画面的那几样。

use super::analysis::CONTENT_KEY;
use super::*;
use crate::services::{image_codec, mutsuki_host};

/// 收进资源库的时间。来源或导入时写明的优先于登记的时间。
const ADDED_AT: &str = "addedToLibraryAt";
/// 一次按编号读这么多件。
const CHUNK: usize = 5_000;

/// 缩略图是不是这个文件自己的画面：宿主或解码插件把整张图缩小得来的才是。
///
/// 视频里截的一帧、音频和书的封面、字体样张、模型和压缩包拼图都不是，两件不同的东西常常共用一张封面。用户换过的封面
/// 也不是，那个按记录看（`entry_thumbnails.custom`）。
pub(super) fn draws_itself(extension: &str) -> bool {
    let extension = extension.to_ascii_lowercase();
    image_codec::is_image_extension(&extension) || mutsuki_host::plugin_decodes(&extension)
}

/// 画面要的几样，和挑哪份留下、比较时要看的元数据。
pub(super) struct Described {
    pub(super) picture: DuplicatePicture,
    pub(super) created_at: String,
    pub(super) metadata: BTreeMap<String, serde_json::Value>,
}

impl Described {
    pub(super) fn added_at(&self) -> &str {
        let stated = self.metadata.get(ADDED_AT).and_then(|value| value.as_str());
        stated.unwrap_or(&self.created_at)
    }
}

/// 按编号读这些素材。回收站里的、没有了的不在结果里。
pub(super) fn describe(
    state: &RepositoryState,
    repo: &RepositoryRecord,
    connection: &Connection,
    asset_ids: &[String],
) -> Result<HashMap<String, Described>, String> {
    let kinds = AssetKinds::load(state);
    let mut described = HashMap::with_capacity(asset_ids.len());
    for ids in asset_ids.chunks(CHUNK) {
        let mut metadata = load_metadata_maps_for_assets(connection, ids).map_err(db_error)?;
        let mut tags = load_tags_for_assets(connection, ids).map_err(db_error)?;
        let rows = load_rows(connection, ids).map_err(db_error)?;
        let paths: Vec<_> = rows.iter().map(|row| row.path.clone()).collect();
        let mut covers = file_thumbnails(state, repo, connection, &paths)?;
        for row in rows {
            let metadata = metadata.remove(&row.asset_id).unwrap_or_default();
            let kind = kinds.resolve(&row.extension, &metadata);
            let (width, height) = kinds.dimensions(kind.as_deref());
            let side = |key: &str| {
                let value = metadata.get(key).and_then(serde_json::Value::as_f64);
                value.filter(|value| *value > 0.0)
            };
            let picture = DuplicatePicture {
                width: side(width),
                height: side(height),
                tags: tags.remove(&row.asset_id).unwrap_or_default(),
                thumbnail_path: covers.remove(&row.path).map(|(path, _)| path),
                asset_id: row.asset_id.clone(),
                path: row.path,
                filename: row.filename,
                size_bytes: row.size_bytes,
                extension: row.extension,
                content_key: row.content_key,
                part_of: None,
            };
            described.insert(
                row.asset_id,
                Described {
                    picture,
                    created_at: row.created_at,
                    metadata,
                },
            );
        }
    }
    Ok(described)
}

struct Row {
    asset_id: String,
    path: String,
    filename: String,
    size_bytes: i64,
    extension: String,
    created_at: String,
    content_key: String,
}

fn load_rows(connection: &Connection, asset_ids: &[String]) -> Result<Vec<Row>, rusqlite::Error> {
    let (among, ids) = among("asset_id", Some(asset_ids));
    connection
        .prepare(&format!(
            "SELECT asset_id, path, filename, size_bytes, extension, created_at, {CONTENT_KEY}
             FROM assets
             WHERE status != 'deleted' {among}"
        ))?
        .query_map(rusqlite::params_from_iter(ids), |row| {
            Ok(Row {
                asset_id: row.get(0)?,
                path: row.get(1)?,
                filename: row.get(2)?,
                size_bytes: row.get(3)?,
                extension: row.get(4)?,
                created_at: row.get(5)?,
                content_key: row.get(6)?,
            })
        })?
        .collect()
}
