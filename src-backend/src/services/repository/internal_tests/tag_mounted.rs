//! 挂载的资源库里改标签：每件先写回来源，写不回去的列出来，再跑一次只做剩下的；撤销也写回去；
//! 来源里还是旧名字的读进来就是新名字。

use super::grouping::open;
use super::tag_change::{everything, run};
use super::test_plugin::{install_test_source, TEST_SOURCE};
use super::*;
use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::rc::Rc;

/// 来源里的内容，和这会儿写不进去的地方。
#[derive(Default)]
struct Source {
    items: BTreeMap<String, Vec<String>>,
    groups: Vec<(String, Vec<String>)>,
    smart_folder: Option<Value>,
    refused: BTreeSet<String>,
    refuses_state: bool,
    writes: usize,
    state_writes: usize,
    /// 写完这一处就断电：素材的路径，或者整份内容（`STATE`）。
    crash: Option<&'static str>,
}

const STATE: &str = "metadata.json";

const NOW: &str = "2026-01-01T00:00:00Z";

impl Source {
    fn answer(&mut self, method: &str, request: &Value) -> Result<Value, String> {
        Ok(match method {
            "filesystem.listFiles" => {
                let file = |(path, tags): (&String, &Vec<String>)| {
                    json!({
                        "relativePath": path, "filename": path, "extension": "png",
                        "sizeBytes": 3, "modifiedAt": NOW, "isVirtual": true, "tags": tags,
                        "localAbsolutePath": format!("/没有/{path}"),
                    })
                };
                self.items.iter().map(file).collect()
            }
            "filesystem.listTree" | "filesystem.listDirectory" => json!([]),
            "filesystem.describeRepositoryState" => json!({
                "directoryMetadataByPath": {}, "quickAccess": [],
                "tagGroups": self.groups.iter().map(|(name, tags)| json!({
                    "tagGroupId": name, "name": name, "tags": tags,
                })).collect::<Vec<_>>(),
                "smartFolders": self.smart_folder.iter().collect::<Vec<_>>(),
                "repositoryActions": [], "trashEntries": [],
            }),
            "filesystem.writeAssetMetadata" => {
                let path = request["path"].as_str().expect("path");
                if self.refused.contains(path) {
                    return Err("磁盘写不进去".to_string());
                }
                self.writes += 1;
                let tags = metadata_tags_from_tag_groups(request["metadata"].get("tagGroups"));
                self.items.insert(path.to_string(), tags);
                if self.crash.is_some_and(|crash| crash == path) {
                    self.crash = None;
                    panic!("写完「{path}」断电");
                }
                json!({})
            }
            "filesystem.writeRepositoryState" => {
                if self.refuses_state {
                    return Err("metadata.json 写不进去".to_string());
                }
                let groups = request["tagGroups"].as_array().expect("groups");
                self.groups = groups
                    .iter()
                    .map(|group| {
                        let tags = metadata_tags_from_tag_groups(group.get("tags"));
                        (group["name"].as_str().expect("name").to_string(), tags)
                    })
                    .collect();
                self.smart_folder = request["smartFolders"].get(0).cloned();
                self.state_writes += 1;
                if self.crash == Some(STATE) {
                    self.crash = None;
                    panic!("写完整份内容断电");
                }
                json!({})
            }
            _ => json!({}),
        })
    }

    fn tags(&self, path: &str) -> Vec<&str> {
        let mut tags = self.items[path].iter().map(String::as_str);
        let mut tags = tags.by_ref().collect::<Vec<_>>();
        tags.sort_unstable();
        tags
    }
}

/// 一个挂载的资源库：三件素材、一个标签组、一个智能文件夹，都写着「角色」。
struct Mounted {
    desk: super::tags::Desk,
    repo_id: String,
    source: Rc<RefCell<Source>>,
}

