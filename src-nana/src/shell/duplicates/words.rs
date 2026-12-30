//! 「重复的」页上的字。只算字，不碰界面；写出来的都是列表里读得到的。

use std::collections::HashSet;

use super::super::inspect_library::format_original_size;
use super::super::plugin_ui::grouped;
use super::drawn::drawn;
use super::state::{SameList, Together, disk_files};
use crate::backend::services::repository::{
    Closeness, DuplicateKind, DuplicatePicture, PartLink, PartOf, SameCopy, SameGroup,
    SimilarFacts, SimilarGroup, SimilarPictures, UnseenFiles, short_name,
};

/// 不带扩展名的文件名。
pub(super) fn stem(filename: &str) -> &str {
    match filename.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() => stem,
        _ => filename,
    }
}

fn folder(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(folder, _)| folder)
}

/// 文件夹怎么叫：最外层没有名字。
fn folder_name(folder: &str) -> &str {
    if folder.is_empty() {
        "最外层"
    } else {
        folder
    }
}

fn size(bytes: i64) -> String {
    format_original_size(Some(bytes.max(0) as f64))
}

fn count(number: usize) -> String {
    grouped(number as i64)
}

/// 一样的那一页的标题。
pub(super) fn same_title(list: Option<&SameList>) -> String {
    match list.map(|list| list.files.groups.len()) {
        None => "重复的".into(),
        Some(0) => "没有一样的".into(),
        Some(groups) => format!("一样的有 {} 组", count(groups)),
    }
}

/// 一样的那一页「全部并好」前面的话。
pub(super) fn same_about(list: &SameList, together: &Together) -> String {
    if let Some(name) = &list.files.managed_by {
        return look_only(name);
    }
    match *together {
        Together { groups: 0, .. } => String::new(),
        Together { freeable, .. } if freeable > 0 => format!(
            "留最早收的，标签、评分、来历和合集并过去，多的进回收站，清空后能省 {}。",
            size(freeable)
        ),
        // 全是同一个文件的几个名字。
        _ => "留最早收的，标签、评分、来历和合集并过去。磁盘上本来就只占一份，不省空间。".into(),
    }
}

/// 「全部并好」不管的那几组。
pub(super) fn apart_groups(together: &Together) -> String {
    match together {
        Together { apart: 0, .. } => String::new(),
        Together {
            groups: 0, apart, ..
        } => format!("{} 组都有成套东西里的，要逐组定。", count(*apart)),
        Together { apart, .. } => {
            format!("{} 组里有成套东西的，不在里面，要逐组定。", count(*apart))
        }
    }
}

fn look_only(name: &str) -> String {
    format!("这个库的文件由「{name}」管，只能看，不能在这里并。")
}

/// 去看着像的那一页的词。
pub(super) fn near_link(list: Option<&SameList>) -> String {
    let groups = list.and_then(|list| list.files.similar_count);
    match groups.filter(|groups| *groups > 0) {
        Some(groups) => format!("看着像的 {} 组", count(groups)),
        None => "看着像的".into(),
    }
}

/// 看着像的还没数全。
pub(super) fn near_pending(list: Option<&SameList>) -> String {
    match list.map_or(0, |list| list.files.similar_pending) {
        0 => String::new(),
        pending => format!("，还有 {} 张图没看过", count(pending)),
    }
}

/// 看着像的那一页的标题。
pub(super) fn near_title(list: Option<&SimilarPictures>) -> String {
    match list.map(|list| (list.groups.len(), list.pending)) {
        None => "看着像的".into(),
        // 还没看完时不能说没有。
        Some((0, 0)) => "没有看着像的".into(),
        Some((0, _)) => "看着像的".into(),
        Some((groups, _)) => format!("看着像的有 {} 组", count(groups)),
    }
}

/// 引用还没读完，现在全部并好可能拆散别的。
pub(super) const READING: &str = "还在看有没有别的文件用着它们，看完就能全部并好。";

