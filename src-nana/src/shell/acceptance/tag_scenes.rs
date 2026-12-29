//! 标签的对照场景，照画板 OrgTags、OrgMerge、OrgBack、OrgOld 和 OrgSource：标签页、并过去以前的卡片、没写完的、
//! 打出旧名字，和一次改好几项的来源。结果都照真实消息送回，编号从排下的请求里取。

use crate::backend::services::mutsuki_runner::PROTOCOL_TAG_CHANGE;
use crate::backend::services::repository::{
    LinkChangePreview, LinkChangeSample, NamedItem, ResolvedTag, TagChangeFailure,
    TagChangePreview, TagChangeRequest, TagChangeResponse, TagDescription, TagEntry, TagGroupEntry,
    TagList, TagSample, TagUse, TaskProgressSnapshot, UnfinishedTagChange,
};

use super::super::files::source_edit::{SourceEditMessage, SourceField};
use super::super::files::{BatchMessage, FilesEffect, FilesMessage};
use super::super::tags::change::{ChangeMessage, change_message};
use super::super::tags::old_name::{OldNameMessage, old_name_message};
use super::super::tags::{TagField, TagsEffect, TagsMessage, tags_message};
use super::super::{ShellMessage, ShellViewModel, WorkspacePanel};
use super::Scene;
use super::base_scene::{Base, SourceState, dir, file};
use super::files_scenes::{metadata_scene, multi_select_scene};

/// 截图里的缩略图。
const COVER: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/cover.png");

/// 本面板的离屏对照场景。
pub(super) const SCENES: &[Scene] = &[
    ("tags-page", page_scene),
    ("tags-plain", || page(list(Vec::new()))),
    ("tags-empty", || page(TagList::default())),
    ("tags-merge", || card_scene(Some("人物"))),
    ("tags-delete", || card_scene(None)),
    ("tags-stuck", stuck_scene),
    ("tags-running", running_scene),
    ("tags-rename", || editing_scene(TagField::Name)),
    ("tags-rename-old", rename_old_scene),
    ("tags-merge-pick", || editing_scene(TagField::Merge)),
    ("tags-group-pick", || editing_scene(TagField::Group)),
    ("tags-color-pick", || editing_scene(TagField::Color)),
    ("tags-group-edit", group_scene),
    ("tag-old-name", old_name_scene),
    ("tag-old-name-many", old_name_many_scene),
    ("source-edit", || source_scene(false)),
    ("source-edit-set", || source_scene(true)),
];

/// 画板上的 24 个标签，分 4 组。
const GROUPS: [(&str, &str, &[(&str, usize)]); 5] = [
    (
        "题材",
        "#3f6fa8",
        &[
            ("人物", 46),
            ("服装", 31),
            ("姿势", 22),
            ("街景", 28),
            ("海边", 17),
            ("植物", 14),
            ("建筑", 12),
            ("食物", 6),
        ],
    ),
    (
        "画法",
        "#5e8c61",
        &[
            ("平涂", 52),
            ("厚涂", 19),
            ("线稿", 27),
            ("像素", 8),
            ("水彩", 11),
        ],
    ),
    (
        "颜色",
        "#c8553d",
        &[("暖色", 64), ("冷色", 41), ("低饱和", 23), ("黑白", 16)],
    ),
    (
        "进度",
        "#7a5aa0",
        &[("已用过", 38), ("待整理", 9), ("要授权", 4)],
    ),
    (
        "",
        "",
        &[("角色", 29), ("2024", 12), ("ref", 8), ("常用", 7)],
    ),
];

fn list(unfinished: Vec<UnfinishedTagChange>) -> TagList {
    let named = |id: &str| (!id.is_empty()).then(|| format!("group-{id}"));
    let groups = GROUPS.iter().filter(|(name, ..)| !name.is_empty());
    let tags = GROUPS.iter().flat_map(|(group, _, tags)| {
        tags.iter().map(move |(name, count)| TagEntry {
            name: name.to_string(),
            count: *count,
            group_id: named(group),
            color: None,
        })
    });
    TagList {
        groups: groups
            .map(|(name, color, tags)| TagGroupEntry {
                group_id: named(name).unwrap_or_default(),
                name: name.to_string(),
                color: Some(color.to_string()),
                tags: tags.iter().map(|(name, _)| name.to_string()).collect(),
            })
            .collect(),
        tags: tags.collect(),
        unfinished,
    }
}

