//! 软件、游戏和项目：找出素材代表哪个文件夹、画缩略图、记下启动过。

use super::*;
use crate::services::mutsuki_host;

/// 启动过多少次、最近一次什么时候，写在素材的元数据里。不进修改历史，和播放进度一样。
const LAUNCH_COUNT: &str = "launchCount";
const LAST_LAUNCHED: &str = "lastLaunchedAt";

/// 一件素材在磁盘上的位置。
pub(crate) struct LocatedWork {
    pub(crate) kind: String,
    pub(crate) path: PathBuf,
    /// 它代表的整个文件夹：资源库里的路径和磁盘上的位置。单个文件没有。
    pub(crate) folder: Option<(String, PathBuf)>,
}

impl RepositoryState {
    /// 这个文件是什么类型、代表哪个文件夹。没有类型认领时是错误。
    pub(crate) fn locate_work(&self, request: &FileReadRequest) -> Result<LocatedWork, String> {
        let path = self.resolve_file_path(request.clone())?;
        let repo = self.load_repository_record(&request.repo_id)?;
        let entry_path = normalize_entry_path(&request.path)?;
        let connection = self.open_repository_connection(
            &repo.summary.repo_id,
            &repo.summary.path,
            &repo.backend_record,
        )?;
        let kinds = AssetKinds::load(self);
        let asset_id = asset_id_at(&connection, &request.repo_id, &entry_path)?;
        let detail = load_asset_detail_from_connection(
            &connection,
            &request.repo_id,
            &asset_id,
            &kinds,
            &self.session_id,
        )
        .map_err(db_error)?;
        let kind = detail
            .asset_kind
            .ok_or_else(|| "没有启用能认出它的素材类型".to_string())?;
        let root = PathBuf::from(&repo.summary.path);
        let folder = match detail.summary.work_folder {
            Some(folder) => {
                let place = resolve_repository_relative_path(&root, &folder.path)?;
                Some((folder.path, place))
            }
            None => None,
        };
        Ok(LocatedWork { kind, path, folder })
    }

    /// 看软件、游戏和项目的插件画的缩略图。没有插件管这一类，或者没什么可画时为空。
    pub(super) fn draw_work(&self, request: &ThumbnailRequest, refresh: bool) -> PreparedThumbnail {
        let request = FileReadRequest {
            repo_id: request.repo_id.clone(),
            path: request.path.clone(),
        };
        // 认不出类型的文件本来就没有缩略图，不算出错。
        let work = self.locate_work(&request).ok()?;
        if !mutsuki_host::plugin_opens_work(&work.kind) {
            return None;
        }
        if refresh {
            mutsuki_host::retry_work(&work.path);
        }
        let folder = work.folder.as_ref().map(|(_, folder)| folder.as_path());
        mutsuki_host::work_thumbnail(&work.kind, &work.path, folder, THUMBNAIL_SIZE)
            .map(|drawn| drawn.map(|drawn| drawn.image))
            .transpose()
    }

    /// 记下启动了一次。
    pub(crate) fn record_launch(&self, request: &FileReadRequest) -> Result<(), String> {
        self.ensure_initialized()?;
        let repo = self.load_repository_record(&request.repo_id)?;
        let connection = self.open_repository_connection(
            &repo.summary.repo_id,
            &repo.summary.path,
            &repo.backend_record,
        )?;
        let entry_path = normalize_entry_path(&request.path)?;
        let asset_id = asset_id_at(&connection, &request.repo_id, &entry_path)?;
        let metadata = load_metadata_map(&connection, &asset_id).map_err(db_error)?;
        let count = metadata
            .get(LAUNCH_COUNT)
            .and_then(serde_json::Value::as_u64)
            .unwrap_or_default()
            .saturating_add(1);
        for (key, value) in [
            (LAUNCH_COUNT, count.into()),
            (LAST_LAUNCHED, now_rfc3339().into()),
        ] {
            asset_store::put_metadata(&connection, &asset_id, key, &value, &now_rfc3339())
                .map_err(db_error)?;
        }
        Ok(())
    }
}

