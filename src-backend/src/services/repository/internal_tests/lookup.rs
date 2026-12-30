//! 联网查信息：发出去什么、限流、缓存、退避、取消和逐个存结果。插件和时钟都是假的，不联网、不真的等。

use super::super::lookup::{LookupHost, RateLimiter};
use super::revision::edit;
use super::*;

const PLUGIN: &str = "user.lookup";

type Reply = Box<dyn Fn(&serde_json::Value) -> Result<serde_json::Value, String> + Send + Sync>;

/// 假的插件和时钟：睡眠只拨快时钟，每次调用记下时刻和载荷。
struct FakeHost {
    manifests: Vec<PluginManifest>,
    reply: Reply,
    clock: Mutex<Duration>,
    wall: SystemTime,
    calls: Mutex<Vec<(Duration, serde_json::Value)>>,
    limiter: RateLimiter,
}

impl FakeHost {
    fn new(
        reply: impl Fn(&serde_json::Value) -> Result<serde_json::Value, String> + Send + Sync + 'static,
    ) -> Self {
        Self {
            manifests: fixture_manifests(),
            reply: Box::new(reply),
            clock: Mutex::new(Duration::from_secs(100)),
            wall: UNIX_EPOCH + Duration::from_secs(1_800_000_000),
            calls: Mutex::default(),
            limiter: RateLimiter::default(),
        }
    }

    fn calls(&self) -> Vec<(Duration, serde_json::Value)> {
        self.calls.lock().expect("calls").clone()
    }
}

impl LookupHost for FakeHost {
    fn manifests(&self) -> Result<Vec<PluginManifest>, String> {
        Ok(self.manifests.clone())
    }

    fn call(
        &self,
        plugin_id: &str,
        action: &str,
        payload: serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        assert_eq!((plugin_id, action), (PLUGIN, "provider.search"));
        let now = self.elapsed();
        self.calls
            .lock()
            .expect("calls")
            .push((now, payload.clone()));
        (self.reply)(&payload)
    }

    fn now(&self) -> SystemTime {
        self.wall
    }

    fn elapsed(&self) -> Duration {
        *self.clock.lock().expect("clock")
    }

    fn sleep(&self, duration: Duration) {
        *self.clock.lock().expect("clock") += duration;
    }

    fn limiter(&self) -> &RateLimiter {
        &self.limiter
    }
}

/// 一直不取消，或者从某次检查起取消。
struct CancelWhen(Box<dyn Fn() -> bool + Send + Sync>);

impl CancellationCheck for CancelWhen {
    fn is_cancelled(&self) -> bool {
        (self.0)()
    }
}

/// 音频库类型和联网源。单测里没有插件宿主，装进资源库的进程插件会标成不可用，所以清单直接交给查询。
fn fixture_manifests() -> Vec<PluginManifest> {
    [
        (
            "user.audio-kind",
            serde_json::json!({ "contributes": { "libraryKind": {
                "id": "audio", "match": [{ "extensions": ["flac"] }]
            } } }),
        ),
        (
            PLUGIN,
            serde_json::json!({
                "runtime": "process", "permissions": ["network"],
                "contributes": { "provider": {
                    "action": "provider.search", "label": "查查", "libraryKinds": ["audio"],
                    "queryFields": ["title", "artist", "album"], "requiredFields": ["title"],
                    "matchFields": ["durationMs"], "requestsPerSecond": 1
                } }
            }),
        ),
    ]
    .map(|(id, overrides)| {
        serde_json::from_value(test_plugin_manifest_json(id, id, overrides))
            .expect("test manifest should parse")
    })
    .to_vec()
}

struct Fixture {
    state: RepositoryState,
    root: PathBuf,
    repo_id: String,
    assets: Vec<String>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

impl Fixture {
    /// 一个资源库，里面是这些文件。
    fn new(label: &str, files: &[&str]) -> Self {
        let (state, root, repo_root, _) = create_test_state(label);
        for name in files {
            fs::write(repo_root.join(name), name).expect("test file should be written");
        }
        let repo_id = create_repository_for_path(&state, &repo_root);
        let assets = files
            .iter()
            .map(|name| asset_id_for_test_path(&state, &repo_id, name))
            .collect();
        Self {
            state,
            root,
            repo_id,
            assets,
        }
    }

