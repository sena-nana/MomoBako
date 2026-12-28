//! 收集的后台部分：跑收集任务，以及先从剪贴板、网页拖来的内容里认出要收什么。

use std::collections::BTreeMap;

use nana_ui::RuntimeProgramContext;
use serde_json::{Value, json};

use super::task_guard::spawn_service;
use crate::MomoBakoApplication;
use crate::backend::app::{FileBrowserService, TaskService};
use crate::backend::services::mutsuki_runner::EntryGather;
use crate::backend::services::repository::{
    DroppedPage, DuplicateChoice, GatherItem, GatherMethod, GatherRequest, GatherResponse,
    GatherSource,
};
use crate::shell::ShellMessage;
use crate::shell::gather::{self, GatherEffect, GatherMessage, Offered, gather_message};

/// 取走排下的收集，逐个派发。
pub(crate) fn effects(
    app: &mut MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
) {
    for effect in app.shell.gather.take_effects() {
        dispatch(app, context, effect);
    }
}

fn dispatch(
    app: &MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
    effect: GatherEffect,
) {
    // 派发失败时也要知道是哪一次，请求里还没有认出来的东西。
    let asked = match &effect {
        GatherEffect::Run(request) => request.clone(),
        GatherEffect::Shoot { repo_id, parent } => request(
            repo_id.clone(),
            parent.clone(),
            GatherMethod::Screenshot,
            Vec::new(),
        ),
        GatherEffect::Unpack {
            repo_id,
            parent,
            method,
            ..
        } => request(repo_id.clone(), parent.clone(), *method, Vec::new()),
    };
    let settled = |request, result| gather_message(GatherMessage::Settled { request, result });
    let lost = asked.clone();
    spawn_service(
        app.services.as_ref(),
        context,
        "收进资源库",
        move |error| settled(lost.clone(), Err(error)),
        |services| {
            let tasks = services.tasks.clone();
            let browser = services.file_browser.clone();
            move || match effect {
                GatherEffect::Run(request) => {
                    let result = run(&tasks, &request);
                    settled(request, result)
                }
                GatherEffect::Shoot { .. } => shoot(&tasks, &browser, asked),
                GatherEffect::Unpack { offered, .. } => {
                    let (request, result) = unpack(&tasks, &browser, asked, offered);
                    settled(request, result)
                }
            }
        },
    );
}

/// 等用户选完再收。截下来的按几点几分起名。
fn shoot(
    tasks: &TaskService,
    browser: &FileBrowserService,
    mut asked: GatherRequest,
) -> ShellMessage {
    let folder = asked.parent_path.as_deref().unwrap_or_default();
    let folder = folder.rsplit('/').next().filter(|name| !name.is_empty());
    let staged = match crate::screenshot::take(folder.unwrap_or("全部")) {
        Ok(Some(png)) => browser.stage_bytes("png", &png),
        Ok(None) => return gather_message(GatherMessage::ShotDropped(None)),
        Err(error) => Err(error),
    };
    let token = match staged {
        Ok(token) => token,
        Err(error) => {
            eprintln!("Nana 没能截屏：{error}");
            return gather_message(GatherMessage::ShotDropped(Some(error)));
        }
    };
    asked.items = vec![GatherItem {
        name: Some(format!("截屏 {}.png", crate::shell::clock())),
        ..gather::item(GatherSource::Staged { token })
    }];
    let result = run(tasks, &asked);
    gather_message(GatherMessage::Settled {
        request: asked,
        result,
    })
}

fn request(
    repo_id: String,
    parent_path: Option<String>,
    method: GatherMethod,
    items: Vec<GatherItem>,
) -> GatherRequest {
    GatherRequest {
        repo_id,
        parent_path,
        method,
        on_duplicate: DuplicateChoice::default(),
        items,
    }
}

fn run(tasks: &TaskService, request: &GatherRequest) -> Result<GatherResponse, String> {
    tasks
        .run::<EntryGather>(request.clone())
        .map(|output| output.result)
}

/// 认出里面有什么再收。认得图片的地址就取原图；取不到、而对方又给了一张画好的图，就收那张。
fn unpack(
    tasks: &TaskService,
    browser: &FileBrowserService,
    mut asked: GatherRequest,
    offered: Offered,
) -> (GatherRequest, Result<GatherResponse, String>) {
    let found = Found::read(&offered);
    let picture = |metadata: BTreeMap<String, Value>| {
        let png = offered.png.as_deref()?;
        let staged = browser.stage_bytes("png", png).map(|token| GatherItem {
            name: Some(picture_name(&metadata)),
            metadata,
            ..gather::item(GatherSource::Staged { token })
        });
        Some(staged)
    };
    asked.items = found.items;
    if !asked.items.is_empty() {
        let result = run(tasks, &asked);
        let nothing = result
            .as_ref()
            .is_ok_and(|response| response.collected.is_empty() && response.duplicates.is_empty());
        if !(nothing && found.one_picture) {
            return (asked, result);
        }
        eprintln!("Nana 原图没取到，改收拿到的那张画面");
        let metadata = asked.items.remove(0).metadata;
        match picture(metadata) {
            Some(Ok(item)) => asked.items = vec![item],
            Some(Err(error)) => return (asked, Err(error)),
            None => return (asked, result),
        }
    } else {
        match picture(found.origin) {
            Some(Ok(item)) => asked.items = vec![item],
            Some(Err(error)) => return (asked, Err(error)),
            None => return (asked, Err("里面没有能收进来的东西".into())),
        }
    }
    let result = run(tasks, &asked);
    (asked, result)
}

