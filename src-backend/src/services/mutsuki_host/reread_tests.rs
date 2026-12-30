//! 文件内容变了以后重读插件填的字段，用真的子进程。

use std::collections::BTreeMap;
use std::io::Cursor;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime};

use image::codecs::gif::GifEncoder;
use serde_json::json;

use super::image_decoder_tests::{picture, Library};
use super::ui_call_tests::{manifest, PLUGIN_ID};
use super::*;
use crate::services::repository::{
    copy_entries, look_at_watched, test_support, Alone, AssetDetail, FileCopyRequest,
    FileRenameRequest, MetadataUpdateRequest, NeverCancelled, OperationAction, OperationRequest,
    SyncRequest, ThumbnailRequest, WatchRuleRequest,
};

/// 读内容的假插件和一个文件，已经同步过一次。
fn library(label: &str, file: &str, content: &[u8]) -> Library {
    library_of(PLUGIN_ID, label, file, content)
}

fn library_of(plugin_id: &str, label: &str, file: &str, content: &[u8]) -> Library {
    let defaults = json!({ "action": "metadata.defaults.batch" });
    let plugin = defaults_plugin(plugin_id, defaults);
    Library::with_plugin(label, &plugin, &[(file, content)])
}

/// 只给默认值的假插件的清单，`defaults` 是 `contributes.metadataDefaults`。
fn defaults_plugin(plugin_id: &str, defaults: Value) -> Value {
    let mut manifest = manifest(
        &["readRepository", "readMetadata", "writeCandidates"],
        Value::Null,
    );
    manifest["pluginId"] = json!(plugin_id);
    manifest["contributes"] = json!({ "metadataDefaults": defaults });
    manifest
}

mod neighbours;
mod same_folder;

/// 一个字段的值和填它的插件。
type Field = (Value, Option<String>);

impl Library {
    fn sync(&self) {
        self.fixture
            .runtime
            .repository_state
            .sync_repository(SyncRequest {
                repo_id: self.fixture.repo_id.clone(),
            })
            .expect("同步");
    }

    /// 监视器报来的增量同步。
    fn sync_path(&self, path: &str) {
        self.fixture
            .runtime
            .repository_state
            .sync_repository_changed_paths(
                &self.fixture.repo_id,
                &std::collections::BTreeSet::from([path.to_string()]),
            )
            .expect("增量同步");
    }

    fn database(&self) -> rusqlite::Connection {
        rusqlite::Connection::open(self.folder.join(".momo/metadata.db")).expect("数据库")
    }

    fn detail(&self, path: &str) -> AssetDetail {
        let state = &self.fixture.runtime.repository_state;
        let snapshot = state.load_snapshot(&self.fixture.repo_id).expect("摘要");
        let asset = snapshot.assets.iter().find(|asset| asset.path == path);
        let asset = asset.unwrap_or_else(|| panic!("{path} 没有入库"));
        state
            .load_asset_detail(&self.fixture.repo_id, &asset.asset_id)
            .expect("详情")
    }

    fn fields(&self, path: &str) -> BTreeMap<String, Field> {
        self.database()
            .prepare(
                "SELECT key, value_json, filled_by FROM metadata
                 JOIN assets USING (asset_id) WHERE path = ?1",
            )
            .expect("查询")
            .query_map([path], |row| {
                let value: String = row.get(1)?;
                Ok((row.get(0)?, (value, row.get(2)?)))
            })
            .expect("字段")
            .map(|row| {
                let (key, (value, by)): (String, (String, Option<String>)) = row.expect("一行");
                (key, (serde_json::from_str(&value).expect("值"), by))
            })
            .collect()
    }

    /// 还等着重读的字段。
    fn waiting(&self) -> Vec<String> {
        self.database()
            .prepare("SELECT key FROM metadata WHERE stale = 1 ORDER BY key")
            .expect("查询")
            .query_map([], |row| row.get(0))
            .expect("字段")
            .collect::<Result<_, _>>()
            .expect("一行")
    }

    fn edit(&self, path: &str, key: &str, value: Value) {
        let asset = self.detail(path).summary;
        let saved = self
            .fixture
            .runtime
            .repository_state
            .update_asset_metadata(MetadataUpdateRequest {
                repo_id: self.fixture.repo_id.clone(),
                asset_id: asset.asset_id,
                expected_version: asset.version,
                metadata: BTreeMap::from([(key.to_string(), value)]),
                source: None,
            })
            .expect("修改");
        assert_eq!(saved.outcome, "success");
    }

