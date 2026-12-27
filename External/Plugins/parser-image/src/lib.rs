//! 图片解析器：读尺寸和 EXIF。同步时填还空着的字段，用户点「读取」时交回候选。
//!
//! 尺寸只看文件头，不解码画面；会动的图再数一遍帧。相机 RAW 只读 TIFF 结构的几种（CR2、NEF、ARW、DNG）。拍摄地点涉及隐私，用户在插件设置里打开后才读。

use std::io::{BufRead, BufReader, Cursor, Read};
use std::path::Path;

use counting::{motion_fields, unfinished_last, Counting, UNCOUNTED};
use exif::{Exif, In, Rational, Reader, Tag, Value as ExifValue};
use momobako_mutsuki_plugin_sdk::disk;
use momobako_mutsuki_plugin_sdk::{
    candidates::{candidates_batch, defaults_batch, put_number, put_text},
    export_mutsuki_momobako_plugin, PluginCallEnvelope,
};
use serde_json::{Map, Value};

mod counting;

/// 候选的来源名。同一来源再读一次会换掉上一次的候选。
const SOURCE: &str = "图片信息";
/// JPEG 和相机 RAW 的标签写在画面数据前面，只看开头这么多。没有标签的 JPEG 整个交给读标签的库，它会一直找到文件末尾。
const HEAD_BYTES: u64 = 1024 * 1024;
/// 除了 JPEG，找标签可能要读完整个文件（TIFF 还要整个放进内存），再大的只报尺寸。
const MAX_TAGGED_BYTES: u64 = 256 * 1024 * 1024;
/// 同步时一次交来几十个文件，要在单次调用的时限里读完，上限低得多。想要大文件的标签可以手动「读取」。
const MAX_SYNC_BYTES: u64 = 16 * 1024 * 1024;
/// 可能会动的扩展名。读过的都写上帧数，静态的写 1。
const MOTION_EXTENSIONS: &[&str] = &["gif", "png", "apng", "webp"];
/// 同步时读的扩展名。
const EXTENSIONS: &[&str] = &[
    "jpg", "jpeg", "png", "apng", "webp", "gif", "bmp", "ico", "tif", "tiff", "heic", "heif",
    "avif", "cr2", "nef", "arw", "dng",
];
/// 上面这些里的相机 RAW，见 [`raw_fields`]。
const RAW_EXTENSIONS: &[&str] = &["cr2", "nef", "arw", "dng"];
/// 插件设置：要不要读拍摄地点。
const READ_LOCATION: &str = "readLocation";

export_mutsuki_momobako_plugin!(
    "momobako.parser.image",
    "0.1.0",
    protocols = ["metadata.candidates.batch", "metadata.defaults.batch"],
    requires = [],
    permissions = ["readRepository", "readMetadata", "writeCandidates"],
    handle_call
);

fn handle_call(request: PluginCallEnvelope) -> Result<Value, String> {
    let location = request.runtime.plugin_config.get(READ_LOCATION) == Some(&Value::Bool(true));
    match request.method.as_str() {
        // 有方向就是读过了：每次同步都会把全部图片再交来一遍。不看宽度，从 Eagle 导入的图带着宽高，
        // 但没有拍摄信息，还得读。可能会动的还要有帧数，已经在库里的动图下次同步就补上；这次数够了的，只缺帧数
        // 的留到下次。
        "metadata.defaults.batch" => {
            let counting = Counting::for_sync();
            defaults_batch(
                unfinished_last(request),
                |entry| {
                    let extension = entry.extension.to_lowercase();
                    let extension = extension.as_str();
                    let missing = |key| !entry.metadata.contains_key(key);
                    EXTENSIONS.contains(&extension)
                        && (missing("orientation")
                            || (MOTION_EXTENSIONS.contains(&extension)
                                && missing("frameCount")
                                && missing(UNCOUNTED)
                                && !counting.spent()))
                },
                |path| read_fields(path, location, MAX_SYNC_BYTES, &counting),
            )
        }
        _ => candidates_batch(request, SOURCE, |path| {
            read_fields(path, location, MAX_TAGGED_BYTES, &Counting::unlimited())
        }),
    }
}

