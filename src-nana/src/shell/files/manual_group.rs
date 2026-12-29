//! 多选「合成一组」：把选中的文件手动归成一组，不限类型；整组选中时能拆开和改名，只选了一部分时能拿出来。
//!
//! 组写在元数据 `manualGroup`（`{ id, title }`）里，走批量编辑，所以能整批撤销。哪些文件同组由后端算好放在
//! `assetGroup` 里，写完重读目录就折成一张卡片。

use serde_json::Value;

use super::batch::BatchChange;
use super::{FileContext, FileRow, FilesState};
use crate::shell::ShellViewModel;

/// 手动组所在的元数据字段。
const FIELD: &str = "manualGroup";

/// 现在选中的这些能怎么改组。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::shell) enum GroupOffer {
    /// 合成新的一组。
    Combine,
    /// 选中的正是一整个手动组：拆开。
    Apart,
    /// 选中的是手动组里的一部分：拿出来。
    Leave,
}

/// 改组名的草稿：哪一组，写成了什么。
pub(in crate::shell) type TitleDraft = Option<(String, String)>;

/// 这一行所在手动组的编号；不在手动组里，或者离开过时没有。没读到内容的行照清单里的组认。
fn group_id(row: &FileRow) -> Option<String> {
    let Some(written) = row.metadata.get(FIELD) else {
        let key = &row.asset_group.as_ref()?.key;
        let (kind, id) = serde_json::from_str::<(String, String)>(key).ok()?;
        return (kind == "manual").then_some(id);
    };
    written.get("id")?.as_str().map(str::to_string)
}

/// 这一行所在手动组的名字。
fn group_name(row: &FileRow) -> Option<&str> {
    let written = row.metadata.get(FIELD).and_then(|group| group.get("title"));
    let listed = row.asset_group.as_ref();
    let listed = listed.filter(|group| is_manual_key(&group.key));
    written
        .and_then(Value::as_str)
        .or(listed.map(|group| group.title.as_str()))
}

impl FilesState {
    /// 选中的这些能怎么改组；正好是一整组专辑、系列时没有，只有一个文件时只能从手动组里拿出来。
    pub(in crate::shell) fn group_offer(&self, ctx: &FileContext) -> Option<GroupOffer> {
        // 分类视图的行来自仓库摘要，看不出现在在哪一组，合成会盖掉已有的组。
        if ctx.category_virtual {
            return None;
        }
        let rows = self.batch_rows(ctx);
        let first = *rows.first()?;
        if let Some(id) = group_id(first)
            && rows.iter().all(|row| group_id(row).as_ref() == Some(&id))
        {
            let whole = first
                .asset_group
                .as_ref()
                .is_some_and(|group| rows.len() >= group.count);
            return Some(if whole {
                GroupOffer::Apart
            } else {
                GroupOffer::Leave
            });
        }
        if rows.len() < 2 {
            return None;
        }
        let key = |row: &FileRow| row.asset_group.as_ref().map(|group| group.key.clone());
        let declared = first.asset_group.as_ref().is_some_and(|group| {
            rows.len() >= group.count && rows.iter().all(|row| key(row) == key(first))
        });
        (!declared).then_some(GroupOffer::Combine)
    }

    /// 选中的正是一整个手动组时，它的编号、现在的名字和正在改的名字。
    pub(in crate::shell) fn group_title(&self, ctx: &FileContext) -> Option<(String, String)> {
        if self.group_offer(ctx)? != GroupOffer::Apart {
            return None;
        }
        let row = *self.batch_rows(ctx).first()?;
        let title = row.asset_group.as_ref()?.title.clone();
        Some((group_id(row)?, title))
    }

    /// 换资源库时等着的改组不再写，记下丢了哪一个。
    pub(super) fn drop_waiting_group(&mut self) {
        if let Some(change) = self.batch.group_waiting.take() {
            eprintln!("Nana 换了资源库，等着写的改组没有写：{change:?}");
        }
    }

    /// 点了那一行动作要写什么。
    fn group_change(&self, ctx: &FileContext) -> Option<BatchChange> {
        let rows = self.batch_rows(ctx);
        let (id, title) = match self.group_offer(ctx)? {
            GroupOffer::Combine => (None, Some(suggested_title(&rows))),
            GroupOffer::Apart => (group_id(rows[0]), None),
            GroupOffer::Leave => (None, None),
        };
        Some(BatchChange::Group { id, title })
    }
}

/// 新组叫什么：选中的里已经有手动组时沿用人数最多的那一组，没有时取文件名开头相同的部分，
/// 再没有就用第一个文件的名字。
fn suggested_title(rows: &[&FileRow]) -> String {
    let mut known: Vec<(&str, usize)> = Vec::new();
    for row in rows {
        let Some(title) = group_name(row).filter(|title| !title.trim().is_empty()) else {
            continue;
        };
        match known.iter_mut().find(|(name, _)| *name == title) {
            Some((_, count)) => *count += 1,
            None => known.push((title, 1)),
        }
    }
    let largest = known
        .iter()
        .rev()
        .max_by_key(|(_, count)| *count)
        .map(|(title, _)| title.to_string());
    if let Some(title) = largest {
        return title;
    }
    let names = rows
        .iter()
        .map(|row| row.display_title())
        .collect::<Vec<_>>();
    shared_name(&names.iter().map(String::as_str).collect::<Vec<_>>())
}

