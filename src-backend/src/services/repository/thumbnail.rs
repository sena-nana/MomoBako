//! Thumbnail, preview token, hashing, and palette utilities.

use super::*;
use crate::services::mutsuki_host::{self, ReaderKind};
use crate::services::{audio_tags, external_tools, image_codec, media_probe};

/// 插件画出的缩略图画面，或者画不出的原因；不归插件画的为空。
pub(super) type DrawnThumbnail = Option<Result<image::DynamicImage, String>>;

/// 取写锁以前准备好的缩略图。等插件可能要几十秒，不能占着资源库的写锁等
/// （`RepositoryState::prepare_thumbnail`）。
///
/// 准备的时候文件可能换了内容，所以记着动手以前看到的大小和修改时间，写的时候对不上就不用。
#[derive(Default)]
pub(crate) struct PreparedThumbnail {
    pub(super) drawn: DrawnThumbnail,
    pub(super) source: Option<SourceMark>,
    /// 因为已经有缩略图才没有画。
    pub(super) existing: bool,
}

/// 源文件的大小和修改时间。
pub(super) type SourceMark = (u64, Option<std::time::SystemTime>);

/// 看一眼源文件，看不到时为空。
pub(super) fn source_mark(path: &Path) -> Option<SourceMark> {
    let info = fs::metadata(path).ok()?;
    Some((info.len(), info.modified().ok()))
}

/// 准备缩略图再写进去，准备好以后文件又变了就重来，一直在变就算了，下次要的时候再画。
///
/// `store` 交回空表示准备好的已经不能用。
pub(crate) fn draw_until_current(
    prepare: impl Fn() -> Result<PreparedThumbnail, String>,
    store: impl Fn(PreparedThumbnail) -> Result<Option<ThumbnailResponse>, String>,
) -> Result<ThumbnailResponse, String> {
    for _ in 0..MAX_DRAWS {
        if let Some(response) = store(prepare()?)? {
            return Ok(response);
        }
    }
    crate::app_log!(
        "warn",
        "thumbnail",
        "sourceKeepsChanging",
        "画缩略图的时候文件一直在变，这次没有画成。",
        serde_json::json!({ "draws": MAX_DRAWS })
    );
    Err("文件一直在变，缩略图没有画成".to_string())
}

/// 一次请求最多画几遍。
const MAX_DRAWS: usize = 3;

/// 生成缩略图时除了源文件还要用到的。
#[derive(Default)]
pub(super) struct ThumbnailSource {
    pub prepared: DrawnThumbnail,
    /// 元数据里有页数：普通压缩包这时才当书读，封面是第一页。
    pub paged: bool,
    /// 音频找封面能往上看几层文件夹，见 [`cover_climb`]。
    pub climb: usize,
    /// 压缩包里有能拼成缩略图的图。
    pub collage: bool,
}

/// 能不能为这个文件生成缩略图：仓库能本地读，扩展名是图片、视频或音频（音频取封面，见 `audio_tags`），或者有插件能解、能取页，或者取锁以前已经画好了。
fn thumbnail_generator_supports(
    repo: &RepositoryRecord,
    file: &DiscoveredFile,
    source: &ThumbnailSource,
) -> bool {
    let extension = file.extension.to_lowercase();
    repository_supports_local_read_access(repo)
        && (can_draw_thumbnail(&extension)
            || mutsuki_host::plugin_reads_pages(&extension, source.paged)
            || source.collage
            || source.prepared.is_some())
}

/// 只看扩展名，能不能画出缩略图。
pub(super) fn can_draw_thumbnail(extension: &str) -> bool {
    let extension = extension.to_ascii_lowercase();
    image_codec::is_image_extension(&extension)
        || is_video_extension(&extension)
        || audio_tags::has_cover_support(&extension)
        || mutsuki_host::plugin_decodes(&extension)
        || mutsuki_host::plugin_reads_pages(&extension, false)
        || mutsuki_host::plugin_reads_text(&extension)
        || mutsuki_host::plugin_opens(ReaderKind::Font, &extension)
        || mutsuki_host::plugin_opens(ReaderKind::Model, &extension)
}