/// 能读引用却没看全的那几个，不知道它们用着谁。写在「全部并好」的位置。
pub(super) fn unseen(files: &UnseenFiles) -> String {
    let name = short_name(&files.name);
    let which = match files.count {
        1 => format!("「{name}」"),
        many => format!("「{name}」等 {} 个文件", count(many)),
    };
    format!("{which}打不开或者太大，不知道用没用着它们，要逐组定。")
}

/// 引用还没读完、有没看全的时，并排比的那一句前面先说清楚。都看过了是空的。
pub(super) fn doubt(pictures: &SimilarPictures) -> String {
    match &pictures.unseen {
        _ if pictures.reading => READING_PICTURES.into(),
        Some(files) => unseen(files).replace("，要逐组定", ""),
        None => String::new(),
    }
}

/// 同上，写在一样的一组里，和 [`torn`] 同一个地方。
const READING_COPIES: &str = "还没看完有没有别的文件用着多的";
/// 同上，写在正在比的一组前面。
const READING_PICTURES: &str = "还没看完有没有别的文件用着它们。";

/// 去一样的那一页的词。
pub(super) fn same_link(list: Option<&SameList>) -> String {
    match list.map_or(0, |list| list.files.groups.len()) {
        0 => "一样的".into(),
        groups => format!("一样的 {} 组", count(groups)),
    }
}

pub(super) fn closeness(closeness: Closeness) -> &'static str {
    match closeness {
        Closeness::Very => "很像",
        Closeness::Somewhat => "有点像",
    }
}

/// 看了多少张了，看完了没有。
pub(super) fn looked(list: &SimilarPictures) -> String {
    match list.pending {
        0 => String::new(),
        pending => format!(
            "{} 张图看了 {} 张，还在看。",
            count(list.total),
            count(list.total.saturating_sub(pending))
        ),
    }
}

/// 正在比的这一组，分成三段：读到的不一样、一共几张画了几张，留一张会怎样，和接「合成一组」「不是一回事」的话。
/// 没有要说的那一段是空的。
pub(super) fn compared(
    group: &SimilarGroup,
    closeness: Closeness,
    managed: Option<&str>,
    doubt: &str,
) -> [String; 3] {
    let areas = group.members.iter().map(pixels).collect::<Option<Vec<_>>>();
    let first_is_largest = areas.is_some_and(|areas| match areas.as_slice() {
        [first, others @ ..] => others.iter().all(|other| first > other),
        [] => false,
    });
    let bigger = match first_is_largest {
        true if group.members.len() == 2 => "左边的大。",
        true => "第一张最大。",
        false if group.facts.same_pixels == Some(true) => "尺寸一样。",
        false => "",
    };
    let alike = match (closeness, bigger.is_empty()) {
        (Closeness::Somewhat, _) => "",
        (Closeness::Very, true) => "看着一样。",
        (Closeness::Very, false) => "看着一样，",
    };
    let (total, shown) = (group.members.len(), drawn(group).len());
    let part = match total - shown {
        0 => String::new(),
        left => format!(
            "一共 {} 张，先比画出来的 {} 张，剩下 {} 张留在组里接着比。",
            count(total),
            count(shown),
            count(left)
        ),
    };
    let about = format!("{alike}{bigger}{part}");
    let Some(name) = managed else {
        let others = match (shown, part.is_empty()) {
            (2, _) => "另一张".to_string(),
            (_, true) => format!("其余 {} 张", count(shown - 1)),
            (_, false) => format!("画出来的其余 {} 张", count(shown - 1)),
        };
        let fate = format!("留一张，{others}进回收站，标签和来历并过来，能撤；");
        return [format!("{about}{doubt}"), fate, "或者".into()];
    };
    [about, look_only(name), "可以".into()]
}

