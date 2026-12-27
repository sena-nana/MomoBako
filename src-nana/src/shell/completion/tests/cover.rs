//! 「保存封面」和「用作封面」：哪些地址能下载，点了以后按钮怎么变，结果写到哪里。

use nana_ui::runtime::{Entity, ScrollOffset, ScrollView};

use super::super::cover::CoverButton;
use super::*;
use crate::shell::files::EnsuredThumbnail;
use crate::shell::view_harness::ShellHarness;

/// 详情列比窗口高。布局盒不算滚动偏移，所以先把 `key` 滚到滚动区上沿下 80px，再点那个视觉位置。
fn click_revealed(harness: &mut ShellHarness, key: &str) {
    let id = harness.keyed(key).unwrap_or_else(|| panic!("没有 {key}"));
    let path = harness
        .document()
        .context()
        .assembly_path(id)
        .unwrap_or_default();
    let scroll_key = path
        .split('/')
        .find(|part| {
            ["file-detail-scroll-", "preview-stats-", "work-scroll-"]
                .iter()
                .any(|prefix| part.starts_with(prefix))
        })
        .unwrap_or_else(|| panic!("按钮不在详情滚动区里：{path}"))
        .to_string();
    let scroll = harness
        .keyed(&scroll_key)
        .unwrap_or_else(|| panic!("没有滚动区 {scroll_key}"));
    let (x, button_y) = harness.center(id);
    let scroll_box = harness
        .document()
        .context()
        .world()
        .layout_box(scroll)
        .expect("滚动区布局");
    let offset = (button_y - scroll_box.y - 80.0).max(0.0);
    harness
        .window
        .document
        .context_mut()
        .scroll_to(
            Entity::<ScrollView>::from_stable_id(scroll),
            ScrollOffset { x: 0.0, y: offset },
        )
        .expect("把封面按钮滚进视口");
    harness.flush();
    let actual = harness
        .document()
        .context()
        .world()
        .scroll_offset(scroll)
        .map(|item| item.y)
        .unwrap_or(0.0);
    let y = button_y - actual;
    let messages = harness.click_messages(x, y);
    harness.settle(messages);
}

fn offered(model: &ShellViewModel) -> Option<CoverButton> {
    view(model).cover
}

fn cover_saves(model: &mut ShellViewModel) -> Vec<(String, String, String)> {
    model
        .files
        .take_effects()
        .into_iter()
        .filter_map(|effect| match effect {
            FilesEffect::SaveCover {
                repo_id,
                path,
                source_url,
                ..
            } => Some((repo_id, path, source_url)),
            _ => None,
        })
        .collect()
}

