//! 两栏要写的，和它们的常驻信号。

use std::collections::BTreeMap;

use nana_ui::runtime::view::{Signal, signal};
use serde_json::Value;

use super::near::Version;
use super::plan::{Declared, Entry, Mark};
use super::readme::Part;
use super::{Checksum, LaunchState, Opening, Picture, choices, kind, shown};
use crate::backend::services::mutsuki_host::{WorkInfo, WorkLanguage};
use crate::shell::ShellViewModel;
use crate::shell::beside;
use crate::shell::field_labels::{field_text, language_name};
use crate::shell::files::local_time;
use crate::shell::files_view::PreviewLook;
use crate::shell::inspect_library::format_original_size;
use crate::shell::inspect_metadata_view::current_card_metadata;
use crate::shell::inspect_view::preview_name;
use crate::shell::plugin_ui::grouped;
use crate::shell::share_bar::shares;
use crate::shell::work_page::year_month;

/// 先排出来的截图，正好一排；多出来的点了再排。
const FIRST_PICTURES: usize = 5;

/// 说明里的一段，图已经换成要画的。
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Piece {
    Part(Part),
    /// 一张图：data URL 和宽高。
    Picture(String, (u32, u32)),
}

/// 一排截图里的一张。
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Shot {
    pub path: String,
    pub look: PreviewLook,
    pub current: bool,
}

/// 左栏。
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct StageView {
    /// 说明就是这一页的内容。
    pub readme: bool,
    /// 有截图：大图占住地方，还没解好时里面是空的。
    pub shot: Option<Option<(String, (u32, u32))>>,
    pub shots: Vec<Shot>,
    /// 没排出来的截图还有几张。
    pub more: usize,
    /// 没有截图、说明也不排在前面时的图标、名字和一句话。
    pub icon: Option<PreviewLook>,
    pub name: String,
    pub summary: String,
    pub versions: Vec<Version>,
    /// 「3.2.1 是库里最新的一版。旧的两版共 158 MB。」
    pub newest: String,
    pub pieces: Vec<Piece>,
    /// 「看完整说明」或「收起」，和「，来自 说明.txt」。
    pub whole: String,
    pub source: String,
}

/// 句子里能换的那一个词。
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Choice {
    pub entries: Vec<Entry>,
    pub at: Option<usize>,
}

impl Choice {
    pub(super) fn word(&self) -> String {
        let entry = self.at.and_then(|at| self.entries.get(at));
        entry.map(|entry| entry.label.clone()).unwrap_or_default()
    }
}

/// 一份放在一起的文档。
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Document {
    pub title: String,
    pub path: String,
    /// 「，18 个文件」。
    pub count: String,
}

/// 右栏。
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct SideView {
    /// 看不了里面时的一句话。
    pub note: String,
    pub verb: String,
    pub mark: Mark,
    /// 打开好了才能启动。
    pub ready: bool,
    /// 「上次玩是 10 月 7 日，开过 14 次」。
    pub usage: String,
    /// 「在玩」，和能换成的。
    pub state: Choice,
    /// 用什么启动。`editor` 时写「用…打开」，跟在按钮下面。
    pub entry: Choice,
    pub editor: bool,
    pub languages: Vec<WorkLanguage>,
    /// 平台、版本、日期这几行。
    pub facts: Vec<String>,
    /// 多大和什么时候添加的。
    pub sizes: Vec<String>,
    pub signer: String,
    /// 缩短的校验值和完整的。
    pub checksum: (String, String),
    /// 文件太大没有自己算，可以点了算。
    pub check: bool,
    pub check_note: String,
    pub save: String,
    pub commit: Option<(String, String)>,
    pub documents_title: String,
    pub documents: Vec<Document>,
}

/// 元数据里的一个字段写成字，没有时是空的。
fn word(metadata: &BTreeMap<String, Value>, key: &str) -> String {
    let value = metadata.get(key).map(|value| field_text(key, value));
    value.unwrap_or_default().trim().to_string()
}

/// 用「，」连起来，空的跳过，一样的只写一次。
fn joined(words: impl IntoIterator<Item = String>) -> String {
    let mut kept: Vec<String> = Vec::new();
    for word in words {
        if !word.is_empty() && !kept.contains(&word) {
            kept.push(word);
        }
    }
    kept.join("，")
}