/// 正在比的那一组不在了。
pub(super) const LOST: &str = "刚才比的那一组已经不在这里了，从右边挑一组接着比。";

/// 有多少像素，没读到宽高时没有。
fn pixels(picture: &DuplicatePicture) -> Option<f64> {
    Some(picture.width? * picture.height?)
}

/// 有几组没并成。
pub(super) fn left(groups: usize) -> String {
    format!("有 {} 组没有并成，原因写在各组里", count(groups))
}

/// 没并成的里面有几组重读以后已经不在列表里了，`left` 是还在的几组。
pub(super) fn scattered(groups: usize, error: &str, left: usize) -> String {
    let gone = format!("有 {} 组没有并成：{error}", count(groups));
    match left {
        0 => gone,
        left => format!("{gone}。另外 {} 组的原因写在组里", count(left)),
    }
}

/// 「都留着」「不是一回事」记好了，后面接「撤销」。
pub(super) fn kept_all(kind: DuplicateKind, copies: usize) -> String {
    match kind {
        DuplicateKind::Same => format!("刚才的 {} 份都留着，不再列出来，", count(copies)),
        DuplicateKind::Similar => format!("刚才的 {} 张不再列在一起，", count(copies)),
    }
}

/// 移走这一张，谁会缺文件。猜的照实说是猜的。
pub(super) fn missed(part_of: &PartOf) -> String {
    let name = &part_of.name;
    match part_of.link {
        PartLink::Member => format!("是「{name}」里的，移走后「{name}」可能缺文件"),
        PartLink::Uses => format!("「{name}」用着它，移走后「{name}」会缺文件"),
        PartLink::Beside => format!("旁边有「{name}」，可能用着它"),
    }
}

/// 一份在画面上叫什么：文件夹的名字；重名时写全路径，同一个文件夹里的写文件名。
#[derive(Clone, Debug, PartialEq)]
enum Place {
    Folder(String),
    File(String),
}

impl Place {
    fn text(&self) -> &str {
        match self {
            Self::Folder(text) | Self::File(text) => text,
        }
    }
}

fn places(copies: &[SameCopy]) -> Vec<Place> {
    let folders = copies.iter().map(|copy| folder(&copy.picture.path));
    let folders = folders.collect::<Vec<_>>();
    let last = |path: &str| path.rsplit('/').next().unwrap_or(path).to_string();
    let copies = copies.iter().zip(&folders);
    copies
        .map(|(copy, own)| {
            if folders.iter().filter(|other| *other == own).count() > 1 {
                return Place::File(copy.picture.filename.clone());
            }
            let short = last(own);
            let clash = folders.iter().filter(|other| last(other) == short).count() > 1;
            let name = if clash { own.to_string() } else { short };
            Place::Folder(folder_name(&name).to_string())
        })
        .collect()
}

/// 几个名字连成一句，多了只写头两个。
fn names(texts: &[&str], unit: &str) -> String {
    match texts {
        [] => String::new(),
        [one] => format!("「{one}」"),
        [one, two] => format!("「{one}」和「{two}」"),
        [one, two, three] => format!("「{one}」、「{two}」和「{three}」"),
        [one, two, ..] => format!("「{one}」、「{two}」等 {} {unit}", count(texts.len())),
    }
}

/// 一样的一组左边的两行。
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct GroupWords {
    pub title: String,
    pub amount: String,
    /// 并完会怎样；不能并时是空的。
    pub fate: String,
    /// 移走的那份在成套东西里、被别的文件用着时，照实说那边会怎样。
    pub torn: String,
}

/// 一份图下面的两行。
#[derive(Clone, Debug, PartialEq)]
pub(super) struct CopyWords {
    pub place: String,
    pub note: String,
}