/// 几个名字开头相同的部分，太短就用第一个名字。
pub(in crate::shell) fn shared_name(names: &[&str]) -> String {
    let Some(first) = names.first() else {
        return String::new();
    };
    let shared = names[1..].iter().fold(*first, |shared, name| {
        let end = shared
            .char_indices()
            .zip(name.chars())
            .find(|((_, left), right)| left != right)
            .map_or(shared.len().min(name.len()), |((at, _), _)| at);
        &shared[..end]
    });
    // 「雨夜 01」「雨夜 02」取「雨夜」：编号和连接符不要。
    let shared = shared
        .trim_end_matches(|letter: char| !letter.is_alphabetic())
        .trim();
    if shared.chars().count() >= 2 {
        shared.to_string()
    } else {
        first.to_string()
    }
}

/// 合成、拆开或拿出来，按现在选中的算。拆开以后没有名字可改，草稿丢掉。
pub(super) fn toggle(model: &mut ShellViewModel) {
    let ctx = FileContext::from_model(model);
    let Some(change) = model.files.group_change(&ctx) else {
        eprintln!("Nana 选中的文件现在不能合成一组");
        return;
    };
    model.files.batch.group_draft = None;
    write(model, &ctx, change);
}

/// 写出去；上一次还没写完时，给整组的改动先等着，由 [`write_waiting`] 接着写。
fn write(model: &mut ShellViewModel, ctx: &FileContext, change: BatchChange) {
    let whole = matches!(&change, BatchChange::Group { id: Some(_), .. });
    if whole && model.files.batch.busy {
        // 回车以后离开输入框会再来一次，和正在写的一样就不用等。
        if model.files.batch.pending.as_ref() != Some(&change) {
            model.files.batch.group_waiting = Some(change);
        }
        return;
    }
    // 只拿出一个时，说明和撤销跟着这个文件，写在它的详情里。
    let rows = model.files.batch_rows(ctx);
    let single = match rows.as_slice() {
        [row] if !whole => row.asset_id.clone(),
        _ => None,
    };
    model.files.apply_batch(ctx, change, single);
}

/// 上一次写完了，接着写等着的那次改组。
pub(super) fn write_waiting(model: &mut ShellViewModel, ctx: &FileContext) {
    if !model.files.batch.busy
        && let Some(change) = model.files.batch.group_waiting.take()
    {
        write(model, ctx, change);
    }
}

/// 把草稿里的名字写给整组；空着或没改时丢掉草稿。草稿记着是哪一组，选中的已经换掉也写给它。
/// 写成以前草稿留着，标题不会闪回旧名字。
pub(super) fn rename(model: &mut ShellViewModel) {
    let ctx = FileContext::from_model(model);
    let Some((id, title)) = model.files.batch.group_draft.clone() else {
        return;
    };
    let title = title.trim().to_string();
    let same = model
        .files
        .listed_rows(&ctx)
        .iter()
        .find(|row| group_id(row).as_ref() == Some(&id))
        .and_then(|row| group_name(row))
        .is_some_and(|now| now == title);
    if title.is_empty() || same {
        model.files.batch.group_draft = None;
        return;
    }
    let change = BatchChange::Group {
        id: Some(id),
        title: Some(title),
    };
    write(model, &ctx, change);
}

/// 改名写成了：行上当场换成新名字，不等目录重读。
pub(super) fn retitle(row: &mut FileRow, title: &str) {
    if let Some(group) = row.metadata.get_mut(FIELD).and_then(Value::as_object_mut) {
        group.insert("title".into(), title.into());
    }
    if let Some(group) = &mut row.asset_group {
        group.title = title.to_string();
    }
}

/// 这个组的键是手动组的，不是专辑、系列。
pub(in crate::shell) fn is_manual_key(key: &str) -> bool {
    key.starts_with(r#"["manual",""#)
}

/// 组改完以后的说明。`changed` 是改了几个，`sent` 是交出去的里改成了几个：多出来的是原来的组只剩一个文件，
/// 后端让它也离开了。
pub(super) fn done_note(
    id: Option<&str>,
    title: Option<&str>,
    changed: usize,
    sent: usize,
) -> String {
    let scattered = if id.is_none() && changed > sent {
        "，只剩一个文件的组也散了"
    } else {
        ""
    };
    match (id, title) {
        (None, Some(title)) => format!("{sent} 个文件合成了「{title}」{scattered}"),
        (Some(_), Some(title)) => format!("组名改成了「{title}」"),
        (Some(_), None) => format!("已拆开，{changed} 个文件各自单独显示"),
        (None, None) => format!("{sent} 个文件离开了这一组{scattered}"),
    }
}

#[cfg(test)]
#[path = "manual_group_tests.rs"]
mod tests;