impl Mounted {
    fn new(name: &str) -> Self {
        let desk = super::tags::Desk::new(name);
        let list = |tags: &[&str]| tags.iter().map(|tag| tag.to_string()).collect::<Vec<_>>();
        let source = Rc::new(RefCell::new(Source {
            items: BTreeMap::from([
                ("a.png".to_string(), list(&["角色", "蓝"])),
                ("b.png".to_string(), list(&["人物", "角色"])),
                ("c.png".to_string(), list(&["角色"])),
            ]),
            groups: vec![("题材".to_string(), list(&["街景", "角色"]))],
            smart_folder: Some(json!({
                "smartFolderId": "smart", "repoId": "", "parentId": null, "name": "高评分参考",
                "query": EntryQuery::of(Condition::field("tags", "is", "角色")),
                "inherits": true, "detachedByUpgrade": false, "sortOrder": 0,
                "createdAt": NOW, "updatedAt": NOW,
            })),
            ..Source::default()
        }));
        let answering = source.clone();
        install_test_source(&desk.state().root, move |method, request| {
            answering.borrow_mut().answer(method, request)
        });
        let created = desk
            .state()
            .create_repository(RepositoryMutationRequest {
                repo_id: None,
                name: "挂载的".to_string(),
                path: "test-source://library".to_string(),
                backend_plugin_id: Some(TEST_SOURCE.to_string()),
                backend_config: None,
                skip_initial_sync: false,
            })
            .expect("mounted library");
        Self {
            desk,
            repo_id: created.repository.repo_id,
            source,
        }
    }

    fn change(&self, from: &[&str], into: Option<&str>) -> TagChangeResponse {
        self.run(TagChangeRequest {
            repo_id: self.repo_id.clone(),
            from: from.iter().map(|tag| tag.to_string()).collect(),
            into: into.map(str::to_string),
            merge: true,
            change_id: None,
        })
    }

    fn resume(&self, change_id: &str) -> TagChangeResponse {
        self.run(TagChangeRequest {
            repo_id: self.repo_id.clone(),
            change_id: Some(change_id.to_string()),
            ..TagChangeRequest::default()
        })
    }

    fn run(&self, request: TagChangeRequest) -> TagChangeResponse {
        run(&self.desk, request, &NeverCancelled).expect("change")
    }

    fn undo(&self, operation: &str) -> OperationOutcome {
        super::operation::undo_operation(self.desk.state(), &self.repo_id, operation)
    }

    fn sync(&self) {
        self.desk
            .state()
            .sync_repository(SyncRequest {
                repo_id: self.repo_id.clone(),
            })
            .expect("sync");
    }

    /// 这边的标签：路径 → 标签，索引和元数据一样。
    fn here(&self) -> BTreeMap<String, Vec<String>> {
        let connection = open(self.desk.state(), &self.repo_id);
        let mut statement = connection
            .prepare("SELECT asset_id, path FROM assets")
            .expect("sql");
        let rows = statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .expect("assets");
        rows.map(|row| {
            let (id, path) = row.expect("row");
            let mut indexed = load_tags(&connection, &id).expect("tags");
            let metadata = load_metadata_map(&connection, &id).expect("metadata");
            let mut tags = metadata_tags_from_tag_groups(metadata.get("tagGroups"));
            indexed.sort();
            tags.sort();
            assert_eq!(indexed, tags, "{path}：索引和元数据不一样");
            (path, tags)
        })
        .collect()
    }

    fn same_as_source(&self) {
        let source = self.source.borrow();
        for (path, tags) in self.here() {
            assert_eq!(source.tags(&path), tags, "{path}：和来源不一样");
        }
    }
}