fn tags(message: TagsMessage) -> ShellMessage {
    tags_message(message)
}

fn loaded(model: &mut ShellViewModel, list: TagList) {
    let generation = model.tags.generation();
    let result = Ok(list);
    model.reduce(tags(TagsMessage::Loaded { generation, result }));
    model.tags.take_effects();
}

fn base() -> Base {
    Base {
        entries: vec![dir("夏日企划"), dir("音声"), dir("想看的番")],
        ..Base::default()
    }
}

/// 进到标签页，标签已经读好。
fn page(list: TagList) -> ShellViewModel {
    open(base(), list)
}

fn open(base: Base, list: TagList) -> ShellViewModel {
    let mut model = base.model();
    model.reduce(ShellMessage::SetWorkspacePanel(WorkspacePanel::Tags));
    loaded(&mut model, list);
    model
}

fn named(name: &str) -> NamedItem {
    NamedItem {
        id: name.into(),
        name: name.into(),
    }
}

fn select(model: &mut ShellViewModel, name: &str) {
    let samples = ["04", "01", "05", "02"].map(|number| TagSample {
        asset_id: format!("person-{number}"),
        path: format!("夏日企划/人物参考 {number}.png"),
        thumbnail_path: Some(COVER.into()),
    });
    model.reduce(tags(TagsMessage::Select(name.into())));
    model.reduce(tags(TagsMessage::Described {
        repo_id: model.workspace.active_repo_id.clone().unwrap_or_default(),
        name: name.into(),
        result: Ok(TagDescription {
            name: name.into(),
            old_names: vec!["人像".into()],
            used: TagUse {
                count: 46,
                samples: samples.to_vec(),
                smart_folders: vec![named("高评分参考")],
                folders: vec!["夏日企划".into()],
                ..TagUse::default()
            },
        }),
    }));
    model.tags.take_effects();
}

/// OrgTags：选着「人物」，刚把「海滩」并进「海边」。
fn page_scene() -> ShellViewModel {
    let mut model = page(list(Vec::new()));
    let ask = |from: &str, into: &str| ChangeMessage::Ask {
        from: from.into(),
        into: Some(into.into()),
    };
    model.reduce(change_message(ask("海滩", "海边")));
    model.reduce(change_message(ChangeMessage::Confirm));
    let request = running(&mut model);
    finished(&mut model, request, 5, None);
    loaded(&mut model, list(Vec::new()));
    select(&mut model, "人物");
    model
}

/// 正交出去的那次改动。
fn running(model: &mut ShellViewModel) -> TagChangeRequest {
    let effects = model.tags.take_effects().into_iter();
    let mut runs = effects.filter_map(|effect| match effect {
        TagsEffect::Run(request) => Some(request),
        _ => None,
    });
    runs.next().unwrap_or_else(|| {
        eprintln!("Nana 标签场景没有交出改动");
        TagChangeRequest {
            repo_id: String::new(),
            from: Vec::new(),
            into: None,
            merge: false,
            change_id: None,
        }
    })
}

fn finished(
    model: &mut ShellViewModel,
    request: TagChangeRequest,
    changed: usize,
    change_id: Option<String>,
) {
    let response = TagChangeResponse {
        repo_id: request.repo_id.clone(),
        operation_id: Some("op-merge".into()),
        change_id,
        changed,
        failures: Vec::new(),
    };
    let result = Ok(response);
    model.reduce(change_message(ChangeMessage::Finished { request, result }));
}

