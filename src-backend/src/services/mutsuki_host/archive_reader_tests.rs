//! 压缩包插件从清单到浏览、预览和取出来的整条路径，用真的子进程。

use serde_json::json;

use super::image_decoder_tests::{picture, Library};
use super::ui_call_tests::manifest;
use super::*;
use crate::app::repository::{FileBrowserService, RepositoryQueryService};
use crate::services::repository::test_support::gather_on;
use crate::services::repository::{
    clear_secret_staging, ArchiveBrowseRequest, ArchiveBrowseResponse, ArchiveLockState,
    ArchiveUnlockRequest, DuplicateChoice, FileReadRequest, GatherItem, GatherMethod,
    GatherRequest, GatherResponse, GatherSource, NeverCancelled, SearchSort, Take, TakeItem,
    TakeRequest, TakeTarget, ThumbnailRequest, ThumbnailResponse,
};

/// 声明了压缩包、默认元数据的假插件清单。
fn reader() -> Value {
    let mut manifest = manifest(
        &["readRepository", "readMetadata", "writeCandidates"],
        Value::Null,
    );
    manifest["contributes"] = json!({
        "archiveReader": {
            "listAction": "pack.list",
            "extractAction": "pack.extract",
            "cancelAction": "pack.cancel",
            "extensions": [".PAK", "rar"],
        },
        "metadataDefaults": { "action": "metadata.defaults.batch" },
    });
    manifest
}

const PACK: &str =
    "图/2.png|@p.png\n图/1.png|@p.png\n图/深/说明.txt|海边\n空/|\n坏.png|!\n封面.png|@p.png";

fn library(label: &str, packs: &[(&str, &str)]) -> Library {
    let picture = picture();
    let mut files: Vec<(&str, &[u8])> = vec![("p.png", &picture)];
    files.extend(packs.iter().map(|(name, text)| (*name, text.as_bytes())));
    Library::with_plugin(label, &reader(), &files)
}

/// 给别处的测试用：这个线程上装一个认得 `.pak` 的压缩包插件，放下就没了。
pub(crate) fn archive_host(label: &str) -> impl Sized {
    library(label, &[])
}

impl Library {
    fn browser(&self) -> FileBrowserService {
        FileBrowserService::new(self.fixture.runtime.clone())
    }

    fn look(&self, request: ArchiveBrowseRequest) -> Result<ArchiveBrowseResponse, String> {
        self.browser().browse_archive(ArchiveBrowseRequest {
            repo_id: self.fixture.repo_id.clone(),
            ..request
        })
    }

    fn names(&self, request: ArchiveBrowseRequest) -> Vec<String> {
        let found = self.look(request).unwrap();
        let entries = found.snapshot.entries.into_iter();
        entries.map(|entry| entry.name).collect()
    }

    fn read(&self, path: &str) -> Result<Vec<u8>, String> {
        RepositoryQueryService::new(self.fixture.runtime.clone()).read_file(FileReadRequest {
            repo_id: self.fixture.repo_id.clone(),
            path: path.to_string(),
        })
    }

    fn place(&self, path: &str) -> Result<std::path::PathBuf, String> {
        let query = RepositoryQueryService::new(self.fixture.runtime.clone());
        query.resolve_file_path(FileReadRequest {
            repo_id: self.fixture.repo_id.clone(),
            path: path.to_string(),
        })
    }

    fn draw(&self, path: &str) -> Result<ThumbnailResponse, String> {
        self.browser().ensure_thumbnail(ThumbnailRequest {
            repo_id: self.fixture.repo_id.clone(),
            path: path.to_string(),
            action: Some("ensure".to_string()),
            source_path: None,
            source_url: None,
            image_bytes: None,
            media_type: None,
        })
    }

    fn unlock(&self, archive_path: &str, password: &str) -> Option<ArchiveLockState> {
        let request = ArchiveUnlockRequest {
            repo_id: self.fixture.repo_id.clone(),
            archive_path: archive_path.to_string(),
            password: password.to_string(),
        };
        assert!(!format!("{request:?}").contains(password));
        self.browser().unlock_archive(request).unwrap()
    }

