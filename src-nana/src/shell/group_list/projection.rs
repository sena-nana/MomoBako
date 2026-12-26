//! 同组列表写什么：头上的叫法、数量和缺号，每一行的次序号、标题、进度、标记和时长。
//!
//! 量词用组自己声明的；没有声明时音频写「轨」，别的写「项」。听过、看过、读过按文件是声音、画面还是书来写。

use crate::backend::services::repository::{AssetGroup, AssetGroupMember, AssetGroupMembers};
use crate::shell::ShellViewModel;
use crate::shell::continue_list::ContinueKind;
use crate::shell::field_labels::field_text;
use crate::shell::playback_progress::{FINISHED, IN_PROGRESS};

/// 有同组列表时音频预览的高度：一张方封面加几行歌词。
const AUDIO_HEIGHT: f32 = 232.0;
/// 有同组列表时视频预览的高度。
const VIDEO_HEIGHT: f32 = 368.0;
/// 缺号不超过这么多个时逐个写出来，再多只写数量。
const NAMED_GAPS: usize = 3;

/// 列表头。
#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::shell) struct GroupHead {
    pub label: String,
    /// 「6 轨，已听 1 轨」或「已看 3 / 6 集，缺第 5 集」。
    pub count: String,
    /// 整组都是音频，给「随机播放」。
    pub shuffle: bool,
    /// 能放下整组的播放集：编号和名字。
    pub playlists: Vec<(String, String)>,
}

/// 行尾的标记。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::shell) enum RowMark {
    #[default]
    None,
    Finished,
    /// 播放条里的就是这一项。
    Playing,
}

/// 列表的一行：一个成员，或者一段缺号。
#[derive(Clone, Debug, PartialEq)]
pub(in crate::shell) struct GroupRow {
    pub key: String,
    /// 缺号没有素材。
    pub asset_id: Option<String>,
    pub number: String,
    /// 编号的量词；一组里可以既有卷又有话。
    pub unit: Option<String>,
    pub title: String,
    /// 看到一半的百分比；没打开过、看完了和缺号没有。
    pub percent: Option<f64>,
    pub mark: RowMark,
    pub duration: String,
    /// 正在预览的就是这一项。
    pub current: bool,
    /// 缩略图文件，视频页的选集用。
    pub thumbnail: Option<String>,
}

impl GroupRow {
    /// 读屏念的一行：标题后面带上画成图标的状态。
    pub(in crate::shell) fn spoken(&self) -> String {
        match self.mark {
            RowMark::None => self.title.clone(),
            RowMark::Finished => format!("{}，已完成", self.title),
            RowMark::Playing => format!("{}，正在播放", self.title),
        }
    }
}

/// 同组列表的投影。`head` 没有值时整张卡片不出现。
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct GroupView {
    pub head: Option<GroupHead>,
    pub rows: Vec<GroupRow>,
}

impl GroupView {
    pub(super) fn project(model: &ShellViewModel) -> Self {
        // 设计稿的前几稿写在右栏里（`design_page.rs`），软件的各个版本写在正文里（`launch_page.rs`），不再列一遍。
        let listed =
            !crate::shell::design_page::shown(model) && !crate::shell::launch_page::shown(model);
        let Some(members) = model.group_list.members.as_ref().filter(|_| listed) else {
            return Self::default();
        };
        let current = model.inspect.open_path().unwrap_or("");
        let player = &model.player;
        let playing = player
            .current_item()
            .filter(|_| player.repo_id.as_deref() == Some(model.group_list.repo_id.as_str()))
            .map(|item| item.path.as_str());
        Self {
            head: Some(head(model, members)),
            rows: rows(members, current, playing),
        }
    }
}

/// 音频作品页的曲目：有组时和同组列表一样；没有组时只有正在看的这一个文件。
pub(in crate::shell) fn track_list(model: &ShellViewModel) -> (Option<GroupHead>, Vec<GroupRow>) {
    if !crate::shell::work_page::shown(model) {
        return Default::default();
    }
    let GroupView { head, rows } = GroupView::project(model);
    if rows.iter().any(|row| row.current) {
        return (head, rows);
    }
    let row = GroupRow {
        key: "alone".into(),
        asset_id: None,
        number: String::new(),
        unit: None,
        title: crate::shell::inspect_view::preview_name(model),
        percent: None,
        mark: RowMark::None,
        duration: String::new(),
        current: true,
        thumbnail: None,
    };
    (None, vec![row])
}

