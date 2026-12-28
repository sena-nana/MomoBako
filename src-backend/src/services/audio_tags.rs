//! 音频文件自带的封面和歌词，以及放在旁边的封面图。缩略图和预览共用这一处。
//!
//! 只读标签，不解声音，不需要 ffmpeg。标签里的字段（曲名、专辑……）归解析插件，不在这里读。

use std::fs;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};

use lofty::config::ParseOptions;
use lofty::error::{ErrorKind, LoftyError};
use lofty::file::{TaggedFile, TaggedFileExt};
use lofty::picture::PictureType;
use lofty::probe::Probe;
use lofty::tag::ItemKey;

use crate::services::image_codec;

#[cfg(test)]
mod tests;

/// 能有封面的音频扩展名（小写）：自带的，或者同一个文件夹里的封面图。
const COVER_EXTENSIONS: &[&str] = &[
    "mp3", "flac", "wav", "m4a", "aac", "ogg", "opus", "ape", "wv", "aiff", "aif", "wma", "mka",
];
/// 文件夹里的封面图叫什么（小写，不含扩展名），排在前面的优先。
const FOLDER_COVERS: &[&str] = &[
    "cover",
    "folder",
    "front",
    "albumart",
    "album",
    "jacket",
    "封面",
    "ジャケット",
];
/// 商店下载的作品自带的主图：`RJ01234567_img_main.jpg`。没有上面那些名字、前面的编号又写在音频的路径里时才用，
/// 几部作品平铺在一个文件夹里也不会用错。
const STORE_COVER_SUFFIX: &str = "_img_main";

/// 这种音频能不能有封面，扩展名大小写都行。
pub fn has_cover_support(extension: &str) -> bool {
    COVER_EXTENSIONS.contains(&extension.to_ascii_lowercase().as_str())
}

/// 找一个音频的封面图：先用文件自带的，没有时用文件夹里的封面图；都没有时为空。
///
/// 同一个文件夹里没有就往上找 `climb` 层：作品常把音轨分在 `Disc 1`、`mp3` 里，封面放在外面。
/// 自带的那张坏了也接着找文件夹里的；什么都没找到时才把坏掉的原因交回去。
pub(crate) fn cover_image(
    path: &Path,
    climb: usize,
) -> Result<Option<image::DynamicImage>, String> {
    let embedded = embedded_cover(path).and_then(|bytes| {
        bytes
            .map(|bytes| image_codec::decode_bytes(&bytes))
            .transpose()
    });
    if let Ok(Some(image)) = embedded {
        return Ok(Some(image));
    }
    let beside = path
        .ancestors()
        .skip(1)
        .take(climb + 1)
        .find_map(|folder| folder_cover(folder, path));
    let Some(beside) = beside else {
        return embedded;
    };
    if let Err(error) = &embedded {
        crate::app_log!(
            "warn",
            "thumbnail",
            "embeddedCoverSkipped",
            "音频自带的封面读不出来，改用文件夹里的。",
            serde_json::json!({ "path": path.display().to_string(), "error": error })
        );
    }
    image_codec::decode_file(&beside, 1024).map(Some)
}

/// 文件自带的歌词，没有时为空。
pub fn embedded_lyrics(path: &Path) -> Result<Option<String>, String> {
    Ok(read_tags(path)?.and_then(|file| {
        file.tags()
            .iter()
            // 有些软件在 Ogg、Opus 和 FLAC 里写成 `UNSYNCEDLYRICS`，标签库不认这个名字。
            .flat_map(|tag| {
                let other = ItemKey::Unknown("UNSYNCEDLYRICS".into());
                [tag.get_string(&ItemKey::Lyrics), tag.get_string(&other)]
            })
            .flatten()
            .map(str::trim)
            .find(|text| !text.is_empty())
            .map(str::to_string)
    }))
}

/// 文件自带的封面字节。有几张时先要「封面」，再要别的。
fn embedded_cover(path: &Path) -> Result<Option<Vec<u8>>, String> {
    let Some(file) = read_tags(path)? else {
        return Ok(None);
    };
    let pictures = || file.tags().iter().flat_map(|tag| tag.pictures());
    let front = pictures().find(|picture| picture.pic_type() == PictureType::CoverFront);
    Ok(front
        .or_else(|| pictures().next())
        .map(|picture| picture.data().to_vec()))
}

/// 读标签。不带标签的格式（WMA、MKA）为空，不算错；库里 panic 当成读不出来。
fn read_tags(path: &Path) -> Result<Option<TaggedFile>, String> {
    let read = || -> Result<TaggedFile, LoftyError> {
        Probe::open(path)?
            .options(ParseOptions::new().read_properties(false))
            .guess_file_type()?
            .read()
    };
    match catch_unwind(AssertUnwindSafe(read)) {
        Ok(Ok(file)) => Ok(Some(file)),
        Ok(Err(error)) if matches!(error.kind(), ErrorKind::UnknownFormat) => Ok(None),
        Ok(Err(error)) => Err(format!("音频标签读不出来：{error}")),
        Err(_) => Err("音频标签内容异常，解析中断".to_string()),
    }
}

/// 一个文件夹里的封面图，名字按 [`FOLDER_COVERS`] 的先后，大小写都行。
fn folder_cover(folder: &Path, audio: &Path) -> Option<PathBuf> {
    let audio = audio.to_string_lossy().to_lowercase();
    fs::read_dir(folder)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .filter_map(|path| {
            let stem = path.file_stem()?.to_str()?.to_lowercase();
            let rank = FOLDER_COVERS
                .iter()
                .position(|name| *name == stem)
                .or_else(|| {
                    let code = stem.strip_suffix(STORE_COVER_SUFFIX)?;
                    (!code.is_empty() && audio.contains(code)).then_some(FOLDER_COVERS.len())
                })?;
            let extension = path.extension()?.to_str()?;
            (image_codec::is_image_extension(extension) && path.is_file()).then_some((rank, path))
        })
        .min()
        .map(|(_, path)| path)
}