/// 照扩展名给一个本地文件画缩略图，写到 `thumbnail`。文件里本来就没有画面（没有封面的音频）时交回假。
///
/// 给没有素材记录的文件用（压缩包里取出来的）；资源库里的走 [`ensure_thumbnail_for_file`]。
pub(super) fn draw_thumbnail_of(
    file: &Path,
    extension: &str,
    thumbnail: &Path,
) -> Result<bool, String> {
    let extension = extension.to_ascii_lowercase();
    if image_codec::is_image_extension(&extension) {
        return generate_image_thumbnail(file, thumbnail).map(|()| true);
    }
    if audio_tags::has_cover_support(&extension) {
        return generate_audio_thumbnail(file, thumbnail, 0);
    }
    if is_video_extension(&extension) {
        return generate_video_thumbnail(file, thumbnail).map(|()| true);
    }
    let opened = [ReaderKind::Font, ReaderKind::Model]
        .into_iter()
        .find(|kind| mutsuki_host::plugin_opens(*kind, &extension));
    let drawn = match opened {
        Some(kind) => mutsuki_host::reader_thumbnail(kind, file, &extension, THUMBNAIL_SIZE)?,
        None if mutsuki_host::plugin_decodes(&extension) => {
            mutsuki_host::decode_image_with_plugin(file, &extension, THUMBNAIL_SIZE)?
        }
        None => mutsuki_host::book_cover(file, &extension, THUMBNAIL_SIZE)?,
    };
    write_thumbnail_image(drawn.image, thumbnail).map(|()| true)
}

/// 元数据里有没有页数。取页插件认出普通压缩包是书时写下它。
pub(super) fn has_page_count(metadata: &BTreeMap<String, serde_json::Value>) -> bool {
    metadata
        .get("pageCount")
        .and_then(serde_json::Value::as_f64)
        .is_some_and(|count| count > 0.0)
}

/// 这个文件生成的缩略图写在哪：仓库缩略图目录下，按仓库、路径和「generated」取 sha256 文件名。
fn generated_thumbnail_path(
    repo: &RepositoryRecord,
    thumbnail_root: &Path,
    file: &DiscoveredFile,
) -> Result<PathBuf, String> {
    let thumbnail_dir = thumbnail_root.join(thumbnail_repository_dir_name(
        &repo.summary.repo_id,
        &repo.summary.path,
    ));
    fs::create_dir_all(&thumbnail_dir).map_err(io_error)?;
    Ok(thumbnail_dir.join(thumbnail_file_name(
        &repo.summary.repo_id,
        &repo.summary.path,
        &file.relative_path,
        "file",
        "generated",
    )))
}

/// 从源文件生成缩略图。返回 `Ok(None)` 表示源文件本身没有画面（没有封面的音频），这时已有的缩略图也删掉。
///
/// 先写到同目录的临时文件，成功以后再替换缓存里的那张：生成失败时旧的缩略图原样留着，失败交给调用方决定
/// 报错还是跳过。只在 [`thumbnail_generator_supports`] 为真时调用。
fn write_generated_thumbnail(
    repo: &RepositoryRecord,
    repo_root: &Path,
    thumbnail_root: &Path,
    file: &DiscoveredFile,
    source: ThumbnailSource,
) -> Result<Option<String>, String> {
    let extension = file.extension.to_lowercase();
    let source_path = resolve_repository_relative_path(repo_root, &file.relative_path)?;
    let thumbnail_path = generated_thumbnail_path(repo, thumbnail_root, file)?;
    // 临时文件仍以 .jpg 结尾，ffmpeg 按扩展名选输出格式。
    let partial_path = thumbnail_path.with_extension("partial.jpg");
    let generated = if image_codec::is_image_extension(&extension) {
        generate_image_thumbnail(&source_path, &partial_path).map(|_| true)
    } else if audio_tags::has_cover_support(&extension) {
        generate_audio_thumbnail(&source_path, &partial_path, source.climb)
    } else if is_video_extension(&extension) {
        generate_video_thumbnail(&source_path, &partial_path).map(|_| true)
    } else {
        // 取锁以前没解：那时还有缩略图，或者解码插件刚装上。下次再来。
        source
            .prepared
            .unwrap_or_else(|| Err("解码插件还没有解这张图".to_string()))
            .and_then(|image| write_thumbnail_image(image, &partial_path))
            .map(|_| true)
    };
    match generated {
        Ok(true) => {
            if let Err(error) = fs::rename(&partial_path, &thumbnail_path) {
                let _ = fs::remove_file(&partial_path);
                return Err(format!("thumbnail replace error: {error}"));
            }
            Ok(Some(thumbnail_path.to_string_lossy().to_string()))
        }
        Ok(false) => {
            let _ = fs::remove_file(&partial_path);
            let _ = fs::remove_file(&thumbnail_path);
            Ok(None)
        }
        Err(error) => {
            let _ = fs::remove_file(&partial_path);
            Err(error)
        }
    }
}