    fn undo(&self) {
        self.fixture
            .runtime
            .repository_state
            .apply_operation(
                OperationRequest {
                    repo_id: self.fixture.repo_id.clone(),
                    action: OperationAction::Undo,
                    operation_id: None,
                },
                &Alone,
                &NeverCancelled,
                &mut |_| Ok(()),
            )
            .expect("撤销");
    }

    /// 换掉文件内容，修改时间也往后挪，不靠运气落在另一个时刻。
    fn rewrite(&self, path: &str, content: &[u8], later: u64) {
        let file = self.folder.join(path);
        fs::create_dir_all(file.parent().expect("文件夹")).expect("建文件夹");
        fs::write(file, content).expect("写文件");
        self.touch(path, later);
    }

    fn touch(&self, path: &str, later: u64) {
        fs::File::options()
            .write(true)
            .open(self.folder.join(path))
            .and_then(|file| file.set_modified(SystemTime::now() + Duration::from_secs(later)))
            .expect("改时间");
    }
}

fn by_plugin(value: Value) -> Field {
    (value, Some(PLUGIN_ID.to_string()))
}

const BEFORE: &str = "format=旧\nartist=甲\nalbum=旧专辑\ngenre=摇滚\ntitle=歌";
const AFTER: &str = "format=新\nartist=乙\nyear=2000\ngenre=民谣";

/// 内容变了：插件填的换成新值，新内容没有的消失，用户改过的留着；算一条修订，不进操作记录。
#[test]
fn changed_content_is_read_again_and_edits_stay() {
    for incremental in [false, true] {
        let label = format!("reread-changed-{incremental}");
        let library = library(&label, "a.facts", BEFORE.as_bytes());
        let first = library.fields("a.facts");
        assert_eq!(first["artist"], by_plugin(json!("甲")));
        assert_eq!(first["title"], by_plugin(json!("歌")));
        assert_eq!(first["rating"], (json!(0), None), "通用的初值没有来源");
        library.edit("a.facts", "genre", json!("我的"));
        library.edit("a.facts", "artist", json!("甲"));
        let version = library.detail("a.facts").summary.version;

        library.rewrite("a.facts", AFTER.as_bytes(), 60);
        if incremental {
            library.sync_path("a.facts");
        } else {
            library.sync();
        }
        let fields = library.fields("a.facts");
        assert_eq!(fields["format"], by_plugin(json!("新")));
        assert_eq!(fields["artist"], by_plugin(json!("乙")), "存回原值不算改过");
        assert_eq!(fields["year"], by_plugin(json!("2000")));
        assert_eq!(fields["genre"], (json!("我的"), None));
        assert!(!fields.contains_key("album"), "新内容没有的字段要消失");
        let seeded = Some("momobako.filename".to_string());
        assert_eq!(
            fields["title"],
            (json!("a.facts"), seeded),
            "标题回到文件名"
        );
        assert!(library.waiting().is_empty());
        let detail = library.detail("a.facts");
        assert_eq!(detail.summary.version, version + 1);
        assert_eq!(detail.revisions[0].operation, "metadata.reread");
        assert_eq!(detail.revisions[0].before["artist"], "甲");
        assert_eq!(detail.revisions[0].after["artist"], "乙");
        assert_eq!(library.calls().len(), 2);

        // 撤销的是用户上一件事，不是这次重读。换回来的是旧内容的值，下次同步核对一遍。
        library.undo();
        library.undo();
        assert_eq!(library.fields("a.facts")["genre"], by_plugin(json!("摇滚")));
        assert_eq!(library.waiting(), ["genre"]);
        library.sync();
        assert_eq!(library.fields("a.facts")["genre"], by_plugin(json!("民谣")));
        library.sync();
        assert_eq!(library.calls().len(), 3, "没变的不再读");
    }
}