/// 读一张图的尺寸、EXIF 和帧数。没有 EXIF 很常见，只交回尺寸。文件比 `limit` 大时不找标签，
/// 数帧读多少由 `counting` 管。
fn read_fields(
    path: &Path,
    location: bool,
    limit: u64,
    counting: &Counting,
) -> Result<Map<String, Value>, String> {
    if has_extension(path, RAW_EXTENSIONS) {
        return raw_fields(path, location);
    }
    let file = disk::open(path).map_err(|error| format!("读不出文件（{error}）"))?;
    let size = imagesize::reader_size(BufReader::new(file))
        .map_err(|error| format!("不是能识别的图片文件（{error}）"))?;
    let exif = read_exif(path, limit);
    let (mut width, mut height) = (size.width as u64, size.height as u64);
    if exif.as_ref().is_some_and(|exif| turned(path, exif)) {
        (width, height) = (height, width);
    }
    let mut fields = Map::new();
    put_size(&mut fields, width, height);
    if let Some(exif) = exif {
        exif_fields(&exif, location, &mut fields);
    }
    if has_extension(path, MOTION_EXTENSIONS) {
        motion_fields(path, counting, &mut fields);
    }
    Ok(fields)
}

/// 读一张相机 RAW 的标签。
///
/// 按 TIFF 读到的第一张图常常是内嵌的小图，尺寸不能用；标签里写了成片宽高的才填。传感器都是横着的，横竖由拍摄
/// 方向定，没有宽高时也填得出来；两样都没有就空着。
fn raw_fields(path: &Path, location: bool) -> Result<Map<String, Value>, String> {
    let exif = read_exif(path, u64::MAX).ok_or("读不出相机写的信息")?;
    let number = |tag| {
        let field = exif.get_field(tag, In::PRIMARY)?;
        field.value.get_uint(0).map(u64::from)
    };
    let direction = number(Tag::Orientation);
    let turned = direction.is_some_and(|value| (5..=8).contains(&value));
    let mut fields = Map::new();
    let size = number(Tag::PixelXDimension).zip(number(Tag::PixelYDimension));
    match size.filter(|(width, height)| *width > 0 && *height > 0) {
        Some((width, height)) if turned => put_size(&mut fields, height, width),
        Some((width, height)) => put_size(&mut fields, width, height),
        // 没读到方向时不猜：填了以后再同步就不会改了。
        None if direction.is_none() => {}
        None => {
            let shape = if turned { "纵向" } else { "横向" };
            put_text(&mut fields, "orientation", shape);
        }
    }
    exif_fields(&exif, location, &mut fields);
    if fields.is_empty() {
        return Err("读不出相机写的信息".into());
    }
    Ok(fields)
}

fn put_size(fields: &mut Map<String, Value>, width: u64, height: u64) {
    put_number(fields, "width", Some(width));
    put_number(fields, "height", Some(height));
    if width > 0 && height > 0 {
        let shape = match width.cmp(&height) {
            std::cmp::Ordering::Greater => "横向",
            std::cmp::Ordering::Less => "纵向",
            std::cmp::Ordering::Equal => "方形",
        };
        put_text(fields, "orientation", shape);
    }
}

fn has_extension(path: &Path, list: &[&str]) -> bool {
    path.extension()
        .and_then(|value| value.to_str())
        .is_some_and(|value| list.contains(&&*value.to_lowercase()))
}

