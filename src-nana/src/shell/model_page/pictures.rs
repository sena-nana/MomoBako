//! 右栏里宿主自己知道的那几行：多大，和模型用到的贴图。贴图在资源库里是图片，这里点一下就去看它。

use nana_ui::runtime::view::{AnyView, IntoView, dynamic, fields, widget};
use nana_ui::runtime::{
    Activate, AlignSpec, LengthSpec, List, ListItem, RadiusTier, SemanticColorRole, Stack,
};
use nana_ui_core::{SpacingStep, TextWeight};

use super::look::ModelSignals;
use super::{ModelMessage, model_message, shown};
use crate::shell::ShellViewModel;
use crate::shell::files_view::style::{self, column, row};
use crate::shell::files_view::{PreviewLook, thumbnail_box};

/// 一张贴图多大。右栏正好排三张。
const PICTURE: f32 = 88.0;

/// 一张找到了的贴图。
#[derive(Clone, Debug, PartialEq)]
struct Picture {
    /// 资源库里的路径。
    path: String,
    name: String,
    look: PreviewLook,
    /// 还没同步进来的打不开。
    known: bool,
}

/// 右栏里要画的。
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Pictures {
    /// 「宽 77，深 85，高 95 厘米」。
    sides: String,
    found: Vec<Picture>,
    /// 「少一张 oak_rough.png，文件夹里没找到。」
    lost: String,
    /// 画的是抽稀过的。
    coarse: bool,
}

impl Pictures {
    pub(super) fn project(model: &ShellViewModel) -> Self {
        let state = &model.models;
        let Some(loaded) = state.model().filter(|_| shown(model)) else {
            return Self::default();
        };
        let info = loaded.info();
        let ([wide, deep, tall], unit) = loaded.sides(state.up());
        let unit = match unit {
            "" => "，文件里没写单位".to_string(),
            unit => format!(" {unit}"),
        };
        let mut found = Vec::<Picture>::new();
        for texture in &info.textures {
            let Some(path) = &texture.path else {
                continue;
            };
            if found.iter().any(|one| one.path == *path) {
                continue;
            }
            let cover = state.covers.get(path).cloned().flatten();
            let mut look = PreviewLook::default();
            look.texture = cover.clone().filter(|path| model.files.cover_ready(path));
            look.slot = cover;
            look.icon = Some(nana_ui::icons_tabler::PHOTO);
            found.push(Picture {
                name: stem(&texture.name).to_string(),
                path: path.clone(),
                look,
                known: texture.asset_id.is_some(),
            });
        }
        let lost = info.textures.iter().filter(|texture| texture.missing);
        let mut names = Vec::<&str>::new();
        for texture in lost {
            let name = file_name(&texture.name);
            if !names.contains(&name) {
                names.push(name);
            }
        }
        Self {
            sides: format!("宽 {wide}，深 {deep}，高 {tall}{unit}"),
            found,
            lost: missing(&names),
            coarse: info.simplified,
        }
    }
}

fn file_name(name: &str) -> &str {
    name.rsplit(['/', '\\']).next().unwrap_or(name)
}

fn stem(name: &str) -> &str {
    let name = file_name(name);
    match name.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() => stem,
        _ => name,
    }
}

/// 缺的贴图写成一句，多了只写头两张的名字。
fn missing(names: &[&str]) -> String {
    match names {
        [] => String::new(),
        [one] => format!("少一张 {one}，文件夹里没找到。"),
        [first, second] => format!("少两张 {first}、{second}，文件夹里没找到。"),
        [first, second, ..] => {
            let count = names.len();
            format!("少 {count} 张，{first}、{second} 等在文件夹里没找到。")
        }
    }
}

/// 贴图里还没有解码好的缩略图。
pub(in crate::shell) fn covers(model: &ShellViewModel) -> impl Iterator<Item = String> {
    model.models.covers.values().flatten().cloned()
}

fn line(words: impl Into<String>) -> nana_ui::runtime::Text {
    style::text(
        words,
        13.0,
        TextWeight::Regular,
        SemanticColorRole::Muted,
        13.0 * style::LINE_BODY,
    )
}