/// 浏览时生成缩略图：不支持的类型和生成失败都不算错，失败记日志、交回没有缩略图。
fn generate_thumbnail_for_file(
    repo: &RepositoryRecord,
    repo_root: &Path,
    thumbnail_root: &Path,
    file: &DiscoveredFile,
    source: ThumbnailSource,
) -> Result<Option<String>, String> {
    if !thumbnail_generator_supports(repo, file, &source) {
        return Ok(None);
    }
    match write_generated_thumbnail(repo, repo_root, thumbnail_root, file, source) {
        Ok(path) => Ok(path),
        Err(error) => {
            crate::app_log!(
                "warn",
                "thumbnail",
                "generateSkipped",
                "缩略图生成已跳过。",
                serde_json::json!({
                    "path": file.relative_path,
                    "error": error,
                })
            );
            Ok(None)
        }
    }
}

/// `ensure` 和 `refresh` 共用的生成逻辑。
///
/// - `ensure`：已有的有效缩略图直接用，没有才生成；生成失败不算错。
/// - `refresh`：按源文件重新生成并替换缓存。没有生成器的类型（PDF、Office、文本、模型……）刷新不了，已有的
///   缩略图留着，不清掉；重新生成失败时旧的也留着，把失败原因交回调用方。
pub(super) fn ensure_thumbnail_for_file(
    repo: &RepositoryRecord,
    repo_root: &Path,
    thumbnail_root: &Path,
    file: &DiscoveredFile,
    existing_thumbnail_path: Option<String>,
    refresh: bool,
    source: ThumbnailSource,
) -> Result<Option<String>, String> {
    let expected_dir = thumbnail_root.join(thumbnail_repository_dir_name(
        &repo.summary.repo_id,
        &repo.summary.path,
    ));
    let existing =
        existing_thumbnail_path.filter(|path| thumbnail_path_is_valid(&expected_dir, path));
    if !refresh {
        if existing.is_some() {
            return Ok(existing);
        }
        return generate_thumbnail_for_file(repo, repo_root, thumbnail_root, file, source);
    }
    if !thumbnail_generator_supports(repo, file, &source) {
        return Ok(existing);
    }
    write_generated_thumbnail(repo, repo_root, thumbnail_root, file, source).map_err(|error| {
        crate::app_log!(
            "warn",
            "thumbnail",
            "refreshFailed",
            "缩略图刷新失败，原来的缩略图留着。",
            serde_json::json!({
                "path": file.relative_path,
                "error": error,
            })
        );
        format!("thumbnail refresh failed: {error}")
    })
}

pub(super) fn thumbnail_path_is_valid(thumbnail_root: &Path, path: &str) -> bool {
    let thumbnail_path = Path::new(path);
    if !thumbnail_path.is_file() {
        return false;
    }

    let Ok(thumbnail_path) = canonicalize_local_path(thumbnail_path) else {
        return false;
    };
    let Ok(thumbnail_root) = canonicalize_local_path(thumbnail_root) else {
        return false;
    };
    thumbnail_path.starts_with(thumbnail_root)
}