fn read_exif(path: &Path, limit: u64) -> Option<Exif> {
    let file = disk::open(path)
        .map_err(|error| eprintln!("image parser cannot open file for EXIF: {error}"))
        .ok()?;
    let size = file.metadata().map_or(0, |file| file.len());
    let mut file = BufReader::new(file);
    let head = file.fill_buf().unwrap_or_default();
    let head_only = head.starts_with(&[0xFF, 0xD8]) || has_extension(path, RAW_EXTENSIONS);
    if !head_only && size > limit {
        eprintln!("image parser skips the tags of a {size} byte file");
        return None;
    }
    // 有一处写坏时，其他标签照样读。
    let mut reader = Reader::new();
    reader.continue_on_error(true);
    let exif = if head_only {
        let mut head = Vec::new();
        if let Err(error) = file.take(HEAD_BYTES).read_to_end(&mut head) {
            eprintln!("image parser cannot read the head of a picture: {error}");
            return None;
        }
        reader.read_from_container(&mut Cursor::new(head))
    } else {
        reader.read_from_container(&mut file)
    };
    let exif = exif.or_else(|error| {
        error.distill_partial_result(|errors| {
            eprintln!("image parser skipped damaged EXIF tags: {errors:?}");
        })
    });
    match exif {
        Ok(exif) => Some(exif),
        // 没有 EXIF（JPEG 只给了开头一段，没有时报的是 Broken JPEG file），或者是读尺寸的库认得、
        // 它不认得的格式。
        Err(
            exif::Error::NotFound(_)
            | exif::Error::InvalidFormat("Unknown image format" | "Broken JPEG file"),
        ) => None,
        Err(error) => {
            eprintln!("image parser cannot read EXIF: {error}");
            None
        }
    }
}

/// 显示时要不要转 90 度，宽高跟着对调。HEIC、HEIF 和 AVIF 的旋转写在容器里，读尺寸时已经算过。
fn turned(path: &Path, exif: &Exif) -> bool {
    let in_container = has_extension(path, &["heic", "heif", "avif"]);
    let value = exif
        .get_field(Tag::Orientation, In::PRIMARY)
        .and_then(|field| field.value.get_uint(0));
    !in_container && value.is_some_and(|value| (5..=8).contains(&value))
}

fn exif_fields(exif: &Exif, location: bool, fields: &mut Map<String, Value>) {
    let shot_at = text(exif, Tag::DateTimeOriginal).or_else(|| text(exif, Tag::DateTimeDigitized));
    if let Some(shot_at) = shot_at.as_deref().and_then(wall_clock) {
        put_text(fields, "shotAt", &shot_at);
    }
    let maker = text(exif, Tag::Make).unwrap_or_default();
    let model = text(exif, Tag::Model).unwrap_or_default();
    put_text(fields, "camera", &camera_name(&maker, &model));
    if let Some(lens) = text(exif, Tag::LensModel) {
        put_text(fields, "lens", &lens);
    }
    if location {
        let latitude = degrees(exif, Tag::GPSLatitude, Tag::GPSLatitudeRef, "S");
        let longitude = degrees(exif, Tag::GPSLongitude, Tag::GPSLongitudeRef, "W");
        if let (Some(latitude), Some(longitude)) = (latitude, longitude) {
            put_text(fields, "gps", &format!("{latitude:.6}, {longitude:.6}"));
        }
    }
}

/// 一个文字标签的内容。
fn text(exif: &Exif, tag: Tag) -> Option<String> {
    let ExifValue::Ascii(parts) = &exif.get_field(tag, In::PRIMARY)?.value else {
        return None;
    };
    let text = String::from_utf8_lossy(parts.first()?);
    let text = text.trim_matches(|c: char| c == '\0' || c.is_whitespace());
    (!text.is_empty()).then(|| text.to_string())
}

/// EXIF 的 `2026:12:01 10:20:30` 写成 `2026/12/01 10:20:30`。
///
/// 这是相机上的钟点，大多没有时区。不写成 ISO 格式，免得界面当成 UTC 再换算一次。
/// 没设过时间的相机写全零或空格，不算。
fn wall_clock(raw: &str) -> Option<String> {
    let (date, time) = raw.split_once(' ')?;
    let numbers = |text: &str| {
        text.split(':')
            .map(|part| part.trim().parse::<u32>().ok())
            .collect::<Option<Vec<_>>>()
    };
    let (date, time) = (numbers(date)?, numbers(time)?);
    let ([year, month, day], [hour, minute, second]) = (&date[..], &time[..]) else {
        return None;
    };
    let valid = *year > 0
        && (1..=12).contains(month)
        && (1..=31).contains(day)
        && *hour < 24
        && *minute < 60
        && *second <= 60;
    valid.then(|| format!("{year:04}/{month:02}/{day:02} {hour:02}:{minute:02}:{second:02}"))
}

