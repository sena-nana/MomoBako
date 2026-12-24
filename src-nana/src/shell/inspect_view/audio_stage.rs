//! 预览音频时写什么：标题、艺人、专辑和封面按元数据取；读取中的准备卡，和不占整页时的一张音频卡片。

use std::collections::BTreeMap;

use nana_ui::icons_tabler::FILE_MUSIC;
use nana_ui::runtime::view::{AnyView, IntoView, signal, widget};
use nana_ui::runtime::{
    AlignSpec, IconGlyph, JustifySpec, LengthSpec, RadiusTier, SemanticColorRole, Stack,
};
use nana_ui_core::{SpacingStep, TextWeight};
use serde_json::Value;

use super::super::files_view::style as files_style;
use super::super::player_view::cover::cover_image;
use super::frame::text;
use crate::theme_map::tiers::{self, Hairline};

/// 准备卡最宽 360：阅读宽度，不是间距，照写像素。
const LOADING_MAX_WIDTH: f32 = 360.0;

/// 音频的标题、副标题和专辑。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::shell) struct AudioCaption {
    pub title: String,
    pub subtitle: String,
    pub album: String,
}

/// 预览条目上的元数据。列表行和搜索命中是映射，播放集条目是 JSON 对象。
#[derive(Clone, Copy)]
pub(in crate::shell) enum AudioMeta<'a> {
    Map(&'a BTreeMap<String, Value>),
    Object(&'a serde_json::Map<String, Value>),
    Empty,
}

impl<'a> AudioMeta<'a> {
    fn get(self, key: &str) -> Option<&'a Value> {
        match self {
            Self::Map(map) => map.get(key),
            Self::Object(object) => object.get(key),
            Self::Empty => None,
        }
    }
}

/// 音频的标题、副标题和专辑。
///
/// 标题用去掉空白的 `title`，没有就用去掉扩展名的文件名。`artists` 是数组时只用其中的非空字符串，
/// 用「 / 」连起来，不再看单个 `artist`；不是数组时才用 `artist`。副标题优先艺人，否则专辑，都没有写「通用音频」。
pub(in crate::shell) fn audio_caption(
    name: &str,
    extension: &str,
    metadata: AudioMeta<'_>,
) -> AudioCaption {
    let title = trimmed_text(metadata.get("title"))
        .unwrap_or_else(|| super::super::player_view::bar::display_title(name, extension));
    let artist = match metadata.get("artists") {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|item| trimmed_text(Some(item)))
            .collect::<Vec<_>>()
            .join(" / "),
        _ => trimmed_text(metadata.get("artist")).unwrap_or_default(),
    };
    let album = trimmed_text(metadata.get("album")).unwrap_or_default();
    let subtitle = if !artist.is_empty() {
        artist
    } else if !album.is_empty() {
        album.clone()
    } else {
        "通用音频".to_string()
    };
    AudioCaption {
        title,
        subtitle,
        album,
    }
}

/// 字符串去掉首尾空白。不是字符串，或去掉以后是空的，都当成没有。
fn trimmed_text(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

/// 预览音频读的这一条：先用文件列表里同一路径（当前目录、智能文件夹或分类），
/// 列表里没有时用播放集条目，再没有才用搜索命中。封面和标题、艺人、专辑用同一条，素材详情不另覆盖。
pub(in crate::shell) struct PreviewEntry<'a> {
    pub meta: AudioMeta<'a>,
    /// 这一条上已经选好的本地封面路径。没有图、或只有网址时为 `None`。
    pub cover: Option<&'a str>,
}

