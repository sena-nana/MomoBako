//! 各档字重的行：一族里的每个文件、集合里的每一款、可变字体的每一档命名字重各一行，从细到粗。

use std::cmp::Ordering;

use super::file::{Cut, LoadedFace};
use super::{FontState, Opening, pick_row};
use crate::backend::services::repository::AssetGroupMember;
use crate::shell::ShellViewModel;

/// 每一行写的字，和拉丁字体写的。
const LINE: &str = "潮水只等人两个钟头 The tide waits 0123";
const LATIN: &str = "The tide waits for no one 0123";

/// 一行说的是哪一款。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct RowKey {
    pub path: String,
    pub face: usize,
    /// 可变字体的哪一档，别的没有。
    pub weight: Option<u16>,
}

/// 一行。
#[derive(Clone, Debug, PartialEq)]
pub(super) struct FontRow {
    pub key: RowKey,
    /// 「粗」。
    pub name: String,
    /// 「700」，还没打开时没有。
    pub weight: Option<u16>,
    /// 写什么字、用哪一款；还没打开或者打不开时没有。
    pub line: Option<(String, Cut)>,
    pub current: bool,
}

impl FontRow {
    /// 「粗 700」。
    pub(super) fn label(&self) -> String {
        match self.weight {
            Some(weight) => format!("{} {weight}", self.name).trim().to_string(),
            None => self.name.clone(),
        }
    }
}

/// 同一族的文件，次序和组里一样；还没读到成员时只有正在看的这个。
pub(super) fn members(model: &ShellViewModel, path: &str) -> Vec<String> {
    let family = family(model, path);
    if family.is_empty() {
        return vec![path.to_string()];
    }
    family.iter().map(|member| member.path.clone()).collect()
}

/// 同一族的几个字体文件；`path` 不在里面时没有。
fn family<'a>(model: &'a ShellViewModel, path: &str) -> Vec<&'a AssetGroupMember> {
    let members = model.group_list.members.as_ref();
    let family = members
        .into_iter()
        .flat_map(|members| &members.members)
        .filter(|member| !member.is_virtual)
        .filter(|member| {
            crate::shell::read_page::declares(model, "fontReader", &member.extension, false)
        })
        .collect::<Vec<_>>();
    if family.iter().any(|member| member.path == path) {
        family
    } else {
        Vec::new()
    }
}

/// 一族有几个文件，一共多大。只有一个文件时没有。
pub(in crate::shell) fn family_size(model: &ShellViewModel) -> Option<(usize, u64)> {
    let family = family(model, &model.fonts.path);
    let total = family.iter().map(|member| member.size_bytes).sum();
    (family.len() > 1 && super::shown(model)).then_some((family.len(), total))
}

/// 排一行要的：先排在哪，再是这一行。
struct Draft {
    row: FontRow,
    order: f32,
    italic: bool,
    family: String,
    style: String,
}

/// 从细到粗的各行。
pub(super) fn rows(model: &ShellViewModel) -> Vec<FontRow> {
    let state = &model.fonts;
    let mut drafts = Vec::new();
    for path in members(model, &state.path) {
        match state.files.get(&path) {
            Some(Opening::Ready(font)) => {
                for (at, face) in font.faces().iter().enumerate() {
                    drafts.extend(opened(state, &path, at, face));
                }
            }
            _ => drafts.push(unopened(model, path)),
        }
    }
    drafts.sort_by(|a, b| {
        a.family
            .cmp(&b.family)
            .then(a.order.partial_cmp(&b.order).unwrap_or(Ordering::Equal))
            .then(a.italic.cmp(&b.italic))
            .then_with(|| a.style.cmp(&b.style))
    });
    let labels = drafts.iter().map(|one| one.row.label()).collect::<Vec<_>>();
    // 集合里的繁体、日文，还有窄体这些，字重一样，得把自己的名字写出来。
    for (at, draft) in drafts.iter_mut().enumerate() {
        let twin = labels.iter().filter(|label| **label == labels[at]).count() > 1;
        if twin && draft.row.line.is_some() {
            draft.row.name = format!("{} {}", draft.family, draft.style).trim().into();
            draft.row.weight = None;
        }
    }
    drafts.into_iter().map(|draft| draft.row).collect()
}

