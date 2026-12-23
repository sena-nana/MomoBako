//! 元数据的修改历史：撤销、重做、列出最近的修订，以及恢复到其中一次。

use super::super::field_labels::field_label;
use super::super::files::local_time;
use super::*;

/// 历史里走哪一步。
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum HistoryStep {
    Undo,
    Redo,
    /// 恢复到这一次修订之后的样子。
    Restore(String),
}

impl HistoryStep {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Undo => "撤销元数据",
            Self::Redo => "重做元数据",
            Self::Restore(_) => "恢复元数据",
        }
    }
}

/// 修改历史里的一行。
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(in crate::shell) struct RevisionRow {
    pub(in crate::shell) id: String,
    pub(in crate::shell) when: String,
    /// 做了什么，和动了哪些字段。
    pub(in crate::shell) what: String,
    /// 素材现在就是这次之后的样子，不用恢复。
    pub(in crate::shell) current: bool,
}

/// 跟着读回的素材详情走的历史。
#[derive(Clone, Debug, Default)]
pub(in crate::shell) struct History {
    can_undo: bool,
    can_redo: bool,
    pub(in crate::shell) rows: Vec<RevisionRow>,
    /// 列表展开着没有。换素材时保留。
    pub(in crate::shell) open: bool,
}

impl History {
    /// 记下读回的详情里的历史。
    pub(super) fn note(&mut self, detail: &AssetDetail) {
        self.can_undo = detail.can_undo;
        self.can_redo = detail.can_redo;
        let latest = detail.revisions.first().map(|revision| &revision.after);
        self.rows = detail
            .revisions
            .iter()
            .map(|revision| RevisionRow {
                id: revision.revision_id.clone(),
                when: local_time::format_or(&revision.timestamp, "时间未知"),
                what: summary(revision),
                current: Some(&revision.after) == latest,
            })
            .collect();
    }

    /// 换素材：上一个素材的历史不留，展开与否留着。
    pub(super) fn clear(&mut self) {
        *self = Self {
            open: self.open,
            ..Self::default()
        };
    }
}

/// 「修改 评分、标签」。最多写三个字段，再多写总数。
fn summary(revision: &crate::backend::services::repository::RevisionEntry) -> String {
    let verb = match revision.operation.as_str() {
        "metadata.seeded" => return "入库".into(),
        "metadata.restored" => "恢复",
        "revision.undo" => "撤销",
        "revision.redo" => "重做",
        _ => "修改",
    };
    let empty = serde_json::Map::new();
    let before = revision.before.as_object().unwrap_or(&empty);
    let after = revision.after.as_object().unwrap_or(&empty);
    let mut fields = Vec::new();
    for key in before.keys().chain(after.keys()) {
        let label = field_label(key);
        if before.get(key) != after.get(key) && !fields.contains(&label) {
            fields.push(label);
        }
    }
    match fields.len() {
        0 => verb.to_string(),
        1..=3 => format!("{verb} {}", fields.join("、")),
        count => format!("{verb} {}等 {count} 项", fields[..3].join("、")),
    }
}

impl InspectState {
    /// 现在能撤销：历史里有上一步，编辑器里没有还没存的改动，也没有保存在途。
    pub(crate) fn can_undo(&self) -> bool {
        self.history.can_undo && self.history_free()
    }

    /// 现在能重做，条件同 [`Self::can_undo`]。
    pub(crate) fn can_redo(&self) -> bool {
        self.history.can_redo && self.history_free()
    }

    /// 编辑器闲着，可以走历史。恢复到某次修订也看它。
    pub(in crate::shell) fn history_free(&self) -> bool {
        self.can_edit() && !self.dirty() && self.conflict.is_empty()
    }

    /// 在历史里走一步。和保存占同一个在途位置：结果按保存结果处理，期间写进草稿的改动留着接着存。
    pub(super) fn step_history(&mut self, step: HistoryStep) {
        let allowed = match &step {
            HistoryStep::Undo => self.can_undo(),
            HistoryStep::Redo => self.can_redo(),
            HistoryStep::Restore(id) => {
                self.history_free()
                    && self
                        .history
                        .rows
                        .iter()
                        .any(|row| row.id == *id && !row.current)
            }
        };
        let (Some(repo_id), Some(asset_id), true) =
            (self.repo_id.clone(), self.asset_id.clone(), allowed)
        else {
            eprintln!("Nana 当前素材不能{}", step.label());
            return;
        };
        self.saving = true;
        self.error.clear();
        self.in_flight = Some(SaveInFlight {
            asset_id: asset_id.clone(),
            sent: self.draft.clone(),
            // 退回去的那一步改没改标签事先不知道，按改了算，摘要跟着重读。
            tags_written: true,
        });
        self.effects.push(InspectEffect::StepHistory {
            repo_id,
            asset_id,
            step,
        });
    }
}