    fn take(&self, archive: &str, entries: &[&str], target: &str) -> GatherResponse {
        let request = GatherRequest {
            repo_id: self.fixture.repo_id.clone(),
            parent_path: Some(target.to_string()),
            method: GatherMethod::Archive,
            on_duplicate: DuplicateChoice::KeepBoth,
            items: vec![GatherItem {
                source: GatherSource::Archive {
                    path: archive.to_string(),
                    entries: entries.iter().map(|entry| entry.to_string()).collect(),
                },
                name: None,
                metadata: Default::default(),
                tags: Vec::new(),
            }],
        };
        // 假宿主只装在这个线程上，不经过任务的线程。
        gather_on(&self.fixture.runtime.repository_state)
            .run(request)
            .unwrap()
    }

    fn source_of(&self, path: &str) -> Value {
        let query = RepositoryQueryService::new(self.fixture.runtime.clone());
        let snapshot = query.get_repository_snapshot(self.fixture.repo_id.clone());
        let assets = snapshot.unwrap().assets;
        let asset = assets.iter().find(|asset| asset.path == path).unwrap();
        let detail = query.get_asset_detail(self.fixture.repo_id.clone(), asset.asset_id.clone());
        let metadata = detail.unwrap().metadata;
        let source = metadata.iter().find(|entry| entry.key == "extractedFrom");
        source.unwrap().value.clone()
    }

    /// 打开的包留在临时目录里的文件夹。
    fn open_folders(&self) -> usize {
        let root = self.fixture.runtime.service_root();
        let folder = plugin_data_dir(&root, "user.ui-sample").join("archives");
        fs::read_dir(folder).map_or(0, |folders| folders.count())
    }
}

fn at(path: &str) -> ArchiveBrowseRequest {
    ArchiveBrowseRequest {
        path: path.to_string(),
        ..Default::default()
    }
}

#[test]
fn an_archive_is_browsed_like_a_folder() {
    let library = library("pack-browse", &[("a.pak", PACK)]);
    let root = library.look(at("a.pak//")).unwrap();
    assert_eq!((root.archive_path.as_str(), root.file_count), ("a.pak", 5));
    assert_eq!(root.format, "ZIP");
    let entries = &root.snapshot.entries;
    let names = entries.iter().map(|entry| entry.name.as_str());
    assert_eq!(
        names.collect::<Vec<_>>(),
        ["图", "空", "坏.png", "封面.png"]
    );
    assert_eq!(entries[0].path, "a.pak//图");
    assert_eq!(entries[0].metadata["fileCount"], 3);
    assert_eq!(entries[3].size_bytes, Some(6));
    assert_eq!(
        entries[3].modified_at.as_deref(),
        Some("2024-05-06T07:08:09Z")
    );

    assert_eq!(library.names(at("a.pak//图")), ["深", "1.png", "2.png"]);
    let sorted = ArchiveBrowseRequest {
        sort: Some(SearchSort {
            field: "name".into(),
            direction: "desc".into(),
        }),
        offset: Some(1),
        limit: Some(1),
        ..at("a.pak//图")
    };
    assert_eq!(library.names(sorted), ["2.png"]);
    let find = |query: &str| ArchiveBrowseRequest {
        query: Some(query.into()),
        ..at("a.pak//")
    };
    assert_eq!(library.names(find("图 PNG")), ["1.png", "2.png"]);
    assert!(library.names(find("没有")).is_empty());
    assert!(library.look(at("a.pak//没有")).is_err());
    assert_eq!(library.calls(), ["list a.pak"], "只列一次");
}

#[test]
fn files_are_taken_out_once_and_thrown_away_with_the_archive() {
    let library = library("pack-read", &[("a.pak", PACK)]);
    assert_eq!(
        library.read("a.pak//图/深/说明.txt").unwrap(),
        "海边".as_bytes()
    );
    library.read("a.pak//图/深/说明.txt").unwrap();
    assert_eq!(library.read("a.pak//坏.png").unwrap_err(), "校验对不上");
    assert_eq!(library.calls(), ["list a.pak", "12 a.pak", "14 a.pak"]);

    let drawn = library.draw("a.pak//图/1.png").unwrap();
    let thumbnail = drawn.thumbnail_path.unwrap();
    assert_eq!(image::image_dimensions(&thumbnail).unwrap(), (256, 192));
    let folder = library.look(at("a.pak//图")).unwrap().snapshot;
    assert_eq!(folder.entries[1].thumbnail_path.as_ref(), Some(&thumbnail));
    assert!(library
        .draw("a.pak//图/深/说明.txt")
        .unwrap()
        .thumbnail_path
        .is_none());

    // 文件换过以后重新打开，原来取出来的没了。
    assert_eq!(library.open_folders(), 1);
    fs::write(library.folder.join("a.pak"), "x.txt|新的").unwrap();
    assert_eq!(library.names(at("a.pak//")), ["x.txt"]);
    assert_eq!(library.open_folders(), 1);
    assert!(!Path::new(&thumbnail).exists());
}