/// 收过以后又长大的换掉库里那件：编号不变，自动信息按新内容重读，用户改过的留着；撤销换回旧内容也重读。
#[test]
fn a_watched_file_that_grew_is_read_again_and_so_is_its_undo() {
    let library = library("reread-grown", "别的.facts", b"format=x");
    let outside = library.folder.parent().expect("上一层").join("盯着");
    fs::create_dir_all(&outside).expect("文件夹");
    let original = outside.join("a.facts");
    let state = &library.fixture.runtime.repository_state;
    state
        .save_watch_rule(WatchRuleRequest {
            repo_id: library.fixture.repo_id.clone(),
            source_path: outside.to_string_lossy().into_owned(),
            ..WatchRuleRequest::default()
        })
        .expect("盯着");
    // 定规则以前就在的不收。
    fs::write(&original, BEFORE).expect("来源");
    let start = Instant::now();
    let look = |seconds| look_at_watched(state, start + Duration::from_secs(seconds));
    look(0);
    look(2);
    let first = library.detail("a.facts").summary.asset_id;
    assert_eq!(library.fields("a.facts")["artist"], by_plugin(json!("甲")));
    library.edit("a.facts", "genre", json!("我的"));

    fs::write(&original, format!("{BEFORE}\nartist=乙\nyear=2000")).expect("长大");
    look(10);
    look(60);
    let fields = library.fields("a.facts");
    assert_eq!(library.detail("a.facts").summary.asset_id, first);
    assert_eq!(fields["artist"], by_plugin(json!("乙")));
    assert_eq!(fields["year"], by_plugin(json!("2000")));
    assert_eq!(fields["genre"], (json!("我的"), None));
    assert!(library.waiting().is_empty());

    // 盯着收的不归 Ctrl+Z 管，从操作记录里撤。
    let repo_id = library.fixture.repo_id.clone();
    let collected = state.list_operations(&repo_id).expect("操作记录").remove(0);
    let undo = OperationRequest {
        repo_id,
        action: OperationAction::Undo,
        operation_id: Some(collected.operation_id),
    };
    let undone = state.apply_operation(undo, &Alone, &NeverCancelled, &mut |_| Ok(()));
    assert!(undone.expect("撤销").failures.is_empty());
    let fields = library.fields("a.facts");
    assert_eq!(library.detail("a.facts").summary.asset_id, first);
    assert_eq!(fields["artist"], by_plugin(json!("甲")));
    assert!(!fields.contains_key("year"));
    assert_eq!(fields["genre"], (json!("我的"), None));
}

/// 复制出来的是新素材，从头读；改名和移动还是原来的素材，来源跟着走。
#[test]
fn copies_are_read_afresh_and_moves_keep_who_filled_them() {
    // 太小的文件不认搬家，用空行凑到 4 KB 以上。
    let content = format!("{BEFORE}{}", "\n".repeat(4096));
    let library = library("reread-copy", "a.facts", content.as_bytes());
    library.edit("a.facts", "genre", json!("我的"));
    let fields = library.fields("a.facts");
    fs::create_dir(library.folder.join("别处")).expect("文件夹");
    library.sync();
    let state = &library.fixture.runtime.repository_state;
    let repo_id = library.fixture.repo_id.clone();
    let copy = FileCopyRequest {
        repo_id: repo_id.clone(),
        source_paths: vec!["a.facts".to_string()],
        parent_path: Some("别处".to_string()),
        mode: Some("copy".to_string()),
        expected: Vec::new(),
    };
    copy_entries(&test_support::gather_on(state), copy).expect("复制");
    library.sync();
    assert_eq!(
        library.fields("别处/a.facts")["genre"],
        by_plugin(json!("摇滚"))
    );

    state
        .rename_entry(FileRenameRequest {
            repo_id: repo_id.clone(),
            path: "a.facts".to_string(),
            new_name: "b.facts".to_string(),
            expected: Vec::new(),
        })
        .expect("改名");
    assert_eq!(library.fields("b.facts"), fields);
    // 在程序外搬走，同步按内容认出来。
    fs::rename(
        library.folder.join("b.facts"),
        library.folder.join("别处/c.facts"),
    )
    .expect("搬");
    library.sync();
    assert_eq!(library.fields("别处/c.facts"), fields);
}

