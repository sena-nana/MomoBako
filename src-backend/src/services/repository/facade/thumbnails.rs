//! 仓库状态的缩略图生成入口。

use super::*;
use crate::services::mutsuki_host::{self, ReaderKind};
use crate::services::repository::progress::overlay_asset_progress;

/// 一张封面的上限。界面在等，比收集短得多。
const COVER_LIMITS: gather::CoverLimits = gather::CoverLimits {
    bytes: MAX_REMOTE_THUMBNAIL_BYTES,
    total: Duration::from_secs(60),
};

/// 封面地址是谁给的，决定能不能去局域网里取。不写在请求里：插件也能提交请求，不能由它自己说。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CoverFrom {
    /// 元数据、来源和联网候选里的，按网页里认出来的那样防着指进内网。
    Found,
    /// 用户自己粘贴的，和收集时粘贴的地址一样，局域网里的也取。
    Pasted,
}

impl RepositoryState {
    /// 要从网上取的封面，归插件解的图、书的封面、字体的样张、模型的样子和压缩包的拼图，在取写锁以前先准备好画面。已经有缩略图、不归插件解或不是要生成的，什么都不做。
    pub(crate) fn prepare_thumbnail(
        &self,
        request: &ThumbnailRequest,
        cover_from: CoverFrom,
        cancellation: &dyn CancellationCheck,
    ) -> PreparedThumbnail {
        if let Some(url) = cover_to_download(request) {
            return PreparedThumbnail {
                downloaded: Some(self.download_cover(request, url, cover_from, cancellation)),
                ..PreparedThumbnail::default()
            };
        }
        let path = self.resolve_file_path(FileReadRequest {
            repo_id: request.repo_id.clone(),
            path: request.path.clone(),
        });
        let mut prepared = PreparedThumbnail {
            source: path.as_deref().ok().and_then(source_mark),
            ..PreparedThumbnail::default()
        };
        prepared.drawn = self.draw_with_plugin(request, path, &mut prepared.existing);
        prepared
    }

    /// 从网上取一张封面。
    fn download_cover(
        &self,
        request: &ThumbnailRequest,
        url: &str,
        cover_from: CoverFrom,
        cancellation: &dyn CancellationCheck,
    ) -> Result<Vec<u8>, String> {
        let from = match cover_from {
            CoverFrom::Pasted => gather::AskedFrom::default(),
            // 文件夹和没入库的查不到元数据，当作没有记网页。
            CoverFrom::Found => gather::AskedFrom {
                browser: true,
                page: self.metadata_of_file(request).ok().and_then(|metadata| {
                    metadata.get(gather::PAGE_URL)?.as_str().map(str::to_string)
                }),
                frame: None,
            },
        };
        gather::download_bytes(&self.root, url, &from, COVER_LIMITS, cancellation).inspect_err(
            |error| {
                crate::app_log!(
                    "warn",
                    "thumbnail",
                    "coverDownloadFailed",
                    "网上的封面没有取下来。",
                    serde_json::json!({
                        "repoId": request.repo_id,
                        "path": request.path,
                        "error": error,
                    })
                );
            },
        )
    }