/// 一样的一组怎么写。`kept` 是要留的那份的编号，`managed` 是不能并，`reading` 是引用还没读完。
pub(super) fn group_words(
    group: &SameGroup,
    kept: &str,
    managed: bool,
    reading: bool,
) -> (GroupWords, Vec<CopyWords>) {
    let copies = &group.copies;
    let places = places(copies);
    let at = copies
        .iter()
        .position(|copy| copy.picture.asset_id == kept)
        .unwrap_or(0);
    let Some(keep) = copies.get(at) else {
        eprintln!("Nana 一样的一组里一份都没有：{}", group.key);
        return Default::default();
    };
    let disks = disk_files(group);
    let amount = match copies.len() {
        copies if disks == 1 => format!("{} 份，磁盘上其实只占一份", count(copies)),
        copies if disks < copies => format!(
            "{} 份一样，磁盘上占 {} 份，各 {}",
            count(copies),
            count(disks),
            size(group.size_bytes)
        ),
        copies => format!("{} 份一样，各 {}", count(copies), size(group.size_bytes)),
    };
    let others = || (0..copies.len()).filter(|index| *index != at);
    let fate = match managed {
        true => String::new(),
        false => {
            let same_disk = |index: &usize| copies[*index].disk_file == keep.disk_file;
            let trashed = others().filter(|index| !same_disk(index));
            let linked = others().filter(same_disk);
            fate(
                &trashed.map(|index| &places[index]).collect::<Vec<_>>(),
                &linked.map(|index| &places[index]).collect::<Vec<_>>(),
            )
        }
    };
    let sets = others().filter_map(|index| copies[index].picture.part_of.as_ref());
    let torn = match managed {
        true => String::new(),
        false => torn(&sets.collect::<Vec<_>>()),
    };
    let torn = match reading && !managed && torn.is_empty() {
        true => READING_COPIES.to_string(),
        false => torn,
    };
    let notes = copies.iter().enumerate().map(|(index, copy)| {
        if managed {
            own_note(copy)
        } else if index == at {
            kept_note(group, copy)
        } else {
            other_note(copy, keep, at == 0)
        }
    });
    let words = notes.zip(&places).map(|(note, place)| CopyWords {
        place: place.text().to_string(),
        note,
    });
    let words = words.collect();
    let title = stem(&keep.picture.filename).to_string();
    let group = GroupWords {
        title,
        amount,
        fate,
        torn,
    };
    (group, words)
}

/// 多的去哪：别的文件进回收站，同一个文件的另一个名字改成合集。
fn fate(trashed: &[&Place], linked: &[&Place]) -> String {
    let texts = |places: &[&Place], folders: bool| {
        let mut seen = HashSet::new();
        let picked = places
            .iter()
            .filter(|place| matches!(place, Place::Folder(_)) == folders);
        let texts = picked.map(|place| place.text().to_string());
        texts
            .filter(|text| seen.insert(text.clone()))
            .collect::<Vec<_>>()
    };
    let join = |texts: Vec<String>, unit: &str| {
        let texts = texts.iter().map(String::as_str).collect::<Vec<_>>();
        names(&texts, unit)
    };
    let mut parts = Vec::new();
    let folders = join(texts(trashed, true), "处");
    let files = join(texts(trashed, false), "份");
    match (folders.is_empty(), files.is_empty()) {
        (true, true) => {}
        (false, true) => parts.push(format!("{folders}里的进回收站")),
        (true, false) => parts.push(format!("{files}进回收站")),
        (false, false) => parts.push(format!("{folders}里的和{files}进回收站")),
    }
    let linked = texts(linked, true);
    let linked = linked.into_iter().filter(|name| name != folder_name(""));
    let linked = join(linked.collect(), "处");
    if !linked.is_empty() {
        parts.push(format!("并完{linked}改成合集"));
    }
    parts.join("，")
}