#[test]
fn an_archive_inside_an_archive_opens_too() {
    let packs = [
        ("in.pak", "深处.txt|找到了"),
        ("out.pak", "里/in.pak|@in.pak"),
    ];
    let library = library("pack-nested", &packs);
    let inner = library.look(at("out.pak//里/in.pak//")).unwrap();
    assert_eq!(inner.archive_path, "out.pak//里/in.pak");
    assert_eq!(
        inner.snapshot.entries[0].path,
        "out.pak//里/in.pak//深处.txt"
    );
    let text = library.read("out.pak//里/in.pak//深处.txt").unwrap();
    assert_eq!(text, "找到了".as_bytes());
    // 套着的包交回它装了什么，界面照着写装箱单。
    let drawn = library.draw("out.pak//里/in.pak").unwrap();
    assert_eq!(drawn.metadata.unwrap()["artist"], "插件填的");
}

#[test]
fn a_password_opens_it_until_it_is_closed() {
    let library = library(
        "pack-locked",
        &[
            ("a.pak", "密码 kouling\nx.txt|秘密"),
            ("b.pak", "y.txt|明的"),
        ],
    );
    let locked = library.look(at("a.pak//")).unwrap();
    assert_eq!(locked.locked, Some(ArchiveLockState::default()));
    assert!(locked.snapshot.entries.is_empty());
    assert!(library.read("a.pak//x.txt").unwrap_err().contains("密码"));

    assert!(library.unlock("a.pak", "wrong-one").unwrap().wrong_password);
    assert_eq!(library.unlock("a.pak", "kouling"), None);
    assert_eq!(library.names(at("a.pak//")), ["x.txt"]);
    assert_eq!(library.read("a.pak//x.txt").unwrap(), "秘密".as_bytes());

    // 离开以后不留密码，也不留解开的内容；没有密码的包不受影响。
    library.names(at("b.pak//"));
    let taken = library.place("a.pak//x.txt").unwrap();
    let plain = library.place("b.pak//y.txt").unwrap();
    library.browser().close_locked_archives().unwrap();
    assert!(!taken.exists() && plain.exists());
    assert!(library.look(at("a.pak//")).unwrap().locked.is_some());
    // 退出时全清掉。
    close_all_archives();
    assert!(!plain.exists());
}

/// 拖出去的文件夹连同下级一起取；里面有坏的就说原因。
#[test]
fn a_folder_is_taken_out_whole() {
    let library = library("pack-folder", &[("a.pak", PACK)]);
    let folder = library.place("a.pak//图").unwrap();
    assert!(folder.join("1.png").is_file() && folder.join("深/说明.txt").is_file());
    assert!(library.place("a.pak//空").unwrap().is_dir());
}

/// 整包一起压的一次全取出来；模型连同旁边的一起取。
#[test]
fn neighbours_come_along_when_they_are_needed() {
    let packs = [
        ("solid.pak", "solid\na.txt|1\nb/c.txt|2"),
        (
            "model.pak",
            "塔/塔.obj|模型\n塔/贴图/红.png|@p.png\n别的.txt|3",
        ),
    ];
    let library = library("pack-together", &packs);
    library.read("solid.pak//a.txt").unwrap();
    library.read("solid.pak//b/c.txt").unwrap();
    library.read("model.pak//塔/塔.obj").unwrap();
    assert_eq!(
        library.calls(),
        [
            "list solid.pak",
            "10,11 solid.pak",
            "list model.pak",
            "10,11 model.pak"
        ]
    );
}

#[test]
fn a_missing_volume_is_asked_about_again() {
    let library = library("pack-broken", &[("a.pak", "broken")]);
    let error = library.look(at("a.pak//")).unwrap_err();
    assert_eq!(error, "少第 2 卷，现在打不开");
    assert_eq!(library.look(at("a.pak//")).unwrap_err(), error);
}