/// 「保存封面」和候选上的「用作封面」按已有的 http(s) 地址下载，写成自定义缩略图。
/// 别的网址、回收站和目录不下载；没写出文件时不编造封面。
#[test]
fn save_cover_downloads_the_https_cover_and_writes_the_thumbnail() {
    let ftp = scene(
        &[(
            "voice.mp3",
            audio(None, &[("coverUrl", json!("ftp://cdn.example/a.jpg"))]),
        )],
        "voice.mp3",
    );
    assert!(offered(&ftp).is_none(), "ftp 不是封面地址");
    let blank = scene(
        &[("voice.mp3", audio(None, &[("cover", json!("  "))]))],
        "voice.mp3",
    );
    assert!(offered(&blank).is_none(), "空白封面不画按钮");

    let cover = "HTTP://cdn.example/work.jpg";
    let candidate_cover = "https://cdn.example/candidate.jpg";
    let files = [(
        "voice.mp3",
        audio(
            None,
            &[
                ("cover", json!(cover)),
                (
                    "providerCandidates",
                    json!([{ "source": "dlsite", "fields": { "circle": "社团", "coverUrl": candidate_cover } }]),
                ),
            ],
        ),
    )];
    let mut model = scene(&files, "voice.mp3");
    let offer = offered(&model).expect("cover 字段的 http 地址");
    assert_eq!(offer.url, cover);
    assert!(!offer.busy && !view(&model).cover_locked);

    let mut directory = scene(&files, "voice.mp3");
    directory.files.rows[0].kind = "directory".into();
    assert!(view(&directory).cover_locked, "目录仍画出按钮，但不能点");
    directory.reduce(ShellMessage::Completion(CompletionMessage::SaveCover(
        cover.into(),
    )));
    assert!(cover_saves(&mut directory).is_empty(), "目录不能保存封面");

    model.reduce(ShellMessage::Completion(CompletionMessage::SaveCover(
        "https://evil.example/a.jpg".into(),
    )));
    assert!(
        cover_saves(&mut model).is_empty(),
        "不是这个文件或候选的地址不下载"
    );
    model.files.trash = true;
    model.reduce(ShellMessage::Completion(CompletionMessage::SaveCover(
        cover.into(),
    )));
    assert!(cover_saves(&mut model).is_empty(), "回收站不保存封面");
    model.files.trash = false;

    let repo = model.workspace.active_repo_id.clone().expect("活动仓库");
    model.reduce(ShellMessage::Files(FilesMessage::ThumbnailEnsured {
        repo_id: repo.clone(),
        path: "voice.mp3".into(),
        result: Ok(EnsuredThumbnail {
            thumbnail_path: Some("thumbs/old.jpg".into()),
            custom: false,
            metadata: None,
        }),
    }));
    let _ = model.files.take_effects();

    let mut harness = ShellHarness::mount(model);
    click_revealed(&mut harness, "completion-open");
    click_revealed(&mut harness, "completion-save-cover");
    assert_eq!(
        cover_saves(&mut harness.model),
        vec![(repo.clone(), "voice.mp3".into(), cover.into())]
    );
    assert!(harness.find("保存中").is_some(), "保存期间按钮写保存中");
    assert!(harness.find("保存封面").is_none());
    click_revealed(&mut harness, "completion-save-cover");
    if harness.keyed("completion-cover-0").is_some() {
        click_revealed(&mut harness, "completion-cover-0");
    }
    assert!(
        cover_saves(&mut harness.model).is_empty(),
        "进行中不重复提交"
    );

    harness.apply(ShellMessage::Completion(CompletionMessage::CoverSaved {
        repo_id: repo.clone(),
        path: "other.mp3".into(),
        result: Ok(EnsuredThumbnail {
            thumbnail_path: Some("thumbs/nope.jpg".into()),
            custom: true,
            metadata: None,
        }),
    }));
    assert_eq!(
        harness.model.files.rows[0].thumbnail_path.as_deref(),
        Some("thumbs/old.jpg")
    );
    harness.flush();
    assert!(
        harness.find("保存中").is_some(),
        "别的路径的结果不结束这次保存"
    );

    harness.apply(ShellMessage::Completion(CompletionMessage::CoverSaved {
        repo_id: repo.clone(),
        path: "voice.mp3".into(),
        result: Ok(EnsuredThumbnail {
            thumbnail_path: None,
            custom: true,
            metadata: None,
        }),
    }));
    assert_eq!(
        harness.model.files.rows[0].thumbnail_path.as_deref(),
        Some("thumbs/old.jpg"),
        "没有路径就不编造封面"
    );
    harness.flush();
    assert!(harness.find("保存封面").is_some());

    click_revealed(&mut harness, "completion-save-cover");
    assert_eq!(cover_saves(&mut harness.model).len(), 1);
    harness.apply(ShellMessage::Completion(CompletionMessage::CoverSaved {
        repo_id: repo.clone(),
        path: "voice.mp3".into(),
        result: Ok(EnsuredThumbnail {
            thumbnail_path: Some("thumbs/cover.jpg".into()),
            custom: true,
            metadata: None,
        }),
    }));
    assert_eq!(
        harness.model.files.rows[0].thumbnail_path.as_deref(),
        Some("thumbs/cover.jpg")
    );
    assert!(harness.model.files.rows[0].thumbnail_custom);
    assert!(
        matches!(harness.model.files.take_effects().as_slice(), [FilesEffect::DecodeThumbnails { paths }] if paths == &["thumbs/cover.jpg".to_string()])
    );
    harness.flush();
    assert!(harness.find("保存封面").is_some());

    click_revealed(&mut harness, "completion-cover-0");
    assert_eq!(
        cover_saves(&mut harness.model),
        vec![(repo.clone(), "voice.mp3".into(), candidate_cover.into())]
    );
    harness.apply(ShellMessage::Completion(CompletionMessage::CoverSaved {
        repo_id: repo,
        path: "voice.mp3".into(),
        result: Err("拒绝访问".into()),
    }));
    assert_eq!(harness.model.files.error, "拒绝访问");
    assert_eq!(
        harness.model.files.rows[0].thumbnail_path.as_deref(),
        Some("thumbs/cover.jpg")
    );
    harness.flush();
    assert!(harness.find("保存封面").is_some());
}

/// 只有用户自己粘贴进「导入 JSON」的地址算自己给的；候选带来的、别的文件粘贴过的都不算。
#[test]
fn only_a_pasted_address_counts_as_the_users_own() {
    let found = "http://192.168.1.9/found.jpg";
    let pasted = "http://192.168.1.9/pasted.jpg";
    let files = ["a.mp3", "b.mp3"].map(|name| {
        let candidates = json!([
            { "source": "manual", "fields": { "coverUrl": found } },
            { "source": "manual", "fields": { "coverUrl": pasted } },
        ]);
        (name, audio(None, &[("providerCandidates", candidates)]))
    });
    let mut model = scene(&files, "a.mp3");
    let save = |model: &mut ShellViewModel, url: &str| {
        let path = model.inspect.open_path().unwrap_or_default().to_string();
        model.reduce(ShellMessage::Completion(CompletionMessage::SaveCover(
            url.into(),
        )));
        let effects = model.files.take_effects();
        // 存完一张才能存下一张。
        let repo_id = model.workspace.active_repo_id.clone().expect("活动仓库");
        model.reduce(ShellMessage::Completion(CompletionMessage::CoverSaved {
            repo_id,
            path,
            result: Err("没连上".into()),
        }));
        effects
            .into_iter()
            .filter_map(|effect| match effect {
                FilesEffect::SaveCover {
                    source_url, pasted, ..
                } => Some((source_url, pasted)),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(save(&mut model, pasted), vec![(pasted.into(), false)]);

    let draft = json!({ "fields": { "coverUrl": pasted } }).to_string();
    for message in [
        CompletionMessage::SetImportDraft(draft),
        CompletionMessage::Import,
    ] {
        model.reduce(ShellMessage::Completion(message));
    }
    assert_eq!(save(&mut model, pasted), vec![(pasted.into(), true)]);
    assert_eq!(save(&mut model, found), vec![(found.into(), false)]);

    let mut other = scene(&files, "b.mp3");
    other.completion.cover = model.completion.cover.clone();
    assert_eq!(save(&mut other, pasted), vec![(pasted.into(), false)]);
}
