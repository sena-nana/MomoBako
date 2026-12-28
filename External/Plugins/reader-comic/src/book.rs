//! 一本书：压缩包里哪些图是页、按什么次序，以及把其中几页写出来。

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read;
use std::path::Path;
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{json, Value};

use crate::container::{read_whole, Container};

/// 能当一页的图片。
const IMAGES: &[&str] = &[
    "jpg", "jpeg", "png", "webp", "gif", "avif", "bmp", "tif", "tiff", "heic", "heif",
];
/// 量宽高最多花这么久。量不完的不报，界面先按竖页排，看到时再按真实的来。
const MEASURE_BUDGET: Duration = Duration::from_secs(2);
/// 宽高写在图片开头这一段里。
const HEAD_BYTES: u64 = 256 * 1024;

/// 按阅读次序排好的页在压缩包里的编号。
///
/// 文件夹逐层比，名字按自然顺序比，`page2` 排在 `page10` 前面；同一层里叫 cover 或「封面」的排最前。
pub fn page_order(container: &Container) -> Vec<usize> {
    let mut pages = container
        .items
        .iter()
        .enumerate()
        .filter(|(_, item)| item.size > 0 && is_page(&item.name))
        .map(|(index, item)| (reading_key(&item.name), index))
        .collect::<Vec<_>>();
    pages.sort();
    pages.into_iter().map(|(_, index)| index).collect()
}

/// 列出页：名字，加上来得及量的宽高。
pub fn list(path: &Path) -> Result<Value, String> {
    let container = Container::open(path)?;
    let pages = page_order(&container);
    let sizes = measure(&container, &pages, Instant::now() + MEASURE_BUDGET);
    let pages = pages
        .iter()
        .map(|index| {
            let mut page = json!({ "name": container.items[*index].name });
            if let Some((width, height)) = sizes.get(index) {
                page["width"] = json!(width);
                page["height"] = json!(height);
            }
            page
        })
        .collect::<Vec<_>>();
    Ok(json!({ "pages": pages }))
}

fn measure(
    container: &Container,
    pages: &[usize],
    deadline: Instant,
) -> BTreeMap<usize, (usize, usize)> {
    let mut sizes = BTreeMap::new();
    let wanted = pages.iter().copied().collect::<BTreeSet<_>>();
    let result = container.visit(&wanted, &mut |index, reader| {
        let mut head = Vec::new();
        if let Ok(reader) = reader {
            // 读不完整也试着量，真正取页时再报错。
            let _ = reader.take(HEAD_BYTES).read_to_end(&mut head);
        }
        if let Ok(size) = imagesize::blob_size(&head) {
            sizes.insert(index, (size.width, size.height));
        }
        Instant::now() < deadline
    });
    if let Err(error) = result {
        eprintln!("page sizes stopped early: {error}");
    }
    sizes
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Output {
    /// 第几页，从 0 开始，和 [`list`] 交回的次序一致。
    index: usize,
    output_path: String,
}

/// 把几页原样写到指定的文件。一页坏了只记那一页。
pub fn extract(path: &Path, outputs: &[Output]) -> Result<Value, String> {
    let container = Container::open(path)?;
    let pages = page_order(&container);
    let mut asked = BTreeMap::new();
    let mut replies = Vec::new();
    for output in outputs {
        match pages.get(output.index) {
            Some(item) => {
                asked.insert(*item, output);
            }
            None => replies.push(json!({ "index": output.index, "error": "没有这一页" })),
        }
    }
    let wanted = asked.keys().copied().collect();
    let mut taken = BTreeSet::new();
    let result = container.visit(&wanted, &mut |item, reader| {
        let output = asked[&item];
        let written = reader.and_then(read_whole).and_then(|bytes| {
            fs::write(&output.output_path, bytes).map_err(|error| format!("写不出来（{error}）"))
        });
        replies.push(match written {
            Ok(()) => json!({ "index": output.index, "name": container.items[item].name }),
            Err(error) => json!({ "index": output.index, "error": error }),
        });
        taken.insert(item);
        true
    });
    let reason = result.err().unwrap_or_else(|| "没有读到这一页".into());
    for (item, output) in &asked {
        if !taken.contains(item) {
            replies.push(json!({ "index": output.index, "error": reason }));
        }
    }
    Ok(json!({ "pages": replies }))
}

/// 是不是一页。系统自动生成的和隐藏的文件不算。
fn is_page(name: &str) -> bool {
    let hidden = name
        .split('/')
        .any(|part| part.starts_with('.') || part == "__MACOSX");
    !hidden && IMAGES.contains(&extension(name).as_str())
}

/// 不算页也不碍事的文件：说明、信息和缩略图缓存。
pub fn is_side_file(name: &str) -> bool {
    let hidden = name
        .split('/')
        .any(|part| part.starts_with('.') || part == "__MACOSX");
    hidden
        || name.is_empty()
        || matches!(
            extension(name).as_str(),
            "xml" | "txt" | "json" | "nfo" | "url" | "db" | "ini" | "html" | "htm"
        )
}

pub fn extension(name: &str) -> String {
    let file = name.rsplit('/').next().unwrap_or(name);
    match file.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() => extension.to_lowercase(),
        _ => String::new(),
    }
}

/// 一层名字的排序键：封面在前，数字按大小比。
type NameKey = (bool, Vec<(u8, u128, char)>);

fn reading_key(name: &str) -> (Vec<NameKey>, String) {
    let parts = name.split('/').map(|part| {
        let stem = part.rsplit_once('.').map_or(part, |(stem, _)| stem);
        let cover = ["cover", "封面"].contains(&stem.trim().to_lowercase().as_str());
        (!cover, natural_key(part))
    });
    (parts.collect(), name.to_string())
}

/// 自然顺序：数字按大小比，字母不分大小写。
fn natural_key(name: &str) -> Vec<(u8, u128, char)> {
    let mut key = Vec::new();
    let mut chars = name.chars().peekable();
    while let Some(c) = chars.next() {
        let Some(digit) = c.to_digit(10) else {
            key.extend(c.to_lowercase().map(|c| (1, 0, c)));
            continue;
        };
        let mut number = u128::from(digit);
        while let Some(digit) = chars.peek().and_then(|c| c.to_digit(10)) {
            number = number.saturating_mul(10).saturating_add(u128::from(digit));
            chars.next();
        }
        key.push((0, number, '0'));
    }
    key
}