pub(super) fn thumbnail_bytes_from_request(request: &ThumbnailRequest) -> Result<Vec<u8>, String> {
    if let Some(bytes) = &request.image_bytes {
        return Ok(bytes.clone());
    }

    if let Some(source_url) = request
        .source_url
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        if request.action.as_deref() != Some("save") {
            return Err("thumbnail sourceUrl can only be used with save action".to_string());
        }
        return download_remote_thumbnail_bytes(source_url);
    }

    let source_path = request
        .source_path
        .as_deref()
        .ok_or_else(|| "thumbnail source is required".to_string())?;
    let path = Path::new(source_path);
    if !path.is_file() {
        return Err(format!("thumbnail source file not found: {source_path}"));
    }
    fs::read(path).map_err(io_error)
}

pub(super) fn download_remote_thumbnail_bytes(url: &str) -> Result<Vec<u8>, String> {
    if !url.starts_with("http://") && !url.starts_with("https://") {
        return Err("thumbnail sourceUrl only supports http and https URLs".to_string());
    }
    let client = reqwest::blocking::Client::builder()
        .user_agent("MomoBakoThumbnail/1")
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|error| format!("thumbnail download client error: {error}"))?;
    let response = client
        .get(url)
        .send()
        .map_err(|error| format!("thumbnail download request failed: {error}"))?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!("thumbnail download returned HTTP {status}"));
    }
    if response
        .content_length()
        .is_some_and(|length| length > MAX_REMOTE_THUMBNAIL_BYTES)
    {
        return Err("thumbnail source is too large".to_string());
    }
    let bytes = response
        .bytes()
        .map_err(|error| format!("thumbnail download body error: {error}"))?;
    if bytes.len() as u64 > MAX_REMOTE_THUMBNAIL_BYTES {
        return Err("thumbnail source is too large".to_string());
    }
    Ok(bytes.to_vec())
}

pub(super) fn save_custom_thumbnail_bytes(
    thumbnail_root: &Path,
    repo: &RepositoryRecord,
    entry_path: &str,
    kind: &str,
    bytes: &[u8],
) -> Result<String, String> {
    save_thumbnail_bytes(thumbnail_root, repo, entry_path, kind, "custom", bytes)
}

fn save_thumbnail_bytes(
    thumbnail_root: &Path,
    repo: &RepositoryRecord,
    entry_path: &str,
    kind: &str,
    source: &str,
    bytes: &[u8],
) -> Result<String, String> {
    if bytes.is_empty() {
        return Err("thumbnail image is empty".to_string());
    }

    let thumbnail_dir = thumbnail_root.join(thumbnail_repository_dir_name(
        &repo.summary.repo_id,
        &repo.summary.path,
    ));
    fs::create_dir_all(&thumbnail_dir).map_err(io_error)?;
    let thumbnail_path = thumbnail_dir.join(thumbnail_file_name(
        &repo.summary.repo_id,
        &repo.summary.path,
        entry_path,
        kind,
        source,
    ));
    image_codec::decode_bytes(bytes)
        .and_then(|image| write_thumbnail_image(image, &thumbnail_path))
        .map_err(|error| format!("thumbnail image error: {error}"))?;
    Ok(thumbnail_path.to_string_lossy().to_string())
}

pub(super) fn thumbnail_repository_dir_name(repo_id: &str, repo_path: &str) -> String {
    sha256_hex(&[repo_id.as_bytes(), repo_path.as_bytes()])
}

pub(super) fn thumbnail_file_name(
    repo_id: &str,
    repo_path: &str,
    entry_path: &str,
    kind: &str,
    source: &str,
) -> String {
    format!(
        "{}.jpg",
        sha256_hex(&[
            repo_id.as_bytes(),
            repo_path.as_bytes(),
            entry_path.as_bytes(),
            kind.as_bytes(),
            source.as_bytes(),
        ])
    )
}

