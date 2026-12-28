//! 批量重命名：按一个名称模板给选中的文件起新名字，先看结果再提交。
//!
//! 模板里花括号中的部分按文件换掉：`{原名}` 是不带扩展名的旧名字，全是数字的是序号（`{01}` 从 1 起、
//! 补到两位），其余按元数据字段找（`{艺术家}`）。扩展名不变。结果和撤销写在批量编辑面板里，
//! 和标签、评分的批量修改是同一处。

use std::collections::{BTreeMap, BTreeSet, HashMap};

use super::super::ShellViewModel;
use super::super::field_labels::{field_label, field_text, present_value};
use super::super::player::yield_files;
use super::reduce::queue_snapshot_after_file_change;
use super::{FileContext, FileDialog, FileRow, FilesEffect, FilesState, RowContent};
use crate::backend::services::repository::{entry_name_problem, is_forbidden_name_char};

/// 「原名」的写法。
pub(in crate::shell) const NAME_TOKEN: &str = "原名";
/// 点「序号」插入的写法。
pub(in crate::shell) const NUMBER_TOKEN: &str = "01";
/// 对话框里最多列几个字段。
const MAX_FIELDS: usize = 10;
/// 写不进文件名的字段：色板和说明文字。
const HIDDEN_FIELDS: &[&str] = &["色板", "注释", "资源库类型"];

/// 服务报回来的结果：改成了的旧路径和新路径，没改成的原因。
#[derive(Clone, Debug, Default)]
pub struct RenameOutcome {
    /// 整批的操作记录，按它撤销。
    pub operation_id: Option<String>,
    pub renamed: Vec<(String, String)>,
    pub failures: Vec<String>,
}

#[derive(Clone, Debug)]
pub enum RenameMessage {
    SetPattern(String),
    SetFind(String),
    SetReplace(String),
    /// 在模板末尾加一段 `{…}`。
    Insert(String),
    Finished {
        repo_id: String,
        result: Result<RenameOutcome, String>,
    },
}

/// 打开对话框时记下的一个文件。之后列表变了也不影响预览。
#[derive(Clone, Debug, PartialEq)]
struct Source {
    path: String,
    name: String,
    /// 元数据字段，按键和中文名都能找。
    fields: BTreeMap<String, String>,
    /// 内容还没读到，不知道有哪些字段。
    unread: bool,
}

/// 一个文件会改成什么。`problem` 不空时不能提交。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(in crate::shell) struct RenamePreview {
    pub path: String,
    pub name: String,
    pub new_name: String,
    pub problem: Option<String>,
}

/// 批量重命名对话框的状态。
#[derive(Clone, Debug, Default)]
pub struct RenameBatch {
    pub(in crate::shell) pattern: String,
    pub(in crate::shell) find: String,
    pub(in crate::shell) replace: String,
    /// 上一次提交整批没成的原因。
    pub(in crate::shell) error: String,
    sources: Vec<Source>,
    /// 同目录里没有选中的文件，新名字不能和它们一样。
    taken: BTreeSet<String>,
}

impl FilesState {
    /// 多选以后点「重命名」：记下选中的文件，模板从原名开始。
    pub(super) fn open_rename_batch(&mut self, ctx: &FileContext) {
        let sources = self
            .batch_rows(ctx)
            .into_iter()
            // 整个文件夹一次改一个，不和文件一起套模板。
            .filter(|row| row.work_folder.is_none())
            .map(Source::of)
            .collect::<Vec<_>>();
        let taken = self
            .listed_rows(ctx)
            .into_iter()
            .filter(|row| sources.iter().all(|source| source.path != row.path))
            .map(|row| row.path.to_lowercase())
            .collect();
        self.rename_batch = RenameBatch {
            pattern: format!("{{{NAME_TOKEN}}}"),
            sources,
            taken,
            ..RenameBatch::default()
        };
        self.dialog = FileDialog::RenameBatch;
    }

    pub(super) fn submit_rename_batch(&mut self, ctx: &FileContext) -> bool {
        let previews = self.rename_batch.previews();
        if previews.iter().any(|item| item.problem.is_some()) {
            eprintln!("Nana 批量重命名还有名称没解决，不提交");
            return false;
        }
        let items = previews
            .into_iter()
            .filter(|item| item.name != item.new_name)
            .map(|item| (item.path, item.new_name))
            .collect::<Vec<_>>();
        let (Some(repo_id), false, false) = (ctx.repo_id.clone(), self.mutating, items.is_empty())
        else {
            eprintln!("Nana 现在不能批量重命名，或者没有要改的名字");
            return false;
        };
        self.rename_batch.error.clear();
        self.begin(None);
        let expected = self.expected_of(items.iter().map(|(path, _)| path));
        self.effects.push(FilesEffect::RenameBatch {
            repo_id,
            items,
            expected,
        });
        true
    }