#[test]
fn a_mounted_library_is_written_back_one_by_one() {
    let mounted = Mounted::new("tags-mounted");
    mounted.same_as_source();
    let other = everything(&mounted.desk);
    let before = mounted.here();
    mounted
        .source
        .borrow_mut()
        .refused
        .insert("b.png".to_string());
    let half = mounted.change(&["角色"], Some("人物"));
    assert_eq!((half.changed, half.failures.len()), (2, 1));
    assert_eq!(half.failures[0].path, "b.png");
    assert!(half.failures[0].error.contains("写不进去"));
    mounted.same_as_source();
    {
        let source = mounted.source.borrow();
        assert_eq!(
            source.groups[0].1,
            ["街景", "角色"],
            "素材没改完，别的先不动"
        );
    }
    let list = mounted
        .desk
        .state()
        .list_tags(&mounted.repo_id)
        .expect("list");
    assert_eq!(list.unfinished[0].failures, half.failures);
    let change_id = half.change_id.expect("unfinished");

    // 还是写不进去：没有多做，也没有丢。
    let again = mounted.resume(&change_id);
    assert_eq!((again.changed, again.failures.len()), (0, 1));
    assert_eq!(again.operation_id, half.operation_id);

    mounted.source.borrow_mut().refused.clear();
    mounted.source.borrow_mut().refuses_state = true;
    let state = mounted.resume(&change_id);
    assert_eq!((state.changed, state.failures.len()), (1, 1));
    assert_eq!(state.failures[0].asset_id, "");
    assert!(state.change_id.is_some());

    mounted.source.borrow_mut().refuses_state = false;
    let writes = mounted.source.borrow().writes;
    let done = mounted.resume(&change_id);
    assert_eq!(
        (done.changed, done.change_id, done.failures.len()),
        (0, None, 0)
    );
    assert_eq!(done.operation_id, half.operation_id);
    mounted.same_as_source();
    {
        let source = mounted.source.borrow();
        assert_eq!(source.writes, writes, "素材不再写一遍");
        assert_eq!(source.tags("a.png"), ["人物", "蓝"]);
        assert_eq!(source.groups[0].1, ["街景", "人物"]);
        assert!(source
            .smart_folder
            .as_ref()
            .expect("smart")
            .to_string()
            .contains("人物"));
    }
    mounted.sync();
    mounted.same_as_source();

    let outcome = mounted.undo(&done.operation_id.expect("operation"));
    assert_eq!(outcome.failures, []);
    assert_eq!(mounted.here(), before);
    mounted.same_as_source();
    let source = mounted.source.borrow();
    assert_eq!(source.groups[0].1, ["街景", "角色"]);
    assert!(source
        .smart_folder
        .as_ref()
        .expect("smart")
        .to_string()
        .contains("角色"));
    assert_eq!(everything(&mounted.desk), other, "别的资源库没动");
}

/// 来源里又冒出旧名字（在 Eagle 里打的）：读进来是新名字，再同步也不反复写。
#[test]
fn old_names_from_the_source_come_in_as_the_new_one() {
    let mounted = Mounted::new("tags-mounted-sync");
    mounted.change(&["角色"], Some("人物"));
    {
        let mut source = mounted.source.borrow_mut();
        let old = vec!["角色".to_string(), "新来的".to_string()];
        source.items.insert("d.png".to_string(), old.clone());
        source.items.insert("a.png".to_string(), old);
        source.groups = vec![("题材".to_string(), vec!["角色".to_string()])];
        let query = EntryQuery::of(Condition::field("tags", "is", "角色"));
        source.smart_folder.as_mut().expect("smart")["query"] = json!(query);
    }
    mounted.sync();
    let here = mounted.here();
    assert_eq!(here["d.png"], ["人物", "新来的"]);
    assert_eq!(here["a.png"], ["人物", "新来的"]);
    let connection = open(mounted.desk.state(), &mounted.repo_id);
    let library = library_of(mounted.desk.state(), &mounted.repo_id);
    let groups = load_repository_tag_groups(&connection, &library).expect("groups");
    assert_eq!(groups[0].tags, ["人物"]);
    let folders = load_smart_folders(&connection, &library).expect("folders");
    assert!(json!(folders[0].query).to_string().contains("人物"));
    let version = |connection: &Connection| -> i64 {
        let sql = "SELECT SUM(version) FROM metadata";
        connection
            .query_row(sql, [], |row| row.get(0))
            .expect("version")
    };
    let known = version(&connection);
    mounted.sync();
    assert_eq!(version(&connection), known, "第二遍没有要写的");
}

