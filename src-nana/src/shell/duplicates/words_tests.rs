//! 「重复的」页上的字：数目、能省多少、多的去哪，都照列表里读得到的写。

use super::super::super::acceptance::duplicate_scenes::{board, crowd, near_board, same_group};
use super::*;
use crate::backend::services::repository::{PartOf, SameFiles};

const MB: i64 = 1024 * 1024;

fn listed(groups: Vec<SameGroup>) -> SameList {
    SameList::new(SameFiles {
        groups,
        ..SameFiles::default()
    })
}

fn words_of(group: &SameGroup) -> (GroupWords, Vec<CopyWords>) {
    group_words(group, &group.kept, false, false)
}

/// 画板上那三组，一字不差。
#[test]
fn the_board_groups_read_as_drawn() {
    let files = board(0);
    let read = |at: usize| {
        let (group, copies) = words_of(&files.groups[at]);
        let copies = copies.into_iter().map(|copy| (copy.place, copy.note));
        (group, copies.collect::<Vec<_>>())
    };
    let (face, copies) = read(0);
    assert_eq!(face.title, "人物参考 04");
    assert_eq!(face.amount, "3 份一样，各 2.3 MB");
    assert_eq!(face.fate, "「夏日企划」和「下载」里的进回收站");
    let said = |place: &str, note: &str| (place.to_string(), note.to_string());
    assert_eq!(
        copies,
        [
            said("角色与人物", "最早收的，4 星"),
            said("夏日企划", "标签「参考」会并过去"),
            said("下载", "没有标签"),
        ]
    );
    let (_, copies) = read(1);
    assert_eq!(copies[1].1, "在「投稿候选」里，会换成左边这份");
    let (coast, copies) = read(2);
    assert_eq!(coast.amount, "2 份，磁盘上其实只占一份");
    assert_eq!(coast.fate, "并完「视频素材」改成合集");
    assert_eq!(copies[1].1, "同一个文件");
}

/// 清空回收站后才省空间；只占一份的不省，也不说省。
#[test]
fn freed_space_counts_files_on_disk() {
    let two = same_group("two", 3 * MB, &[("甲/a.png", &[]), ("乙/a.png", &[])]);
    let mut linked = same_group("linked", 9 * MB, &[("甲/b.png", &[]), ("乙/b.png", &[])]);
    linked.copies[1].disk_file = 0;
    let about = |groups: Vec<SameGroup>| {
        let list = listed(groups);
        same_about(&list, &list.together(&Default::default()))
    };
    let both = about(vec![two, linked.clone()]);
    assert!(both.contains("清空后能省 3.0 MB"), "{both}");
    let only = about(vec![linked]);
    assert!(
        only.contains("不省空间") && !only.contains("能省"),
        "{only}"
    );
}

/// 会拆散别的东西的不进「全部并好」，改留它自己那份就不会拆，又算进来。
#[test]
fn groups_that_break_a_set_are_left_out() {
    let mut group = same_group("map", MB, &[("图/木纹.png", &[]), ("模型/木纹.png", &[])]);
    group.copies[1].picture.part_of = Some(PartOf {
        id: "chair".into(),
        name: "椅子".into(),
        link: PartLink::Member,
    });
    let (words, _) = words_of(&group);
    assert_eq!(
        words.torn,
        "多的这份是「椅子」里的，移走后「椅子」可能缺文件"
    );
    let own = group.copies[1].picture.asset_id.clone();
    assert!(group_words(&group, &own, false, false).0.torn.is_empty());

    let list = listed(vec![group.clone()]);
    let left = list.together(&Default::default());
    assert_eq!((left.groups, left.freeable, left.apart), (0, 0, 1));
    assert_eq!(apart_groups(&left), "1 组都有成套东西里的，要逐组定。");
    let chosen = [(group.key.clone(), own)].into_iter().collect();
    assert_eq!(list.together(&chosen).groups, 1);
}

