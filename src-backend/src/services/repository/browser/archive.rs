//! 像文件夹一样看压缩包里面：把带 `//` 的路径一层层打开，列出包里的条目，给它们画缩略图。
//!
//! 包里的东西没有素材记录，也不写数据库：列表从包的清单现算，取出来的文件和缩略图都在插件的临时目录里，关包就没了。
//! 打开和取文件可能要几分钟，这里的函数都不占资源库的锁，只拿到包的绝对路径。

use super::ordering::{sort_by_path, sort_directory_entries, DirectorySort, MetadataValues};
use super::*;
use crate::services::mutsuki_host::{self, ArchiveLock, OpenArchive, Opened};

/// 比这还大的不为了缩略图取出来。
const THUMBNAIL_SOURCE_BYTES: u64 = 256 << 20;

/// 带 `//` 的是压缩包里的路径。
pub fn is_archive_path(path: &str) -> bool {
    path.contains("//")
}

/// 最外面那个包在资源库里的路径。
pub(crate) fn outer_archive(path: &str) -> &str {
    path.split_once("//").map_or(path, |(outer, _)| outer)
}

/// 一个带 `//` 的路径打开以后：最里面的那个包，和包里的哪个位置。
pub(crate) struct Located {
    pub(crate) archive: Arc<OpenArchive>,
    /// 最里面那个包的路径，不带最后的 `//`。
    pub(crate) archive_path: String,
    /// 包里的位置，最外层是空的。
    pub(crate) inside: String,
}

/// 哪个包要密码。
pub(crate) struct LockedArchive {
    pub(crate) archive_path: String,
    pub(crate) lock: ArchiveLock,
}

/// 从资源库里的包开始，一层层打开到路径指的地方。遇到要密码的停下来。
pub(crate) fn locate(
    outer_file: &Path,
    path: &str,
    stop: mutsuki_host::Stop,
) -> Result<Result<Located, LockedArchive>, String> {
    let mut parts = path.split("//").peekable();
    let mut archive_path = parts.next().unwrap_or_default().to_string();
    let mut file = outer_file.to_path_buf();
    let mut outer = None;
    while let Some(inside) = parts.next() {
        let archive = match mutsuki_host::open_archive(&file, None, outer.take(), stop)? {
            Opened::Open(archive) => archive,
            Opened::Locked(lock) => return Ok(Err(LockedArchive { archive_path, lock })),
        };
        let inside = inside.trim_matches('/');
        if parts.peek().is_none() {
            return Ok(Ok(Located {
                archive,
                archive_path,
                inside: inside.to_string(),
            }));
        }
        file = archive.file(entry_index(&archive, inside)?, stop)?;
        archive_path = format!("{archive_path}//{inside}");
        outer = Some(archive);
    }
    Err(format!("不是压缩包里的路径：{path}"))
}

fn entry_index(archive: &OpenArchive, inside: &str) -> Result<usize, String> {
    archive
        .find(inside)
        .ok_or_else(|| format!("包里没有这个文件：{inside}"))
}

/// 包里的一个文件，或一个文件夹连同下级，取到临时目录里，交回绝对路径和这个包。包关掉、又没人拿着它时
/// 临时目录跟着删，用完以前别放手。
pub(crate) fn archive_file(
    outer_file: &Path,
    path: &str,
    stop: mutsuki_host::Stop,
) -> Result<(PathBuf, Arc<OpenArchive>), String> {
    let place = locate(outer_file, path, stop)?
        .map_err(|locked| format!("{} 有密码，先打开它输密码", locked.archive_path))?;
    let archive = place.archive;
    let file = match archive.folders.contains_key(&place.inside) {
        true => archive.folder(&place.inside, stop)?,
        false => archive.file(entry_index(&archive, &place.inside)?, stop)?,
    };
    Ok((file, archive))
}

/// 用密码打开一个包并留着。密码不对时交回要密码的状态。
pub(crate) fn unlock_archive(
    outer_file: &Path,
    archive_path: &str,
    password: &str,
) -> Result<Option<ArchiveLockState>, String> {
    let stop = || Ok(());
    let (file, outer) = match archive_path.rsplit_once("//") {
        None => (outer_file.to_path_buf(), None),
        Some(_) => match locate(outer_file, archive_path, &stop)? {
            Ok(place) => {
                let index = entry_index(&place.archive, &place.inside)?;
                (place.archive.file(index, &stop)?, Some(place.archive))
            }
            Err(locked) => return Ok(Some(lock_state(locked.lock))),
        },
    };
    Ok(
        match mutsuki_host::open_archive(&file, Some(password), outer, &stop)? {
            Opened::Open(_) => None,
            Opened::Locked(lock) => Some(lock_state(lock)),
        },
    )
}