/// 打开好的一款：可变字体每一档命名字重一行。
fn opened(state: &FontState, path: &str, at: usize, face: &LoadedFace) -> Vec<Draft> {
    let mut named = face
        .about
        .instances
        .iter()
        .filter(|_| face.weights().is_some())
        .map(|one| one.weight)
        .collect::<Vec<_>>();
    named.sort_unstable();
    named.dedup();
    let weights = if named.is_empty() {
        vec![None]
    } else {
        named.into_iter().map(Some).collect()
    };
    let chosen = state
        .face()
        .filter(|_| state.path == path && state.pick.face == at)
        .map(|(_, weight)| weight);
    let words = line_of(face);
    let italic = face.about.italic;
    let one = |weight: Option<u16>| {
        let heavy = weight.map_or_else(|| face.usual(), f32::from);
        let number = heavy.round() as u16;
        let mut name = weight_name(number).to_string();
        if italic {
            name.push_str("斜体");
        }
        Draft {
            row: FontRow {
                key: RowKey {
                    path: path.to_string(),
                    face: at,
                    weight,
                },
                name,
                weight: Some(number),
                line: Some((words.clone(), face.cut(heavy))),
                current: chosen
                    .is_some_and(|chosen| weight.is_none() || (chosen - heavy).abs() < 0.5),
            },
            order: heavy,
            italic,
            family: face.about.family.clone(),
            style: face.about.style.clone(),
        }
    };
    weights.into_iter().map(one).collect()
}

/// 还没打开的文件，名字和次序照元数据里的样式名。
fn unopened(model: &ShellViewModel, path: String) -> Draft {
    let state = &model.fonts;
    let style = model
        .group_list
        .members
        .as_ref()
        .and_then(|members| members.members.iter().find(|member| member.path == path))
        .map(|member| member.title.clone())
        .unwrap_or_default();
    // 和打开好的排在一起，免得打开一个挪一次。
    let family = state
        .face()
        .map(|(face, _)| face.about.family.clone())
        .unwrap_or_default();
    Draft {
        order: guessed(&style),
        italic: is_italic(&style),
        family,
        row: FontRow {
            current: path == state.path,
            key: RowKey {
                path,
                face: 0,
                weight: None,
            },
            name: style.clone(),
            weight: None,
            line: None,
        },
        style,
    }
}

/// 一行写什么：写不全中文的只写拉丁字，也不行时写插件挑的几个字。
fn line_of(face: &LoadedFace) -> String {
    let fits = [LINE, LATIN]
        .into_iter()
        .find(|words| face.lacks(words).is_empty());
    fits.map_or_else(|| face.about.sample.clone(), str::to_string)
}

/// 字重的中文名。
pub(super) fn weight_name(weight: u16) -> &'static str {
    match weight {
        0..150 => "极细",
        150..250 => "特细",
        250..325 => "细",
        325..375 => "偏细",
        375..450 => "常规",
        450..550 => "中等",
        550..650 => "次粗",
        650..750 => "粗",
        750..850 => "更粗",
        _ => "特粗",
    }
}

fn is_italic(style: &str) -> bool {
    let style = style.to_lowercase();
    ["italic", "oblique", "斜"]
        .iter()
        .any(|word| style.contains(word))
}

/// 从样式名猜字重，打开以前先照它排。
fn guessed(style: &str) -> f32 {
    let style = style.to_lowercase().replace([' ', '-', '_'], "");
    const NAMES: [(&str, f32); 14] = [
        ("extralight", 200.0),
        ("ultralight", 200.0),
        ("semilight", 350.0),
        ("demilight", 350.0),
        ("thin", 100.0),
        ("light", 300.0),
        ("medium", 500.0),
        ("semibold", 600.0),
        ("demibold", 600.0),
        ("extrabold", 800.0),
        ("ultrabold", 800.0),
        ("black", 900.0),
        ("heavy", 900.0),
        ("bold", 700.0),
    ];
    NAMES
        .iter()
        .find(|(name, _)| style.contains(name))
        .map_or(400.0, |(_, weight)| *weight)
}

/// 滑杆拖到了这个字重：可变字体直接用，一档一个文件的换到最接近的那个。
pub(super) fn weigh(model: &mut ShellViewModel, weight: f32) {
    let range = model.fonts.face().map(|(face, _)| face.weights());
    if let Some(Some((least, most))) = range {
        model.fonts.pick.weight = Some(weight.clamp(least, most));
        return;
    }
    let italic = model
        .fonts
        .face()
        .is_some_and(|(face, _)| face.about.italic);
    let near = rows(model)
        .into_iter()
        .filter(|row| row.name.ends_with("斜体") == italic)
        .filter_map(|row| Some((f32::from(row.weight?), row)))
        .min_by(|(a, _), (b, _)| (a - weight).abs().total_cmp(&(b - weight).abs()));
    if let Some((_, row)) = near.filter(|(_, row)| !row.current) {
        pick_row(model, row.key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 样式名猜出来的先后，和打开以后一样。
    #[test]
    fn style_names_sort_like_weights() {
        let mut styles = [
            "Black",
            "Bold",
            "ExtraLight",
            "Regular",
            "Semi Bold",
            "Light",
        ];
        styles.sort_by(|a, b| guessed(a).total_cmp(&guessed(b)));
        assert_eq!(
            styles,
            [
                "ExtraLight",
                "Light",
                "Regular",
                "Semi Bold",
                "Bold",
                "Black"
            ]
        );
        assert!(is_italic("Bold Italic") && !is_italic("Bold"));
        assert_eq!(
            [200, 400, 700, 900].map(weight_name),
            ["特细", "常规", "粗", "特粗"]
        );
    }
}