/// OrgMerge：「角色」拖到「人物」上，或者点了「删掉这个标签」。
fn card_scene(into: Option<&str>) -> ShellViewModel {
    let mut model = page(list(Vec::new()));
    model.reduce(change_message(ChangeMessage::Ask {
        from: "角色".into(),
        into: into.map(str::to_string),
    }));
    let used = TagUse {
        count: 29,
        trashed_count: 2,
        smart_folders: vec![named("高评分参考")],
        folders: vec!["想看的番".into()],
        actions: vec![named("整理新图")],
        ..TagUse::default()
    };
    let result = Ok(TagChangePreview {
        used,
        overlap: into.map_or(0, |_| 7),
        result: into.map_or(0, |_| 68),
    });
    let ask = model.tags.change.ask_id();
    model.reduce(change_message(ChangeMessage::Previewed { ask, result }));
    model.tags.take_effects();
    model
}

/// 没写完的那次合并。
fn unfinished(failures: Vec<TagChangeFailure>) -> Vec<UnfinishedTagChange> {
    vec![UnfinishedTagChange {
        change_id: "change-1".into(),
        operation_id: "op-merge".into(),
        from: vec!["角色".into()],
        into: Some("人物".into()),
        failures,
    }]
}

/// OrgBack：挂着的 Eagle 库里有 3 项没写回去。
fn stuck_scene() -> ShellViewModel {
    let failure = |path: &str, error: &str| TagChangeFailure {
        asset_id: path.replace('/', "-"),
        path: path.into(),
        error: error.into(),
    };
    let failures = vec![
        failure("旧城立面.png", "文件正被别的程序用着"),
        failure("晨雾山谷.png", "文件正被别的程序用着"),
        failure("人物参考 01.png", "只读，改不了"),
    ];
    let covered = |path: &str| {
        let mut entry = file(path, 1024);
        entry.thumbnail_path = Some(COVER.into());
        entry
    };
    let base = Base {
        name: "Eagle 图库",
        entries: failures.iter().map(|item| covered(&item.path)).collect(),
        source: Some(SourceState {
            plugin_id: "momobako.source.eagle-library",
            kind: "eagle-library",
            cache_path: "",
            logged_in: true,
            login_expired: false,
        }),
        ..Base::default()
    };
    let mut model = open(base, list(Vec::new()));
    model.reduce(change_message(ChangeMessage::Ask {
        from: "角色".into(),
        into: Some("人物".into()),
    }));
    model.reduce(change_message(ChangeMessage::Confirm));
    let request = running(&mut model);
    finished(&mut model, request, 26, Some("change-1".into()));
    loaded(&mut model, list(unfinished(failures)));
    model
}

/// 正写着，写到第 26 项。
fn running_scene() -> ShellViewModel {
    let mut model = page(list(Vec::new()));
    model.reduce(change_message(ChangeMessage::Ask {
        from: "角色".into(),
        into: Some("人物".into()),
    }));
    model.reduce(change_message(ChangeMessage::Confirm));
    model.tags.take_effects();
    let progress = TaskProgressSnapshot {
        task_id: "task-tags".into(),
        protocol_id: PROTOCOL_TAG_CHANGE.into(),
        status: "running".into(),
        phase: None,
        label: None,
        current: Some(26),
        total: Some(29),
        percent: Some(89.0),
        error: None,
        updated_at: super::base_scene::NOW.into(),
    };
    model.reduce(ShellMessage::TaskProgressLoaded(vec![progress]));
    loaded(&mut model, list(unfinished(Vec::new())));
    model
}

/// 选着「人物」，正改它的一处。
fn editing_scene(field: TagField) -> ShellViewModel {
    let mut model = page(list(Vec::new()));
    select(&mut model, "人物");
    model.reduce(tags(TagsMessage::Edit(field, "人物".into())));
    model
}

/// 给「人物」改名，打的是并过的旧名字。
fn rename_old_scene() -> ShellViewModel {
    let mut model = editing_scene(TagField::Name);
    let (field, of) = (TagField::Name, "人物".to_string());
    let typed = TagsMessage::SetDraft(field, of.clone(), "海滩".into());
    model.reduce(tags(typed));
    model.reduce(tags(TagsMessage::Commit(field, of)));
    merged(&mut model, "海边");
    model
}