/// 只碰了修改时间的不重读，也不写修订。
#[test]
fn a_touched_file_is_not_read_again() {
    let library = library("reread-touched", "a.facts", BEFORE.as_bytes());
    let revisions = library.detail("a.facts").revisions.len();
    library.touch("a.facts", 60);
    library.sync();
    library.sync_path("a.facts");
    assert_eq!(library.calls().len(), 1);
    assert_eq!(library.detail("a.facts").revisions.len(), revisions);
}

/// 插件没答上来时旧值留着，下次同步再问，答上来了才换。
#[test]
fn an_unanswered_file_keeps_its_old_values() {
    let library = library("reread-unanswered", "a.facts", BEFORE.as_bytes());
    let before = library.fields("a.facts");
    let hold = library.folder.join("hold");
    fs::write(&hold, "").expect("挡住插件");
    library.rewrite("a.facts", AFTER.as_bytes(), 60);
    library.sync();
    library.sync();
    assert_eq!(library.fields("a.facts"), before);
    assert_eq!(
        library.waiting(),
        ["album", "artist", "format", "genre", "title"]
    );
    assert_eq!(library.calls().len(), 3, "每次同步都再问");

    fs::remove_file(hold).expect("放开插件");
    library.sync();
    let fields = library.fields("a.facts");
    assert_eq!(fields["artist"], by_plugin(json!("乙")));
    assert!(!fields.contains_key("album"));
    assert!(library.waiting().is_empty());
}

/// 插件只读出一部分：读出的先填上，没读出的旧值留着，下次同步再问，补全了才算完。第一次见到的文件也一样。
#[test]
fn a_partly_read_file_is_filled_now_and_completed_later() {
    let library = library("reread-part", "a.facts", BEFORE.as_bytes());
    let part = library.folder.join("part");
    fs::write(&part, "").expect("只读一部分");
    fs::write(library.folder.join("b.facts"), BEFORE).expect("新文件");
    library.rewrite(
        "a.facts",
        "format=新\nartist=乙\nalbum=新专辑".as_bytes(),
        60,
    );
    for _ in 0..2 {
        library.sync();
        let fields = library.fields("a.facts");
        assert_eq!(fields["artist"], by_plugin(json!("乙")));
        assert_eq!(fields["album"], by_plugin(json!("旧专辑")));
        let new = library.fields("b.facts");
        assert_eq!(new["artist"], by_plugin(json!("甲")));
        assert!(!new.contains_key("album"));
    }
    let revisions = library.detail("a.facts").revisions.len();
    fs::remove_file(part).expect("读得全了");
    library.sync();
    assert_eq!(
        library.fields("a.facts")["album"],
        by_plugin(json!("新专辑"))
    );
    assert_eq!(
        library.fields("b.facts")["album"],
        by_plugin(json!("旧专辑"))
    );
    assert!(library.waiting().is_empty());
    assert_eq!(
        library.detail("a.facts").revisions.len(),
        revisions,
        "并进上一条重读"
    );
    let calls = library.calls().len();
    library.sync();
    assert_eq!(library.calls().len(), calls, "补全了不再问");
}

/// 用户把标题写成文件名或者清空，就是要它这样：改别的字段再撤销、文件换内容，插件都不能盖掉。
#[test]
fn a_title_the_user_chose_is_never_replaced() {
    for (at, title) in ["a.facts", "a", ""].into_iter().enumerate() {
        let library = library(&format!("reread-title-{at}"), "a.facts", BEFORE.as_bytes());
        library.edit("a.facts", "title", json!(title));
        library.edit("a.facts", "artist", json!("丙"));
        library.undo();
        library.sync();
        assert_eq!(library.fields("a.facts")["artist"], by_plugin(json!("甲")));
        assert_eq!(library.fields("a.facts")["title"], (json!(title), None));
        library.rewrite("a.facts", "format=新\ntitle=新歌".as_bytes(), 60);
        library.sync();
        assert_eq!(library.fields("a.facts")["title"], (json!(title), None));
        // 改标题那一步也撤掉，标题又归插件管。
        library.undo();
        library.sync();
        assert_eq!(library.fields("a.facts")["title"], by_plugin(json!("新歌")));
    }
}