/// 取出预览音频这一条的元数据和封面路径。
pub(in crate::shell) fn preview_entry(model: &crate::shell::ShellViewModel) -> PreviewEntry<'_> {
    let empty = PreviewEntry {
        meta: AudioMeta::Empty,
        cover: None,
    };
    let Some(path) = model
        .inspect
        .target_path
        .as_deref()
        .filter(|path| !path.is_empty())
    else {
        return empty;
    };
    let files = &model.files;
    let ctx = super::super::files::FileContext::from_model(model);
    if let Some(row) = files
        .listed_rows(&ctx)
        .into_iter()
        .find(|row| row.path == path)
    {
        return entry_of(AudioMeta::Map(&row.metadata), row.thumbnail_path.as_deref());
    }
    if let Some(row) = files
        .rows
        .iter()
        .chain(files.virtual_rows.iter())
        .chain(files.category_rows.iter())
        .find(|row| row.path == path)
    {
        return entry_of(AudioMeta::Map(&row.metadata), row.thumbnail_path.as_deref());
    }
    if let Some(item) = model
        .player
        .listed
        .as_ref()
        .and_then(|detail| detail.items.iter().find(|item| item.path == path))
    {
        let meta = match item.metadata.as_ref() {
            Some(value) => match value.as_object() {
                Some(object) => AudioMeta::Object(object),
                None if value.is_null() => AudioMeta::Empty,
                None => {
                    eprintln!("Nana 播放集条目的元数据不是对象，不采用：{path}");
                    AudioMeta::Empty
                }
            },
            None => AudioMeta::Empty,
        };
        return entry_of(meta, item.thumbnail_path.as_deref());
    }
    if let Some(hit) = model.inspect.results.iter().find(|hit| hit.path == path) {
        return entry_of(AudioMeta::Map(&hit.metadata), None);
    }
    empty
}

/// 封面路径和元数据配成一条。`thumbnail` 是条目上的 `thumbnailPath`，自定义缩略图也在这里。
fn entry_of<'a>(meta: AudioMeta<'a>, thumbnail: Option<&'a str>) -> PreviewEntry<'a> {
    PreviewEntry {
        cover: cover_file(thumbnail, meta),
        meta,
    }
}

/// 封面先用 `thumbnailPath`，没有再用 `coverArt`。去掉空白后是空的不算有图。
/// `http` / `https` 还没落地成文件，这里不下载，交回空。
pub(in crate::shell) fn cover_file<'a>(
    thumbnail: Option<&'a str>,
    metadata: AudioMeta<'a>,
) -> Option<&'a str> {
    let path = present(thumbnail).or_else(|| {
        metadata
            .get("coverArt")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
    })?;
    if is_remote(path) { None } else { Some(path) }
}

/// 本地封面文件的长度和修改时间。文件不在时为 `None`。
pub(super) fn cover_stamp(path: &str) -> Option<(u64, u128)> {
    let meta = std::fs::metadata(path).ok()?;
    let modified = meta
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_millis();
    Some((meta.len(), modified))
}

/// 用现有缩略图解码把本地图片收成封面 data URL。读失败、不是图片或编不成图时记日志并返回空，不填假像素。
pub(super) fn cover_data_url(path: &str) -> Option<String> {
    let frame = match super::super::decode_thumbnail_file(path) {
        Ok(frame) => frame,
        Err(error) => {
            eprintln!("Nana 音频封面读不出来，画图标：{path}：{error}");
            return None;
        }
    };
    match super::super::inspect::rgba_png_data_url(frame.width, frame.height, &frame.rgba) {
        Some(url) => Some(url),
        None => {
            eprintln!("Nana 音频封面编码失败，画图标：{path}");
            None
        }
    }
}

/// 去掉首尾空白。空的当成没有。
fn present(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|text| !text.is_empty())
}

/// `http://` 或 `https://`。这种地址还不是本地文件。
fn is_remote(path: &str) -> bool {
    (path.len() >= 7 && path[..7].eq_ignore_ascii_case("http://"))
        || (path.len() >= 8 && path[..8].eq_ignore_ascii_case("https://"))
}

/// 封面方块的边长。照写像素，没有对应的档。
const COVER: f32 = 132.0;