    fn write(&self, index: usize, key: &str, value: serde_json::Value) {
        edit(&self.state, &self.repo_id, &self.assets[index], key, value);
    }

    /// 查全部素材，返回结果和报过的进度。
    fn run(
        &self,
        host: &FakeHost,
        refresh: bool,
        cancellation: &dyn CancellationCheck,
    ) -> (MetadataLookupResponse, Vec<LookupProgress>) {
        let progress = std::cell::RefCell::new(Vec::new());
        let response = Lookup {
            state: &self.state,
            host,
            cancellation,
            report: &|event| progress.borrow_mut().push(event),
            store: &|asset_id, candidates| {
                self.state
                    .store_lookup_candidates(&self.repo_id, asset_id, candidates)
            },
        }
        .run(MetadataLookupRequest {
            repo_id: self.repo_id.clone(),
            plugin_id: PLUGIN.to_string(),
            asset_ids: self.assets.clone(),
            refresh,
        })
        .expect("lookup should run");
        (response, progress.into_inner())
    }

    fn candidates(&self, path: &str) -> Vec<serde_json::Value> {
        metadata_for_asset_path(&self.state, &self.repo_id, path)
            .get("providerCandidates")
            .and_then(|value| value.as_array().cloned())
            .unwrap_or_default()
    }
}

fn found(album: &str) -> Result<serde_json::Value, String> {
    Ok(serde_json::json!({
        "status": "found",
        "candidates": [
            { "source": "冒充别人", "confidence": 0.96, "fields": { "album": album } },
            { "confidence": 7, "fields": { "album": "另一张", "year": 1999 } },
            { "confidence": 0.5, "fields": {} }
        ]
    }))
}

fn status(name: &str) -> Result<serde_json::Value, String> {
    Ok(serde_json::json!({ "status": name }))
}

fn outcomes(response: &MetadataLookupResponse) -> Vec<LookupOutcome> {
    response.items.iter().map(|item| item.outcome).collect()
}

/// 只发清单列的字段；种下的标题、文件名、路径、库名都不发，没有标题就不问。
#[test]
fn only_the_declared_values_leave_the_host() {
    let fixture = Fixture::new("lookup-query", &["秘密.flac", "写过.flac", "图.png"]);
    fixture.write(0, "artist", serde_json::json!("歌手"));
    fixture.write(1, "title", serde_json::json!("别的"));
    fixture.write(1, "title", serde_json::json!("写过"));
    fixture.write(1, "artist", serde_json::json!(["甲", "乙"]));
    fixture.write(1, "album", serde_json::json!("写过.flac"));
    fixture.write(1, "comment", serde_json::json!("私人备注"));
    fixture.write(1, "durationMs", serde_json::json!(218000));
    let host = FakeHost::new(|_| status("notFound"));
    let (response, _) = fixture.run(&host, false, &NeverCancelled);
    assert_eq!(
        outcomes(&response),
        [
            LookupOutcome::MissingFields,
            LookupOutcome::NotFound,
            LookupOutcome::Unsupported
        ]
    );
    let calls = host.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0].1,
        serde_json::json!({
            "query": { "title": "写过", "artist": "甲, 乙" },
            "match": { "durationMs": 218000 }
        })
    );
}