/// 移走的在哪几套东西里、被谁用着。说得准的在前，几种分开说。
fn torn(sets: &[&PartOf]) -> String {
    let told = |link: PartLink| {
        let mut seen = HashSet::new();
        let sets = sets.iter().filter(|set| set.link == link);
        let sets = sets.map(|set| set.name.as_str());
        let sets = sets.filter(|name| seen.insert(*name)).collect::<Vec<_>>();
        Some(match (link, sets.as_slice()) {
            (_, []) => return None,
            (PartLink::Member, [name]) => {
                format!("多的这份是「{name}」里的，移走后「{name}」可能缺文件")
            }
            (PartLink::Member, sets) => {
                format!("多的是{}里的，移走后它们可能缺文件", names(sets, "套"))
            }
            (PartLink::Uses, [name]) => {
                format!("「{name}」用着多的这份，移走后「{name}」会缺文件")
            }
            (PartLink::Uses, sets) => {
                format!("{}用着多的，移走后它们会缺文件", names(sets, "个"))
            }
            (PartLink::Beside, sets) => {
                format!("多的旁边有{}，可能用着它", names(sets, "个"))
            }
        })
    };
    let links = [PartLink::Member, PartLink::Uses, PartLink::Beside];
    links
        .into_iter()
        .filter_map(told)
        .collect::<Vec<_>>()
        .join("；")
}

fn stars(copy: &SameCopy) -> Option<String> {
    let rating = copy.rating.filter(|rating| *rating > 0.0)?;
    Some(match rating.fract() == 0.0 {
        true => format!("{rating:.0} 星"),
        false => format!("{rating:.1} 星"),
    })
}

fn tags(tags: &[&str]) -> String {
    match tags {
        [] => "没有标签".into(),
        tags if tags.len() > 3 => {
            let shown = tags[..2].iter().map(|tag| format!("「{tag}」"));
            let shown = shown.collect::<String>();
            format!("标签{shown}等 {} 个", tags.len())
        }
        tags => {
            let shown = tags.iter().map(|tag| format!("「{tag}」"));
            format!("标签{}", shown.collect::<String>())
        }
    }
}

fn tag_names(copy: &SameCopy) -> Vec<&str> {
    copy.picture.tags.iter().map(String::as_str).collect()
}

/// 只能看的库：写它自己的。
fn own_note(copy: &SameCopy) -> String {
    let tags = tags(&tag_names(copy));
    match stars(copy) {
        Some(stars) if copy.picture.tags.is_empty() => stars,
        Some(stars) => format!("{stars}，{tags}"),
        None => tags,
    }
}

/// 要留的那份：是不是最早收的，几星。
fn kept_note(group: &SameGroup, copy: &SameCopy) -> String {
    let earliest = group.kept_is_earliest && copy.picture.asset_id == group.kept;
    let first = earliest.then(|| "最早收的".to_string());
    let words = first.into_iter().chain(stars(copy)).collect::<Vec<_>>();
    match words.is_empty() {
        true => tags(&tag_names(copy)),
        false => words.join("，"),
    }
}

/// 多的那份：它有什么要带过去。`leftmost` 是留的那份排在最左边。
fn other_note(copy: &SameCopy, keep: &SameCopy, leftmost: bool) -> String {
    if copy.disk_file == keep.disk_file {
        return "同一个文件".into();
    }
    let held = |id: &str| {
        let mut held = keep.collections.iter();
        held.any(|item| item.collection_id == id)
    };
    let collections = copy.collections.iter();
    let collections = collections.filter(|item| !held(&item.collection_id));
    let collections = collections
        .map(|item| item.name.as_str())
        .collect::<Vec<_>>();
    if !collections.is_empty() {
        let kept = if leftmost {
            "左边这份"
        } else {
            "留下的那份"
        };
        return format!("在{}里，会换成{kept}", names(&collections, "个合集"));
    }
    if copy.picture.tags.is_empty() {
        return tags(&[]);
    }
    let own = tag_names(copy).into_iter();
    let new = own.filter(|tag| !keep.picture.tags.iter().any(|held| held == tag));
    let new = new.collect::<Vec<_>>();
    match new.is_empty() {
        true => "标签都已经有了".into(),
        false => format!("{}会并过去", tags(&new)),
    }
}