/// 新内容没有标题时回到文件名，再换成有标题的又跟着换。连着几次重读只有一条修订。
#[test]
fn rereads_in_a_row_are_one_revision() {
    let library = library("reread-merged", "a.facts", BEFORE.as_bytes());
    for (at, content) in [AFTER, "format=再新\ntitle=新歌"].into_iter().enumerate() {
        library.rewrite("a.facts", content.as_bytes(), 60 * (at as u64 + 1));
        library.sync();
    }
    assert_eq!(library.fields("a.facts")["title"], by_plugin(json!("新歌")));
    let detail = library.detail("a.facts");
    let rereads = detail.revisions.iter();
    let rereads = rereads.filter(|revision| revision.operation == "metadata.reread");
    let rereads = rereads.collect::<Vec<_>>();
    assert_eq!(rereads.len(), 1);
    assert_eq!(rereads[0].before["title"], "歌");
    assert_eq!(rereads[0].after["title"], "新歌");
}

/// 新内容坏了，读过没有字段：以前填的去掉，以后每次同步都不再问。
#[test]
fn a_broken_file_loses_its_fields_once() {
    let library = library("reread-broken", "a.facts", BEFORE.as_bytes());
    library.rewrite("a.facts", b"broken", 60);
    library.sync();
    let fields = library.fields("a.facts");
    assert!(!fields.contains_key("artist") && !fields.contains_key("format"));
    assert!(library.waiting().is_empty());
}

/// 以前的插件漏掉一个文件不说原因：旧值留着，不再问。
#[test]
fn an_old_plugin_that_skips_a_file_is_not_asked_again() {
    let library = library("reread-old", "a.facts", BEFORE.as_bytes());
    let before = library.fields("a.facts");
    for name in ["hold", "old"] {
        fs::write(library.folder.join(name), "").expect("标记");
    }
    library.rewrite("a.facts", AFTER.as_bytes(), 60);
    for _ in 0..3 {
        library.sync();
    }
    assert_eq!(library.fields("a.facts"), before);
    assert!(library.waiting().is_empty());
    assert_eq!(library.calls().len(), 2);
}

/// 新内容解不开画面时，主色和色板留着旧的。
#[test]
fn colours_stay_when_the_picture_cannot_be_decoded() {
    let library = library("reread-colours", "a.gif", &gif(&[[230, 20, 20]]));
    let palette = library.fields("a.gif")["palette"].clone();
    library.rewrite("a.gif", b"GIF89a", 60);
    library.sync();
    assert_eq!(library.fields("a.gif")["palette"], palette);
    assert!(library.waiting().is_empty());
}

/// 填它的插件已经卸掉：内容没变时旧值留着，变了以后按还在的插件说的来。
#[test]
fn fields_of_a_removed_plugin_go_with_the_old_content() {
    let library = library("reread-removed", "a.facts", BEFORE.as_bytes());
    // 撤销换回了卸掉的插件填的值；去掉 `format`，在的插件会再读一遍。
    library
        .database()
        .execute_batch(
            r#"UPDATE metadata SET value_json = '"从前的"', filled_by = 'user.removed', stale = 1
               WHERE key = 'album';
               DELETE FROM metadata WHERE key = 'format';"#,
        )
        .expect("改库");
    let kept = (json!("从前的"), Some("user.removed".to_string()));
    library.sync();
    assert_eq!(library.calls().len(), 2);
    assert_eq!(library.fields("a.facts")["album"], kept);
    library.rewrite("a.facts", AFTER.as_bytes(), 60);
    library.sync();
    assert!(!library.fields("a.facts").contains_key("album"));
}

/// 读到一半崩溃也一样。崩溃次数全程序按插件号记，用自己的插件号才不会连累别的测试。
#[test]
fn a_crash_while_reading_keeps_the_old_values() {
    let library = library_of(
        "user.reread-crash",
        "reread-crash",
        "a.facts",
        BEFORE.as_bytes(),
    );
    let before = library.fields("a.facts");
    library.rewrite("a.facts", b"crash", 60);
    library.sync();
    assert_eq!(library.fields("a.facts"), before);
    assert!(library.waiting().contains(&"artist".to_string()));
}

/// 一张 GIF，每帧一个颜色。
fn gif(colours: &[[u8; 3]]) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut encoder = GifEncoder::new(Cursor::new(&mut bytes));
    for [r, g, b] in colours {
        let frame = image::RgbaImage::from_pixel(64, 48, image::Rgba([*r, *g, *b, 255]));
        encoder.encode_frame(image::Frame::new(frame)).expect("帧");
    }
    drop(encoder);
    bytes
}