/// 音频本身：封面、标题和副标题，有歌词时右边是歌词。压缩包里的声音和插件模板里的 `MediaPlayer` 画它，
/// 平时预览音频是整页的作品页（`shell/work_page.rs`）。
pub(super) fn audio_card(
    caption: &AudioCaption,
    art: Option<&str>,
    lines: &[super::super::inspect_lyrics::LyricLine],
    active: Option<usize>,
) -> AnyView {
    let glyph: Vec<AnyView> = if art.is_none() {
        vec![
            widget(
                IconGlyph::new(FILE_MUSIC)
                    .size(COVER / 5.0)
                    .role(SemanticColorRole::Faint),
            )
            .into_any(),
        ]
    } else {
        Vec::new()
    };
    let cover = files_style::fixed(Stack::column(0.0), COVER, COVER)
        .align(AlignSpec::Center)
        .justify(JustifySpec::Center)
        .surface(SemanticColorRole::Subtle)
        .radius(RadiusTier::Lg)
        .with_layout(|layout| {
            layout.overflow_x = nana_ui_core::OverflowSpec::Hidden;
            layout.overflow_y = nana_ui_core::OverflowSpec::Hidden;
            layout.paint.content_image = art.map(|url| cover_image(url.to_string()));
        });
    let words = widget(
        files_style::column(SpacingStep::Xs)
            .min_width(LengthSpec::Px(0.0))
            .grow(0.0)
            .shrink(1.0),
    )
    .children((
        widget(files_style::heading(caption.title.as_str())).key("inspect-audio-title"),
        widget(files_style::subline(caption.subtitle.as_str())).key("inspect-audio-artist"),
    ));
    let mut children = vec![
        widget(cover)
            .children(glyph)
            .key("inspect-audio-cover")
            .into_any(),
        words.into_any(),
    ];
    if !lines.is_empty() {
        let (lines, active) = (signal(lines.to_vec()), signal(active));
        children.push(
            widget(
                Stack::fill_column(0.0)
                    .min_width(LengthSpec::Px(0.0))
                    .min_height(LengthSpec::Px(0.0))
                    .with_layout(|layout| layout.flex_basis = Some(LengthSpec::Px(0.0))),
            )
            .children((super::lyrics::lyric_column(
                lines,
                active,
                nana_ui::runtime::view::computed(|| true),
            ),))
            .into_any(),
        );
    }
    widget(tiers::pad_xy(
        Stack::fill_row(0.0)
            .gap_theme(SpacingStep::Page)
            .align(AlignSpec::Center)
            .justify(JustifySpec::Center)
            .min_height(LengthSpec::Px(0.0)),
        SpacingStep::Page,
        SpacingStep::Xl,
    ))
    .children(children)
    .key("inspect-player-mount")
    .into_any()
}

/// 准备卡：读取或解码时居中。落影取主题的表面高度档，进度轨是不定进度。
/// 最宽 360，窄时左右各让出 `Xxxl`。
pub(super) fn loading_card(name: &str, video: bool) -> AnyView {
    let name = if name.is_empty() {
        "准备播放".to_string()
    } else {
        name.to_string()
    };
    let detail = if video {
        "准备媒体"
    } else {
        "准备音频"
    };
    let card = widget(
        tiers::pad_xy(
            Hairline::hairline(
                files_style::column(SpacingStep::Lg).surface(SemanticColorRole::Surface),
                SemanticColorRole::BorderSoft,
            ),
            SpacingStep::Xxl,
            SpacingStep::Xxl,
        )
        .radius(RadiusTier::Md)
        .max_width(LOADING_MAX_WIDTH)
        .painter(super::preview_paint::LoadingCardShadow)
        .with_layout(|layout| {
            let margin = tiers::space_px(SpacingStep::Xxxl);
            layout.width = Some(LengthSpec::percent_offset(100.0, -margin * 2.0));
        }),
    )
    .children((
        widget(
            text(
                &name,
                13.0,
                TextWeight::Bold,
                SemanticColorRole::Text,
                20.15,
            )
            .truncating(),
        )
        .key("inspect-media-loading-name"),
        widget(
            text(
                detail,
                12.0,
                TextWeight::Regular,
                SemanticColorRole::Muted,
                18.6,
            )
            .truncating(),
        )
        .key("inspect-media-loading-detail"),
        super::preview_paint::loading_progress(),
    ))
    .key("inspect-media-loading")
    .into_any();
    widget(
        Stack::fill_column(0.0)
            .align(AlignSpec::Center)
            .justify(JustifySpec::Center)
            .surface(SemanticColorRole::Background),
    )
    .children((card,))
    .key("inspect-player-mount")
    .into_any()
}

#[cfg(test)]
mod tests;