/// 查到的按来源存成候选，来源名由宿主写；同一首再查用缓存，过期或要求重查才再问。
#[test]
fn answers_are_stored_as_candidates_and_cached_for_thirty_days() {
    let fixture = Fixture::new("lookup-cache", &["a.flac"]);
    fixture.write(0, "title", serde_json::json!("曲名"));
    let mut host = FakeHost::new(|_| found("专辑"));
    let (response, progress) = fixture.run(&host, false, &NeverCancelled);
    assert_eq!(outcomes(&response), [LookupOutcome::Found]);
    assert!(response.items[0].revision_id.is_some());
    assert_eq!(progress[0].label, "正在查 查查");
    assert_eq!(progress[0].percent, None);
    let candidates = fixture.candidates("a.flac");
    assert_eq!(candidates.len(), 2, "空的候选不要");
    assert!(candidates.iter().all(|item| item["source"] == "查查"));
    assert_eq!(candidates[1]["confidence"], 1.0);

    let (again, _) = fixture.run(&host, false, &NeverCancelled);
    assert_eq!(outcomes(&again), [LookupOutcome::Found]);
    assert_eq!(again.items[0].revision_id, None, "一样的候选不写修订");
    assert_eq!(host.calls().len(), 1);
    fixture.run(&host, true, &NeverCancelled);
    assert_eq!(host.calls().len(), 2);

    let cached = || {
        let dir = plugin_data_dir(&fixture.state.root, PLUGIN).join("lookup-cache");
        fs::read_dir(dir)
            .expect("cache directory")
            .flatten()
            .map(|entry| entry.path())
            .collect::<Vec<_>>()
    };
    assert_eq!(cached().len(), 1);
    let text = fs::read_to_string(&cached()[0]).expect("cache file");
    assert!(!text.contains("a.flac") && !text.contains("曲名"));
    // 换一首歌查，让上一首的缓存在开头就被清掉，不会被重写。
    host.wall += Duration::from_secs(31 * 24 * 60 * 60);
    fixture.write(0, "title", serde_json::json!("另一首"));
    let old = cached();
    fixture.run(&host, false, &NeverCancelled);
    assert_eq!(host.calls().len(), 3);
    assert_eq!(cached().len(), 1);
    assert_ne!(cached(), old, "过期的删掉");
}

/// 一秒一次；被限流时按服务说的等，报出剩余秒数，然后接着查。
#[test]
fn requests_are_paced_and_throttling_backs_off() {
    let fixture = Fixture::new("lookup-pace", &["a.flac", "b.flac", "c.flac"]);
    for (index, title) in ["甲", "乙", "丙"].iter().enumerate() {
        fixture.write(index, "title", serde_json::json!(title));
    }
    let refused = std::sync::atomic::AtomicBool::new(false);
    let host = FakeHost::new(move |payload| {
        if payload["query"]["title"] == "乙"
            && !refused.swap(true, std::sync::atomic::Ordering::Relaxed)
        {
            return Ok(serde_json::json!({ "status": "throttled", "retryAfterSeconds": 5 }));
        }
        found("专辑")
    });
    let (response, progress) = fixture.run(&host, false, &NeverCancelled);
    assert_eq!(outcomes(&response), [LookupOutcome::Found; 3]);
    let times = host
        .calls()
        .iter()
        .map(|(time, _)| time.as_secs())
        .collect::<Vec<_>>();
    assert_eq!(times, [100, 101, 106, 107]);
    assert_eq!(progress[1].label, "正在查 查查，第 2 个，共 3 个");
    let waits = progress
        .iter()
        .filter(|event| event.phase == "waiting")
        .map(|event| event.label.as_str())
        .collect::<Vec<_>>();
    assert_eq!(waits.len(), 5);
    assert_eq!(waits[0], "查得太频繁，5 秒后自动继续。");
}

/// 一直被限流时重试三次就停，后面的不再问；连不上时连着三个就停。
#[test]
fn a_refusing_or_unreachable_service_is_given_up() {
    let names = ["a.flac", "b.flac", "c.flac", "d.flac", "e.flac"];
    let fixture = Fixture::new("lookup-giveup", &names);
    for index in 0..names.len() {
        fixture.write(index, "title", serde_json::json!(format!("曲{index}")));
    }
    let host = FakeHost::new(|_| status("throttled"));
    let (response, _) = fixture.run(&host, false, &NeverCancelled);
    assert_eq!(outcomes(&response), [LookupOutcome::Throttled; 5]);
    assert_eq!(host.calls().len(), 4);

    let host = FakeHost::new(|_| status("networkError"));
    let (response, _) = fixture.run(&host, false, &NeverCancelled);
    assert_eq!(outcomes(&response), [LookupOutcome::NetworkFailed; 5]);
    assert_eq!(host.calls().len(), 3);

    let host = FakeHost::new(|_| Err("插件崩了".to_string()));
    let (response, _) = fixture.run(&host, false, &NeverCancelled);
    assert_eq!(outcomes(&response), [LookupOutcome::Failed; 5]);
    assert_eq!(response.items[0].error.as_deref(), Some("插件崩了"));
    // 失败的都没进缓存。
    let host = FakeHost::new(|_| found("专辑"));
    fixture.run(&host, false, &NeverCancelled);
    assert_eq!(host.calls().len(), 5);
}

