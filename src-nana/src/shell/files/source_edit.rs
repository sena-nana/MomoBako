//! 一次改好选中几项的来源网址：把网址里的一段换成另一段，都写成一个，或者都去掉。动手以前先看会改成什么样。
//!
//! 打到一半的按「哪个资源库的哪几项」分开记着（[`SourceEdits::edits`]）：点了别处、换了选择或资源库再回来都还在，
//! 只有取消和改完了才清掉。写的永远是现在选中的那几项，和打开时的选择对不上时这一栏根本不显示。
//! 写入走批量编辑（[`BatchChange::Link`]），结果和「撤销」也写在那里。

use crate::backend::services::repository::{
    LinkChange, LinkChangePreview, LinkChangePreviewRequest,
};

use super::super::ShellViewModel;
use super::batch::{self, BatchChange};
use super::{FileContext, FilesEffect};

/// 怎么改。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SourceHow {
    /// 网址里的一段换成另一段。
    #[default]
    Replace,
    /// 都写成一个网址。
    Set,
    Clear,
}

/// 三个能打字的地方。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceField {
    From,
    To,
    Address,
}

#[derive(Clone, Debug)]
pub enum SourceEditMessage {
    /// 给选中的几项打开。
    Open,
    /// 下面几条的头一个数是哪一次编辑：换了选择以后才到的字，仍记给它自己。
    Type(u64, SourceField, String),
    SetHow(u64, SourceHow),
    /// 没有来源的也写上。
    SetMissing(u64, bool),
    Previewed {
        ask: u64,
        result: Result<LinkChangePreview, String>,
    },
    Confirm(u64),
    Cancel(u64),
}

/// 一次编辑，属于打开时选中的那几项。
#[derive(Clone, Debug)]
pub(in crate::shell) struct SourceEdit {
    pub id: u64,
    repo_id: String,
    selection: Vec<String>,
    asset_ids: Vec<String>,
    pub how: SourceHow,
    pub from: String,
    pub to: String,
    pub address: String,
    pub add_missing: bool,
    /// 照现在写的会改成什么样；改了字还没算好时是上一次的。
    pub preview: Option<LinkChangePreview>,
    pub error: String,
    /// 正在算的那一次；算着的时候又改了字，算完再算一次。
    asking: Option<u64>,
    stale: bool,
}

impl SourceEdit {
    /// 现在写的是什么改法；还没写够时没有。
    fn change(&self) -> Option<LinkChange> {
        match self.how {
            SourceHow::Replace => (!self.from.trim().is_empty()).then(|| LinkChange::Replace {
                from: self.from.trim().into(),
                to: self.to.trim().into(),
            }),
            SourceHow::Set => (!self.address.trim().is_empty()).then(|| LinkChange::Set {
                address: self.address.trim().into(),
                add_missing: self.add_missing,
            }),
            SourceHow::Clear => Some(LinkChange::Clear),
        }
    }

    /// 眼前的预览就是照现在写的算的。
    pub fn settled(&self) -> bool {
        self.asking.is_none() && !self.stale && self.change().is_some()
    }

    /// 会改几项。
    pub fn changed(&self) -> usize {
        self.preview.as_ref().map_or(0, |preview| preview.changed)
    }
}

#[derive(Clone, Debug, Default)]
pub(in crate::shell) struct SourceEdits {
    edits: Vec<SourceEdit>,
    ids: u64,
    /// 正在写的是哪个资源库的哪一次编辑、照什么写的。
    sending: Option<(String, u64, LinkChange)>,
}

impl SourceEdits {
    fn edit(&mut self, id: u64) -> Option<&mut SourceEdit> {
        let found = self.edits.iter_mut().find(|edit| edit.id == id);
        if found.is_none() {
            eprintln!("Nana 改来源的这一栏已经关了：第 {id} 次");
        }
        found
    }

    /// 最近一次编号，场景和测试按它交回预览。
    #[cfg(any(test, feature = "acceptance"))]
    pub(in crate::shell) fn last_id(&self) -> u64 {
        self.ids
    }
}

/// 给现在选中的这几项开着的那一栏。
pub(in crate::shell) fn current(model: &ShellViewModel) -> Option<&SourceEdit> {
    let repo_id = model.workspace.active_repo_id.as_deref()?;
    let selected = model.files.selected_paths();
    let mut edits = model.source_edits.edits.iter();
    edits.find(|edit| edit.repo_id == repo_id && edit.selection == selected)
}

/// 「改来源网址」现在能不能点；`None` 时不列。
pub(in crate::shell) fn offered(model: &ShellViewModel, ctx: &FileContext) -> Option<bool> {
    let any = model.files.selected_paths().len() > 1 && !model.files.batch_rows(ctx).is_empty();
    any.then(|| !model.files.batch_busy())
}