    /// 改成了的行当场换上新路径和新名字，选择跟着走，缩略图和元数据都留着。
    pub(in crate::shell) fn move_renamed(&mut self, renamed: &[(String, String)]) {
        let moved = renamed
            .iter()
            .map(|(path, new_path)| (path.as_str(), new_path.as_str()))
            .collect::<HashMap<_, _>>();
        for row in self
            .rows
            .iter_mut()
            .chain(self.virtual_rows.iter_mut())
            .chain(self.category_rows.iter_mut())
        {
            let Some(new_path) = moved.get(row.path.as_str()) else {
                continue;
            };
            row.name = file_name(new_path).to_string();
            for alias in &mut row.alias_paths {
                if *alias == row.path {
                    *alias = new_path.to_string();
                }
            }
            row.path = new_path.to_string();
        }
        for path in self
            .selected
            .iter_mut()
            .chain(self.primary.as_mut())
            .chain(self.anchor.as_mut())
            .chain(self.batch.selection.iter_mut())
        {
            if let Some(new_path) = moved.get(path.as_str()) {
                *path = new_path.to_string();
            }
        }
    }
}

impl Source {
    fn of(row: &FileRow) -> Self {
        let mut fields = BTreeMap::new();
        for (key, value) in row
            .metadata
            .iter()
            .filter(|(_, value)| present_value(value))
        {
            let text = field_text(key, value);
            fields.insert(field_label(key).to_string(), text.clone());
            fields.insert(key.clone(), text);
        }
        Self {
            path: row.path.clone(),
            name: row.name.clone(),
            fields,
            unread: row.content != RowContent::Ready,
        }
    }
}

impl RenameBatch {
    pub(super) fn paths(&self) -> impl Iterator<Item = &str> {
        self.sources.iter().map(|source| source.path.as_str())
    }

    /// 打开对话框时还没读到内容的，读到以后补上字段。
    pub(super) fn refill(&mut self, rows: &[FileRow]) {
        let read = rows
            .iter()
            .map(|row| (row.path.as_str(), row))
            .collect::<HashMap<_, _>>();
        for source in &mut self.sources {
            if let Some(row) = read.get(source.path.as_str()) {
                source.fields = Source::of(row).fields;
                source.unread = false;
            }
        }
    }

    /// 每个选中的文件都填了的字段的中文名，供对话框插入。没有中文名的键和不成一行字的不列。
    pub(in crate::shell) fn shared_fields(&self) -> Vec<String> {
        let Some((first, rest)) = self.sources.split_first() else {
            return Vec::new();
        };
        first
            .fields
            .keys()
            .filter(|key| !key.is_ascii() && !HIDDEN_FIELDS.contains(&key.as_str()))
            .filter(|key| rest.iter().all(|source| source.fields.contains_key(*key)))
            .take(MAX_FIELDS)
            .cloned()
            .collect()
    }

    /// 每个文件会改成什么，按列表里的先后，序号也照这个次序。
    pub(in crate::shell) fn previews(&self) -> Vec<RenamePreview> {
        let mut previews = self
            .sources
            .iter()
            .enumerate()
            .map(|(index, source)| {
                let (new_name, problem) = match self.new_name(source, index) {
                    Ok(name) => (name, None),
                    Err(problem) => (source.name.clone(), Some(problem)),
                };
                RenamePreview {
                    path: source.path.clone(),
                    name: source.name.clone(),
                    new_name,
                    problem,
                }
            })
            .collect::<Vec<_>>();
        let mut counts = HashMap::<String, usize>::new();
        for item in &previews {
            *counts.entry(item.target()).or_default() += 1;
        }
        for item in &mut previews {
            let target = item.target();
            if item.problem.is_some() {
                continue;
            }
            if counts[&target] > 1 {
                item.problem = Some("和另一个新名称重复".into());
            } else if self.taken.contains(&target) {
                item.problem = Some("目录里已有同名文件".into());
            }
        }
        previews
    }