fn lock_state(lock: ArchiveLock) -> ArchiveLockState {
    ArchiveLockState {
        wrong_password: lock.wrong_password,
        names_hidden: lock.names_hidden,
    }
}

/// 列出包里的一个文件夹，或者在它连同下级里按名字找。
pub(crate) fn browse_archive(
    state: &RepositoryState,
    outer_file: &Path,
    request: ArchiveBrowseRequest,
) -> Result<ArchiveBrowseResponse, String> {
    let repo = state.load_repository_record(&request.repo_id)?;
    let snapshot = |entries: Vec<FileBrowserEntry>, page: (usize, usize, Option<usize>, bool)| {
        FileBrowserSnapshot {
            repo_id: request.repo_id.clone(),
            root_path: repo.summary.path.clone(),
            backend_plugin_id: repo.backend_record.plugin_id.clone(),
            backend_kind: repo.summary.backend.kind.clone(),
            cache_state: RepositoryStructureCacheState::Ready,
            indexed_at: None,
            current_path: request.path.clone(),
            total_entries: page.0,
            loaded_count: page.1,
            next_offset: page.2,
            has_more: page.3,
            sort: request.sort.clone(),
            special_location: None,
            tree: None,
            entries,
        }
    };
    let place = match locate(outer_file, &request.path, &|| Ok(()))? {
        Ok(place) => place,
        Err(locked) => {
            return Ok(ArchiveBrowseResponse {
                archive_path: locked.archive_path,
                locked: Some(lock_state(locked.lock)),
                format: String::new(),
                file_count: 0,
                total_size: None,
                snapshot: snapshot(Vec::new(), (0, 0, None, false)),
            })
        }
    };
    if !place.inside.is_empty() && !place.archive.folders.contains_key(&place.inside) {
        return Err(format!("包里没有这个文件夹：{}", place.inside));
    }
    let mut entries = listed_entries(&place, request.query.as_deref().unwrap_or_default());
    let sort = request.sort.as_ref().map(DirectorySort::parse);
    match sort.transpose()? {
        Some(sort) => {
            sort_directory_entries(&mut entries, Some(&sort), &MetadataValues::default());
        }
        None => sort_by_path(&mut entries),
    }
    let limit = request.limit.filter(|limit| *limit > 0);
    let (entries, total, loaded, next, more) =
        paginate_listed_entries(entries, request.offset.unwrap_or(0), limit);
    let (assets, thumbnails, folders) = Default::default();
    let mut entries = map_file_browser_entries(entries, &assets, &thumbnails, &folders);
    let prefix = format!("{}//", place.archive_path);
    for entry in &mut entries {
        let inside = entry.path.strip_prefix(&prefix).unwrap_or(&entry.path);
        if let Some(count) = place.archive.folders.get(inside) {
            entry
                .metadata
                .insert("fileCount".to_string(), serde_json::json!(count));
        }
        let index = place.archive.find(inside);
        entry.thumbnail_path = index
            .and_then(|index| place.archive.thumbnail_file(index).ok())
            .filter(|file| entry.kind == "file" && file.is_file())
            .map(|file| file.to_string_lossy().into_owned());
    }
    attach_thumbnail_sizes(&mut entries);
    AssetKinds::load(state).attach(&mut entries);
    Ok(ArchiveBrowseResponse {
        archive_path: place.archive_path.clone(),
        locked: None,
        format: place.archive.format.clone(),
        file_count: place.archive.files.len(),
        total_size: place.archive.total_size(),
        snapshot: snapshot(entries, (total, loaded, next, more)),
    })
}

