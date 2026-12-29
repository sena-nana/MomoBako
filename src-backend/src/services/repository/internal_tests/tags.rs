//! 标签管理的测试：数得对、找得全，撤标签改动只撤当时增减的那几个。

use super::grouping::open;
use super::operation::{undo_operation, Bench};
use super::*;
use serde_json::json;

/// 一个资源库，标签用在素材、分组、智能文件夹、文件夹标签、监视规则和仓库动作里。
pub(super) struct Desk {
    pub(super) bench: Bench,
}

impl Desk {
    pub(super) fn new(name: &str) -> Self {
        let desk = Self {
            bench: Bench::new(name),
        };
        for (path, tags) in [
            ("图/a.png", &["角色", "蓝"][..]),
            ("图/b.png", &["人物", "角色"]),
            ("图/内/c.png", &["人物"]),
            ("别处/d.png", &["角色"]),
        ] {
            desk.tag(path, tags);
        }
        desk.bench.delete(&["别处/d.png"], None).expect("delete");
        desk
    }

    pub(super) fn state(&self) -> &RepositoryState {
        &self.bench.state
    }

    pub(super) fn repo_id(&self) -> String {
        self.bench.repo_id.clone()
    }

    fn batch(&self, path: &str, add: &[&str], remove: &[&str]) -> String {
        let list = |tags: &[&str]| tags.iter().map(|tag| tag.to_string()).collect();
        let done = self
            .state()
            .update_metadata_batch(MetadataBatchRequest {
                repo_id: self.repo_id(),
                asset_ids: vec![self.bench.id(path).to_string()],
                rating: None,
                adopt_candidates: false,
                add_tags: list(add),
                remove_tags: list(remove),
                patches: Vec::new(),
                group: None,
                link: None,
                source: None,
            })
            .expect("batch");
        done.operation_id.expect("operation")
    }

    pub(super) fn tag(&self, path: &str, tags: &[&str]) -> String {
        self.batch(path, tags, &[])
    }

    pub(super) fn untag(&self, path: &str, tags: &[&str]) -> String {
        self.batch(path, &[], tags)
    }

    pub(super) fn color(&self, tag: &str, color: &str) {
        self.state()
            .save_tag(TagSaveRequest {
                repo_id: self.repo_id(),
                name: tag.to_string(),
                color: Some(color.to_string()),
                group_id: None,
            })
            .expect("color");
    }

    /// 素材现在的标签，回收站里的也看得到。
    pub(super) fn tags(&self, original: &str) -> Vec<String> {
        let connection = open(self.state(), &self.bench.repo_id);
        let metadata = load_metadata_map(&connection, self.bench.id(original)).expect("metadata");
        let tags = metadata_tags_from_tag_groups(metadata.get("tagGroups"));
        let mut indexed = load_tags(&connection, self.bench.id(original)).expect("tags");
        let mut sorted = tags.clone();
        indexed.sort();
        sorted.sort();
        assert_eq!(indexed, sorted, "索引和元数据里的标签不一样");
        tags
    }

    pub(super) fn group(&self, id: &str, tags: &[&str]) {
        let connection = open(self.state(), &self.bench.repo_id);
        let library = library_of(self.state(), &self.bench.repo_id);
        connection
            .execute(
                "INSERT INTO tag_groups (tag_group_id, repo_id, name, sort_order, created_at, updated_at)
                 VALUES (?1, ?2, ?1, (SELECT COUNT(*) FROM tag_groups), '', '')",
                params![id, library],
            )
            .expect("group");
        for (index, tag) in tags.iter().enumerate() {
            connection
                .execute(
                    "INSERT INTO tag_group_members (tag_group_id, repo_id, tag, normalized_tag, sort_order)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![id, library, tag, tag.to_lowercase(), index as i64],
                )
                .expect("member");
        }
    }

    pub(super) fn smart_folder(&self, name: &str, condition: Condition) {
        self.state()
            .create_smart_folder(SmartFolderMutationRequest {
                repo_id: self.repo_id(),
                smart_folder_id: None,
                parent_id: None,
                name: name.to_string(),
                query: EntryQuery::of(condition),
                inherits: true,
            })
            .expect("smart folder");
    }

    pub(super) fn action(&self, id: &str, config: serde_json::Value, raw: serde_json::Value) {
        let connection = open(self.state(), &self.bench.repo_id);
        let library = library_of(self.state(), &self.bench.repo_id);
        connection
            .execute(
                "INSERT INTO repository_actions (action_id, repo_id, source, name, status, enabled,
                   raw_json, sort_order, created_at, updated_at)
                 VALUES (?1, ?2, 'eagle', ?1, 'ready', 1, ?3, 0, '', '')",
                params![id, library, json!({ "steps": [raw] }).to_string()],
            )
            .expect("action");
        connection
            .execute(
                "INSERT INTO repository_action_steps (step_id, action_id, repo_id, step_kind, label,
                   status, config_json, raw_json, sort_order)
                 VALUES (?1 || '-0', ?1, ?2, 'tagGroups.set', '', 'ready', ?3, ?4, 0)",
                params![id, library, config.to_string(), raw.to_string()],
            )
            .expect("step");
    }

    pub(super) fn folder_tags(&self, path: &str, tags: &[&str]) {
        self.state()
            .set_folder_tags(FolderTagsRequest {
                repo_id: self.repo_id(),
                path: path.to_string(),
                tags: tags.iter().map(|tag| tag.to_string()).collect(),
            })
            .expect("folder tags");
    }

    pub(super) fn watch(&self, folder: &str, tags: &[&str]) -> String {
        let source = self.bench.root.join("盯着");
        fs::create_dir_all(&source).expect("watched");
        self.state()
            .save_watch_rule(WatchRuleRequest {
                rule_id: None,
                repo_id: self.repo_id(),
                parent_path: folder.to_string(),
                source_path: source.to_string_lossy().into_owned(),
                tags: tags.iter().map(|tag| tag.to_string()).collect(),
                move_original: false,
                paused: true,
            })
            .expect("watch rule")
    }

    /// 把「角色」写进每一种地方。
    pub(super) fn everywhere(&self) {
        self.group("题材", &["人物", "街景"]);
        self.group("没人用的", &["角色", "空的"]);
        self.smart_folder("高评分参考", Condition::field("tags", "is", "角色"));
        self.smart_folder("别的", Condition::field("tags", "is", "蓝"));
        let raw = json!({ "type": "addTags", "tags": ["角色"] });
        self.action("整理新图", json!({ "tags": ["角色"] }), raw);
        self.folder_tags("图", &["角色", "收来的"]);
        self.watch("别处", &["角色"]);
    }
}