    /// 按模板拼一个名字，扩展名照旧。缺字段、有不能用的字符或拼出来是空的都说明原因。
    fn new_name(&self, source: &Source, index: usize) -> Result<String, String> {
        let (stem, extension) = match source.name.rsplit_once('.') {
            Some((stem, extension)) if !stem.is_empty() => (stem, Some(extension)),
            _ => (source.name.as_str(), None),
        };
        let stem = if self.find.is_empty() {
            stem.to_string()
        } else {
            stem.replace(&self.find, &self.replace)
        };
        let mut built = String::new();
        let mut rest = self.pattern.as_str();
        while let Some(open) = rest.find('{') {
            let Some(close) = rest[open..].find('}').map(|close| open + close) else {
                break;
            };
            built.push_str(&rest[..open]);
            let token = rest[open + 1..close].trim();
            if token == NAME_TOKEN || token == "name" {
                built.push_str(&stem);
            } else if !token.is_empty() && token.bytes().all(|byte| byte.is_ascii_digit()) {
                let start = token.parse::<usize>().map_err(|_| "序号太长".to_string())?;
                let width = token.len();
                built.push_str(&format!("{:0width$}", start + index));
            } else {
                let value = source.fields.get(token).filter(|_| !source.unread);
                let value = value.ok_or_else(|| match source.unread {
                    true => "还没读到这个文件的信息".to_string(),
                    false => format!("没有“{token}”"),
                })?;
                built.push_str(&value.replace(is_forbidden_name_char, "-"));
            }
            rest = &rest[close + 1..];
        }
        built.push_str(rest);
        let built = built.trim();
        if built.is_empty() || built == "." || built == ".." {
            return Err("名称是空的".into());
        }
        let name = match extension {
            Some(extension) => format!("{built}.{extension}"),
            None => built.to_string(),
        };
        // 和后端改名用同一套规则，预览里就说清楚；名字没变的不核对，盘上本来就有。
        match entry_name_problem(&name) {
            Some(problem) if name != source.name => Err(problem),
            _ => Ok(name),
        }
    }
}

impl RenamePreview {
    /// 改完以后的路径，比较时不分大小写。
    fn target(&self) -> String {
        let path = match self.path.rsplit_once('/') {
            Some((parent, _)) => format!("{parent}/{}", self.new_name),
            None => self.new_name.clone(),
        };
        path.to_lowercase()
    }
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// 批量重命名的消息。改成了就关对话框、换好列表行，再静默重读目录，让排序和后端一致。
pub(super) fn reduce(model: &mut ShellViewModel, message: RenameMessage) {
    let ctx = FileContext::from_model(model);
    let batch = &mut model.files.rename_batch;
    match message {
        RenameMessage::SetPattern(value) => batch.pattern = value,
        RenameMessage::SetFind(value) => batch.find = value,
        RenameMessage::SetReplace(value) => batch.replace = value,
        RenameMessage::Insert(token) => batch.pattern.push_str(&format!("{{{token}}}")),
        RenameMessage::Finished { repo_id, result } => {
            let renamed = result.as_ref().map(|outcome| outcome.renamed.as_slice());
            yield_files::settled(model, &repo_id, result.is_ok(), renamed.ok());
            model.files.end_left_running(&repo_id);
            if ctx.repo_id.as_deref() != Some(repo_id.as_str()) {
                eprintln!("Nana 批量重命名的结果回来时已经换了资源库：{repo_id}");
                return;
            }
            let files = &mut model.files;
            files.mutating = false;
            files.settle_mutation(result.is_ok());
            let outcome = match result {
                Ok(outcome) => outcome,
                Err(error) => {
                    eprintln!("Nana 批量重命名失败：{error}");
                    files.rename_batch.error = error;
                    return;
                }
            };
            files.dialog = FileDialog::Closed;
            files.rename_batch = RenameBatch::default();
            files.move_renamed(&outcome.renamed);
            let mut note = format!("已改名 {} 个文件", outcome.renamed.len());
            if let Some(first) = outcome.failures.first() {
                for failure in &outcome.failures {
                    eprintln!("Nana 批量重命名有文件没改成：{failure}");
                }
                note.push_str(&format!("，{} 个失败：{first}", outcome.failures.len()));
            }
            let changed = !outcome.renamed.is_empty();
            files.note_rename(note, outcome.operation_id);
            if changed {
                if !ctx.is_virtual() && !files.off_directory(&ctx) {
                    let path = files.current_path.clone();
                    files.request_browse(&ctx, &path);
                }
                queue_snapshot_after_file_change(model, false);
            }
        }
    }
}

#[cfg(test)]
#[path = "rename_batch_tests.rs"]
mod tests;