/// 取消时正在问的那个问完、存下，后面的不问；等待中取消马上停。
#[test]
fn cancelling_keeps_what_was_found() {
    let fixture = Fixture::new("lookup-cancel", &["a.flac", "b.flac", "c.flac"]);
    for (index, title) in ["甲", "乙", "丙"].iter().enumerate() {
        fixture.write(index, "title", serde_json::json!(title));
    }
    let requested = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let seen = requested.clone();
    let cancellation = CancelWhen(Box::new(move || {
        seen.load(std::sync::atomic::Ordering::Relaxed)
    }));
    let flag = requested.clone();
    let host = FakeHost::new(move |payload| {
        flag.store(
            payload["query"]["title"] == "乙",
            std::sync::atomic::Ordering::Relaxed,
        );
        found("专辑")
    });
    let (response, _) = fixture.run(&host, false, &cancellation);
    assert!(response.cancelled);
    assert_eq!(outcomes(&response), [LookupOutcome::Found; 2]);
    assert_eq!(fixture.candidates("b.flac").len(), 2);
    assert!(fixture.candidates("c.flac").is_empty());

    requested.store(false, std::sync::atomic::Ordering::Relaxed);
    let flag = requested.clone();
    let host = FakeHost::new(move |_| {
        flag.store(true, std::sync::atomic::Ordering::Relaxed);
        status("throttled")
    });
    let (response, _) = fixture.run(&host, true, &cancellation);
    assert!(response.cancelled && response.items.is_empty());
    assert_eq!(host.calls().len(), 1);
}

/// 同一来源的几个候选互相替代：批量采纳只用第一个，不拿第二个补缺。
#[test]
fn adoption_does_not_mix_alternative_results() {
    let fixture = Fixture::new("lookup-adopt", &["a.flac"]);
    fixture.write(0, "title", serde_json::json!("曲名"));
    fixture.run(&FakeHost::new(|_| found("专辑")), false, &NeverCancelled);
    fixture
        .state
        .update_metadata_batch(MetadataBatchRequest {
            repo_id: fixture.repo_id.clone(),
            asset_ids: fixture.assets.clone(),
            rating: None,
            adopt_candidates: true,
            add_tags: Vec::new(),
            remove_tags: Vec::new(),
            patches: Vec::new(),
            group: None,
            link: None,
            source: None,
        })
        .expect("adoption should run");
    let metadata = metadata_for_asset_path(&fixture.state, &fixture.repo_id, "a.flac");
    assert_eq!(metadata["album"], "专辑");
    assert!(!metadata.contains_key("year"));
    assert!(fixture.candidates("a.flac").is_empty());
}

#[test]
fn an_unknown_provider_is_an_error() {
    let fixture = Fixture::new("lookup-unknown", &["a.flac"]);
    let host = FakeHost::new(|_| status("notFound"));
    let result = Lookup {
        state: &fixture.state,
        host: &host,
        cancellation: &NeverCancelled,
        report: &|_| {},
        store: &|_, _| Ok(None),
    }
    .run(MetadataLookupRequest {
        repo_id: fixture.repo_id.clone(),
        plugin_id: "user.audio-kind".to_string(),
        asset_ids: fixture.assets.clone(),
        refresh: false,
    });
    assert!(result.is_err());
}