#[test]
fn a_tag_is_counted_and_found_in_every_place_that_names_it() {
    let desk = Desk::new("tags-describe");
    desk.everywhere();
    let state = desk.state();
    let repo_id = desk.repo_id();

    let list = state.list_tags(&repo_id).expect("list");
    let shown = list.tags.iter().map(|tag| {
        let group = tag.group_id.as_deref().unwrap_or("-");
        (tag.name.as_str(), tag.count, group)
    });
    let mut shown = shown.collect::<Vec<_>>();
    shown.sort();
    let mut expected = [
        ("人物", 2, "题材"),
        ("空的", 0, "没人用的"),
        ("蓝", 1, "-"),
        ("街景", 0, "题材"),
        ("角色", 2, "没人用的"),
    ];
    expected.sort();
    assert_eq!(shown, expected);
    let groups = list.groups.iter().map(|group| group.name.as_str());
    assert_eq!(groups.collect::<Vec<_>>(), ["题材", "没人用的"]);

    let found = state.describe_tag(&repo_id, " 角色 ").expect("describe");
    let used = found.used;
    assert_eq!((used.count, used.trashed_count), (2, 1));
    assert_eq!(used.samples.len(), 2);
    let names = |items: &[NamedItem]| {
        items
            .iter()
            .map(|item| item.name.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(names(&used.smart_folders), ["高评分参考"]);
    assert_eq!(names(&used.actions), ["整理新图"]);
    assert_eq!(used.folders, ["图"]);
    assert_eq!(used.watch_rules.len(), 1);
    assert_eq!(used.watch_rules[0].parent_path, "别处");

    let blue = state.describe_tag(&repo_id, "蓝").expect("describe").used;
    assert_eq!(
        (blue.count, blue.folders.len(), blue.actions.len()),
        (1, 0, 0)
    );
}

#[test]
fn a_change_is_counted_before_it_is_made() {
    let desk = Desk::new("tags-preview");
    let preview = |from: &[&str], into: Option<&str>| {
        desk.state().preview_tag_change(TagChangePreviewRequest {
            repo_id: desk.repo_id(),
            from: from.iter().map(|tag| tag.to_string()).collect(),
            into: into.map(str::to_string),
        })
    };
    let merge = preview(&["角色"], Some("人物")).expect("merge");
    assert_eq!((merge.used.count, merge.used.trashed_count), (2, 1));
    assert_eq!((merge.overlap, merge.result), (1, 3));
    // 新名字自己混在旧名字里不算。
    assert_eq!(preview(&["人物", "角色"], Some("人物")), Ok(merge));
    let many = preview(&["角色", "蓝"], Some("新的")).expect("rename");
    assert_eq!((many.used.count, many.overlap, many.result), (2, 0, 2));
    let gone = preview(&["角色"], None).expect("delete");
    assert_eq!((gone.used.count, gone.overlap, gone.result), (2, 0, 0));
    for (from, into) in [
        (&["人物"][..], Some("人物")),
        (&[], None),
        (&["角色"], Some(" ")),
    ] {
        assert!(preview(from, into).is_err(), "{from:?} {into:?}");
    }
}

/// 撤一次加标签：后来又加的留着，不挡着撤；重做也一样。
#[test]
fn undoing_tags_takes_back_only_what_was_added() {
    let desk = Desk::new("tags-undo");
    let added = desk.tag("图/a.png", &["夏天"]);
    desk.tag("图/a.png", &["后来的"]);
    let removed = desk.untag("图/a.png", &["角色"]);
    desk.tag("图/a.png", &["最后的"]);
    assert_eq!(desk.tags("图/a.png"), ["蓝", "夏天", "后来的", "最后的"]);

    let undo = |operation: &str| {
        let outcome = undo_operation(desk.state(), &desk.bench.repo_id, operation);
        assert_eq!((outcome.changed, outcome.failures), (1, Vec::new()));
        desk.tags("图/a.png")
    };
    assert_eq!(undo(&added), ["蓝", "后来的", "最后的"]);
    assert_eq!(undo(&removed), ["角色", "蓝", "后来的", "最后的"]);
    desk.bench.redo();
    assert_eq!(desk.tags("图/a.png"), ["蓝", "后来的", "最后的"]);
    desk.bench.redo();
    let tags = desk.tags("图/a.png");
    assert_eq!(tags, ["蓝", "夏天", "后来的", "最后的"]);
}