/// 视频页的选集：同组列表的头和每一行。没有组，或者正在看的不在这一组里时是空的。
pub(in crate::shell) fn episode_list(model: &ShellViewModel) -> (Option<GroupHead>, Vec<GroupRow>) {
    let GroupView { head, rows } = GroupView::project(model);
    if rows.iter().any(|row| row.current) {
        (head, rows)
    } else {
        Default::default()
    }
}

/// 正在看的那一集在组里怎么叫：「第 4 集，已看 3 集」。没有连续编号的组写数量和看过多少。
pub(in crate::shell) fn episode_line(model: &ShellViewModel) -> Option<String> {
    let members = model.group_list.members.as_ref()?;
    let listed = listed(members);
    let path = model.inspect.open_path()?;
    let current = listed.iter().find(|member| member.path == path)?;
    let (Some(unit), Some(number)) = (&members.group.unit, current.number) else {
        return Some(head(model, members).count);
    };
    let rest = match listed.iter().filter(|member| finished(member)).count() {
        0 => format!("共 {} {unit}", listed.len()),
        done => format!("已看 {done} {unit}"),
    };
    Some(format!("第 {number} {unit}，{rest}"))
}

/// 正在看的这一本在一套里叫什么：「第 2 卷」，和下面一行。没有编号时没有。
///
/// 下面一行先写它自己的标题（只是文件名时不写），再写读过几本：只读完一本时说是哪一本。
pub(in crate::shell) fn volume_heading(model: &ShellViewModel) -> Option<(String, String)> {
    let members = model.group_list.members.as_ref()?;
    let listed = listed(members);
    let path = model.inspect.open_path()?;
    let current = listed.iter().find(|member| member.path == path)?;
    let name = |member: &AssetGroupMember| Some((member.number?, member.unit.clone()?));
    let (number, unit) = name(current)?;
    let done = listed
        .iter()
        .filter(|member| finished(member))
        .collect::<Vec<_>>();
    let read = match done.as_slice() {
        [] => format!("共 {}", total(&listed)),
        [only] => match name(only) {
            Some((number, unit)) => format!("第 {number} {unit}已读完"),
            None => "已读完 1 本".into(),
        },
        many => format!(
            "已读 {}",
            total(&many.iter().map(|one| **one).collect::<Vec<_>>())
        ),
    };
    let stem = path.rsplit('/').next().unwrap_or(path);
    let stem = stem.rsplit_once('.').map_or(stem, |(stem, _)| stem);
    let title = current.title.trim();
    let line = if title.is_empty() || title == stem {
        read
    } else {
        format!("{title}，{read}")
    };
    Some((format!("第 {number} {unit}"), line))
}

/// 「5 卷」；量词不止一种时各写各的：「3 卷 12 话」。
fn total(members: &[&AssetGroupMember]) -> String {
    let mut counts: Vec<(&str, usize)> = Vec::new();
    for member in members {
        let unit = member.unit.as_deref().unwrap_or("本");
        match counts.iter_mut().find(|(known, _)| *known == unit) {
            Some((_, count)) => *count += 1,
            None => counts.push((unit, 1)),
        }
    }
    let words = counts.iter().map(|(unit, count)| format!("{count} {unit}"));
    words.collect::<Vec<_>>().join(" ")
}

/// 一套有几本：「卷数」和「5」。量词不止一种时没有。
pub(in crate::shell) fn tally(model: &ShellViewModel) -> Option<(String, String)> {
    let members = model.group_list.members.as_ref()?;
    let unit = members.group.unit.as_deref()?;
    Some((format!("{unit}数"), listed(members).len().to_string()))
}