/// 改过名的文件，标题还是导入时种下的旧文件名，不能发出去。
#[test]
fn a_renamed_file_does_not_leak_its_old_name() {
    let fixture = Fixture::new("lookup-renamed", &["张三病历.flac"]);
    let connection = super::grouping::open(&fixture.state, &fixture.repo_id);
    connection
        .execute(
            "UPDATE assets SET path = '01.flac', filename = '01.flac'",
            [],
        )
        .expect("改名");
    drop(connection);
    let host = FakeHost::new(|_| status("notFound"));
    let (response, _) = fixture.run(&host, false, &NeverCancelled);
    assert_eq!(outcomes(&response), [LookupOutcome::MissingFields]);
    // 只认来源：写过几遍、看不出扩展名也不发。
    super::grouping::open(&fixture.state, &fixture.repo_id)
        .execute(
            "UPDATE metadata SET version = 3, value_json = '\"张三病历\"' WHERE key = 'title'",
            [],
        )
        .expect("重写");
    let (response, _) = fixture.run(&host, false, &NeverCancelled);
    assert_eq!(outcomes(&response), [LookupOutcome::MissingFields]);
    // 编辑过又撤销，写回来的还是旧文件名。
    fixture.write(0, "title", serde_json::json!("别的"));
    fixture.write(0, "title", serde_json::json!("张三病历.flac"));
    fixture.run(&host, false, &NeverCancelled);
    assert!(host.calls().is_empty());
}

/// 第一次入库时插件就认出来的标题不是文件名，能拿去查。
#[test]
fn a_title_recognised_on_import_can_be_asked_for() {
    let fixture = Fixture::new("lookup-recognised", &["Night.Flight.flac"]);
    let mut connection = super::grouping::open(&fixture.state, &fixture.repo_id);
    let tx = connection.transaction().expect("transaction");
    tx.execute("DELETE FROM metadata", []).expect("从头入库");
    ensure_default_metadata(
        &tx,
        &fixture.assets[0],
        "Night.Flight.flac",
        "Night.Flight.flac",
        "flac",
        &now_rfc3339(),
        None,
        &[],
        Some(&defaults_by(
            "parser",
            BTreeMap::from([("title".to_string(), serde_json::json!("夜航"))]),
        )),
        true,
    )
    .expect("defaults");
    tx.commit().expect("commit");
    drop(connection);
    let host = FakeHost::new(|_| status("notFound"));
    fixture.run(&host, false, &NeverCancelled);
    assert_eq!(host.calls()[0].1["query"]["title"], "夜航");
}

/// 同样的扩展名，有字段认出是别的类型的不归这个来源。
#[test]
fn only_files_of_the_served_kind_are_asked_about() {
    let fixture = Fixture::new("lookup-kind", &["a.flac", "b.flac"]);
    for index in 0..2 {
        fixture.write(index, "title", serde_json::json!("夜航"));
    }
    fixture.write(1, "narrator", serde_json::json!("林屿"));
    let mut host = FakeHost::new(|_| status("notFound"));
    let voice = serde_json::json!({ "contributes": { "libraryKind": {
        "id": "voice", "match": [{ "extensions": ["flac"], "fields": ["narrator"] }]
    } } });
    let voice = test_plugin_manifest_json("user.voice-kind", "user.voice-kind", voice);
    host.manifests
        .push(serde_json::from_value(voice).expect("manifest"));
    let (response, _) = fixture.run(&host, false, &NeverCancelled);
    assert_eq!(
        outcomes(&response),
        [LookupOutcome::NotFound, LookupOutcome::Unsupported]
    );
}

/// 插件给的值类型不对或太长时不采用，其余照收。
#[test]
fn malformed_candidate_values_are_dropped() {
    let fixture = Fixture::new("lookup-values", &["a.flac"]);
    fixture.write(0, "title", serde_json::json!("曲名"));
    let host = FakeHost::new(|_| {
        Ok(serde_json::json!({
            "status": "found",
            "candidates": [{ "confidence": 1, "fields": {
                "album": { "name": "专辑" }, "year": "去年", "artist": "歌".repeat(3_000_000),
                "genre": ["流行"], "trackNumber": 3
            } }]
        }))
    });
    fixture.run(&host, false, &NeverCancelled);
    assert_eq!(
        fixture.candidates("a.flac")[0]["fields"],
        serde_json::json!({ "genre": ["流行"], "trackNumber": 3 })
    );
}