pub(super) fn reduce(model: &mut ShellViewModel, message: SourceEditMessage) {
    match message {
        SourceEditMessage::Open => open(model),
        SourceEditMessage::Type(id, field, text) => {
            if let Some(edit) = model.source_edits.edit(id) {
                match field {
                    SourceField::From => edit.from = text,
                    SourceField::To => edit.to = text,
                    SourceField::Address => edit.address = text,
                }
            }
            preview(model, id);
        }
        SourceEditMessage::SetHow(id, how) => {
            if let Some(edit) = model.source_edits.edit(id) {
                edit.how = how;
            }
            preview(model, id);
        }
        SourceEditMessage::SetMissing(id, add) => {
            if let Some(edit) = model.source_edits.edit(id) {
                edit.add_missing = add;
            }
            preview(model, id);
        }
        SourceEditMessage::Previewed { ask, result } => previewed(model, ask, result),
        SourceEditMessage::Confirm(id) => confirm(model, id),
        SourceEditMessage::Cancel(id) => model.source_edits.edits.retain(|edit| edit.id != id),
    }
}

fn open(model: &mut ShellViewModel) {
    let ctx = FileContext::from_model(model);
    let Some(repo_id) = ctx
        .repo_id
        .clone()
        .filter(|_| offered(model, &ctx) == Some(true))
    else {
        eprintln!("Nana 选中的现在不能改来源");
        return;
    };
    if current(model).is_some() {
        return;
    }
    let rows = model.files.batch_rows(&ctx).into_iter();
    let asset_ids = rows.filter_map(|row| row.asset_id.clone()).collect();
    let selection = model.files.selected_paths().to_vec();
    let state = &mut model.source_edits;
    state.ids += 1;
    state.edits.push(SourceEdit {
        id: state.ids,
        repo_id,
        selection,
        asset_ids,
        how: SourceHow::default(),
        from: String::new(),
        to: String::new(),
        address: String::new(),
        add_missing: false,
        preview: None,
        error: String::new(),
        asking: None,
        stale: false,
    });
}

/// 照现在写的再算一次。同一栏一次只问一回，算着的时候改了字就等它回来再问。
fn preview(model: &mut ShellViewModel, id: u64) {
    let state = &mut model.source_edits;
    state.ids += 1;
    let ask = state.ids;
    let Some(edit) = state.edit(id) else {
        return;
    };
    edit.stale = edit.asking.is_some();
    if edit.stale {
        return;
    }
    let Some(link) = edit.change() else {
        edit.preview = None;
        edit.error.clear();
        return;
    };
    edit.asking = Some(ask);
    let request = LinkChangePreviewRequest {
        repo_id: edit.repo_id.clone(),
        asset_ids: edit.asset_ids.clone(),
        link,
    };
    let effect = FilesEffect::PreviewSource { request, ask };
    model.files.effects.push(effect);
}

fn previewed(model: &mut ShellViewModel, ask: u64, result: Result<LinkChangePreview, String>) {
    let mut edits = model.source_edits.edits.iter_mut();
    let Some(edit) = edits.find(|edit| edit.asking == Some(ask)) else {
        eprintln!("Nana 丢掉过期的来源预览：第 {ask} 次");
        return;
    };
    edit.asking = None;
    if edit.stale {
        let id = edit.id;
        return preview(model, id);
    }
    match result {
        Ok(preview) => {
            edit.preview = Some(preview);
            edit.error.clear();
        }
        Err(error) => {
            eprintln!("Nana 算不出来源会改成什么样：{error}");
            edit.preview = None;
            edit.error = error;
        }
    }
}

fn confirm(model: &mut ShellViewModel, id: u64) {
    let ready = current(model).filter(|edit| edit.id == id && edit.settled() && edit.changed() > 0);
    let change = ready.and_then(|edit| Some((edit.repo_id.clone(), edit.change()?)));
    let Some((repo_id, link)) = change.filter(|_| !model.files.batch_busy()) else {
        eprintln!("Nana 现在不能改来源：第 {id} 次");
        return;
    };
    model.source_edits.sending = Some((repo_id, id, link.clone()));
    let ctx = FileContext::from_model(model);
    batch::write_batch(model, &ctx, BatchChange::Link(link), None);
}

/// 批量编辑的结果回来了。写进去了这一栏就收起；写的工夫里又改了字的留着，照新的再算。没写成的留着字，原因写在里面。
pub(super) fn finished(model: &mut ShellViewModel, repo_id: &str, error: Option<&str>) {
    let sent = &mut model.source_edits.sending;
    let Some((_, id, link)) = sent.take_if(|(of, ..)| of == repo_id) else {
        return;
    };
    match error {
        None => {
            let same = |edit: &SourceEdit| edit.change().as_ref() == Some(&link);
            let edits = &mut model.source_edits.edits;
            edits.retain(|edit| edit.id != id || !same(edit));
            if edits.iter().any(|edit| edit.id == id) {
                preview(model, id);
            }
        }
        Some(error) => {
            if let Some(edit) = model.source_edits.edit(id) {
                edit.error = error.to_string();
            }
        }
    }
}

#[cfg(test)]
mod tests;