/// 正在看的这一本后面（`step` 为正）或前面那一本：素材编号和路径。
pub(in crate::shell) fn beside(model: &ShellViewModel, path: &str, step: i32) -> Option<Beside> {
    let members = model.group_list.members.as_ref()?;
    let listed = listed(members);
    let at = listed.iter().position(|member| member.path == path)?;
    let at = usize::try_from(i64::try_from(at).ok()? + i64::from(step)).ok()?;
    let member = listed.get(at)?;
    Some(Beside {
        asset_id: member.asset_id.clone(),
        path: member.path.clone(),
        extension: member.extension.clone(),
        name: match (member.number, &member.unit) {
            (Some(number), Some(unit)) => format!("第 {number} {unit}"),
            _ => member.title.clone(),
        },
        thumbnail: member.thumbnail_path.clone(),
    })
}

/// 同一组里相邻的一本。
#[derive(Clone, Debug, PartialEq)]
pub(in crate::shell) struct Beside {
    pub asset_id: String,
    pub path: String,
    pub extension: String,
    /// 「第 3 卷」，没有编号时是标题。
    pub name: String,
    pub thumbnail: Option<String>,
}

/// 选集用的量词；没有声明时没有。
pub(in crate::shell) fn unit(model: &ShellViewModel) -> Option<&str> {
    model.group_list.members.as_ref()?.group.unit.as_deref()
}

/// 预览框该多高：没有同组列表时占满（`None`），有列表时声音和画面各有固定高度，文档和图片仍尽量占满。
pub(in crate::shell) fn media_height(model: &ShellViewModel) -> Option<f32> {
    model.group_list.members.as_ref()?;
    let extension = model.inspect.open_path()?.rsplit_once('.')?.1;
    match ContinueKind::of(extension) {
        ContinueKind::Audio => Some(AUDIO_HEIGHT),
        ContinueKind::Video => Some(VIDEO_HEIGHT),
        ContinueKind::Book => None,
    }
}

/// 列出来的成员：组里有声音或画面时只列它们，同一作品里的歌词、封面和说明书不算一轨；都不能播放时全列。
/// 手动合成的组本来就什么都能放，全列。
pub(super) fn listed(members: &AssetGroupMembers) -> Vec<&AssetGroupMember> {
    let playable =
        |member: &&AssetGroupMember| ContinueKind::of(&member.extension) != ContinueKind::Book;
    let tracks = members.members.iter().filter(playable).collect::<Vec<_>>();
    if tracks.is_empty() || crate::shell::files::is_manual_key(&members.group.key) {
        members.members.iter().collect()
    } else {
        tracks
    }
}

fn head(model: &ShellViewModel, members: &AssetGroupMembers) -> GroupHead {
    let listed = listed(members);
    let kinds = |kind: ContinueKind| {
        listed
            .iter()
            .all(|member| ContinueKind::of(&member.extension) == kind)
    };
    let (noun, verb) = if kinds(ContinueKind::Audio) {
        ("轨", "已听")
    } else if kinds(ContinueKind::Book) {
        ("项", "已读")
    } else {
        ("项", "已看")
    };
    let writable = crate::shell::files::FileContext::from_model(model).writable;
    GroupHead {
        label: members.group.label.clone(),
        count: count(&members.group, &listed, noun, verb),
        shuffle: verb == "已听",
        playlists: if writable {
            playlists(model, &listed)
        } else {
            Vec::new()
        },
    }
}

/// 数量和看过多少，缺号接在后面。
fn count(group: &AssetGroup, listed: &[&AssetGroupMember], noun: &str, verb: &str) -> String {
    let total = listed.len();
    let started = listed.iter().any(|item| item.progress.is_some());
    let done = listed.iter().filter(|item| finished(item)).count();
    let base = match &group.unit {
        Some(unit) if started => format!("{verb} {done} / {total} {unit}"),
        Some(unit) => format!("{total} {unit}"),
        None if done > 0 => format!("{total} {noun}，{verb} {done} {noun}"),
        None => format!("{total} {noun}"),
    };
    match missing_label(group) {
        Some(missing) => format!("{base}，{missing}"),
        None => base,
    }
}