pub(super) fn size(bytes: u64) -> String {
    format_original_size(Some(bytes as f64))
}

/// 千位隔开：2,318。
fn count(number: usize) -> String {
    grouped(number as i64)
}

fn numeral(number: usize) -> String {
    const WORDS: [&str; 9] = ["", "一", "两", "三", "四", "五", "六", "七", "八"];
    let word = WORDS.get(number).filter(|word| !word.is_empty());
    word.map_or_else(|| format!(" {number} "), |word| word.to_string())
}

/// 这一件的名字：插件从里面读到的，或者用户写的。没有时用文件名。
pub(in crate::shell) fn title(model: &ShellViewModel) -> Option<String> {
    let title = || word(&current_card_metadata(model), "title");
    shown(model).then(title).filter(|title| !title.is_empty())
}

/// 名字下面那一行：谁做的；没有写时是它所在的文件夹。
pub(in crate::shell) fn subtitle(model: &ShellViewModel) -> Option<String> {
    if !shown(model) {
        return None;
    }
    let metadata = current_card_metadata(model);
    let fields = ["developer", "publisher", "vendor"];
    let made = joined(fields.map(|key| word(&metadata, key)));
    if !made.is_empty() {
        return Some(made);
    }
    let folder = model.launch.work().and_then(|work| work.folder.as_deref());
    let place = folder.unwrap_or(&model.launch.path);
    // 就在库的最外层时没有可写的，不写它自己的文件夹。
    let above = place.rsplit_once('/').map_or("", |(above, _)| above);
    Some(above.rsplit('/').next().unwrap_or(above).to_string())
}

/// 启动过几次、上次是什么时候。刚启动过的用自己记的，元数据读回来以后两边一样。
pub(super) fn launches(model: &ShellViewModel) -> (u64, String) {
    let metadata = current_card_metadata(model);
    let count = metadata.get("launchCount").and_then(Value::as_u64);
    let count = count.unwrap_or_default();
    match &model.launch.launched {
        Some((own, at)) if *own > count => (*own, at.clone()),
        _ => (count, word_raw(&metadata, "lastLaunchedAt")),
    }
}

fn word_raw(metadata: &BTreeMap<String, Value>, key: &str) -> String {
    let value = metadata.get(key).and_then(Value::as_str);
    value.unwrap_or_default().to_string()
}

impl StageView {
    fn project(model: &ShellViewModel) -> Self {
        let Some(kind) = kind(model).filter(|_| shown(model)) else {
            return Self::default();
        };
        let declared = Declared::of(model, kind);
        let state = &model.launch;
        let metadata = current_card_metadata(model);
        let summary = ["summary", "description"].map(|key| word(&metadata, key));
        let mut view = Self {
            summary: summary
                .into_iter()
                .find(|word| !word.is_empty())
                .unwrap_or_default(),
            ..Self::default()
        };
        view.write_versions(&state.near.versions);
        let info = state.work().map(|work| &work.info);
        // 说明还没读出来的那一会儿，也按说明在前排，免得图标闪一下。
        let written = state
            .reading
            .as_ref()
            .is_none_or(|one| !one.parts.is_empty());
        view.readme = declared.readme
            && match info {
                Some(info) => info.readme.is_some() && written,
                None => !matches!(state.opening, Some(Opening::Failed(_))),
            };
        if let Some(info) = info.filter(|_| !view.readme) {
            view.write_pictures(model, info);
        }
        if view.shot.is_none() && !view.readme {
            view.icon = Some(beside::look(model, &state.path));
            view.name = preview_name(model);
        }
        view.write_text(state, info);
        view
    }

    fn write_pictures(&mut self, model: &ShellViewModel, info: &WorkInfo) {
        let state = &model.launch;
        let Some(path) = info.pictures.get(state.picture) else {
            return;
        };
        self.shot = Some(match state.pictures.get(path) {
            Some(Picture::Drawn(url, size)) => Some((url.clone(), *size)),
            _ => None,
        });
        if info.pictures.len() < 2 {
            return;
        }
        let first = match state.all_pictures {
            true => info.pictures.len(),
            false => FIRST_PICTURES,
        };
        self.more = info.pictures.len().saturating_sub(first);
        let shots = info.pictures.iter().take(first).enumerate();
        self.shots = shots
            .map(|(at, path)| Shot {
                look: beside::look(model, path),
                path: path.clone(),
                current: at == state.picture,
            })
            .collect();
    }