/// 读到真的引用说会缺，猜的说可能；几种都有时分开说。
#[test]
fn how_sure_a_set_is_follows_how_it_was_known() {
    let part_of = |name: &str, link| PartOf {
        id: name.into(),
        name: name.into(),
        link,
    };
    let (uses, beside) = (
        part_of("椅子.gltf", PartLink::Uses),
        part_of("椅子.fbx", PartLink::Beside),
    );
    assert_eq!(
        missed(&uses),
        "「椅子.gltf」用着它，移走后「椅子.gltf」会缺文件"
    );
    assert_eq!(missed(&beside), "旁边有「椅子.fbx」，可能用着它");
    let copies: [(&str, &[&str]); 3] = [("a/图.png", &[]), ("b/图.png", &[]), ("c/图.png", &[])];
    let mut group = same_group("a", MB, &copies);
    group.copies[1].picture.part_of = Some(beside);
    group.copies[2].picture.part_of = Some(uses);
    assert_eq!(
        words_of(&group).0.torn,
        "「椅子.gltf」用着多的这份，移走后「椅子.gltf」会缺文件；多的旁边有「椅子.fbx」，可能用着它"
    );
}

/// 一次画不完的写清一共几张、先比几张、剩几张，进回收站的只有画出来的。
#[test]
fn a_large_group_says_how_many_are_left() {
    let words = compared(&crowd(40).groups[0], Closeness::Very, None, "");
    assert!(
        words[0].ends_with("一共 40 张，先比画出来的 24 张，剩下 16 张留在组里接着比。"),
        "{}",
        words[0]
    );
    assert!(
        words[1].starts_with("留一张，画出来的其余 23 张进回收站"),
        "{}",
        words[1]
    );
}

/// 来源自己管文件的库：名字用来源给的，不说会进回收站。
#[test]
fn a_managed_library_is_only_looked_at() {
    let mut list = listed(board(0).groups);
    list.files.managed_by = Some("某个来源".into());
    let about = same_about(&list, &list.together(&Default::default()));
    assert_eq!(
        about,
        "这个库的文件由「某个来源」管，只能看，不能在这里并。"
    );
    let group = &list.files.groups[0];
    let (words, copies) = group_words(group, &group.kept, true, false);
    assert!(words.fate.is_empty() && words.torn.is_empty());
    assert!(copies.iter().all(|copy| !copy.note.contains("并")));
}

/// 同名的文件夹写全路径，同一个文件夹里的写文件名。
#[test]
fn places_tell_the_copies_apart() {
    let clash = same_group("a", MB, &[("春/图/a.png", &[]), ("夏/图/a.png", &[])]);
    let (_, copies) = words_of(&clash);
    assert_eq!((&*copies[0].place, &*copies[1].place), ("春/图", "夏/图"));
    let beside = same_group("b", MB, &[("图/b.png", &[]), ("图/b (1).png", &[])]);
    let (words, copies) = words_of(&beside);
    assert_eq!(copies[1].place, "b (1).png");
    assert_eq!(words.fate, "「b (1).png」进回收站");
    let root = same_group("c", MB, &[("c.png", &[]), ("图/c.png", &[])]);
    assert_eq!(words_of(&root).1[0].place, "最外层");
}

/// 没看完时照实说看了多少张，不说没有。
#[test]
fn unfinished_looking_is_said() {
    let mut list = near_board();
    assert!(looked(&list).is_empty());
    list.pending = 860;
    assert_eq!(looked(&list), "1,284 张图看了 424 张，还在看。");
    list.groups.clear();
    assert_eq!(near_title(Some(&list)), "看着像的");
    list.pending = 0;
    assert_eq!(near_title(Some(&list)), "没有看着像的");
}