    /// 让插件画。已经有缩略图所以不画的，记在 `existing`。
    fn draw_with_plugin(
        &self,
        request: &ThumbnailRequest,
        path: Result<PathBuf, String>,
        existing: &mut bool,
    ) -> DrawnThumbnail {
        let refresh = match request.action.as_deref() {
            None | Some("ensure") => false,
            Some("refresh") => true,
            Some(_) => return None,
        };
        let extension = Path::new(&request.path).extension()?.to_str()?;
        let book = self.reads_as_book(request, extension);
        let opened = [ReaderKind::Font, ReaderKind::Model]
            .into_iter()
            .find(|kind| mutsuki_host::plugin_opens(*kind, extension));
        let name = request.path.rsplit('/').next().unwrap_or_default();
        let archive = !book && mutsuki_host::plugin_opens_archive(name);
        let decoded =
            book || archive || opened.is_some() || mutsuki_host::plugin_decodes(extension);
        // 宿主自己画得出缩略图的留给宿主，不去查类型。
        if !decoded && preview_media_type_for_extension(extension).starts_with("image/") {
            return None;
        }
        *existing = !refresh && self.has_thumbnail(request).unwrap_or(false);
        if *existing {
            return None;
        }
        if !decoded {
            return self.draw_work(request, refresh);
        }
        if archive {
            // 包里没有图的不拼，界面照元数据写装箱单。
            let metadata = self.metadata_of_file(request).unwrap_or_default();
            return match path {
                Ok(path) => draw_archive_collage(&path, &metadata),
                Err(error) => Some(Err(error)),
            };
        }
        Some(path.and_then(|path| {
            if book {
                if refresh {
                    mutsuki_host::retry_book(&path);
                }
                return mutsuki_host::book_cover(&path, extension, THUMBNAIL_SIZE)
                    .map(|page| page.image);
            }
            if let Some(kind) = opened {
                if refresh {
                    mutsuki_host::retry_open(kind, &path);
                }
                return mutsuki_host::reader_thumbnail(kind, &path, extension, THUMBNAIL_SIZE)
                    .map(|drawn| drawn.image);
            }
            if refresh {
                mutsuki_host::retry_image_decode(&path);
            }
            mutsuki_host::decode_image_with_plugin(&path, extension, THUMBNAIL_SIZE)
                .map(|decoded| decoded.image)
        }))
    }

    /// 这个文件能不能当书读。普通压缩包要看元数据里有没有页数，查不出来时当成没有。
    fn reads_as_book(&self, request: &ThumbnailRequest, extension: &str) -> bool {
        if mutsuki_host::plugin_reads_text(extension) {
            return true;
        }
        if !mutsuki_host::plugin_reads_pages(extension, true) {
            return false;
        }
        if mutsuki_host::plugin_reads_pages(extension, false) {
            return true;
        }
        self.metadata_of_file(request)
            .is_ok_and(|metadata| has_page_count(&metadata))
    }

    fn metadata_of_file(
        &self,
        request: &ThumbnailRequest,
    ) -> Result<BTreeMap<String, serde_json::Value>, String> {
        self.ensure_initialized()?;
        let repo = self.load_repository_record(&request.repo_id)?;
        let entry_path = normalize_entry_path(&request.path)?;
        let connection = self.open_repository_connection(
            &repo.summary.repo_id,
            &repo.summary.path,
            &repo.backend_record,
        )?;
        let asset_id = connection
            .query_row(
                "SELECT asset_id FROM assets WHERE repo_id = ?1 AND path = ?2 AND status != 'deleted'",
                params![&request.repo_id, &entry_path],
                |row| row.get::<_, String>(0),
            )
            .map_err(db_error)?;
        load_metadata_map(&connection, &asset_id).map_err(db_error)
    }