/// 这个文件夹里的条目，路径都带着包的前缀。`query` 里每个词都要在名字或下级路径里出现。
fn listed_entries(place: &Located, query: &str) -> Vec<FileSystemEntry> {
    let base = match place.inside.as_str() {
        "" => String::new(),
        inside => format!("{inside}/"),
    };
    let words = query.to_lowercase();
    let words = words.split_whitespace().collect::<Vec<_>>();
    let entry = |inside: &str, kind, size: Option<u64>, modified_at: Option<String>| {
        let name = inside.rsplit('/').next().unwrap_or(inside);
        let extension = match kind {
            FileSystemEntryKind::Directory => None,
            FileSystemEntryKind::File => Path::new(name)
                .extension()
                .map(|extension| extension.to_string_lossy().to_lowercase()),
        };
        FileSystemEntry {
            path: format!("{}//{inside}", place.archive_path),
            name: name.to_string(),
            kind,
            extension,
            size_bytes: size.map(|size| i64::try_from(size).unwrap_or(i64::MAX)),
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
        }
    };
    let folders = place.archive.folders.keys().filter(|folder| {
        let below = folder.strip_prefix(&base);
        words.is_empty() && below.is_some_and(|below| !below.is_empty() && !below.contains('/'))
    });
    let folders = folders.map(|folder| entry(folder, FileSystemEntryKind::Directory, None, None));
    let files = place.archive.files.iter().filter(|file| {
        file.path.strip_prefix(&base).is_some_and(|below| {
            if words.is_empty() {
                return !below.contains('/');
            }
            let below = below.to_lowercase();
            words.iter().all(|word| below.contains(word))
        })
    });
    let files = files.map(|file| {
        let modified_at = file.modified_at.clone();
        entry(
            &file.path,
            FileSystemEntryKind::File,
            file.size,
            modified_at,
        )
    });
    folders.chain(files).collect()
}

/// 包里一个条目的缩略图，画过的直接用。画不了的类型没有缩略图，不算错；包里套着的包另外交回它装了什么。
pub(crate) fn archive_thumbnail(
    service_root: &Path,
    outer_file: &Path,
    request: ThumbnailRequest,
) -> Result<ThumbnailResponse, String> {
    let refresh = match request.action.as_deref() {
        None | Some("ensure") => false,
        Some("refresh") => true,
        Some(_) => return Err("压缩包里的文件不能自己换缩略图，先取出来".to_string()),
    };
    let stop = || Ok(());
    let answer = |thumbnail: Option<PathBuf>, metadata| ThumbnailResponse {
        repo_id: request.repo_id.clone(),
        path: request.path.clone(),
        asset_id: String::new(),
        kind: "file".to_string(),
        thumbnail_path: thumbnail.map(|path| path.to_string_lossy().into_owned()),
        thumbnail_custom: false,
        metadata,
    };
    let Ok(place) = locate(outer_file, &request.path, &stop)? else {
        return Ok(answer(None, None));
    };
    let index = entry_index(&place.archive, &place.inside)?;
    let thumbnail = place.archive.thumbnail_file(index)?;
    if refresh {
        place.archive.retry();
    } else if thumbnail.is_file() {
        return Ok(answer(Some(thumbnail), None));
    }
    let name = place.inside.rsplit('/').next().unwrap_or_default();
    let extension = name.rsplit_once('.').map_or("", |(_, end)| end);
    let nested = mutsuki_host::plugin_opens_archive(name);
    let size = place.archive.files[index].size;
    if size.is_some_and(|size| size > THUMBNAIL_SOURCE_BYTES)
        || !(nested || can_draw_thumbnail(extension))
    {
        return Ok(answer(None, None));
    }
    let file = place.archive.file(index, &stop)?;
    if nested {
        let metadata = defaults_of_file(service_root, &request.path, &file)?;
        let drawn = match draw_archive_collage(&file, &metadata) {
            Some(collage) => Some(save_thumbnail(collage?, &thumbnail)?),
            None => None,
        };
        return Ok(answer(drawn, Some(metadata)));
    }
    let partial = thumbnail.with_extension("partial.jpg");
    let drawn = draw_thumbnail_of(&file, extension, &partial)?;
    if drawn {
        fs::rename(&partial, &thumbnail).map_err(io_error)?;
    }
    Ok(answer(drawn.then_some(thumbnail), None))
}

fn save_thumbnail(image: image::DynamicImage, thumbnail: &Path) -> Result<PathBuf, String> {
    write_thumbnail_image(image, thumbnail)?;
    Ok(thumbnail.to_path_buf())
}
