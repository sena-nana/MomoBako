//! 并排比时的大图。缩略图只有 256px，看不出细处的差别，正在比的那几张另解一份大的。
//!
//! 一张一张地解，解好以前画缩略图。按内容记，换到别的组就丢掉；解不出来的只记日志，接着画缩略图。

use std::collections::HashMap;
use std::sync::Arc;

use super::super::ShellViewModel;
use super::state::Page;
use super::{DuplicateEffect, open};

/// 画面上放大图的最长边，按两倍屏留够。
pub(crate) const LARGE_EDGE: u32 = 960;

/// 解好的、解不出来的，和正在解的那一张。
#[derive(Clone, Debug, Default)]
pub(crate) struct LargePictures {
    /// 按内容记的 data URL，解不出来的是空的。
    pub ready: Arc<HashMap<String, Option<Arc<str>>>>,
    reading: Option<String>,
}

/// 跟上正在比的那一组：丢掉别的组的，还差哪张就解哪张。
pub(super) fn follow(model: &mut ShellViewModel) {
    let repo_id = model.workspace.active_repo_id.clone();
    let shown = open(model) && model.duplicates.page == Page::Near;
    let state = &mut model.duplicates;
    let members = state.comparing().filter(|_| shown);
    let members = members.map(|group| group.members.as_slice());
    let members = members.unwrap_or_default();
    let wanted = members
        .iter()
        .take(super::view::SHOWN)
        .map(|member| (member.content_key.clone(), member.path.clone()))
        .collect::<Vec<_>>();
    let stale = |key: &String| !wanted.iter().any(|(wanted, _)| wanted == key);
    if state.large.ready.keys().any(stale) {
        Arc::make_mut(&mut state.large.ready).retain(|key, _| !stale(key));
    }
    if state.large.reading.is_some() {
        return;
    }
    let next = wanted
        .into_iter()
        .find(|(key, _)| !state.large.ready.contains_key(key));
    if let (Some((content_key, path)), Some(repo_id)) = (next, repo_id) {
        state.large.reading = Some(content_key.clone());
        state.effects.push(DuplicateEffect::Large {
            repo_id,
            path,
            content_key,
        });
    }
}

/// 一张解好了，接着解下一张。
pub(super) fn read(
    model: &mut ShellViewModel,
    content_key: String,
    result: Result<String, String>,
) {
    let large = &mut model.duplicates.large;
    // 换过资源库以后回来的不收。
    if large.reading.as_ref() != Some(&content_key) {
        eprintln!("Nana 丢掉过期的大图：{content_key}");
        return;
    }
    large.reading = None;
    if let Err(error) = &result {
        eprintln!("Nana 解不出并排比的大图，接着用缩略图：{error}");
    }
    let picture = result.ok().map(Arc::from);
    Arc::make_mut(&mut large.ready).insert(content_key, picture);
    follow(model);
}
