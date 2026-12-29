//! 选中的里面还没读到内容的那些（见 `shell/files/content.rs`）。
//!
//! 全选十万件时不等内容一批批读完：导出估大小要的像素宽高请后端按编号合起来数；在线条目要的下载办法在交给后端以前
//! 分批读内容现算，在任务线程上做。

use std::collections::{HashMap, HashSet};

use super::super::ShellViewModel;
use super::super::collections;
use super::super::entry_actions::SourceContext;
use super::super::files::{FileContext, FileRow};
use super::export_view::chosen_format;
use super::picks::download_of;
use super::{Pick, Scope, TakeEffect, export};
use crate::backend::services::repository::{
    GroupsSummary, GroupsSummaryRequest, PluginManifest, TakeRequest,
};

/// 一次读多少件的内容。
const BATCH: usize = 500;

/// 数大小没数成时再数几次。
const RETRIES: usize = 2;

/// 交出去以前要现算下载办法的在线条目。
#[derive(Clone, Debug)]
pub(crate) struct OnlineLookup {
    pub(crate) folder: String,
    pub(crate) collection: Option<String>,
    asset_ids: HashSet<String>,
    plugins: Vec<PluginManifest>,
    context: SourceContext,
}

/// 插件清单不能比，同一份请求里也不会不一样。
impl PartialEq for OnlineLookup {
    fn eq(&self, other: &Self) -> bool {
        (
            &self.folder,
            &self.collection,
            &self.asset_ids,
            &self.context,
        ) == (
            &other.folder,
            &other.collection,
            &other.asset_ids,
            &other.context,
        )
    }
}

impl OnlineLookup {
    /// 没有这样的条目时没有。
    pub(super) fn of(model: &ShellViewModel, picks: &[Pick]) -> Option<Self> {
        let unread = picks.iter().filter(|pick| pick.unread && pick.online);
        let asset_ids = unread
            .filter_map(|pick| pick.asset_id.clone())
            .collect::<HashSet<_>>();
        (!asset_ids.is_empty()).then(|| Self {
            folder: model.files.found_folder().to_string(),
            collection: collections::shown(model).map(str::to_string),
            asset_ids,
            plugins: model.admin.plugins.clone(),
            context: SourceContext::of(model),
        })
    }

    /// 读内容，给请求补上下载办法。读不到的照样交给后端，由它逐个说明为什么取不到。`stopped` 说已经取消时
    /// 不再读后面的。
    pub(crate) fn fill(
        &self,
        request: &mut TakeRequest,
        stopped: impl Fn() -> bool,
        load: impl Fn(Vec<String>) -> Result<Vec<FileRow>, String>,
    ) {
        let mut items = request
            .items
            .iter_mut()
            .filter_map(|item| {
                let id = item.asset_id.clone()?;
                self.asset_ids.contains(&id).then_some((id, item))
            })
            .collect::<HashMap<_, _>>();
        let ids = items.keys().cloned().collect::<Vec<_>>();
        for batch in ids.chunks(BATCH) {
            if stopped() {
                eprintln!("Nana 已经取消，不再读在线条目怎么下载");
                return;
            }
            let rows = match load(batch.to_vec()) {
                Ok(rows) => rows,
                Err(error) => {
                    eprintln!("Nana 读在线条目怎么下载失败：{error}");
                    continue;
                }
            };
            for row in rows {
                let item = row.asset_id.as_ref().and_then(|id| items.get_mut(id));
                if let Some(item) = item {
                    item.download = download_of(&self.plugins, &row, &self.context);
                }
            }
        }
    }
}

/// 后端按编号数出来的，和数的是哪些。
#[derive(Clone, Debug, Default)]
pub(super) struct Counted {
    /// 哪个资源库里的，两个资源库可以有一样的路径。
    repo_id: Option<String>,
    paths: Vec<String>,
    generation: u64,
    summary: Option<GroupsSummary>,
    /// 失败过几次，和是不是等着再数一次。
    failures: usize,
    again: bool,
}

impl Counted {
    /// 选的还是这些时，数出来的是多少。
    pub(super) fn of(&self, paths: &[String]) -> Option<&GroupsSummary> {
        self.summary.as_ref().filter(|_| self.paths == paths)
    }

    /// 数出来的换了没有，记着的说明照它认。
    pub(super) fn stamp(&self) -> (u64, bool) {
        (self.generation, self.summary.is_some())
    }
}

/// 归约收尾：导出那张卡片要估大小、选中的又没读全时，请后端数一次。选的没变不再问。
pub(in crate::shell) fn settle(model: &mut ShellViewModel) {
    let ctx = FileContext::from_model(model);
    let counted = &mut model.take.counted;
    if counted.repo_id != ctx.repo_id {
        *counted = Counted {
            repo_id: ctx.repo_id.clone(),
            generation: counted.generation + 1,
            ..Counted::default()
        };
    }
    if model.files.found_revision(&ctx).is_none() {
        return;
    }
    // 不转格式也不改大小时，加起来就是，用不着宽高。
    let converts = chosen_format(model).id.is_some() || model.settings.export.max_edge.is_some();
    if !converts {
        return;
    }
    let Some(Scope::Paths(paths)) = export::scope(model) else {
        return;
    };
    let counted = &model.take.counted;
    let same = counted.paths == paths;
    let failures = if same { counted.failures } else { 0 };
    if same && !counted.again {
        return;
    }
    let chosen = paths.iter().map(String::as_str).collect::<HashSet<_>>();
    let rows = model.files.listed_rows(&ctx).into_iter();
    let rows = rows
        .filter(|row| chosen.contains(row.path.as_str()))
        .collect::<Vec<_>>();
    if !rows.iter().any(|row| row.blank()) {
        return;
    }
    let Some(repo_id) = ctx.repo_id.clone() else {
        return;
    };
    let request = GroupsSummaryRequest {
        repo_id,
        asset_ids: rows.iter().filter_map(|row| row.asset_id.clone()).collect(),
        folder: model.files.found_folder().to_string(),
        ..GroupsSummaryRequest::default()
    };
    let counted = &mut model.take.counted;
    *counted = Counted {
        repo_id: ctx.repo_id.clone(),
        paths,
        generation: counted.generation + 1,
        summary: None,
        failures,
        again: false,
    };
    let generation = counted.generation;
    model.take.effects.push(TakeEffect::Count {
        generation,
        request,
    });
}

/// 数好了。选的又换了时不要。
pub(super) fn counted(
    model: &mut ShellViewModel,
    generation: u64,
    result: Result<GroupsSummary, String>,
) {
    let counted = &mut model.take.counted;
    if counted.generation != generation {
        return;
    }
    match result {
        Ok(summary) => counted.summary = Some(summary),
        Err(error) => {
            counted.failures += 1;
            counted.again = counted.failures <= RETRIES;
            eprintln!(
                "Nana 第 {} 次数选中的文件失败，先不写大概多大：{error}",
                counted.failures
            );
        }
    }
}
