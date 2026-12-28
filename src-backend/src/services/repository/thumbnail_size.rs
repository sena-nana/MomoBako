//! 缩略图的宽高：只读文件头，随目录条目给前端排版。
//!
//! 有了它，按原始比例排的布局第一次就排对，不会等缩略图一张张解码出来再整片移位。

use std::sync::{LazyLock, Mutex};
use std::time::SystemTime;

use super::*;

/// 记住这么多张，满了整个清掉重来。
const REMEMBERED: usize = 20_000;

/// 缩略图路径、修改时间和量出来的宽高。读不出来的也记，免得每次列目录都重试。
type Sizes = HashMap<String, (SystemTime, Option<(u32, u32)>)>;

static SIZES: LazyLock<Mutex<Sizes>> = LazyLock::new(Mutex::default);

/// 给有缩略图的文件写上缩略图宽高。元数据里已经有原图宽高的跳过。
pub(super) fn attach_thumbnail_sizes(entries: &mut [FileBrowserEntry]) {
    for entry in entries.iter_mut().filter(|entry| entry.kind == "file") {
        let measured = ["width", "height"]
            .iter()
            .all(|key| entry.metadata.get(*key).and_then(|value| value.as_f64()) > Some(0.0));
        if !measured {
            entry.thumbnail_size = entry.thumbnail_path.as_deref().and_then(thumbnail_size);
        }
    }
}

/// 一张缩略图的宽高。文件路径不变、内容换了时按修改时间重读。
pub(super) fn thumbnail_size(path: &str) -> Option<(u32, u32)> {
    let modified = fs::metadata(path).and_then(|file| file.modified()).ok()?;
    let mut sizes = SIZES.lock().unwrap_or_else(|error| error.into_inner());
    if let Some((known, size)) = sizes.get(path) {
        if *known == modified {
            return *size;
        }
    }
    let size = match image::image_dimensions(path) {
        Ok((width, height)) if width > 0 && height > 0 => Some((width, height)),
        Ok(_) => None,
        Err(error) => {
            crate::app_log!(
                "warn",
                "thumbnail",
                "thumbnail.size",
                &format!("读不出缩略图宽高：{path}：{error}")
            );
            None
        }
    };
    if sizes.len() >= REMEMBERED {
        sizes.clear();
    }
    sizes.insert(path.to_string(), (modified, size));
    size
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_replaced_thumbnail_is_measured_again() {
        let dir = test_support::unique_temp_dir("thumbnail-size");
        fs::create_dir_all(&dir).expect("临时目录");
        let path = dir.join("a.png");
        let text = path.to_string_lossy().to_string();
        image::RgbImage::new(30, 20).save(&path).expect("写图");
        assert_eq!(thumbnail_size(&text), Some((30, 20)));
        image::RgbImage::new(10, 40).save(&path).expect("换图");
        let later = SystemTime::now() + std::time::Duration::from_secs(5);
        fs::File::options()
            .write(true)
            .open(&path)
            .and_then(|file| file.set_modified(later))
            .expect("改时间");
        assert_eq!(thumbnail_size(&text), Some((10, 40)));
        assert_eq!(thumbnail_size("不存在.png"), None);
        let _ = fs::remove_dir_all(dir);
    }
}
