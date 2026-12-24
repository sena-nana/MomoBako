//! 插件在素材信息里加的几块（`inspector`）：文件详情和预览页右列各画一份，用同一套投影和视图。

use std::sync::Arc;

use nana_ui::runtime::view::{AnyView, IntoView, Signal, each};
use serde_json::Value;

use super::{LoadedUi, Notice, Target, panel};
use crate::shell::ShellViewModel;
use crate::shell::files::FileRow;

/// 插件加的一块。
#[derive(Clone, Debug)]
pub(in crate::shell) struct PluginBlock {
    ui: Arc<LoadedUi>,
    data: Arc<Value>,
    asset_id: Option<String>,
    notice: Option<Notice>,
}

impl PluginBlock {
    /// 换了插件或模板内容以后是另一块。能交互的界面换了素材也重建，本地状态不带到下一个素材。
    fn key(&self) -> (u64, Option<String>) {
        let asset_id = self.asset_id.clone().filter(|_| self.ui.interactive());
        (self.ui.stamp, asset_id)
    }

    /// 事件和说明认的就是这个目标。
    pub(in crate::shell) fn target(&self) -> Target {
        Target::block(self.ui.stamp, self.asset_id.clone())
    }
}

impl PartialEq for PluginBlock {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.ui, &other.ui)
            && self.asset_id == other.asset_id
            && self.notice == other.notice
            && self.data == other.data
    }
}

/// 这种素材的插件声明的几块，数据叠上已经读回的详情。
pub(in crate::shell) fn plugin_blocks_for(
    model: &ShellViewModel,
    row: &FileRow,
) -> Vec<PluginBlock> {
    let uis = &model.admin.plugin_uis;
    let overlay = model.files.detail_metadata(row.asset_id.as_deref());
    uis.inspectors(row.asset_kind.as_deref())
        .iter()
        .map(|ui| {
            let target = Target::block(ui.stamp, row.asset_id.clone());
            PluginBlock {
                ui: ui.clone(),
                data: uis.asset(ui, row, overlay),
                asset_id: row.asset_id.clone(),
                notice: model.plugin_ui.notice(&target).cloned(),
            }
        })
        .collect()
}

fn find<'a>(blocks: &'a [PluginBlock], key: &(u64, Option<String>)) -> Option<&'a PluginBlock> {
    blocks.iter().find(|block| block.key() == *key)
}

/// 一列插件信息块。没有时不占位。`key` 是这一列的键，两处各不相同。
pub(in crate::shell) fn plugin_block_list(
    blocks: Signal<Vec<PluginBlock>>,
    key: &'static str,
) -> AnyView {
    each(blocks, PluginBlock::key, move |block: PluginBlock| {
        let identity = block.key();
        let first = block.data.clone();
        let shown = identity.clone();
        let data = move || {
            blocks
                .with(|blocks| find(blocks, &shown).map(|block| block.data.clone()))
                .unwrap_or_else(|| first.clone())
        };
        let notice = move || {
            blocks.with(|blocks| find(blocks, &identity).and_then(|block| block.notice.clone()))
        };
        panel(
            &block.ui,
            block.asset_id.clone(),
            data,
            notice,
            format!("{key}-{}", block.ui.id),
        )
        .unwrap_or_else(|| ().into_any())
    })
    .visible(move || blocks.with(|blocks| !blocks.is_empty()))
    .key(format!("{key}s"))
    .into_any()
}