fn first_pixel(path: &str) -> [u8; 3] {
    let image = image::ImageReader::open(Path::new(path)).expect("缩略图");
    image.decode().expect("解码").to_rgb8().get_pixel(8, 8).0
}

/// 静态图换成动图再换回来：帧数、色板和缩略图都跟着新内容。用户自己换的缩略图留着。
#[test]
fn a_picture_that_starts_or_stops_moving_follows_its_content() {
    let (red, blue) = ([230, 20, 20], [20, 20, 230]);
    let library = library("reread-gif", "a.gif", &gif(&[red]));
    let thumbnail = || library.thumbnail("a.gif", "ensure").unwrap().unwrap();
    let reddish = |[r, _, b]: [u8; 3]| r > b;
    assert_eq!(library.fields("a.gif")["frameCount"].0, 1);
    assert!(reddish(first_pixel(&thumbnail())));
    let red_palette = library.fields("a.gif")["palette"].0.clone();

    library.rewrite("a.gif", &gif(&[blue, red, blue]), 60);
    library.sync();
    let fields = library.fields("a.gif");
    assert_eq!(fields["frameCount"].0, 3);
    assert_ne!(fields["palette"].0, red_palette);
    assert!(!fields.contains_key("thumbnailPalette"));
    assert_eq!(library.detail("a.gif").summary.thumbnail_path, None);
    assert!(!reddish(first_pixel(&thumbnail())), "缩略图按新内容重画");

    library.rewrite("a.gif", &gif(&[red]), 120);
    library.sync();
    assert_eq!(library.fields("a.gif")["frameCount"].0, 1);
    assert!(reddish(first_pixel(&thumbnail())));

    let state = &library.fixture.runtime.repository_state;
    let saved = state.ensure_thumbnail(ThumbnailRequest {
        repo_id: library.fixture.repo_id.clone(),
        path: "a.gif".to_string(),
        action: Some("save".to_string()),
        source_path: None,
        source_url: None,
        image_bytes: Some(picture()),
        media_type: None,
    });
    let custom = saved.expect("自定义缩略图").thumbnail_path;
    library.rewrite("a.gif", &gif(&[blue]), 180);
    library.sync();
    assert_eq!(library.thumbnail("a.gif", "ensure").unwrap(), custom);
}

/// 没变的文件不再问插件；换了版本的重新问一遍（要不要重读由它自己定），答得一样就只记一笔，素材不算改过。
#[test]
fn an_unchanged_file_is_only_asked_about_by_a_newer_plugin() {
    let library = library("reread-version", "a.facts", BEFORE.as_bytes());
    // 插件记次数的 `calls` 也收进来，以后旁边不再多出文件。
    library.sync();
    let column = |name: &str| -> String {
        let sql = format!("SELECT {name} FROM assets WHERE path = 'a.facts'");
        let database = library.database();
        database
            .query_row(&sql, [], |row| row.get(0))
            .expect("记录")
    };
    let recorded = || column("defaults_from");
    let older = |lost: &str| {
        let database = library.database();
        let sql = format!(
            "DELETE FROM metadata WHERE key IN ({lost});
             UPDATE assets SET defaults_from = replace(defaults_from, '@', '@0.');"
        );
        database.execute_batch(&sql).expect("旧版本");
    };
    let (fields, written, before) = (library.fields("a.facts"), column("updated_at"), recorded());
    assert!(before.contains(PLUGIN_ID));

    // 缺着字段而记录说补齐过的，不会再去问。
    let forget = "DELETE FROM metadata WHERE key IN ('format', 'album')";
    library.database().execute(forget, []).expect("删字段");
    library.sync();
    library.sync_path("a.facts");
    assert_eq!(library.calls().len(), 1);

    // 换了版本的再问，多读出来的填上。
    older("'format', 'album'");
    library.sync();
    assert_eq!(library.calls().len(), 2);
    assert_eq!(library.fields("a.facts"), fields);
    assert_eq!(recorded(), before);

    // 问了没有新东西的不写素材。
    let written_again = column("updated_at");
    assert_ne!(written_again, written);
    older("''");
    library.sync();
    assert_eq!((column("updated_at"), recorded()), (written_again, before));
}