/// 点开「题材」这一组。
fn group_scene() -> ShellViewModel {
    let mut model = page(list(Vec::new()));
    let of = "group-题材".to_string();
    model.reduce(tags(TagsMessage::Edit(TagField::GroupName, of)));
    model
}

/// 后端答复：打的名字已经并进 `now` 了。
fn merged(model: &mut ShellViewModel, now: &str) {
    let ask = model.tags.old_name.ask_id();
    let result = Ok(ResolvedTag {
        name: now.into(),
        merged_into: Some(now.into()),
    });
    model.reduce(old_name_message(OldNameMessage::Resolved { ask, result }));
    model.tags.take_effects();
}

/// OrgOld：单件详情里打出「角色」，它已经并进「封面」了，这一项已经有「封面」。
fn old_name_scene() -> ShellViewModel {
    let mut model = metadata_scene();
    for message in [
        FilesMessage::TagMenuToggled(true),
        FilesMessage::SetTagDraft("角色".into()),
        FilesMessage::SubmitTagDraft("角色".into()),
    ] {
        model.reduce(ShellMessage::Files(message));
    }
    merged(&mut model, "封面");
    model
}

/// 选了几项时打出「角色」。
fn old_name_many_scene() -> ShellViewModel {
    let mut model = multi_select_scene();
    for message in [
        BatchMessage::SetTagDraft("角色".into()),
        BatchMessage::SubmitTagDraft("角色".into()),
    ] {
        model.reduce(ShellMessage::Files(FilesMessage::Batch(message)));
    }
    merged(&mut model, "人物");
    model
}

/// OrgSource：选了几项，换掉网址里的一段；`set` 时都写成一个。
fn source_scene(set: bool) -> ShellViewModel {
    let mut model = multi_select_scene();
    let send = |model: &mut ShellViewModel, message| {
        model.reduce(ShellMessage::Files(FilesMessage::SourceEdit(message)));
    };
    send(&mut model, SourceEditMessage::Open);
    let id = model.source_edits.last_id();
    if set {
        let how = super::super::files::source_edit::SourceHow::Set;
        send(&mut model, SourceEditMessage::SetHow(id, how));
        let address = "https://example.com/works".into();
        let typed = SourceEditMessage::Type(id, SourceField::Address, address);
        send(&mut model, typed);
    } else {
        for (field, text) in [
            (SourceField::From, "old.example.com"),
            (SourceField::To, "example.com/works"),
        ] {
            send(&mut model, SourceEditMessage::Type(id, field, text.into()));
        }
    }
    // 打第二处时第一次还没算回来，答复以后又问一次。
    answer_previews(&mut model, set);
    answer_previews(&mut model, set);
    model
}

/// 替后端答复排着的来源预览：头两项会改，别的没有来源。
fn answer_previews(model: &mut ShellViewModel, set: bool) {
    for effect in model.files.take_effects() {
        let FilesEffect::PreviewSource { request, ask } = effect else {
            continue;
        };
        let samples = request.asset_ids.iter().enumerate();
        let samples = samples.map(|(index, asset_id)| {
            let has = index < 2;
            let number = ["2041", "1977"].get(index).copied().unwrap_or_default();
            LinkChangeSample {
                asset_id: asset_id.clone(),
                before: has.then(|| format!("https://old.example.com/{number}")),
                after: has.then(|| match set {
                    true => "https://example.com/works".into(),
                    false => format!("https://example.com/works/{number}"),
                }),
                more: usize::from(index == 1),
                error: None,
            }
        });
        let samples = samples.collect::<Vec<_>>();
        let result = Ok(LinkChangePreview {
            changed: samples.iter().filter(|item| item.after.is_some()).count(),
            unchanged: samples.iter().filter(|item| item.after.is_none()).count(),
            refused: 0,
            samples,
        });
        model.reduce(ShellMessage::Files(FilesMessage::SourceEdit(
            SourceEditMessage::Previewed { ask, result },
        )));
    }
}