    fn write_versions(&mut self, versions: &[Version]) {
        self.versions = versions.to_vec();
        let Some(newest) = versions.first() else {
            return;
        };
        let older = versions.iter().filter(|one| one.title != newest.title);
        let mut titles: Vec<&str> = older.clone().map(|one| one.title.as_str()).collect();
        titles.dedup();
        if !titles.is_empty() {
            self.newest = format!(
                "{} 是库里最新的一版。旧的{}版共 {}。",
                newest.title,
                numeral(titles.len()),
                size(older.map(|one| one.bytes).sum())
            );
        }
    }

    fn write_text(&mut self, state: &LaunchState, info: Option<&WorkInfo>) {
        let Some(reading) = state.reading.as_ref().filter(|one| !one.parts.is_empty()) else {
            return;
        };
        let name = info
            .and_then(|info| info.readme.as_ref())
            .map(|readme| readme.path.rsplit('/').next().unwrap_or(&readme.path))
            .unwrap_or_default();
        let opening = reading.opening();
        let whole = self.readme || state.whole || opening.is_empty();
        let parts = if whole { &reading.parts } else { &opening };
        let pieces = parts.iter().filter_map(|part| match part {
            Part::Picture(path) => match state.pictures.get(path)? {
                Picture::Drawn(url, size) => Some(Piece::Picture(url.clone(), *size)),
                Picture::Asked(_) | Picture::Failed => None,
            },
            part => Some(Piece::Part(part.clone())),
        });
        self.pieces = pieces.collect();
        if self.readme {
            if reading.cut {
                self.source = format!("后面的太长没有排出来，全文在 {name}");
            }
        } else if !opening.is_empty() && opening.len() < reading.parts.len() {
            self.whole = if whole { "收起" } else { "看完整说明" }.into();
            self.source = format!("，来自 {name}");
        } else {
            // 两段就是全部，不用展开。
            self.source = format!("来自 {name}");
        }
    }
}

impl SideView {
    fn project(model: &ShellViewModel) -> Self {
        let Some(kind) = kind(model).filter(|_| shown(model)) else {
            return Self::default();
        };
        let declared = Declared::of(model, kind);
        let state = &model.launch;
        let metadata = current_card_metadata(model);
        let (verb, mark) = declared.button(&metadata);
        let work = state.work();
        let info = work.map(|work| &work.info);
        let whole = work.is_some_and(|work| work.folder.is_some());
        let (mut entries, at, _) = choices(model, &declared);
        // 单个安装包启动的就是它自己，不用说。
        if !whole && !declared.editor && entries.len() < 2 {
            entries.clear();
        }
        let mut view = Self {
            verb,
            mark,
            ready: !matches!(state.opening, None | Some(Opening::Asked(_))),
            usage: usage(model, &declared),
            editor: declared.editor,
            entry: Choice {
                at: Some(at),
                entries,
            },
            documents_title: declared.documents.clone(),
            ..Self::default()
        };
        if let Some(Opening::Failed(reason)) = &state.opening {
            view.note = format!("里面有什么看不了：{reason}");
        }
        if let Some((field, options)) = &declared.state {
            let now = word(&metadata, field);
            let entry = |word: &String| Entry {
                key: word.clone(),
                label: word.clone(),
            };
            view.state = Choice {
                at: options.iter().position(|option| *option == now),
                entries: options.iter().map(entry).collect(),
            };
        }
        view.write_facts(&metadata, info, whole);
        view.write_sizes(model, &metadata, info);
        view.write_checksum(state, work.is_some() && !whole);
        if let Some(info) = info {
            view.write_info(info, model.continues.now());
        }
        view
    }