/// 剪贴板里的图片没有名字。
fn picture_name(metadata: &BTreeMap<String, Value>) -> String {
    let title = metadata.get("originTitle").and_then(Value::as_str);
    let title = title.map(str::trim).filter(|title| !title.is_empty());
    format!("{}.png", title.unwrap_or("粘贴的图片"))
}

/// 认出来的。
#[derive(Debug, Default, PartialEq)]
struct Found {
    items: Vec<GatherItem>,
    /// 只有一张图片，取不到时能用画面代替。
    one_picture: bool,
    /// 从哪个网页来的。
    origin: BTreeMap<String, Value>,
}

impl Found {
    /// 文件最准，其次网页片段里的图片，再其次文字里的地址。只有链接时才收链接。
    fn read(offered: &Offered) -> Self {
        if !offered.paths.is_empty() {
            return Self {
                items: gather::path_items(offered.paths.iter().cloned()),
                ..Self::default()
            };
        }
        let html = offered.html.as_deref();
        let mut pages = html
            .map(FileBrowserService::read_dropped_page)
            .into_iter()
            .collect::<Vec<_>>();
        let lines = [
            offered.uris.join("\n"),
            offered.text.clone().unwrap_or_default(),
        ];
        pages.extend(
            lines
                .iter()
                .map(|text| FileBrowserService::read_dropped_text(text)),
        );
        let mut origin = BTreeMap::new();
        for page in &pages {
            for (key, value) in [
                ("originTitle", &page.title),
                ("originReferrer", &page.page_url),
            ] {
                if let Some(value) = value {
                    origin
                        .entry(key.to_string())
                        .or_insert_with(|| json!(value));
                }
            }
        }
        let first = |list: fn(&DroppedPage) -> &Vec<String>| {
            pages.iter().map(list).find(|list| !list.is_empty())
        };
        let images = first(|page| &page.images);
        // 有画好的图、却只认出链接时，链接是图片外面的那一层。
        let links = first(|page| &page.links).filter(|_| offered.png.is_none());
        let urls = images.or(links).cloned().unwrap_or_default();
        let items = urls.into_iter().map(|url| GatherItem {
            metadata: origin.clone(),
            ..gather::item(GatherSource::Url {
                url,
                headers: BTreeMap::new(),
                from_page: offered.html.is_some(),
            })
        });
        let items = items.collect::<Vec<_>>();
        Self {
            one_picture: items.len() == 1 && offered.png.is_some(),
            items,
            origin,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn urls(offered: &Offered) -> Vec<String> {
        let items = Found::read(offered).items.into_iter();
        items
            .filter_map(|item| match item.source {
                GatherSource::Url { url, .. } => Some(url),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_dragged_picture_is_taken_by_its_own_address() {
        let offered = Offered {
            html: Some(
                r#"<a href="https://x.test/work/1"><img src="https://img.x.test/1.png" alt="海边"></a>"#
                    .into(),
            ),
            text: Some("https://x.test/work/1".into()),
            png: Some(vec![1].into()),
            ..Offered::default()
        };
        let found = Found::read(&offered);
        assert!(found.one_picture);
        assert_eq!(found.origin["originTitle"], "海边");
        assert_eq!(urls(&offered), ["https://img.x.test/1.png"]);
    }

    #[test]
    fn without_markup_the_address_comes_from_the_text() {
        let text = |text: &str| Offered {
            text: Some(text.into()),
            ..Offered::default()
        };
        assert_eq!(
            urls(&text("https://img.x.test/1.png\n随便写的字")),
            ["https://img.x.test/1.png"]
        );
        assert!(Found::read(&text("只是一段话")).items.is_empty());
        // 有画面时，光一个网页链接不顶用，收画面。
        let pictured = Offered {
            png: Some(vec![1].into()),
            ..text("https://x.test/work/1")
        };
        assert!(Found::read(&pictured).items.is_empty());
    }

    #[test]
    fn files_win_over_everything_else() {
        let offered = Offered {
            paths: vec!["C:/图/1.png".into()],
            text: Some("https://img.x.test/1.png".into()),
            ..Offered::default()
        };
        let items = Found::read(&offered).items;
        assert_eq!(items, gather::path_items(["C:/图/1.png".to_string()]));
    }
}
