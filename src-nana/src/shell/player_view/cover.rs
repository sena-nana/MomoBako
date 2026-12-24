//! 播放条、当前队列和播放集行共用的封面图：把条目的 `thumbnailPath` 读成 data URL，按 cover 铺进方块。

use nana_ui_core::{
    BackgroundImage, BackgroundImageFit, BackgroundPosition, BackgroundRepeat, ImageSampling,
};

/// 把条目的 `thumbnailPath` 收成封面 data URL。
///
/// 只认这一个字段，不改用 `coverArt`。去掉空白后为空、或是还没落地的 http(s)，都不算有图，也不下载。
/// 读失败、不是图片、编不成图时记日志并交回空，调用方继续写类型字或扩展名，不填假像素。`place` 是日志里的位置名。
///
/// 要读盘和解码：放在按路径记住结果的 `computed` 里调，路径不变不重读。
pub(in crate::shell) fn local_cover_url(path: Option<&str>, place: &str) -> Option<String> {
    let path = path.map(str::trim).filter(|text| !text.is_empty())?;
    if is_remote(path) {
        return None;
    }
    let frame = match crate::shell::decode_thumbnail_file(path) {
        Ok(frame) => frame,
        Err(error) => {
            eprintln!("Nana {place}读不出来，仍写文字：{path}：{error}");
            return None;
        }
    };
    let url = crate::shell::inspect::rgba_png_data_url(frame.width, frame.height, &frame.rgba);
    if url.is_none() {
        eprintln!("Nana {place}编码失败，仍写文字：{path}");
    }
    url
}

/// `http://` 或 `https://`。这种地址还不是本地文件。
fn is_remote(path: &str) -> bool {
    (path.len() >= 7 && path[..7].eq_ignore_ascii_case("http://"))
        || (path.len() >= 8 && path[..8].eq_ignore_ascii_case("https://"))
}

/// 把 data URL 收成 cover 内容图。
pub(in crate::shell) fn cover_image(url: String) -> BackgroundImage {
    BackgroundImage::Url {
        url,
        fit: BackgroundImageFit::Cover,
        size_width: None,
        size_height: None,
        position: BackgroundPosition::center(),
        repeat: BackgroundRepeat::NoRepeat,
        sampling: ImageSampling::Resample,
    }
}