/// 多大。放在插件写的那几行前面。
pub(in crate::shell) fn sides(signals: ModelSignals) -> AnyView {
    let pictures = signals.pictures;
    let words = move || pictures.with(|one| one.sides.clone());
    widget(
        style::column(SpacingStep::Xs)
            .width(LengthSpec::Fill)
            .grow(0.0)
            .shrink(0.0),
    )
    .visible(move || !words().is_empty())
    .children((widget(line("")).prop::<String, fields::text::value>(words),))
    .into_any()
}

/// 用到的贴图。没有时整段不出现。
pub(in crate::shell) fn pictures(signals: ModelSignals) -> AnyView {
    dynamic(signals.pictures, move |all: &Pictures| {
        if all.found.is_empty() && all.lost.is_empty() && !all.coarse {
            return ().into_any();
        }
        let mut parts = Vec::new();
        if all.coarse {
            parts.push(widget(line("面太多，画的是抽稀过的。")).into_any());
        }
        if !all.found.is_empty() || !all.lost.is_empty() {
            parts.push(
                widget(line("用到的贴图"))
                    .key("model-textures-title")
                    .into_any(),
            );
        }
        if !all.found.is_empty() {
            let list = List::new().label("用到的贴图").style(
                row(SpacingStep::Lg)
                    .wrap(true)
                    .align(AlignSpec::Start)
                    .width(LengthSpec::Fill)
                    .node_style(),
            );
            let cells = all.found.iter().map(cell).collect::<Vec<_>>();
            parts.push(widget(list).children(cells).into_any());
        }
        if !all.lost.is_empty() {
            parts.push(widget(line(all.lost.clone())).into_any());
        }
        widget(
            column(SpacingStep::Lg)
                .width(LengthSpec::Fill)
                .grow(0.0)
                .shrink(0.0),
        )
        .children(parts)
        .key("model-textures")
        .into_any()
    })
    .into_any()
}

fn cell(picture: &Picture) -> AnyView {
    let key = style::key_part(&picture.path);
    let look = picture.look.clone();
    let face = thumbnail_box(
        move || look.clone(),
        PICTURE,
        PICTURE,
        RadiusTier::Lg,
        &format!("model-texture-{key}"),
    );
    let mut entry = ListItem::new(String::new()).read_only(!picture.known);
    entry.style = style::fixed(Stack::column(0.0), PICTURE, PICTURE)
        .radius(RadiusTier::Lg)
        .node_style();
    let path = picture.path.clone();
    let name = picture.name.clone();
    let entry = widget(entry)
        .prop::<String, fields::list_item::accessible_name>(move || name.clone())
        .content(face)
        .key(format!("model-texture-open-{key}"))
        .on_cx(move |_, _: &Activate, cx| {
            cx.dispatch_program_all(model_message(ModelMessage::Texture(path.clone())));
        });
    let mut name = style::text(
        picture.name.clone(),
        13.0,
        TextWeight::Regular,
        SemanticColorRole::Text,
        13.0 * style::LINE_BODY,
    )
    .truncating();
    name.decorative = true;
    {
        let layout = std::sync::Arc::make_mut(&mut name.style.layout);
        layout.width = Some(LengthSpec::Px(PICTURE));
        layout.max_width = Some(LengthSpec::Px(PICTURE));
    }
    widget(column(SpacingStep::Sm).with_layout(|layout| {
        layout.width = Some(LengthSpec::Px(PICTURE));
        layout.flex_grow = Some(0.0);
        layout.flex_shrink = Some(0.0);
    }))
    .children((entry, widget(name)))
    .key(format!("model-texture-cell-{key}"))
    .into_any()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_pictures_are_named() {
        assert_eq!(missing(&["a.png"]), "少一张 a.png，文件夹里没找到。");
        assert_eq!(
            missing(&["a.png", "b.png", "c.png"]),
            "少 3 张，a.png、b.png 等在文件夹里没找到。"
        );
        assert_eq!(stem("tex\\木纹.png"), "木纹");
        assert_eq!(stem(".png"), ".png");
    }
}