/// 并排比只写读到的：哪张大、差几秒，读不到的不写。
#[test]
fn only_facts_that_were_read_are_told() {
    let list = near_board();
    let facts = list.groups.iter().map(near_fact).collect::<Vec<_>>();
    assert_eq!(
        facts,
        [
            "尺寸和格式不同",
            "比例不同",
            "尺寸一样",
            "尺寸一样",
            "3 张，前后差 2 秒",
            "格式不同"
        ]
    );
    let poster = &list.groups[0];
    let words = compared(poster, Closeness::Very, None, "");
    assert_eq!(
        words,
        [
            "看着一样，左边的大。",
            "留一张，另一张进回收站，标签和来历并过来，能撤；",
            "或者"
        ]
    );
    let first = picture_facts(poster, &poster.members[0]);
    assert_eq!(first[0].value, "3000 × 4000，6.8 MB");
    assert!(first[0].strong && !first[3].strong);
    let second = picture_facts(poster, &poster.members[1]);
    assert!(!second[0].strong && second[3].strong, "标签是左边没有的");
    assert_eq!(second[1].value, "JPEG");

    let mut unknown = poster.clone();
    for member in &mut unknown.members {
        (member.width, member.height) = (None, None);
    }
    unknown.facts = SimilarFacts {
        same_format: true,
        ..SimilarFacts::default()
    };
    assert_eq!(near_fact(&unknown), "");
    assert_eq!(
        compared(&unknown, Closeness::Somewhat, None, "")[0].find("大"),
        None
    );
}

/// 有一张没读到宽高时，不说哪张大，也不加粗。
#[test]
fn an_unread_size_is_not_zero() {
    let mut poster = near_board().groups[0].clone();
    (poster.members[1].width, poster.members[1].height) = (None, None);
    poster.facts.same_pixels = None;
    let words = compared(&poster, Closeness::Very, None, "");
    assert_eq!(words[0], "看着一样。");
    let facts = picture_facts(&poster, &poster.members[0]);
    assert!(!facts[0].strong);
}

/// 时间的写法不一样也按真的先后，不比字符串。
#[test]
fn the_earliest_copy_is_told_by_the_backend() {
    let mut group = same_group("a", MB, &[("春/a.png", &[]), ("夏/a.png", &[])]);
    group.copies[0].added_at = Some("2026-01-01T16:00:00+08:00".into());
    group.copies[1].added_at = Some("2026-01-01T09:00:00Z".into());
    assert_eq!(words_of(&group).1[0].note, "最早收的");
    group.kept_is_earliest = false;
    group.copies[1].added_at = Some("2026-01-01T07:00:00+08:00".into());
    assert_eq!(words_of(&group).1[0].note, "没有标签");
}

/// 名字很长时缩短中间，最后「要逐组定」不会被挤出去。
#[test]
fn a_long_name_keeps_both_ends() {
    let long = format!("{}第三版 定稿.html", "夏日企划的网页说明".repeat(9));
    assert!(long.chars().count() >= 90);
    let files = |name: &str, count| UnseenFiles {
        count,
        name: name.into(),
    };
    assert_eq!(
        unseen(&files(&long, 1)),
        "「夏日企划的网页说明夏日企划…三版 定稿.html」打不开或者太大，不知道用没用着它们，要逐组定。"
    );
    assert!(
        unseen(&files(&long, 12))
            .starts_with("「夏日企划的网页说明夏日企划…三版 定稿.html」等 12 个文件")
    );
    assert!(unseen(&files("说明.html", 1)).starts_with("「说明.html」打不开"));
    let doubtful = SimilarPictures {
        unseen: Some(files(&long, 1)),
        ..SimilarPictures::default()
    };
    assert_eq!(doubt(&doubtful).chars().count(), 24 + 2 + 18);
}

#[test]
fn short_names_stay_short() {
    for name in [
        "字".repeat(24),
        "字".repeat(300),
        format!("{}.{}", "a".repeat(40), "b".repeat(40)),
        format!("{}.photoshop", "字".repeat(80)),
        format!(".{}", "字".repeat(80)),
    ] {
        let short = short_name(&name);
        assert_eq!(short.chars().count(), 24, "{short}");
    }
    assert!(short_name(&format!("{}.photoshop", "字".repeat(80))).ends_with("字字字.photoshop"));
}