    fn write_info(&mut self, info: &WorkInfo, now: i64) {
        self.languages = shares(&info.languages);
        if let Some(signer) = &info.signer {
            self.signer = format!("文件上有「{signer}」的签名，没有联网核对证书");
        }
        let save = info.save.as_ref().map(|save| save.label.clone());
        self.save = save.unwrap_or_default();
        self.commit = info.commit.as_ref().map(|commit| {
            let day = local_time::format_recent(&commit.at, now).unwrap_or_default();
            let branch = match commit.branch.is_empty() {
                true => String::new(),
                false => format!("{} 分支", commit.branch),
            };
            (commit.message.clone(), joined([branch, day]))
        });
        let documents = info.documents.iter().map(|one| Document {
            title: one.title.clone(),
            path: one.path.clone(),
            count: one
                .count
                .map(|files| format!("，{} 个文件", count(files)))
                .unwrap_or_default(),
        });
        self.documents = documents.collect();
    }

    fn write_facts(
        &mut self,
        metadata: &BTreeMap<String, Value>,
        info: Option<&WorkInfo>,
        whole: bool,
    ) {
        let word = |key: &str| word(metadata, key);
        let requirement = info.and_then(|info| info.requirement.clone());
        let requirement = requirement.unwrap_or_else(|| word("requirement"));
        let system = match requirement.is_empty() {
            true => word("platform"),
            false => requirement,
        };
        // 安装包的版本已经写在按钮和版本行里。
        let version = match word("version") {
            version if version.is_empty() || !whole => String::new(),
            version => format!("{version} 版"),
        };
        let released = metadata.get("releaseDate").map(year_month);
        let released = match released.unwrap_or_default() {
            month if month.is_empty() => month,
            month => format!("{month}发行"),
        };
        // 项目的「语言」是编程语言，已经画成比例条；游戏的是界面文字。
        let language = match info.is_some_and(|info| !info.languages.is_empty()) {
            true => String::new(),
            false => spoken(metadata.get("language")),
        };
        let license = match word("license") {
            license if license.is_empty() || license.contains("许可") => license,
            license => format!("{license} 许可"),
        };
        let tools = ["engine", "framework", "packageManager"].map(word);
        self.facts = [
            joined([system, word("architecture"), version]),
            joined([released, language]),
            joined(tools.into_iter().chain([license])),
        ]
        .into_iter()
        .filter(|line| !line.is_empty())
        .collect();
    }

    /// 多大和什么时候添加的。生成的文件夹不算在里面，另外写一句。
    fn write_sizes(
        &mut self,
        model: &ShellViewModel,
        metadata: &BTreeMap<String, Value>,
        info: Option<&WorkInfo>,
    ) {
        let near = &model.launch.near;
        let skipped = info.and_then(|info| info.skipped.as_ref());
        let mut lines = Vec::new();
        match (near.files, skipped) {
            (Some(files), Some(skipped)) => {
                // 摘要可能是在生成这些文件之前读的，减出负数时照全部写。
                // 库里没收的那部分（`node_modules`）本来就不在总数里，不能再减一次。
                let held = skipped.listed_bytes.unwrap_or(skipped.bytes);
                let bytes = near.bytes.checked_sub(held).unwrap_or(near.bytes);
                let held = skipped.listed_files.unwrap_or(skipped.files);
                let own = files.checked_sub(held).filter(|files| *files > 0);
                let own = count(own.unwrap_or(files));
                lines.push(format!("{own} 个源文件，{}", size(bytes)));
                let names = listed(&skipped.names);
                lines.push(format!("不算 {names} 里的 {}", size(skipped.bytes)));
            }
            (Some(files), None) => {
                let bytes = size(near.bytes);
                lines.push(format!("整个文件夹 {bytes}，{} 个文件", count(files)));
            }
            (None, _) if near.bytes > 0 => {
                lines.push(joined([word(metadata, "installerType"), size(near.bytes)]));
            }
            (None, _) => {}
        }
        let added = &model.inspect.facts.added_to_library_at;
        if let Some(day) = local_time::format_recent(added, model.continues.now()) {
            // 「今天 21:14」后面空一格，「9 月 2 日」不用。
            let gap = if day.ends_with(char::is_numeric) {
                " "
            } else {
                ""
            };
            lines.push(format!("{day}{gap}添加"));
        }
        self.sizes = lines;
    }