pub(super) fn preview_file_token(
    repo_id: &str,
    repo_path: &str,
    entry_path: &str,
    size_bytes: u64,
    modified_at: &str,
) -> String {
    sha256_hex(&[
        repo_id.as_bytes(),
        repo_path.as_bytes(),
        entry_path.as_bytes(),
        size_bytes.to_string().as_bytes(),
        modified_at.as_bytes(),
    ])
}

/// 预览源的媒体类型，按小写扩展名给。桌面端只在类型以 `image/` 开头时把字节当图片解码，
/// 图片扩展名必须落在 `image/*` 上（合同见 `docs/api-design.md` 的 `files:preparePreviewSource`）。
pub fn preview_media_type_for_extension(extension: &str) -> &'static str {
    match extension {
        "png" => "image/png",
        "apng" => "image/apng",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        "tif" | "tiff" => "image/tiff",
        "avif" => "image/avif",
        "heic" => "image/heic",
        "heif" => "image/heif",
        "ico" => "image/x-icon",
        "svg" => "image/svg+xml",
        "glb" | "vrm" => "model/gltf-binary",
        "gltf" => "model/gltf+json",
        "obj" => "text/plain",
        "fbx" => "application/octet-stream",
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "mkv" => "video/x-matroska",
        "webm" => "video/webm",
        "avi" => "video/x-msvideo",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "ogg" | "opus" => "audio/ogg",
        "flac" => "audio/flac",
        "m4a" | "aac" => "audio/aac",
        "aif" | "aiff" => "audio/aiff",
        "wma" => "audio/x-ms-wma",
        "mka" => "audio/x-matroska",
        "pdf" => "application/pdf",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "docm" => "application/vnd.ms-word.document.macroenabled.12",
        "dotx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.template",
        "dotm" => "application/vnd.ms-word.template.macroenabled.12",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "xlsm" => "application/vnd.ms-excel.sheet.macroenabled.12",
        "xlsb" => "application/vnd.ms-excel.sheet.binary.macroenabled.12",
        "xltx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.template",
        "xltm" => "application/vnd.ms-excel.template.macroenabled.12",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "pptm" => "application/vnd.ms-powerpoint.presentation.macroenabled.12",
        "ppsx" => "application/vnd.openxmlformats-officedocument.presentationml.slideshow",
        "ppsm" => "application/vnd.ms-powerpoint.slideshow.macroenabled.12",
        "potx" => "application/vnd.openxmlformats-officedocument.presentationml.template",
        "potm" => "application/vnd.ms-powerpoint.template.macroenabled.12",
        "doc" | "dot" => "application/msword",
        "xls" | "xlt" => "application/vnd.ms-excel",
        "ppt" | "pps" | "pot" => "application/vnd.ms-powerpoint",
        "md" | "markdown" | "mdown" | "mkd" | "mkdn" | "mdx" => "text/markdown",
        "txt" | "text" | "log" | "csv" | "tsv" | "yaml" | "yml" | "toml" | "xml" | "html"
        | "css" | "scss" | "sass" | "less" | "js" | "jsx" | "ts" | "tsx" | "vue" | "rs" | "py"
        | "rb" | "go" | "java" | "c" | "h" | "cpp" | "hpp" | "cs" | "php" | "sh" | "bash"
        | "zsh" | "ps1" | "bat" | "cmd" | "ini" | "cfg" | "conf" | "env" | "gitignore"
        | "gitattributes" => "text/plain",
        "json" | "jsonl" => "application/json",
        _ => "application/octet-stream",
    }
}

pub(super) fn sha256_hex(parts: &[&[u8]]) -> String {
    let mut hash = Sha256::new();
    for part in parts {
        hash.update(part);
        hash.update([0xff]);
    }
    hex::encode(hash.finalize())
}

pub(super) fn file_sha256_hash(path: &Path) -> Result<String, String> {
    Ok(format!("sha256:{}", file_sha256(path)?))
}

/// 文件内容的 SHA-256，小写十六进制。
pub(crate) fn file_sha256(path: &Path) -> Result<String, String> {
    file_start_sha256(path, u64::MAX, &NeverCancelled).map(|(_, hash)| hash)
}