#[test]
fn a_collage_is_the_thumbnail_of_an_archive_with_pictures() {
    let library = library(
        "pack-collage",
        &[("拼图.pak", PACK), ("字.pak", "x.txt|字")],
    );
    let drawn = library.thumbnail("拼图.pak", "ensure").unwrap().unwrap();
    // 三张里坏了一张，剩下两张上下摆。
    assert_eq!(image::image_dimensions(drawn).unwrap(), (229, 256));
    assert_eq!(library.thumbnail("字.pak", "ensure").unwrap(), None);
    assert_eq!(library.open_folders(), 0, "只为缩略图打开的用完就关");
}

#[test]
fn files_are_put_into_the_library_and_remember_the_archive() {
    let library = library("pack-extract", &[("a.pak", PACK)]);
    let paths = |response: &GatherResponse| {
        let collected = response.collected.iter();
        let mut paths = collected
            .map(|entry| entry.path.clone())
            .collect::<Vec<_>>();
        paths.sort();
        paths
    };
    let taken = library.take("a.pak", &["图/1.png", "图/深", "坏.png"], "取出来");
    assert_eq!(paths(&taken), ["取出来/1.png", "取出来/深"]);
    assert_eq!(taken.failed.len(), 1);
    assert_eq!(taken.failed[0].name, "坏.png");
    let file = library.folder.join("取出来/深/说明.txt");
    assert_eq!(fs::read(&file).unwrap(), "海边".as_bytes());
    let written = time::OffsetDateTime::from(fs::metadata(&file).unwrap().modified().unwrap());
    assert_eq!(written.year(), 2024, "用包里写的修改时间");

    // 重名的加编号，已有的不动；同一个文件夹里的跟着文件夹改名。
    let again = library.take("a.pak", &["图/1.png", "图/深"], "取出来");
    assert_eq!(paths(&again), ["取出来/1 (2).png", "取出来/深 (2)"]);
    let whole = library.take("a.pak", &[], "整个");
    assert_eq!(paths(&whole), ["整个/图", "整个/封面.png"]);
    assert_eq!(
        library.read("整个/图/2.png").unwrap(),
        library.read("a.pak//图/2.png").unwrap()
    );
    assert_eq!(library.source_of("取出来/1.png"), "a.pak");
    assert_eq!(library.open_folders(), 1, "取的时候用的文件夹都删了");
}

/// 交给剪贴板和别的软件的是另抄的一份，包关了还在；从加密的包里取的，退出时清掉。
#[test]
fn files_handed_out_outlive_the_archive() {
    let library = library(
        "archive-take",
        &[
            ("a.pak", "图/1.txt|海边\n图/深/2.txt|山"),
            ("b.pak", "密码 kouling\nx.txt|秘密"),
        ],
    );
    assert_eq!(library.unlock("b.pak", "kouling"), None);
    let stage = |path: &str| {
        let done = Take {
            state: &library.fixture.runtime.repository_state,
            cancellation: &NeverCancelled,
            report: &|_| {},
            free_bytes: &|_| None,
        }
        .run(TakeRequest {
            repo_id: library.fixture.repo_id.clone(),
            items: vec![TakeItem {
                path: path.to_string(),
                download: None,
                asset_id: None,
            }],
            convert: None,
            groups: None,
            picture: false,
            target: TakeTarget::Staging,
            urgent: false,
        });
        done.unwrap().files
    };
    let [folder] = &stage("a.pak//图")[..] else {
        panic!("文件夹只交一项")
    };
    let folder = std::path::Path::new(&folder.path);
    let secret = std::path::PathBuf::from(&stage("b.pak//x.txt")[0].path);
    close_all_archives();
    assert!(folder.ends_with("图"));
    let read = |file: &str| fs::read_to_string(folder.join(file)).unwrap();
    assert_eq!(
        (read("1.txt"), read("深/2.txt")),
        ("海边".into(), "山".into())
    );
    assert_eq!(fs::read_to_string(&secret).unwrap(), "秘密");
    clear_secret_staging(&library.fixture.runtime.service_root());
    assert!(!secret.exists() && folder.is_dir());
}