/// 缺哪几号：「缺第 5、7 集」，多了只写数量。不缺或没有连续编号时没有。卡片角标和列表头写一样的。
pub(in crate::shell) fn missing_label(group: &AssetGroup) -> Option<String> {
    let unit = group.unit.as_ref()?;
    let missing = &group.missing;
    Some(match missing.len() {
        0 => return None,
        few if few <= NAMED_GAPS => {
            let numbers = missing.iter().map(i64::to_string).collect::<Vec<_>>();
            format!("缺第 {} {unit}", numbers.join("、"))
        }
        many if many >= AssetGroup::MAX_MISSING => format!("缺 {many} {unit}以上"),
        many => format!("缺 {many} {unit}"),
    })
}

fn finished(member: &AssetGroupMember) -> bool {
    member
        .progress
        .as_ref()
        .is_some_and(|progress| progress.status == FINISHED)
}

/// 放得下每一个成员的播放集。
fn playlists(model: &ShellViewModel, members: &[&AssetGroupMember]) -> Vec<(String, String)> {
    let mut extensions = members
        .iter()
        .map(|member| member.extension.as_str())
        .collect::<Vec<_>>();
    extensions.sort_unstable();
    extensions.dedup();
    let fits = extensions
        .iter()
        .map(|extension| model.player.playlists_for(extension))
        .collect::<Vec<_>>();
    model
        .player
        .playlists
        .iter()
        .filter(|playlist| fits.iter().all(|ids| ids.contains(&playlist.playlist_id)))
        .map(|playlist| (playlist.playlist_id.clone(), playlist.name.clone()))
        .collect()
}

/// 成员按次序排，缺的号插在前后两个编号之间，连着缺的合成一行。
///
/// `missing` 从小到大，成员按编号从小到大，所以走一遍就能插好；没有编号的成员不会带出缺号。
fn rows(members: &AssetGroupMembers, current: &str, playing: Option<&str>) -> Vec<GroupRow> {
    let unit = members.group.unit.as_deref().unwrap_or("集");
    let mut gaps = runs(&members.group.missing).into_iter().peekable();
    let listed = listed(members);
    let mut rows = Vec::with_capacity(listed.len());
    for (index, member) in listed.into_iter().enumerate() {
        if let Some(number) = member.number {
            while let Some((from, to)) = gaps.next_if(|(from, _)| *from < number) {
                rows.push(gap_row(from, to, unit));
            }
        }
        rows.push(member_row(index, member, current, playing));
    }
    rows
}

/// 连着的号合成一段。
fn runs(numbers: &[i64]) -> Vec<(i64, i64)> {
    let mut runs: Vec<(i64, i64)> = Vec::new();
    for &number in numbers {
        match runs.last_mut() {
            Some((_, to)) if *to + 1 == number => *to = number,
            _ => runs.push((number, number)),
        }
    }
    runs
}

fn gap_row(from: i64, to: i64, unit: &str) -> GroupRow {
    GroupRow {
        key: format!("gap-{from}"),
        asset_id: None,
        number: from.to_string(),
        unit: Some(unit.into()),
        title: if from == to {
            format!("缺这一{unit}")
        } else {
            format!("缺第 {from}–{to} {unit}")
        },
        percent: None,
        mark: RowMark::None,
        duration: String::new(),
        current: false,
        thumbnail: None,
    }
}

fn member_row(
    index: usize,
    member: &AssetGroupMember,
    current: &str,
    playing: Option<&str>,
) -> GroupRow {
    let progress = member.progress.as_ref();
    GroupRow {
        key: member.asset_id.clone(),
        asset_id: Some(member.asset_id.clone()),
        number: member
            .number
            .map_or_else(|| (index + 1).to_string(), |number| number.to_string()),
        unit: member.number.and(member.unit.clone()),
        title: member.title.clone(),
        percent: progress
            .filter(|progress| progress.status == IN_PROGRESS)
            .map(|progress| progress.percent)
            .filter(|percent| *percent > 0.0 && *percent < 100.0),
        mark: if playing == Some(member.path.as_str()) {
            RowMark::Playing
        } else if finished(member) {
            RowMark::Finished
        } else {
            RowMark::None
        },
        duration: member
            .duration_ms
            .map(|ms| field_text("durationMs", &ms.into()))
            .unwrap_or_default(),
        current: member.path == current,
        thumbnail: member.thumbnail_path.clone(),
    }
}
