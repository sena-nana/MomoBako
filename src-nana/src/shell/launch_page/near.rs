//! 和这一件放在一起的：同组的别的版本、截图和文档各是哪个素材，整个文件夹有多大。
//!
//! 哪些算同一组由资源库类型的清单声明，这里只照组里写好的标题和备注排。

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use super::readme::{self, Part};
use super::{LaunchState, Reading, extension};
use crate::shell::ShellViewModel;
use crate::shell::beside::{self, Beside};
use crate::shell::files::local_time;
use crate::shell::group_list;
use crate::shell::inspect_view::list_fact_row;

/// 用户自己写的备注，排在插件写的后面、颜色浅一点。
const COMMENT: &str = "comment";

/// 同组的一个。
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Version {
    pub path: String,
    pub title: String,
    /// 「Windows，64 位，NSIS 安装包」。
    pub note: String,
    pub comment: String,
    pub bytes: u64,
    /// 修改时间，「10 月 3 日」。
    pub day: String,
    pub current: bool,
}

/// 放在一起的。
#[derive(Clone, Debug, Default)]
pub(super) struct Near {
    /// 照哪一次读到的同组成员、哪一份摘要算的，打开和说明读好了没有。
    key: Option<(u64, u64, bool, bool)>,
    /// 新的在前。只有一个时是空的。
    pub versions: Vec<Version>,
    /// 这一页提到的文件各是哪个素材。
    pub assets: BTreeMap<String, String>,
    /// 这个文件或者整个文件夹多大。
    pub bytes: u64,
    /// 整个文件夹里有多少个文件；单个文件没有。
    pub files: Option<usize>,
}

/// 同组成员、资源库摘要、打开的结果或者说明变了才重算，算完替截图和图标要缩略图。
pub(super) fn settle(model: &mut ShellViewModel) {
    let state = &model.launch;
    let key = (
        model.group_list.revision(),
        model.library.revision(),
        state.work().is_some(),
        state.reading.is_some(),
    );
    if state.near.key == Some(key) {
        return;
    }
    let near = Near {
        key: Some(key),
        ..gather(model)
    };
    let pictures = state.work().map(|work| work.info.pictures.clone());
    let files = pictures
        .into_iter()
        .flatten()
        .chain([state.path.clone()])
        .map(|path| Beside {
            asset_id: near.assets.get(&path).cloned(),
            cover: None,
            path,
        })
        .collect::<Vec<_>>();
    let repo_id = state.repo_id.clone();
    model.launch.near = near;
    beside::want(model, &repo_id, &files);
}

fn gather(model: &ShellViewModel) -> Near {
    let state = &model.launch;
    let row = list_fact_row(model, &state.path);
    let mut near = Near {
        bytes: row.map_or(0, |row| row.size_bytes.max(0) as u64),
        files: row.and_then(|row| Some(row.work_folder.as_ref()?.file_count)),
        versions: versions(model),
        ..Near::default()
    };
    let mut wanted = BTreeSet::from([state.path.clone()]);
    if let Some(work) = state.work() {
        let info = &work.info;
        wanted.extend(info.documents.iter().map(|one| one.path.clone()));
        wanted.extend(info.pictures.iter().cloned());
        wanted.extend(info.readme.iter().map(|readme| readme.path.clone()));
    }
    let pictures = state.reading.iter().flat_map(Reading::pictures);
    wanted.extend(pictures.map(str::to_string));
    wanted.extend(linked(state));
    for asset in model.library.assets_of(&state.repo_id) {
        if wanted.contains(&asset.path) {
            near.assets
                .insert(asset.path.clone(), asset.asset_id.clone());
        }
        // 从播放集或别处打开时不在列表里，大小照摘要写。
        if asset.path == state.path && row.is_none() {
            near.bytes = asset.size_bytes.max(0) as u64;
            near.files = asset.work_folder.as_ref().map(|folder| folder.file_count);
        }
    }
    near
}

/// 说明里链接到的、放在一起的文件。
fn linked(state: &LaunchState) -> Vec<String> {
    let base = state.work().and_then(|work| work.info.readme.as_ref());
    let (Some(reading), Some(base)) = (state.reading.as_ref(), base) else {
        return Vec::new();
    };
    let spans = reading.parts.iter().flat_map(|part| match part {
        Part::Text(spans) | Part::Item(_, spans) | Part::Quote(spans) => spans.as_slice(),
        _ => &[],
    });
    spans
        .filter_map(|span| readme::beside(&base.path, span.link.as_deref()?))
        .collect()
}

/// 同组的各个，新的在前。标题一样的（同一版给不同系统的）照组里的次序放在一起。
fn versions(model: &ShellViewModel) -> Vec<Version> {
    let (_, _, members) = group_list::members_around(model, &model.launch.path);
    if members.len() < 2 {
        return Vec::new();
    }
    let now = model.continues.now();
    let text = |value: &Value| value.as_str().unwrap_or_default().trim().to_string();
    let mut runs: Vec<Vec<Version>> = Vec::new();
    for member in members {
        let (comment, note): (Vec<_>, Vec<_>) =
            member.note.iter().partition(|(key, _)| key == COMMENT);
        let note = note.iter().map(|(_, value)| text(value));
        let note = note.filter(|text| !text.is_empty()).collect::<Vec<_>>();
        let comment = comment.first().map(|(_, value)| text(value));
        let comment = comment.unwrap_or_default();
        let version = Version {
            title: match member.title.trim() {
                "" => file_stem(&member.path).to_string(),
                title => title.to_string(),
            },
            note: match note.is_empty() {
                true => extension(&member.path).to_uppercase(),
                false => note.join("，"),
            },
            comment: comment.lines().next().unwrap_or_default().to_string(),
            bytes: member.size_bytes,
            day: local_time::format_recent(&member.modified_at, now).unwrap_or_default(),
            current: member.path == model.launch.path,
            path: member.path,
        };
        match runs.last_mut() {
            Some(run) if run[0].title == version.title => run.push(version),
            _ => runs.push(vec![version]),
        }
    }
    runs.into_iter().rev().flatten().collect()
}

fn file_stem(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.rsplit_once('.').map_or(name, |(stem, _)| stem)
}
