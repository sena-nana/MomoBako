//! 和正在看的设计稿放在一起的：同一稿件的各稿、旁边导出的图。
//!
//! 各稿来自同组列表，哪些算一组由资源库类型插件声明，这里只照组的量词写；导出的图按文件名认。

use super::DesignState;
use crate::shell::ShellViewModel;
use crate::shell::beside::{self, Beside, extension};
use crate::shell::files::local_time;
use crate::shell::group_list;
use crate::shell::media_formats;
use crate::shell::read_page;

/// 导出的图最多列几张。
const MAX_EXPORTS: usize = 12;

/// 同组的一稿。
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Draft {
    pub file: Beside,
    pub number: Option<i64>,
    /// 修改时间，「10 月 12 日」。
    pub day: String,
    pub current: bool,
}

/// 放在一起的文件。
#[derive(Clone, Debug, Default)]
pub(super) struct Near {
    /// 照哪一次读到的同组成员、哪一份摘要算的。
    key: Option<(u64, u64, bool)>,
    /// 量词，比如「稿」。
    pub unit: String,
    /// 新的在前。只有一稿时是空的。
    pub drafts: Vec<Draft>,
    pub exports: Vec<Beside>,
}

/// 右栏里能点的文件是哪个素材。
pub(super) fn asset_of(state: &DesignState, path: &str) -> Option<String> {
    let near = state.near.drafts.iter().map(|draft| &draft.file);
    let near = near.chain(&state.near.exports);
    let known = near.into_iter().find(|file| file.path == path);
    if let Some(file) = known {
        return file.asset_id.clone();
    }
    let design = state.design()?;
    let font = design.fonts.iter().filter_map(|font| font.found.as_ref());
    if let Some(font) = font.into_iter().find(|font| font.path == path) {
        return Some(font.asset_id.clone());
    }
    let mut links = design.links.iter();
    let link = links.find(|link| link.path.as_deref() == Some(path))?;
    link.asset_id.clone()
}

/// 同组成员、资源库摘要或者打开的结果变了才重算，算完替它们要缩略图。
pub(super) fn settle(model: &mut ShellViewModel) {
    let opened = model.designs.design().is_some();
    let key = (
        model.group_list.revision(),
        model.library.revision(),
        opened,
    );
    if model.designs.near.key == Some(key) {
        return;
    }
    let near = Near {
        key: Some(key),
        ..gather(model)
    };
    let mut files = near.exports.clone();
    files.extend(near.drafts.iter().map(|draft| draft.file.clone()));
    model.designs.near = near;
    let repo_id = model.designs.repo_id.clone();
    beside::want(model, &repo_id, &files);
}

fn gather(model: &ShellViewModel) -> Near {
    let state = &model.designs;
    let assets = || model.library.assets_of(&state.repo_id);
    let (unit, title, members) = group_list::members_around(model, &state.path);
    let now = model.continues.now();
    let mut drafts = members
        .into_iter()
        .map(|member| {
            let asset = assets().find(|asset| asset.path == member.path);
            Draft {
                number: member.number,
                day: asset
                    .and_then(|asset| local_time::format_recent(&asset.modified_at, now))
                    .unwrap_or_default(),
                current: member.path == state.path,
                file: Beside {
                    path: member.path.clone(),
                    asset_id: Some(member.asset_id.clone()),
                    cover: member.thumbnail_path.clone(),
                },
            }
        })
        .collect::<Vec<_>>();
    drafts.reverse();
    let (folder, name) = state.path.rsplit_once('/').unwrap_or(("", &state.path));
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    let exports = assets().filter(|asset| {
        !asset.is_virtual
            && exported(&asset.path, folder, &[stem, &title])
            && media_formats::is_picture(&asset.extension)
            && !read_page::declares(model, "designReader", &asset.extension, false)
    });
    let exports = exports.take(MAX_EXPORTS).map(|asset| Beside {
        path: asset.path.clone(),
        asset_id: Some(asset.asset_id.clone()),
        cover: asset.thumbnail_path.clone(),
    });
    Near {
        key: None,
        exports: exports.collect(),
        unit: unit.unwrap_or_else(|| "稿".into()),
        drafts,
    }
}

/// 是不是从这份稿导出来的：在同一个文件夹或者它下面一层，名字以稿名开头，后面不再接着别的字。
fn exported(path: &str, folder: &str, names: &[&str]) -> bool {
    let inside = match folder {
        "" => Some(path),
        _ => path
            .strip_prefix(folder)
            .and_then(|rest| rest.strip_prefix('/')),
    };
    let Some(inside) = inside.filter(|inside| inside.matches('/').count() <= 1) else {
        return false;
    };
    let file = inside.rsplit('/').next().unwrap_or(inside);
    let stem = file.strip_suffix(extension(file)).unwrap_or(file);
    names.iter().any(|name| {
        let rest = stem.strip_prefix(name).filter(|_| !name.trim().is_empty());
        rest.is_some_and(|rest| !rest.starts_with(char::is_alphanumeric))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exports_share_the_name_and_the_folder() {
        let names = ["包装 v3", "包装"];
        assert!(exported("企划/包装-正面.png", "企划", &names));
        assert!(exported("企划/导出/包装@2x.png", "企划", &names));
        assert!(exported("包装.png", "", &names));
        assert!(!exported("企划/包装纸.png", "企划", &names), "另一个词");
        assert!(!exported("别处/包装.png", "企划", &names));
        assert!(!exported("企划/a/b/包装.png", "企划", &names));
        assert!(!exported("企划/封面.png", "企划", &["", "包装"]));
    }
}