/// 同 [`file_sha256`]，读每一块以前都看一眼要不要停。
pub(super) fn file_sha256_until(
    path: &Path,
    stop: &dyn CancellationCheck,
) -> Result<String, String> {
    file_start_sha256(path, u64::MAX, stop).map(|(_, hash)| hash)
}

/// 只算开头最多 `limit` 字节的，交回真的读了多少。读每一块以前都看一眼要不要停。
pub(super) fn file_start_sha256(
    path: &Path,
    limit: u64,
    stop: &dyn CancellationCheck,
) -> Result<(u64, String), String> {
    #[cfg(test)]
    test_support::note_file_hashed();
    let mut file = File::open(path).map_err(io_error)?.take(limit);
    let mut hash = Sha256::new();
    let mut size = 0;
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        stop.checkpoint()?;
        let read = file.read(&mut buffer).map_err(io_error)?;
        if read == 0 {
            return Ok((size, hex::encode(hash.finalize())));
        }
        hash.update(&buffer[..read]);
        size += read as u64;
    }
}

pub(super) fn file_content_hash_and_size(path: &Path) -> Result<Option<(String, i64)>, String> {
    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(io_error(error)),
    };
    if !metadata.is_file() {
        return Ok(None);
    }
    let size_bytes = i64::try_from(metadata.len())
        .map_err(|_| "file size exceeds supported range".to_string())?;
    let content_hash = file_sha256_hash(path)?;
    Ok(Some((content_hash, size_bytes)))
}

pub(super) fn current_file_matches_content(
    path: &Path,
    expected_hash: &str,
    expected_size_bytes: i64,
) -> Result<bool, String> {
    let Some((content_hash, size_bytes)) = file_content_hash_and_size(path)? else {
        return Ok(false);
    };
    Ok(content_hash == expected_hash && size_bytes == expected_size_bytes)
}

pub(super) fn is_content_hash(value: &str) -> bool {
    let Some(hex) = value.strip_prefix("sha256:") else {
        return false;
    };
    hex.len() == 64 && hex.bytes().all(|byte| byte.is_ascii_hexdigit())
}

pub(super) fn generate_image_thumbnail(
    source_path: &Path,
    thumbnail_path: &Path,
) -> Result<(), String> {
    image_codec::decode_file(source_path, THUMBNAIL_SIZE)
        .and_then(|image| write_thumbnail_image(image, thumbnail_path))
        .map_err(|error| format!("image thumbnail error: {error}"))
}

/// 缩小后存成 JPEG。透明图先垫底色；灰度和 16 位的先换成 8 位彩色，JPEG 存不了。
pub(super) fn write_thumbnail_image(image: image::DynamicImage, path: &Path) -> Result<(), String> {
    image_codec::flatten(image)
        .thumbnail(THUMBNAIL_SIZE, THUMBNAIL_SIZE)
        .into_rgb8()
        .save_with_format(path, image::ImageFormat::Jpeg)
        .map_err(|error| error.to_string())
}

pub(super) fn generate_video_thumbnail(
    source_path: &Path,
    thumbnail_path: &Path,
) -> Result<(), String> {
    external_tools::ensure_ffmpeg_ready()?;

    // 读不出时长的从开头附近取，ffmpeg 自己会说明打不开的原因。
    let duration_us = media_probe::probe(source_path)
        .ok()
        .and_then(|probe| probe.duration_us);
    // 上次半途留下的不能当成这次的结果。
    let _ = fs::remove_file(thumbnail_path);
    let mut failure = "视频里取不出画面".to_string();
    // 没下完的文件、画面比声音短的文件，中间没有画面，这时 ffmpeg 照样算成功，只是不写文件。退回开头再取。
    for second in [thumbnail_second(duration_us), 1.0, 0.0] {
        let status = child_process::command(external_tools::ffmpeg_path())
            .args(video_thumbnail_ffmpeg_args(
                source_path,
                thumbnail_path,
                second,
            ))
            .status()
            .map_err(|error| format!("ffmpeg unavailable: {error}"))?;
        if !status.success() {
            failure = format!("ffmpeg exited with status: {status}");
        } else if thumbnail_path.is_file() {
            return Ok(());
        }
    }
    Err(failure)
}