/// 相机名：型号里已经带厂商名的不重复写。
fn camera_name(maker: &str, model: &str) -> String {
    let brand = maker.split_whitespace().next().unwrap_or_default();
    if model.is_empty() || model.to_lowercase().starts_with(&brand.to_lowercase()) {
        let name = if model.is_empty() { maker } else { model };
        return name.to_string();
    }
    format!("{maker} {model}")
}

/// 度分秒换成十进制度数，南纬和西经是负数。
fn degrees(exif: &Exif, value: Tag, reference: Tag, negative: &str) -> Option<f64> {
    let ExifValue::Rational(parts) = &exif.get_field(value, In::PRIMARY)?.value else {
        return None;
    };
    let [degree, minute, second] = parts.get(..3)? else {
        return None;
    };
    if [degree, minute, second].iter().any(|part| part.denom == 0) {
        return None;
    }
    let number = Rational::to_f64;
    let total = number(degree) + number(minute) / 60.0 + number(second) / 3600.0;
    let sign = if text(exif, reference).as_deref() == Some(negative) {
        -1.0
    } else {
        1.0
    };
    (total <= 180.0).then_some(sign * total)
}

#[cfg(test)]
mod tests {
    use super::*;
    use exif::{experimental::Writer, Field};
    use momobako_mutsuki_plugin_sdk::candidates::batch_request;
    use momobako_mutsuki_plugin_sdk::candidates::DEFAULTS_BATCH;
    use std::io::Cursor;

    /// 只有文件头的 300×200 JPEG，带一段 EXIF。
    fn photo() -> Vec<u8> {
        let ascii = |tag, text: &str| Field {
            tag,
            ifd_num: In::PRIMARY,
            value: ExifValue::Ascii(vec![text.as_bytes().to_vec()]),
        };
        let place = |tag, parts: [u32; 3]| Field {
            tag,
            ifd_num: In::PRIMARY,
            value: ExifValue::Rational(parts.map(|num| Rational { num, denom: 1 }).to_vec()),
        };
        let fields = [
            ascii(Tag::Make, "SONY"),
            ascii(Tag::Model, "ILCE-7M4"),
            ascii(Tag::LensModel, "FE 35mm F1.8"),
            ascii(Tag::DateTimeOriginal, "2026:12:01 10:20:30"),
            Field {
                tag: Tag::Orientation,
                ifd_num: In::PRIMARY,
                value: ExifValue::Short(vec![6]),
            },
            place(Tag::GPSLatitude, [35, 30, 0]),
            ascii(Tag::GPSLatitudeRef, "S"),
            place(Tag::GPSLongitude, [139, 45, 0]),
            ascii(Tag::GPSLongitudeRef, "E"),
        ];
        let mut writer = Writer::new();
        for field in &fields {
            writer.push_field(field);
        }
        let mut exif = Cursor::new(Vec::new());
        writer.write(&mut exif, false).expect("EXIF");
        let mut body = b"Exif\0\0".to_vec();
        body.extend(exif.into_inner());
        let mut jpeg = vec![0xFF, 0xD8, 0xFF, 0xE1];
        jpeg.extend((body.len() as u16 + 2).to_be_bytes());
        jpeg.extend(body);
        jpeg.extend([0xFF, 0xC0, 0, 11, 8, 0, 200, 1, 44, 1, 1, 0x11, 0]);
        jpeg.extend([0xFF, 0xD9]);
        jpeg
    }