    fn write_checksum(&mut self, state: &LaunchState, single: bool) {
        match &state.checksum {
            Some(Checksum::Known(sum)) => self.checksum = (short(sum), sum.clone()),
            Some(Checksum::Asked(_)) => self.check_note = "正在算 SHA-256".into(),
            Some(Checksum::Failed(error)) => {
                self.check_note = format!("SHA-256 算不出来：{error}");
            }
            None => self.check = single && state.near.bytes > 0,
        }
    }
}

/// 「9c41 7be0 … 55d2」。
fn short(sum: &str) -> String {
    let last = sum.get(sum.len().saturating_sub(4)..);
    match (sum.get(..4), sum.get(4..8), last) {
        (Some(first), Some(second), Some(last)) if sum.len() > 12 => {
            format!("{first} {second} … {last}")
        }
        _ => sum.to_string(),
    }
}

/// 「target 和 node_modules」，三个以上写「dist、target 等 5 个文件夹」。
fn listed(names: &[String]) -> String {
    match names {
        [first, second] => format!("{first} 和 {second}"),
        [first, second, _, ..] => format!("{first}、{second} 等 {} 个文件夹", names.len()),
        _ => names.concat(),
    }
}

/// 语言代码写成名字，几种用顿号隔开。
fn spoken(value: Option<&Value>) -> String {
    let one = |code: &str| {
        let code = code.trim();
        language_name(code).unwrap_or(code).to_string()
    };
    match value {
        Some(Value::String(code)) => one(code),
        Some(Value::Array(codes)) => {
            let codes = codes.iter().filter_map(Value::as_str).take(4);
            codes.map(one).collect::<Vec<_>>().join("、")
        }
        _ => String::new(),
    }
}

fn usage(model: &ShellViewModel, declared: &Declared) -> String {
    let (count, last) = launches(model);
    if count == 0 {
        return String::new();
    }
    let last = local_time::format_recent(&last, model.continues.now());
    let last = last.map(|last| {
        let gap = if last.starts_with(char::is_numeric) {
            " "
        } else {
            ""
        };
        format!("{}{gap}{last}", declared.last)
    });
    joined([last.unwrap_or_default(), format!("开过 {count} 次")])
}

/// 两栏的常驻信号。
#[derive(Clone, Copy)]
pub(in crate::shell) struct LaunchSignals {
    pub(super) stage: Signal<StageView>,
    pub(super) side: Signal<SideView>,
}

impl LaunchSignals {
    pub(in crate::shell) fn new(model: &ShellViewModel) -> Self {
        Self {
            stage: signal(StageView::project(model)),
            side: signal(SideView::project(model)),
        }
    }

    /// 左上角压着一张截图，「返回」要让进图里。
    pub(in crate::shell) fn pictured(self) -> bool {
        self.stage.with(|stage| stage.shot.is_some())
    }

    pub(in crate::shell) fn write(&self, model: &ShellViewModel) {
        self.stage.try_set_if_changed(StageView::project(model));
        self.side.try_set_if_changed(SideView::project(model));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_and_names_read_like_sentences() {
        assert_eq!(count(2318), "2,318");
        assert_eq!(count(214), "214");
        assert_eq!(short("9c417be0aaaaaaaaaaaaaaaa55d2"), "9c41 7be0 … 55d2");
        let names = |names: &[&str]| {
            let names = names.iter().map(|one| one.to_string());
            listed(&names.collect::<Vec<_>>())
        };
        assert_eq!(names(&["target", "node_modules"]), "target 和 node_modules");
        assert_eq!(names(&["a", "b", "c"]), "a、b 等 3 个文件夹");
        assert_eq!(numeral(2), "两");
    }

    #[test]
    fn versions_say_which_is_newest() {
        let version = |title: &str, bytes: u64| Version {
            title: title.into(),
            bytes: bytes * 1024 * 1024,
            ..Version::default()
        };
        let mut view = StageView::default();
        view.write_versions(&[
            version("3.2.1", 86),
            version("3.2.1", 94),
            version("3.0.0", 81),
            version("2.9.4", 77),
        ]);
        assert!(
            view.newest
                .starts_with("3.2.1 是库里最新的一版。旧的两版共 158")
        );
        let mut same = StageView::default();
        same.write_versions(&[version("3", 1), version("3", 2)]);
        assert_eq!(same.newest, "", "只有一个版本时没有新旧");
    }
}