/// 看着像的一组在右边那一列怎么写：有几张，读到的头一样不同。
pub(super) fn near_fact(group: &SimilarGroup) -> String {
    let facts = &group.facts;
    let fact = match facts {
        SimilarFacts {
            same_ratio: Some(false),
            ..
        } => "比例不同".into(),
        SimilarFacts {
            same_pixels: Some(false),
            same_format: false,
            ..
        } => "尺寸和格式不同".into(),
        SimilarFacts {
            same_pixels: Some(false),
            ..
        } => "尺寸不同".into(),
        SimilarFacts {
            same_format: false, ..
        } => "格式不同".into(),
        SimilarFacts { seconds_apart, .. } => apart(*seconds_apart)
            .or_else(|| (facts.same_pixels == Some(true)).then(|| "尺寸一样".into()))
            .unwrap_or_default(),
    };
    match (group.members.len(), fact.is_empty()) {
        (0..=2, _) => fact,
        (many, true) => format!("{} 张", count(many)),
        (many, false) => format!("{} 张，{fact}", count(many)),
    }
}

/// 拍的时间隔多久，隔得久了就不提。
fn apart(seconds: Option<i64>) -> Option<String> {
    match seconds? {
        seconds @ 0..60 => Some(format!("前后差 {seconds} 秒")),
        seconds @ 60..3600 => Some(format!("前后差 {} 分钟", seconds / 60)),
        _ => None,
    }
}

/// 并排比时一张图下面的一行：是什么、写什么、要不要加粗。
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Fact {
    pub name: &'static str,
    pub value: String,
    pub strong: bool,
}

/// 并排比时一张图下面的几行。比别的大的、有第一张没有的标签的加粗。
pub(super) fn picture_facts(group: &SimilarGroup, picture: &DuplicatePicture) -> Vec<Fact> {
    let members = || group.members.iter();
    let area = pixels(picture);
    // 有一张没读到宽高就说不出哪张大。
    let read = members().all(|other| pixels(other).is_some());
    let largest = read
        && members().all(|other| pixels(other) <= area)
        && members().any(|other| pixels(other) < area);
    let level = members().all(|other| pixels(other) == area);
    let heaviest = level
        && members().all(|other| other.size_bytes <= picture.size_bytes)
        && members().any(|other| other.size_bytes < picture.size_bytes);
    let bytes = size(picture.size_bytes);
    let scale = match (picture.width, picture.height) {
        (Some(width), Some(height)) => format!("{width:.0} × {height:.0}，{bytes}"),
        _ => bytes,
    };
    let first = group.members.first().filter(|first| *first != picture);
    let added = first.is_some_and(|first| {
        let mut tags = picture.tags.iter();
        tags.any(|tag| !first.tags.contains(tag))
    });
    let mut facts = vec![
        Fact {
            name: "大小",
            value: scale,
            strong: largest || heaviest,
        },
        Fact {
            name: "格式",
            value: format_name(&picture.extension),
            strong: false,
        },
        Fact {
            name: "位置",
            value: folder_name(folder(&picture.path)).to_string(),
            strong: false,
        },
    ];
    facts.push(Fact {
        name: "标签",
        value: match picture.tags.is_empty() {
            true => "没有".into(),
            false => picture.tags.join("、"),
        },
        strong: added,
    });
    facts
}

fn format_name(extension: &str) -> String {
    let extension = extension.trim_start_matches('.').to_uppercase();
    match extension.as_str() {
        "JPG" | "JPE" | "JFIF" => "JPEG".into(),
        "TIF" => "TIFF".into(),
        "" => "没有扩展名".into(),
        _ => extension,
    }
}

#[cfg(test)]
#[path = "words_tests.rs"]
mod tests;
