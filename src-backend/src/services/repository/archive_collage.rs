//! 压缩包的缩略图：包里有图时一大三小拼成一张。
//!
//! 拼哪几张由压缩包插件在填元数据时挑好（`previewEntries`），这里只取出来、照各自的类型解开、摆好。

use super::*;
use crate::services::image_codec;
use crate::services::mutsuki_host::{self, Opened};

/// 拼好的图，按缩略图最大的边画两倍，再由写缩略图的统一缩小。
const WIDTH: u32 = 432;
const TOP: u32 = 326;
const BOTTOM: u32 = 150;
const GAP: u32 = 6;
/// 缝的颜色，和装箱单的底色一样，深浅主题里都不刺眼。
const GROUND: image::Rgb<u8> = image::Rgb([244, 245, 240]);

/// 元数据里挑好的几张。
pub(super) fn collage_entries(metadata: &BTreeMap<String, serde_json::Value>) -> Vec<String> {
    let entries = metadata.get("previewEntries");
    let entries = entries.and_then(serde_json::Value::as_array);
    let entries = entries.into_iter().flatten().filter_map(|one| one.as_str());
    entries.take(4).map(str::to_string).collect()
}

/// 拼出一个包的缩略图。包里没有图时为空；有几张解不开就用剩下的拼，全解不开才算失败。
pub(super) fn draw_archive_collage(
    archive: &Path,
    metadata: &BTreeMap<String, serde_json::Value>,
) -> Option<Result<image::DynamicImage, String>> {
    let entries = collage_entries(metadata);
    if entries.is_empty() || !archive.file_name()?.to_str().is_some_and(opens) {
        return None;
    }
    Some(pictures(archive, &entries).map(|pictures| arrange(&pictures)))
}

fn opens(name: &str) -> bool {
    mutsuki_host::plugin_opens_archive(name)
}

fn pictures(archive: &Path, entries: &[String]) -> Result<Vec<image::DynamicImage>, String> {
    let stop = || Ok(());
    let Opened::Open(archive) = mutsuki_host::peek_archive(archive, &stop)? else {
        return Err("压缩包有密码".to_string());
    };
    let mut pictures = Vec::new();
    let mut failure = "包里没有能看的图".to_string();
    for entry in entries {
        let picture = archive
            .find(entry)
            .ok_or_else(|| format!("包里没有 {entry}"))
            .and_then(|index| archive.file(index, &stop))
            .and_then(|file| {
                let extension = extension_of(entry);
                mutsuki_host::decode_picture(&file, extension, WIDTH.max(TOP))
            });
        match picture {
            Ok(picture) => pictures.push(picture.image),
            Err(error) => {
                eprintln!("压缩包拼图少了一张：{entry}：{error}");
                failure = error;
            }
        }
    }
    match pictures.is_empty() {
        true => Err(failure),
        false => Ok(pictures),
    }
}

fn extension_of(name: &str) -> &str {
    name.rsplit_once('.').map_or("", |(_, end)| end)
}

/// 摆法：一张就是它自己；多张时第一张在上面占整行，其余在下面平分。
fn arrange(pictures: &[image::DynamicImage]) -> image::DynamicImage {
    let [first, rest @ ..] = pictures else {
        return image::DynamicImage::new_rgb8(1, 1);
    };
    if rest.is_empty() {
        return first.clone();
    }
    let mut sheet = image::RgbImage::from_pixel(WIDTH, TOP + GAP + BOTTOM, GROUND);
    let mut put = |picture: &image::DynamicImage, left: u32, top: u32, width: u32, height: u32| {
        let filter = image::imageops::FilterType::Triangle;
        let picture = image_codec::flatten(picture.clone()).resize_to_fill(width, height, filter);
        image::imageops::overlay(&mut sheet, &picture.into_rgb8(), left.into(), top.into());
    };
    put(first, 0, 0, WIDTH, TOP);
    let count = rest.len() as u32;
    let width = (WIDTH - GAP * (count - 1)) / count;
    for (at, picture) in (0..).zip(rest) {
        let left = at * (width + GAP);
        // 除不尽剩下的几格给最后一张。
        let width = if at + 1 == count { WIDTH - left } else { width };
        put(picture, left, TOP + GAP, width, BOTTOM);
    }
    image::DynamicImage::ImageRgb8(sheet)
}