/// 资源库里的一个字体，名字都只留字母和数字、小写。
struct KnownFont {
    file: String,
    family: String,
    style: String,
    found: mutsuki_host::FoundFont,
}

impl RepositoryState {
    /// 这些字体各是资源库里的哪个文件，没有的为空。
    ///
    /// 算法：设计稿里写的多半是 PostScript 名（`SourceHanSerifSC-Heavy`），字体文件也常这么叫，先按文件名认；
    /// 认不出再按元数据里的字体族和字重名，两边都写了字重名时要一样，免得拿常规体顶替粗体。
    pub(crate) fn fonts_named(
        &self,
        repo_id: &str,
        names: &[mutsuki_host::DesignFont],
    ) -> Result<Vec<Option<mutsuki_host::FoundFont>>, String> {
        if names.is_empty() {
            return Ok(Vec::new());
        }
        let repo = self.load_repository_record(repo_id)?;
        let connection = self.open_repository_connection(
            &repo.summary.repo_id,
            &repo.summary.path,
            &repo.backend_record,
        )?;
        let known = known_fonts(&connection, repo_id).map_err(db_error)?;
        Ok(names
            .iter()
            .map(|font| {
                let (name, family) = (bare_name(&font.name), bare_name(&font.family));
                let style = bare_style(font.style.as_deref().unwrap_or_default());
                let by_file = known
                    .iter()
                    .find(|one| !name.is_empty() && one.file == name);
                let by_family = || {
                    known.iter().find(|one| {
                        !family.is_empty() && one.family == family && one.style == style
                    })
                };
                let found = by_file.or_else(by_family)?;
                Some(found.found.clone())
            })
            .collect())
    }
}

fn known_fonts(connection: &Connection, repo_id: &str) -> Result<Vec<KnownFont>, rusqlite::Error> {
    let mut statement = connection.prepare(
        r#"
        SELECT asset_id, path,
          (SELECT value_json FROM metadata WHERE metadata.asset_id = assets.asset_id AND key = 'family'),
          (SELECT value_json FROM metadata WHERE metadata.asset_id = assets.asset_id AND key = 'style')
        FROM assets
        WHERE repo_id = ?1 AND status != 'deleted'
          AND LOWER(extension) IN ('ttf', 'otf', 'ttc', 'otc', 'woff', 'woff2')
        ORDER BY path
        "#,
    )?;
    let text = |json: Option<String>| {
        let value = json.and_then(|json| serde_json::from_str::<String>(&json).ok());
        value.unwrap_or_default()
    };
    let rows = statement.query_map([repo_id], |row| {
        let path = row.get::<_, String>(1)?;
        let name = path.rsplit('/').next().unwrap_or(&path);
        Ok(KnownFont {
            file: bare_name(name.rsplit_once('.').map_or(name, |(stem, _)| stem)),
            family: bare_name(&text(row.get(2)?)),
            style: bare_style(&text(row.get(3)?)),
            found: mutsuki_host::FoundFont {
                asset_id: row.get(0)?,
                path,
            },
        })
    })?;
    rows.collect()
}

fn bare_name(name: &str) -> String {
    name.chars()
        .filter(|letter| letter.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// 常规体有写 `Regular` 的，也有不写的。
fn bare_style(style: &str) -> String {
    let style = bare_name(style);
    if style == "regular" {
        String::new()
    } else {
        style
    }
}

fn asset_id_at(connection: &Connection, repo_id: &str, path: &str) -> Result<String, String> {
    connection
        .query_row(
            "SELECT asset_id FROM assets WHERE repo_id = ?1 AND path = ?2 AND status != 'deleted'",
            params![repo_id, path],
            |row| row.get(0),
        )
        .optional()
        .map_err(db_error)?
        .ok_or_else(|| format!("asset not found: {path}"))
}