/// 音频自己和同一个文件夹里都没有封面时，能往上看几层文件夹。
///
/// 再往上可能就是别的专辑或歌手的图了，所以只到类型声明的那个文件夹为止（见 [`CoverFolder`]）：`folder` 是
/// 它的路径，改名或移动后对不上时找名字里带着 `name` 的那一层。没有声明或都对不上的，只认 `CD1`、`Disc 2`
/// 这样分碟的文件夹，看它外面一层，而且不看资源库最外面那层。
pub(super) fn cover_climb(relative_path: &str, folder: Option<&str>, name: Option<&str>) -> usize {
    let inside = folder
        .filter(|folder| !folder.is_empty())
        .and_then(|folder| relative_path.strip_prefix(folder)?.strip_prefix('/'));
    if let Some(inside) = inside {
        return inside.matches('/').count();
    }
    let parts = relative_path.split('/').collect::<Vec<_>>();
    let named = name
        .map(str::to_lowercase)
        .filter(|name| !name.is_empty())
        .and_then(|name| {
            parts
                .iter()
                .position(|part| part.to_lowercase().contains(&name))
        });
    if let Some(at) = named {
        return parts.len().saturating_sub(at + 2);
    }
    let mut folders = relative_path.rsplit('/').skip(1);
    let is_disc = folders.next().is_some_and(|folder| {
        let folder = folder.to_lowercase();
        ["disc", "disk", "cd"]
            .iter()
            .find_map(|word| folder.strip_prefix(word))
            .map(|rest| rest.trim_start_matches([' ', '_', '-', '.']))
            .is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit()))
    });
    usize::from(is_disc && folders.next().is_some())
}

/// 音频的缩略图是它的封面；自己没有、文件夹里也没有时交回假。
pub(super) fn generate_audio_thumbnail(
    source_path: &Path,
    thumbnail_path: &Path,
    climb: usize,
) -> Result<bool, String> {
    match audio_tags::cover_image(source_path, climb)? {
        Some(cover) => write_thumbnail_image(cover, thumbnail_path).map(|_| true),
        None => Ok(false),
    }
}

/// 从哪一秒取画面：全长的五分之一处。片头常是黑场、标志或同一段片头曲，每一集看上去都一样。
pub(super) fn thumbnail_second(duration_us: Option<u64>) -> f64 {
    duration_us.map_or(1.0, |duration| duration as f64 / 5_000_000.0)
}

/// 取一帧画面的参数。在取的位置之后看 24 帧，`thumbnail` 滤镜从里面挑最有代表性的，避开转场的黑帧。
pub(super) fn video_thumbnail_ffmpeg_args(
    source_path: &Path,
    thumbnail_path: &Path,
    second: f64,
) -> Vec<OsString> {
    // 从头取时不写位置：没下完的 MKV 没有索引，跳到零秒会一下跳到文件尾。
    let mut args: Vec<OsString> = Vec::new();
    if second > 0.0 {
        args.extend(["-ss".into(), format!("{second:.3}").into()]);
    }
    args.extend([
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-y".into(),
        "-i".into(),
        source_path.as_os_str().to_os_string(),
        "-frames:v".into(),
        "1".into(),
        "-update".into(),
        "1".into(),
        "-vf".into(),
        format!("thumbnail=24,scale='min({THUMBNAIL_SIZE},iw)':-1").into(),
        thumbnail_path.as_os_str().to_os_string(),
    ]);
    args
}

#[derive(Debug, Default)]
pub(super) struct PaletteBucket {
    pub(super) count: u64,
    pub(super) red_sum: u64,
    pub(super) green_sum: u64,
    pub(super) blue_sum: u64,
}