    /// 这个文件现在有没有能用的缩略图，自定义的也算。只看，不改。
    fn has_thumbnail(&self, request: &ThumbnailRequest) -> Result<bool, String> {
        self.ensure_initialized()?;
        let repo = self.load_repository_record(&request.repo_id)?;
        let entry_path = normalize_entry_path(&request.path)?;
        let connection = self.open_repository_connection(
            &repo.summary.repo_id,
            &repo.summary.path,
            &repo.backend_record,
        )?;
        let custom =
            load_entry_thumbnail_record(&connection, &request.repo_id, &entry_path, "file")
                .map_err(db_error)?
                .filter(|record| record.custom)
                .map(|record| record.path);
        let generated = connection
            .query_row(
                "SELECT thumbnail_path FROM assets WHERE repo_id = ?1 AND path = ?2 AND status != 'deleted'",
                params![&request.repo_id, &entry_path],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()
            .map_err(db_error)?
            .flatten();
        let folder = self
            .repository_thumbnail_root(&repo)?
            .join(thumbnail_repository_dir_name(
                &repo.summary.repo_id,
                &repo.summary.path,
            ));
        Ok([custom, generated]
            .into_iter()
            .flatten()
            .any(|path| thumbnail_path_is_valid(&folder, &path)))
    }

    /// 测试里一步做完；产品里先准备、再取锁写入。
    #[cfg(test)]
    pub fn ensure_thumbnail(&self, request: ThumbnailRequest) -> Result<ThumbnailResponse, String> {
        draw_until_current(
            || Ok(self.prepare_thumbnail(&request, CoverFrom::Found, &NeverCancelled)),
            |prepared| self.store_thumbnail(&request, prepared),
        )
    }

    /// 生成、保存、清除或恢复缩略图，结果写进资源库。`prepared` 来自 [`Self::prepare_thumbnail`]，准备好以后文件又
    /// 变了、或者当时有的缩略图已经被同步去掉时什么都不写，交回空，要重新准备（[`draw_until_current`]）。
    pub(crate) fn store_thumbnail(
        &self,
        request: &ThumbnailRequest,
        prepared: PreparedThumbnail,
    ) -> Result<Option<ThumbnailResponse>, String> {
        self.ensure_initialized()?;
        let repo = self.load_repository_record(&request.repo_id)?;
        let entry_path = normalize_entry_path(&request.path)?;
        let repo_root = PathBuf::from(&repo.summary.path);
        let entry = stat_backend_entry(&self.root, &repo, &repo_root, &entry_path)?;
        let connection = self.open_repository_connection(
            &repo.summary.repo_id,
            &repo.summary.path,
            &repo.backend_record,
        )?;
        let thumbnail_root = self.repository_thumbnail_root(&repo)?;
        let action = request.action.as_deref().unwrap_or("ensure");
        let kind = match entry.kind {
            FileSystemEntryKind::Directory => "directory",
            FileSystemEntryKind::File => "file",
        };

        if kind == "directory" {
            let response = match action {
                // 文件夹只有自定义缩略图，没有可重新生成的：刷新和 ensure 一样交回现有的，不清掉自定义。
                "ensure" | "refresh" => {
                    let record = load_entry_thumbnail_record(
                        &connection,
                        &request.repo_id,
                        &entry_path,
                        kind,
                    )
                    .map_err(db_error)?;
                    normalize_entry_thumbnail_record(
                        &connection,
                        &repo,
                        &thumbnail_root,
                        &entry_path,
                        kind,
                        record,
                    )?
                    .map(|record| (Some(record.path), record.custom))
                    .unwrap_or((None, false))
                }
                "save" => {
                    let bytes = thumbnail_bytes_from_request(request, prepared.downloaded)?;
                    let thumbnail_path = save_custom_thumbnail_bytes(
                        &thumbnail_root,
                        &repo,
                        &entry_path,
                        kind,
                        &bytes,
                    )?;
                    upsert_entry_thumbnail_record(
                        &connection,
                        &request.repo_id,
                        &entry_path,
                        kind,
                        &thumbnail_path,
                        true,
                    )
                    .map_err(db_error)?;
                    (Some(thumbnail_path), true)
                }
                "clear" => {
                    remove_entry_thumbnail_record(&connection, &request.repo_id, &entry_path, kind)
                        .map_err(db_error)?;
                    (None, false)
                }
                value => return Err(format!("unsupported thumbnail action: {value}")),
            };

            return Ok(Some(ThumbnailResponse {
                repo_id: request.repo_id.clone(),
                path: entry_path,
                asset_id: String::new(),
                kind: kind.to_string(),
                thumbnail_path: response.0,
                thumbnail_custom: response.1,
                metadata: None,
            }));
        }

        let asset = connection
            .query_row(
                r#"
                SELECT asset_id, filename, extension, size_bytes, modified_at, thumbnail_path
                FROM assets
                WHERE repo_id = ?1 AND path = ?2 AND status != 'deleted'
                "#,
                params![&request.repo_id, &entry_path],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, i64>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, Option<String>>(5)?,
                    ))
                },
            )
            .optional()
            .map_err(db_error)?
            .ok_or_else(|| format!("asset not found: {}", request.path))?;

        let (asset_id, filename, extension, size_bytes, modified_at, existing_thumbnail_path) =
            asset;
        let existing_thumbnail_path = normalize_asset_thumbnail_path(
            &connection,
            &repo,
            &thumbnail_root,
            &asset_id,
            &entry_path,
            existing_thumbnail_path,
        )?;
        let file = DiscoveredFile {
            absolute_path: Some(resolve_repository_relative_path(&repo_root, &entry_path)?),
            relative_path: entry_path.clone(),
            filename,
            extension,
            size_bytes,
            created_at: None,
            modified_at,
            is_virtual: false,
            provider_id: None,
            provider_item_id: None,
            source_payload: None,
            local_absolute_path: None,
            status: None,
            shared_asset_id: None,
            tags: None,
            thumbnail_local_absolute_path: None,
            known_hash: None,
        };
        let existing = prepared.existing;
        let outdated = prepared.drawn.is_some()
            && prepared.source != file.absolute_path.as_deref().and_then(source_mark);
        let metadata = load_metadata_map(&connection, &asset_id).map_err(db_error)?;
        let (cover_path, cover_name) =
            AssetKinds::load(self).cover_folder(&file.extension, &metadata);
        let source = ThumbnailSource {
            prepared: prepared.drawn,
            paged: has_page_count(&metadata),
            collage: !collage_entries(&metadata).is_empty(),
            climb: cover_climb(&entry_path, cover_path.as_deref(), cover_name.as_deref()),
        };
        let existing_record =
            load_entry_thumbnail_record(&connection, &request.repo_id, &entry_path, kind)
                .map_err(db_error)?;
        let custom_record = normalize_entry_thumbnail_record(
            &connection,
            &repo,
            &thumbnail_root,
            &entry_path,
            kind,
            existing_record,
        )?
        .filter(|record| record.custom);
        let gone = existing && custom_record.is_none() && existing_thumbnail_path.is_none();
        if outdated || (action == "ensure" && gone) {
            return Ok(None);
        }
        let (thumbnail_path, thumbnail_custom) = match action {
            "ensure" => {
                if let Some(record) = custom_record {
                    (Some(record.path), true)
                } else {
                    (
                        ensure_thumbnail_for_file(
                            &repo,
                            &repo_root,
                            &thumbnail_root,
                            &file,
                            existing_thumbnail_path,
                            false,
                            source,
                        )?,
                        false,
                    )
                }
            }
            // 重新生成源文件的缩略图；有自定义缩略图时列表显示的还是它，交回的也是它。
            "refresh" => {
                let generated = ensure_thumbnail_for_file(
                    &repo,
                    &repo_root,
                    &thumbnail_root,
                    &file,
                    existing_thumbnail_path,
                    true,
                    source,
                )?;
                match custom_record {
                    Some(record) => (Some(record.path), true),
                    None => (generated, false),
                }
            }
            "save" => {
                let bytes = thumbnail_bytes_from_request(request, prepared.downloaded)?;
                let thumbnail_path =
                    save_custom_thumbnail_bytes(&thumbnail_root, &repo, &entry_path, kind, &bytes)?;
                upsert_entry_thumbnail_record(
                    &connection,
                    &request.repo_id,
                    &entry_path,
                    kind,
                    &thumbnail_path,
                    true,
                )
                .map_err(db_error)?;
                (Some(thumbnail_path), true)
            }
            "clear" => {
                remove_entry_thumbnail_record(&connection, &request.repo_id, &entry_path, kind)
                    .map_err(db_error)?;
                (existing_thumbnail_path, false)
            }
            value => return Err(format!("unsupported thumbnail action: {value}")),
        };

        if thumbnail_custom {
            asset_store::set_asset_thumbnail(&connection, &asset_id, None).map_err(db_error)?;
        } else {
            asset_store::set_asset_thumbnail(&connection, &asset_id, thumbnail_path.as_deref())
                .map_err(db_error)?;
        }
        // 字体的样张是白纸黑字，记下来会混进按颜色找。用户自己换的图照记。
        let specimen = !thumbnail_custom
            && Path::new(&entry_path)
                .extension()
                .and_then(|extension| extension.to_str())
                .is_some_and(|extension| mutsuki_host::plugin_opens(ReaderKind::Font, extension));
        let colours = thumbnail_path.as_deref().filter(|_| !specimen);
        sync_thumbnail_palette_metadata(&connection, &asset_id, colours).map_err(db_error)?;
        // 界面会拿这份元数据整行替换，要和列表一样叠上进度。
        let mut metadata = load_metadata_map(&connection, &asset_id).map_err(db_error)?;
        overlay_asset_progress(&connection, &asset_id, &mut metadata).map_err(db_error)?;

        Ok(Some(ThumbnailResponse {
            repo_id: request.repo_id.clone(),
            path: entry_path,
            asset_id,
            kind: kind.to_string(),
            thumbnail_path,
            thumbnail_custom,
            metadata: Some(metadata),
        }))
    }
}