/// 在挂载的资源库里改别的字段，不会把来源的标签写没。
#[test]
fn changing_a_rating_keeps_the_tags_of_the_source() {
    let mounted = Mounted::new("tags-mounted-rating");
    let connection = open(mounted.desk.state(), &mounted.repo_id);
    // 以前的版本只写进索引，元数据里是空的。
    connection
        .execute(
            "UPDATE metadata SET value_json = '[]' WHERE key = 'tagGroups'",
            [],
        )
        .expect("old library");
    let id: String = connection
        .query_row(
            "SELECT asset_id FROM assets WHERE path = 'a.png'",
            [],
            |row| row.get(0),
        )
        .expect("asset");
    let edit = |rating: Option<i64>, tag: Option<&str>| {
        let request = MetadataBatchRequest {
            repo_id: mounted.repo_id.clone(),
            asset_ids: vec![id.clone()],
            rating,
            adopt_candidates: false,
            add_tags: tag.map(str::to_string).into_iter().collect(),
            remove_tags: Vec::new(),
            patches: Vec::new(),
            group: None,
            link: None,
            source: None,
        };
        let state = mounted.desk.state();
        state.update_metadata_batch(request).expect("edit");
    };
    edit(Some(4), None);
    assert_eq!(mounted.source.borrow().tags("a.png"), ["蓝", "角色"]);
    edit(None, Some("红"));
    assert_eq!(mounted.source.borrow().tags("a.png"), ["红", "蓝", "角色"]);
}

/// 来源写好了、这边还没提交就断电：不管先同步还是直接接着做，都认得那一处改过，整个撤得干净。
#[test]
fn a_crash_after_the_source_is_written_loses_nothing() {
    for crash in ["b.png", STATE] {
        for (synced, go_on) in [(false, true), (true, true), (false, false), (true, false)] {
            let mounted = Mounted::new("tags-mounted-crash");
            let before = mounted.here();
            let shown = |mounted: &Mounted| {
                let source = mounted.source.borrow();
                let smart = source.smart_folder.as_ref().expect("smart")["query"].to_string();
                (source.groups.clone(), smart)
            };
            let state_before = shown(&mounted);
            mounted.source.borrow_mut().crash = Some(crash);
            let crashed =
                catch_unwind(AssertUnwindSafe(|| mounted.change(&["角色"], Some("人物"))));
            let case = format!("{crash} 同步 {synced} 接着做 {go_on}");
            assert!(crashed.is_err(), "{case}");
            if synced {
                mounted.sync();
            }
            let list = mounted.desk.state().list_tags(&mounted.repo_id);
            let left = list.expect("list").unfinished.remove(0);
            if go_on {
                let done = mounted.resume(&left.change_id);
                assert_eq!(
                    (done.failures, done.change_id),
                    (Vec::new(), None),
                    "{case}"
                );
                for (path, tags) in mounted.here() {
                    assert!(!tags.contains(&"角色".to_string()), "{case} {path}");
                }
                mounted.same_as_source();
                assert!(shown(&mounted).1.contains("人物"), "{case}");
            }
            let outcome = mounted.undo(&left.operation_id);
            assert_eq!(outcome.failures, [], "{case}");
            assert_eq!(mounted.here(), before, "{case}");
            mounted.same_as_source();
            assert_eq!(shown(&mounted), state_before, "{case}");
        }
    }
}

/// 撤到一半，来源写好了、这边还没提交就断电：下次接着撤完，两边都回到原来的样子，不会撤一半留一半。
#[test]
fn a_crash_after_an_undo_wrote_the_source_is_carried_on() {
    for crash in ["b.png", STATE] {
        for synced in [false, true] {
            let case = format!("{crash} 同步 {synced}");
            let mounted = Mounted::new("tags-mounted-undo-crash");
            let before = mounted.here();
            let done = mounted.change(&["角色"], Some("人物"));
            let operation = done.operation_id.expect("operation");
            mounted.source.borrow_mut().crash = Some(crash);
            let crashed = catch_unwind(AssertUnwindSafe(|| mounted.undo(&operation)));
            assert!(crashed.is_err(), "{case}");
            if synced {
                mounted.sync();
            }
            // 随便做一件别的，开头先收拾没撤完的。
            let state = mounted.desk.state();
            state
                .save_tag(TagSaveRequest {
                    repo_id: mounted.repo_id.clone(),
                    name: "蓝".to_string(),
                    color: Some("#0000ff".to_string()),
                    group_id: None,
                })
                .expect("color");
            assert_eq!(mounted.here(), before, "{case}");
            mounted.same_as_source();
            let source = mounted.source.borrow();
            assert_eq!(source.groups[0].1, ["街景", "角色"], "{case}");
            let smart = source.smart_folder.as_ref().expect("smart").to_string();
            assert!(smart.contains("角色"), "{case}：{smart}");
            let resolved = state.resolve_tag(&mounted.repo_id, "角色");
            assert_eq!(resolved.expect("resolve").merged_into, None, "{case}");
        }
    }
}