/// 同步时取主色。只取宿主自己会解的图片：同步拿着写事务，不等解码插件；插件解的图和视频一样，生成缩略图时
/// 再从缩略图取（`thumbnailPalette`）。
pub(super) fn extract_image_palette(source_path: &Path, extension: &str) -> Vec<String> {
    if !image_codec::is_image_extension(extension) {
        return Vec::new();
    }

    let image = match image_codec::decode_file(source_path, 160) {
        Ok(image) => image,
        Err(error) => {
            crate::app_log!(
                "warn",
                "thumbnail",
                "paletteSkipped",
                "图片解不开，没有取主色。",
                serde_json::json!({ "path": source_path.display().to_string(), "error": error })
            );
            return Vec::new();
        }
    };
    let sampled = if image.width().max(image.height()) > 160 {
        image.thumbnail(160, 160)
    } else {
        image
    };
    let thumbnail = sampled.to_rgba8();
    let mut buckets = BTreeMap::<(u8, u8, u8), PaletteBucket>::new();

    for pixel in thumbnail.pixels() {
        let [red, green, blue, alpha] = pixel.0;
        if alpha < 128 {
            continue;
        }
        let bucket = buckets
            .entry((red & 0xf8, green & 0xf8, blue & 0xf8))
            .or_default();
        bucket.count += 1;
        bucket.red_sum += u64::from(red);
        bucket.green_sum += u64::from(green);
        bucket.blue_sum += u64::from(blue);
    }

    let mut colors = buckets
        .into_iter()
        .filter(|(_, bucket)| bucket.count > 0)
        .collect::<Vec<_>>();
    colors.sort_by(|(left_key, left), (right_key, right)| {
        right
            .count
            .cmp(&left.count)
            .then_with(|| left_key.cmp(right_key))
    });

    colors
        .into_iter()
        .take(5)
        .map(|(_, bucket)| averaged_hex_color(&bucket))
        .collect()
}

pub(super) fn averaged_hex_color(bucket: &PaletteBucket) -> String {
    let red = rounded_channel_average(bucket.red_sum, bucket.count);
    let green = rounded_channel_average(bucket.green_sum, bucket.count);
    let blue = rounded_channel_average(bucket.blue_sum, bucket.count);
    format!("#{red:02X}{green:02X}{blue:02X}")
}

pub(super) fn rounded_channel_average(sum: u64, count: u64) -> u8 {
    ((sum + count / 2) / count) as u8
}

pub(super) fn is_video_extension(extension: &str) -> bool {
    matches!(
        extension,
        "mp4" | "mov" | "mkv" | "webm" | "avi" | "m4v" | "wmv" | "flv" | "m2ts" | "mpg" | "mpeg"
    )
}

#[cfg(test)]
mod cover_climb_tests {
    use super::cover_climb;

    /// 只到作品文件夹或分碟的专辑为止，别的文件夹不往上看。
    #[test]
    fn covers_never_come_from_another_work() {
        for (path, root, climb) in [
            ("音声/作品/mp3/本篇/01.mp3", Some("音声/作品"), 2),
            ("音声/作品/01.mp3", Some("音声/作品"), 0),
            ("音声/作品二/a/01.mp3", Some("音声/作品"), 0),
            ("作品.mp3", Some("作品.mp3"), 0),
            ("歌手/专辑/01.mp3", None, 0),
            ("专辑/CD2/01.mp3", None, 1),
            ("歌手/专辑/Disc 1 本篇/01.mp3", None, 1),
            ("歌手/cdefg/01.mp3", None, 0),
            ("cd1/01.mp3", None, 0),
        ] {
            assert_eq!(cover_climb(path, root, None), climb, "{path}");
        }
        // 作品文件夹改过名：按编号找。
        for (path, climb) in [
            ("ASMR/[社团] 作品 [rj01234567]/mp3/01.mp3", 1),
            ("ASMR/[社团] 作品 [RJ01234567]/01.mp3", 0),
            ("ASMR/RJ01234567.mp3", 0),
            ("ASMR/作品/mp3/01.mp3", 0),
        ] {
            let found = cover_climb(path, Some("音声/RJ01234567 作品"), Some("RJ01234567"));
            assert_eq!(found, climb, "{path}");
        }
    }
}