    /// 竖着拍的照片宽高对调；地点默认不读，设置打开后才有；坏文件只记自己的错误。
    #[test]
    fn reads_exif_and_keeps_the_location_private_by_default() {
        let root = std::env::temp_dir().join(format!("momobako-image-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("temp dir");
        let (good, bad) = (root.join("a.jpg"), root.join("b.png"));
        std::fs::write(&good, photo()).expect("photo");
        std::fs::write(&bad, b"not an image").expect("bad file");
        let request = || batch_request([("a.jpg", good.as_path()), ("b.png", bad.as_path())]);

        let answer = handle_call(request()).expect("batch");
        assert_eq!(
            answer["candidatesByPath"]["a.jpg"]["fields"],
            serde_json::json!({
                "width": 200, "height": 300, "orientation": "纵向",
                "shotAt": "2026/12/01 10:20:30", "camera": "SONY ILCE-7M4", "lens": "FE 35mm F1.8",
            })
        );
        assert!(answer["errorsByPath"]["b.png"].is_string());

        let mut allowed = request();
        let config = &mut allowed.runtime.plugin_config;
        config.insert(READ_LOCATION.into(), Value::Bool(true));
        let answer = handle_call(allowed).expect("batch");
        assert_eq!(
            answer["candidatesByPath"]["a.jpg"]["fields"]["gps"],
            "-35.500000, 139.750000"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    /// 同步时只读认得的、还没读过的图，地点同样默认不读。
    #[test]
    fn defaults_fill_unread_pictures() {
        let path =
            std::env::temp_dir().join(format!("momobako-default-{}.jpg", std::process::id()));
        std::fs::write(&path, photo()).expect("photo");
        let mut request = batch_request(std::iter::empty());
        request.method = DEFAULTS_BATCH.into();
        request.payload = serde_json::json!({ "entries": [
            { "path": "新.JPG", "absolutePath": path, "extension": "JPG", "metadata": { "width": 1 } },
            { "path": "旧.jpg", "absolutePath": path, "extension": "jpg", "metadata": { "orientation": "横向" } },
            { "path": "片.mkv", "absolutePath": path, "extension": "mkv" },
        ] });
        let answer = handle_call(request);
        let _ = std::fs::remove_file(&path);
        let answer = answer.expect("batch");
        let found = answer["defaultsByPath"].as_object().expect("defaults");
        assert_eq!(found.len(), 1);
        assert_eq!(found["新.JPG"]["shotAt"], "2026/12/01 10:20:30");
        assert!(found["新.JPG"].get("gps").is_none());
    }

    /// 会动的图写帧数和时长，静态的写 1；从前读过、还没有帧数的再读一次，写了的不再读。
    #[test]
    fn moving_pictures_get_their_frames_and_length() {
        let frame = [
            b"\x21\xF9\x04\0\x08\0\0\0".as_slice(),
            b"\x2C\0\0\0\0\x06\0\x04\0\0\x02\x02\x44\x51\0",
        ]
        .concat();
        let gif = |frames: usize| {
            let mut bytes = b"GIF89a\x06\0\x04\0\0\0\0".to_vec();
            bytes.extend(frame.repeat(frames));
            bytes.push(0x3B);
            bytes
        };
        let root = std::env::temp_dir().join(format!("momobako-motion-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("temp dir");
        let (moving, still) = (root.join("a.gif"), root.join("b.gif"));
        std::fs::write(&moving, gif(36)).expect("gif");
        std::fs::write(&still, gif(1)).expect("gif");
        let mut request = batch_request(std::iter::empty());
        request.method = DEFAULTS_BATCH.into();
        let read = serde_json::json!({ "orientation": "横向" });
        let counted = serde_json::json!({ "orientation": "横向", "frameCount": 1 });
        let uncounted = serde_json::json!({ "orientation": "横向", "framesUncounted": true });
        request.payload = serde_json::json!({ "entries": [
            { "path": "动", "absolutePath": moving, "extension": "gif", "metadata": read },
            { "path": "静", "absolutePath": still, "extension": "GIF", "metadata": read },
            { "path": "读过", "absolutePath": still, "extension": "gif", "metadata": counted },
            { "path": "没数", "absolutePath": still, "extension": "gif", "metadata": uncounted },
        ] });
        let answer = handle_call(request).expect("batch");
        let large = read_fields(
            &moving,
            false,
            MAX_SYNC_BYTES,
            &Counting::new(100, 1000, None),
        )
        .expect("fields");
        let _ = std::fs::remove_dir_all(root);
        let found = answer["defaultsByPath"].as_object().expect("defaults");
        assert_eq!(found.len(), 2);
        assert_eq!(
            (&found["动"]["frameCount"], &found["动"]["durationMs"]),
            (&36.into(), &2880.into())
        );
        assert_eq!(found["静"]["frameCount"], 1);
        assert!(found["静"].get("durationMs").is_none());
        assert!(!large.contains_key("frameCount") && large.contains_key("width"));
        assert_eq!(large[UNCOUNTED], true, "太大的记一笔，下次不再读");
    }

    /// 上次没数完的排到后面，又没数完的再往后排，数完了回到原来的位置。
    #[test]
    fn an_unfinished_picture_waits_behind_the_others() {
        let root = std::env::temp_dir().join(format!("momobako-turns-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("temp dir");
        let mut gif = b"GIF89a\x06\0\x04\0\0\0\0".to_vec();
        gif.extend(b"\x2C\0\0\0\0\x06\0\x04\0\0\x02\x02\x44\x51\0".repeat(3));
        gif.push(0x3B);
        let files = ["a", "b", "c"].map(|name| root.join(name));
        for file in &files {
            std::fs::write(file, &gif).expect("gif");
        }
        let order = || {
            let request = batch_request(files.iter().map(|file| ("", file.as_path())));
            let request = unfinished_last(request);
            let entries = request.payload["entries"].as_array().expect("entries");
            let name = |entry: &Value| {
                let path = Path::new(entry["absolutePath"].as_str().expect("path"));
                path.file_name()
                    .and_then(|name| name.to_str())
                    .expect("name")
                    .to_string()
            };
            entries.iter().map(name).collect::<String>()
        };
        let count = |file: &Path, bytes: u64| {
            motion_fields(file, &Counting::new(1000, bytes, None), &mut Map::new());
        };
        assert_eq!(order(), "abc");
        count(&files[0], 10);
        assert_eq!(order(), "bca");
        count(&files[1], 10);
        assert_eq!(order(), "cab");
        count(&files[0], 10);
        assert_eq!(order(), "cba");
        count(&files[1], 10_000);
        assert_eq!(order(), "bca");
        count(&files[0], 10_000);
        assert_eq!(order(), "abc");
        let _ = std::fs::remove_dir_all(root);
    }

    /// 一次调用数够了就停：已经读的照交，后面的尺寸不受影响，只缺帧数的留到下次。
    #[test]
    fn counting_stops_when_the_call_has_read_enough() {
        let root = std::env::temp_dir().join(format!("momobako-budget-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("temp dir");
        let path = root.join("a.gif");
        let mut gif = b"GIF89a\x06\0\x04\0\0\0\0".to_vec();
        gif.extend(b"\x2C\0\0\0\0\x06\0\x04\0\0\x02\x02\x44\x51\0".repeat(3));
        gif.push(0x3B);
        std::fs::write(&path, &gif).expect("gif");
        let read = |counting: &Counting| {
            read_fields(&path, false, MAX_SYNC_BYTES, counting).expect("fields")
        };
        // 认格式要先读一遍开头，小文件等于读两遍；三遍的份额够一个半文件。
        let counting = Counting::new(1000, gif.len() as u64 * 3, None);
        assert_eq!(read(&counting)["frameCount"], 3);
        assert!(!counting.spent());
        for _ in 0..2 {
            let later = read(&counting);
            assert!(!later.contains_key("frameCount") && !later.contains_key(UNCOUNTED));
            assert_eq!(later["width"], 6);
            assert!(counting.spent());
        }
        // 时间到了和文件大小无关，头一个也只留到下次，不记「太大」。
        let slow = Counting::new(1000, 1000, Some(std::time::Duration::ZERO));
        let left = read(&slow);
        assert!(!left.contains_key("frameCount") && !left.contains_key(UNCOUNTED));
        // 数帧以前花掉的时间不算。
        let time = std::time::Duration::from_millis(500);
        let waited = Counting::new(1000, 1000, Some(time));
        std::thread::sleep(time);
        assert_eq!(read(&waited)["frameCount"], 3);
        let _ = std::fs::remove_dir_all(root);
    }

    /// 没有标签的 JPEG 只看开头，照样有尺寸，不当成坏文件。
    #[test]
    fn a_large_jpeg_without_tags_keeps_its_size() {
        let mut bytes = vec![
            0xFF, 0xD8, 0xFF, 0xC0, 0, 11, 8, 0, 200, 1, 44, 1, 1, 0x11, 0,
        ];
        bytes.extend([0xFF, 0xDA, 0, 2]);
        bytes.resize(3 * HEAD_BYTES as usize, 0);
        let path = std::env::temp_dir().join(format!("momobako-plain-{}.jpg", std::process::id()));
        std::fs::write(&path, bytes).expect("photo");
        let fields = read_fields(&path, false, MAX_SYNC_BYTES, &Counting::unlimited());
        let _ = std::fs::remove_file(&path);
        assert_eq!(
            Value::Object(fields.expect("fields")),
            serde_json::json!({ "width": 300, "height": 200, "orientation": "横向" })
        );
    }

    /// 相机 RAW：尺寸不拿内嵌小图的，没写成片宽高时只填横竖；后面再长也只读开头。
    #[test]
    fn a_raw_photo_gets_camera_fields_without_a_wrong_size() {
        // 样照里 EXIF 段的内容本身就是一份 TIFF，和 RAW 的开头一样。
        let mut bytes = photo()[12..].to_vec();
        bytes.resize(2 * HEAD_BYTES as usize, 0);
        let path = std::env::temp_dir().join(format!("momobako-raw-{}.NEF", std::process::id()));
        std::fs::write(&path, bytes).expect("photo");
        let fields = read_fields(&path, false, MAX_SYNC_BYTES, &Counting::unlimited());
        std::fs::write(&path, b"not a raw").expect("bad file");
        let bad = read_fields(&path, false, MAX_SYNC_BYTES, &Counting::unlimited());
        let _ = std::fs::remove_file(&path);
        assert_eq!(
            Value::Object(fields.expect("fields")),
            serde_json::json!({
                "orientation": "纵向", "shotAt": "2026/12/01 10:20:30",
                "camera": "SONY ILCE-7M4", "lens": "FE 35mm F1.8",
            })
        );
        assert!(bad.is_err());
    }

    /// 末尾指向下一组标签的位置写坏时，前面读到的标签照样用。
    #[test]
    fn a_damaged_tag_table_keeps_the_readable_part() {
        let mut bytes = photo();
        let start = 12;
        let long = |bytes: &[u8], at: usize| {
            u32::from_be_bytes(
                bytes[start + at..start + at + 4]
                    .try_into()
                    .expect("four bytes"),
            )
        };
        let table = long(&bytes, 4) as usize;
        let count = usize::from(u16::from_be_bytes([
            bytes[start + table],
            bytes[start + table + 1],
        ]));
        let next = start + table + 2 + count * 12;
        assert_eq!(long(&bytes, next - start), 0);
        bytes[next..next + 4].copy_from_slice(&0xFFFF_FFF0_u32.to_be_bytes());
        let path = std::env::temp_dir().join(format!("momobako-exif-{}.jpg", std::process::id()));
        std::fs::write(&path, bytes).expect("photo");
        let fields = read_fields(&path, false, MAX_TAGGED_BYTES, &Counting::unlimited());
        let _ = std::fs::remove_file(&path);
        let fields = fields.expect("fields");
        assert_eq!(fields["orientation"], "纵向");
        assert_eq!(fields["camera"], "SONY ILCE-7M4");
    }

    #[test]
    fn camera_names_and_unset_clocks() {
        assert_eq!(camera_name("Canon", "Canon EOS R5"), "Canon EOS R5");
        assert_eq!(camera_name("NIKON CORPORATION", "NIKON Z 6"), "NIKON Z 6");
        assert_eq!(camera_name("Apple", ""), "Apple");
        assert_eq!(camera_name("", "X100V"), "X100V");
        assert_eq!(wall_clock("0000:00:00 00:00:00"), None);
        assert_eq!(wall_clock("    :  :     :  :  "), None);
    }
}