/// 断电以后那一处一时写不进去：说不准写没写成的留着，不当成没动过，写得进去了照样撤得回来。
#[test]
fn a_place_that_can_not_be_settled_is_still_undone_later() {
    let mounted = Mounted::new("tags-mounted-crash-refused");
    let before = mounted.here();
    mounted.source.borrow_mut().crash = Some("b.png");
    let crashed = catch_unwind(AssertUnwindSafe(|| mounted.change(&["角色"], Some("人物"))));
    assert!(crashed.is_err());
    mounted.sync();
    let refuse = |on: bool| {
        let mut source = mounted.source.borrow_mut();
        source.refused = on.then(|| "b.png".to_string()).into_iter().collect();
    };
    refuse(true);
    let list = mounted.desk.state().list_tags(&mounted.repo_id);
    let left = list.expect("list").unfinished.remove(0);
    let done = mounted.resume(&left.change_id);
    assert_eq!((done.failures, done.change_id), (Vec::new(), None));
    refuse(false);
    assert_eq!(mounted.undo(&left.operation_id).failures, []);
    assert_eq!(mounted.here(), before);
    mounted.same_as_source();
}

/// 撤销时连着的几处标签组、条件一起退，来源只写一次；写不成就都算没退，再撤一次还能退。
#[test]
fn records_are_undone_together_and_written_once() {
    let mounted = Mounted::new("tags-mounted-undo-once");
    let done = mounted.change(&["角色"], Some("人物"));
    let operation = done.operation_id.expect("operation");
    mounted.source.borrow_mut().refuses_state = true;
    let outcome = mounted.undo(&operation);
    let failed = outcome.failures.iter();
    let failed = failed.filter(|failure| failure.error.contains("写不进去"));
    assert_eq!(failed.count(), 4, "{:?}", outcome.failures);
    let resolved = mounted
        .desk
        .state()
        .resolve_tag(&mounted.repo_id, "角色")
        .expect("resolve");
    assert_eq!(resolved.merged_into.as_deref(), Some("人物"), "指向也没退");

    mounted.source.borrow_mut().refuses_state = false;
    let writes = mounted.source.borrow().state_writes;
    let outcome = mounted.undo(&operation);
    assert_eq!(outcome.failures, []);
    assert_eq!(mounted.source.borrow().state_writes, writes + 1);
    assert_eq!(mounted.source.borrow().groups[0].1, ["街景", "角色"]);
}

/// 来源里的组也跟着用户后来换的走，写回去的没有没人用的名字。
#[test]
fn an_undone_rename_is_written_back_to_the_group_the_user_chose() {
    let mounted = Mounted::new("tags-mounted-regrouped");
    let second = ("地点".to_string(), vec!["海边".to_string()]);
    mounted.source.borrow_mut().groups.push(second);
    mounted.sync();
    let done = mounted.change(&["角色"], Some("主角"));
    let request = TagSaveRequest {
        repo_id: mounted.repo_id.clone(),
        name: "主角".to_string(),
        group_id: Some("地点".to_string()),
        ..TagSaveRequest::default()
    };
    mounted.desk.state().save_tag(request).expect("group");
    let outcome = mounted.undo(&done.operation_id.expect("operation"));
    assert_eq!(outcome.failures, []);
    let source = mounted.source.borrow();
    assert_eq!(source.groups[0].1, ["街景"]);
    assert_eq!(source.groups[1].1, ["海边", "角色"]);
}
