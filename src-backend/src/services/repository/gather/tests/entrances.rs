//! 完成标准：每一种入口收进来的结果一样，每一种都能撤。

use super::*;
use crate::services::mutsuki_host::archive_reader_tests::archive_host;

const PICTURE: &str = "同一张图";
/// 只有这几样写着是从哪来的、什么时候来的，各个入口不一样；别的都要一样。
const OWN: [&str; 7] = [
    "extractedFrom",
    "addedToLibraryAt",
    "collectedBy",
    "collectedAt",
    "sourceUrl",
    "originReferrer",
    "modifiedAt",
];

/// 收进来以后素材的样子：除了从哪来的，别的都比。
#[derive(Debug, PartialEq)]
struct Kept {
    content: String,
    asset: (String, i64, String),
    metadata: BTreeMap<String, serde_json::Value>,
    items: usize,
}

fn kept(yard: &Yard) -> Kept {
    let (_, connection) = open_repository(&yard.bench.state, &yard.bench.repo_id).expect("open");
    let asset = connection
        .query_row(
            "SELECT status, size_bytes, hash FROM assets WHERE path = '图/新.png'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .expect("asset");
    let mut metadata = yard.metadata("图/新.png");
    for key in ["collectedBy", "collectedAt"] {
        assert!(metadata.contains_key(key), "没记下 {key}");
    }
    metadata.retain(|key, _| !OWN.contains(&key.as_str()));
    let listed = yard.bench.list();
    assert_eq!(listed.len(), 1, "一次收集记成一件事");
    Kept {
        content: fs::read_to_string(yard.bench.folder.join("图/新.png")).expect("file"),
        asset,
        metadata,
        items: listed[0].total,
    }
}

/// 从界面来的一件，走同一个请求。
fn ask(yard: &Yard, method: GatherMethod, source: GatherSource, name: Option<&str>) {
    let mut request = yard.request(vec![source]);
    request.method = method;
    request.items[0].name = name.map(str::to_string);
    let response = yard.run(request);
    assert_eq!(response.failed, [], "{method:?}");
}

fn bytes(yard: &Yard) -> GatherSource {
    let token = yard.bench.state.stage_bytes("png", PICTURE.as_bytes());
    GatherSource::Staged {
        token: token.expect("stage"),
    }
}

fn watched(yard: &Yard) {
    let state = &yard.bench.state;
    let rule = WatchRuleRequest {
        repo_id: yard.bench.repo_id.clone(),
        parent_path: "图".into(),
        source_path: yard.outside.to_string_lossy().into_owned(),
        ..WatchRuleRequest::default()
    };
    state.save_watch_rule(rule).expect("rule");
    yard.file("新.png", PICTURE);
    let now = Instant::now();
    for at in [now, now + Duration::from_secs(2)] {
        let look = Look {
            everything: true,
            ..Look::default()
        };
        let passed = state.watching.pass(state, &|work| work(), at, &look);
        passed.expect("pass");
    }
}

#[test]
fn every_entrance_gives_the_same_result_and_can_be_undone() {
    let entrances: Vec<(&str, fn(&Yard))> = vec![
        ("打开对话框", |yard| {
            let source = yard.file("新.png", PICTURE);
            ask(yard, GatherMethod::Picker, source, None);
        }),
        ("资源管理器拖入", |yard| {
            let source = yard.file("新.png", PICTURE);
            ask(yard, GatherMethod::Drop, source, None);
        }),
        ("浏览器拖入", |yard| {
            let url = test_support::serve_test_http_body(PICTURE.as_bytes());
            let source = GatherSource::Url {
                url,
                headers: BTreeMap::new(),
                from_page: true,
            };
            let mut request = yard.request(vec![source]);
            request.method = GatherMethod::WebDrop;
            request.items[0].name = Some("新.png".into());
            // 测试里的网站开在本机，算内网，要说出在哪个网页上。
            let page = json!("http://127.0.0.1/gallery");
            request.items[0]
                .metadata
                .insert("originReferrer".into(), page);
            assert_eq!(yard.run(request).failed, []);
        }),
        ("外部接口", |yard| {
            let url = test_support::serve_test_http_body(PICTURE.as_bytes());
            let request = json!({
                "repoId": yard.bench.repo_id,
                "parentPath": "图",
                "items": [{
                    "kind": "remoteUrl",
                    "url": url,
                    "filename": "新.png",
                    "pageUrl": "http://127.0.0.1/gallery",
                }],
            });
            let request = serde_json::from_value(request).expect("request");
            let gate = test_support::OpenGate::new();
            let state = &yard.bench.state;
            let response = state.add_external_assets("entrance".into(), request, &gate);
            assert_eq!(response.status, "success", "{:?}", response.failed);
        }),
        ("粘贴", |yard| {
            ask(yard, GatherMethod::Paste, bytes(yard), Some("新.png"));
        }),
        ("截屏", |yard| {
            ask(yard, GatherMethod::Screenshot, bytes(yard), Some("新.png"));
        }),
        ("压缩包", |yard| {
            let _host = archive_host("entrance-host");
            yard.file("包.pak", &format!("新.png|{PICTURE}"));
            let source = GatherSource::Archive {
                path: yard.outside.join("包.pak").to_string_lossy().into_owned(),
                entries: Vec::new(),
            };
            ask(yard, GatherMethod::Archive, source, None);
        }),
        ("监视文件夹", watched),
    ];
    let mut first = None;
    for (index, (name, collect)) in entrances.into_iter().enumerate() {
        let yard = Yard::new(&format!("entrance-{index}"));
        let tags = FolderTagsRequest {
            repo_id: yard.bench.repo_id.clone(),
            path: "图".into(),
            tags: vec!["夏日".into()],
        };
        yard.bench.state.set_folder_tags(tags).expect("tags");
        let before = yard.bench.files();
        collect(&yard);
        let result = kept(&yard);
        assert_eq!(result.metadata["tagGroups"], json!(["夏日"]), "{name}");
        match &first {
            None => first = Some(result),
            Some(first) => assert_eq!(&result, first, "{name}收进来的不一样"),
        }
        assert!(yard.staging_is_empty(), "{name}留下了暂存");
        yard.bench.assert_consistent(name);
        // 盯着的文件夹自己收的不归 Ctrl+Z，从「最近做过的事」里撤。
        let (state, repo_id) = (&yard.bench.state, &yard.bench.repo_id);
        let undone = undo_operation(state, repo_id, &yard.bench.list()[0].operation_id);
        assert_eq!(undone.failures, [], "{name}撤不了");
        assert_eq!(yard.bench.files(), before, "{name}撤了没还原");
        yard.bench.assert_consistent(name);
    }
}
