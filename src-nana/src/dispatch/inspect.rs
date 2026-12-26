//! 把预览、元数据和搜索副作用交给已有的仓库查询与交互应用服务。
//!
//! 图片解码失败写回错误态。文本超过上限不截断冒充成功。搜索结果按代次丢弃。任务都经 `task_guard` 派发：服务没
//! 起来、任务排不进去或解码时 panic 都按失败写回，预览不会停在读取中。

use std::collections::BTreeMap;

use nana_ui::RuntimeProgramContext;
use serde_json::Value;

use crate::backend::app::RepositoryQueryService;
use crate::backend::services::audio_tags::embedded_lyrics;
use crate::backend::services::repository::{
    EntryScope, FacetRequest, FieldProfileRequest, FilePreviewSourceResponse, FileReadRequest,
    MetadataUpdateRequest, RevisionActionRequest, RevisionRestoreRequest, SearchRequest,
};
use crate::dispatch::playback_source::{
    MediaRequest as OpenRequest, Opened, Requester, open_media,
};
use crate::dispatch::task_guard::spawn_service;
use crate::shell::SourcePrep;
use crate::shell::inspect_lyrics::{self, LyricHint};
use crate::shell::media_formats::is_video;
use crate::shell::{
    EditorMessage, FacetJob, FinderMessage, HistoryStep, InspectEffect, InspectMessage,
    PREVIEW_MAX_EDGE, PreviewPixels, SearchRow, ShellMessage, fit_texture, load_facets,
    plugin_preview_pixels,
};
use crate::{MomoBakoApplication, decode_preview_pixels, prepare_preview_text};

/// 执行预览和搜索归约留下的请求。
pub(crate) fn effects(
    app: &mut MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
) {
    for effect in app.shell.inspect.take_effects() {
        match effect {
            InspectEffect::LoadImage { repo_id, path } => {
                dispatch_image(app, context, repo_id, path)
            }
            InspectEffect::LoadText {
                repo_id,
                path,
                markdown,
                generation,
            } => {
                dispatch_text(app, context, repo_id, path, markdown, generation);
            }
            InspectEffect::LoadNative {
                repo_id,
                path,
                view_id,
                generation,
            } => {
                dispatch_native(app, context, repo_id, path, view_id, generation);
            }
            InspectEffect::Autoplay { path, generation } => {
                app.shell
                    .reduce(ShellMessage::Inspect(InspectMessage::Autoplay {
                        path,
                        generation,
                    }));
            }
            InspectEffect::LoadMedia {
                repo_id,
                path,
                generation,
                virtual_entry,
            } => {
                dispatch_media(
                    app,
                    context,
                    MediaRequest {
                        repo_id,
                        path,
                        generation,
                        virtual_entry,
                    },
                );
            }
            InspectEffect::LoadLyrics {
                repo_id,
                audio_path,
                generation,
                lyric_path,
            } => {
                dispatch_lyrics(app, context, repo_id, audio_path, generation, lyric_path);
            }
            InspectEffect::SaveMetadata {
                repo_id,
                asset_id,
                expected_version,
                metadata,
            } => {
                dispatch_save(app, context, repo_id, asset_id, expected_version, metadata);
            }
            InspectEffect::StepHistory {
                repo_id,
                asset_id,
                step,
            } => dispatch_history(app, context, repo_id, asset_id, step),
            InspectEffect::LoadAsset { repo_id, asset_id } => {
                let ask = app.shell.detail_asks.ask();
                dispatch_asset(app, context, repo_id, asset_id, ask)
            }
            InspectEffect::ReloadAsset { repo_id, asset_id } => {
                dispatch_refresh_asset(app, context, repo_id, asset_id)
            }
            InspectEffect::Search {
                generation,
                request,
            } => dispatch_search(app, context, generation, request),
            InspectEffect::CountText {
                generation,
                request,
            } => dispatch_text_count(app, context, generation, request),
            InspectEffect::LoadFacets { generation, job } => {
                dispatch_facets(app, context, generation, job)
            }
            InspectEffect::LoadFieldProfile {
                generation,
                request,
            } => dispatch_field_profile(app, context, generation, request),
        }
    }
}

/// 图片预览要用的服务调用。产品里是仓库查询应用服务，测试里换成带后端真实媒体类型的替身。
pub(crate) trait ImagePreviewSource {
    /// 准备预览源：后端按扩展名给出媒体类型和令牌，顺带写访问记录。
    fn prepare(&self, request: FileReadRequest) -> Result<FilePreviewSourceResponse, String>;
    /// 读出文件字节。
    fn read(&self, request: FileReadRequest) -> Result<Vec<u8>, String>;
    /// 让解码插件解这张图；没有插件认这个扩展名时为空，由宿主自己解。
    fn decode(&self, request: FileReadRequest) -> Option<Result<PreviewPixels, String>>;
}

/// 产品里的预览源：在任务线程里调用仓库查询服务。
pub(crate) struct QueryImageSource {
    pub(crate) query: RepositoryQueryService,
}

impl ImagePreviewSource for QueryImageSource {
    fn prepare(&self, request: FileReadRequest) -> Result<FilePreviewSourceResponse, String> {
        self.query.prepare_preview_file_source(request)
    }

    fn read(&self, request: FileReadRequest) -> Result<Vec<u8>, String> {
        self.query.read_file(request)
    }

    fn decode(&self, request: FileReadRequest) -> Option<Result<PreviewPixels, String>> {
        let again = request.clone();
        let decoded = self.query.decode_image(request, PREVIEW_MAX_EDGE)?;
        Some(decoded.and_then(|decoded| {
            let size = (decoded.width, decoded.height);
            // 好几块画板的设计稿留着透明，画板之间露出舞台的灰底，白纸由界面垫（`design_page/boards.rs`）。
            if self.query.design_boards(again) > 1 {
                fit_texture(decoded.image, size)
            } else {
                plugin_preview_pixels(decoded.image, size)
            }
        }))
    }
}

fn dispatch_image(
    app: &MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
    repo_id: String,
    path: String,
) {
    let (fail_repo, fail_path) = (repo_id.clone(), path.clone());
    let failed = move |error| ShellMessage::PreviewPixelsLoaded {
        source: empty_source(&fail_repo, &fail_path),
        pixels: Err(error),
    };
    spawn_service(
        app.services.as_ref(),
        context,
        "图片预览",
        failed,
        |services| {
            let source = QueryImageSource {
                query: services.repository_query.clone(),
            };
            move || load_image_preview(&source, repo_id, path)
        },
    );
}

/// 图片预览在任务线程里做的事：准备预览源；有解码插件认这个扩展名就让它解，否则媒体类型是 `image/*` 才读字节、
/// 解成像素。准备、读取、解码失败和不是图片的媒体类型都按失败交回，预览框写原因。
pub(crate) fn load_image_preview(
    source: &impl ImagePreviewSource,
    repo_id: String,
    path: String,
) -> ShellMessage {
    let prepared = match source.prepare(FileReadRequest {
        repo_id: repo_id.clone(),
        path: path.clone(),
    }) {
        Ok(prepared) => prepared,
        Err(error) => {
            eprintln!("Nana 准备图片预览失败：{path}：{error}");
            return ShellMessage::PreviewPixelsLoaded {
                source: empty_source(&repo_id, &path),
                pixels: Err(error),
            };
        }
    };
    let request = FileReadRequest {
        repo_id,
        path: path.clone(),
    };
    let pixels = if let Some(decoded) = source.decode(request.clone()) {
        decoded.map_err(|error| format!("图片解码失败：{error}"))
    } else if prepared.media_type.starts_with("image/") {
        source
            .read(request)
            .and_then(|bytes| decode_preview_pixels(&bytes))
    } else {
        Err(format!("原生纹理预览暂不支持 {}", prepared.media_type))
    };
    if let Err(error) = &pixels {
        eprintln!("Nana 图片预览失败：{path}：{error}");
    }
    ShellMessage::PreviewPixelsLoaded {
        source: prepared,
        pixels,
    }
}

/// 把资源库里的一张图解成像素，不经过预览框。游戏的截图和说明里的图用它。
pub(crate) fn load_preview_pixels(
    query: RepositoryQueryService,
    request: FileReadRequest,
) -> Result<PreviewPixels, String> {
    let source = QueryImageSource { query };
    match load_image_preview(&source, request.repo_id, request.path) {
        ShellMessage::PreviewPixelsLoaded { pixels, .. } => pixels,
        _ => Err("图片没有解出来".into()),
    }
}

/// 一次音视频预览读取。`virtual_entry` 是在线条目，先准备播放源。
struct MediaRequest {
    repo_id: String,
    path: String,
    generation: u64,
    virtual_entry: bool,
}

/// 打开音视频：先试流式会话，打不开时整段解码。在线条目先经 `momobako.playback.prepare` 准备播放源，准备失败时
/// 标成可以重试，预览框给「重试」（`dispatch/playback_source.rs`）。
fn dispatch_media(
    app: &MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
    request: MediaRequest,
) {
    let MediaRequest {
        repo_id,
        path,
        generation,
        virtual_entry,
    } = request;
    let fail_path = path.clone();
    let failed = move |error| {
        let prep = SourcePrep {
            retryable: virtual_entry,
            ..SourcePrep::default()
        };
        media_message(fail_path.clone(), generation, Err(error), prep)
    };
    let extension = std::path::Path::new(&path)
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_string();
    spawn_service(
        app.services.as_ref(),
        context,
        "音视频预览",
        failed,
        |services| {
            let query = services.repository_query.clone();
            let tasks = services.tasks.clone();
            move || {
                // 和播放条装当前项走同一条路：坏的 wav、mp3、flac、ogg 报它自己的原因，预览页写出来的和播放条一致。
                let (result, mut prep, hint) = open_media(
                    &query,
                    &tasks,
                    OpenRequest {
                        requester: Requester::Preview,
                        repo_id: &repo_id,
                        path: &path,
                        extension: &extension,
                        virtual_entry,
                    },
                );
                // 音频解出来以后再读歌词，舞台先出来，读的时候写「读取歌词...」。视频不读。
                inspect_lyrics::schedule_lyrics(
                    &mut prep,
                    hint,
                    result.is_ok() && !is_video(&extension),
                );
                match result {
                    Ok(Opened::Stream(parts)) => {
                        ShellMessage::Inspect(InspectMessage::StreamLoaded {
                            path,
                            generation,
                            parts,
                            prep,
                        })
                    }
                    Ok(Opened::Memory(parts)) => media_message(path, generation, Ok(parts), prep),
                    Err(error) => media_message(path, generation, Err(error), prep),
                }
            }
        },
    );
}

fn dispatch_text(
    app: &MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
    repo_id: String,
    path: String,
    markdown: bool,
    generation: u64,
) {
    let fail_path = path.clone();
    let failed = move |error| body_error(fail_path.clone(), markdown, generation, error);
    spawn_service(
        app.services.as_ref(),
        context,
        "文本预览",
        failed,
        |services| {
            let query = services.repository_query.clone();
            move || {
                let result = query
                    .read_file(FileReadRequest {
                        repo_id,
                        path: path.clone(),
                    })
                    .map(|bytes| prepare_preview_text(&bytes));
                if let Err(error) = &result {
                    eprintln!("Nana 读取文本预览失败：{path}：{error}");
                }
                ShellMessage::Inspect(InspectMessage::BodyLoaded {
                    path,
                    markdown,
                    generation,
                    result,
                })
            }
        },
    );
}

fn dispatch_native(
    app: &MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
    repo_id: String,
    path: String,
    view_id: String,
    generation: u64,
) {
    let fail_path = path.clone();
    let failed = move |error| native_message(fail_path.clone(), generation, Err(error));
    spawn_service(
        app.services.as_ref(),
        context,
        "原生预览",
        failed,
        |services| {
            let query = services.repository_query.clone();
            move || {
                let result = query
                    .read_file(FileReadRequest {
                        repo_id,
                        path: path.clone(),
                    })
                    .and_then(|bytes| crate::shell::load_native_preview(&view_id, &bytes));
                native_message(path, generation, result)
            }
        },
    );
}

fn dispatch_save(
    app: &MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
    repo_id: String,
    asset_id: String,
    expected_version: i64,
    metadata: BTreeMap<String, Value>,
) {
    let failed = |error| saved_message(Err(error));
    spawn_service(
        app.services.as_ref(),
        context,
        "保存元数据",
        failed,
        |services| {
            let query = services.repository_query.clone();
            move || {
                let request = MetadataUpdateRequest {
                    repo_id,
                    asset_id,
                    expected_version,
                    metadata,
                    source: Some("desktop".into()),
                };
                saved_message(
                    query
                        .update_asset_metadata(request)
                        .map(|response| (response.outcome, response.asset)),
                )
            }
        },
    );
}

/// 撤销、重做或恢复到某次修订，结果按保存结果归约。
fn dispatch_history(
    app: &MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
    repo_id: String,
    asset_id: String,
    step: HistoryStep,
) {
    let name = step.label();
    let failed = |error| saved_message(Err(error));
    spawn_service(app.services.as_ref(), context, name, failed, |services| {
        let interaction = services.repository_interaction.clone();
        move || {
            let result = match step {
                HistoryStep::Undo => {
                    interaction.undo_last_revision(RevisionActionRequest { repo_id, asset_id })
                }
                HistoryStep::Redo => {
                    interaction.redo_last_revision(RevisionActionRequest { repo_id, asset_id })
                }
                HistoryStep::Restore(revision_id) => {
                    interaction.restore_revision(RevisionRestoreRequest {
                        repo_id,
                        asset_id,
                        revision_id,
                    })
                }
            };
            saved_message(
                result
                    .map(|response| (response.outcome, response.asset))
                    .map_err(|error| format!("{name}：{error}")),
            )
        }
    });
}

/// 刷新重读素材详情。和单击的 `LoadAsset` 分开：结果不改选中路径，也不打开预览。
fn dispatch_refresh_asset(
    app: &MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
    repo_id: String,
    asset_id: String,
) {
    let failed = |error| ShellMessage::RefreshAssetLoaded(Err(error));
    spawn_service(
        app.services.as_ref(),
        context,
        "刷新素材详情",
        failed,
        |services| {
            let query = services.repository_query.clone();
            move || ShellMessage::RefreshAssetLoaded(query.get_asset_detail(repo_id, asset_id))
        },
    );
}

fn dispatch_asset(
    app: &MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
    repo_id: String,
    asset_id: String,
    ask: u64,
) {
    let failed = move |error| ShellMessage::AssetDetailRead {
        ask,
        result: Err(error),
    };
    spawn_service(
        app.services.as_ref(),
        context,
        "文件元数据",
        failed,
        |services| {
            let query = services.repository_query.clone();
            move || ShellMessage::AssetDetailRead {
                ask,
                result: query.get_asset_detail(repo_id, asset_id),
            }
        },
    );
}

fn dispatch_search(
    app: &MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
    generation: u64,
    request: SearchRequest,
) {
    let failed = move |error| search_message(generation, Err(error));
    spawn_service(
        app.services.as_ref(),
        context,
        "搜索",
        failed,
        |services| {
            let query = services.repository_query.clone();
            move || {
                let result = query.search_assets(request).map(|response| {
                    response
                        .results
                        .into_iter()
                        .map(SearchRow::from_hit)
                        .collect()
                });
                search_message(generation, result)
            }
        },
    );
}

/// 统计更多条件里各字段的取值。
fn dispatch_facets(
    app: &MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
    generation: u64,
    job: FacetJob,
) {
    let loaded =
        move |result| ShellMessage::Inspect(InspectMessage::FacetsLoaded { generation, result });
    spawn_service(
        app.services.as_ref(),
        context,
        "统计筛选取值",
        move |error| loaded(Err(error)),
        |services| {
            let query = services.repository_query.clone();
            move || loaded(load_facets(job, |request| query.load_facets(request)))
        },
    );
}

/// 统计正在改的字段有哪些取值、数值怎么分布。
fn dispatch_field_profile(
    app: &MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
    generation: u64,
    request: FieldProfileRequest,
) {
    let loaded =
        move |result| ShellMessage::Conditions(EditorMessage::Loaded { generation, result });
    spawn_service(
        app.services.as_ref(),
        context,
        "统计字段取值",
        move |error| loaded(Err(error)),
        |services| {
            let query = services.repository_query.clone();
            move || loaded(query.load_field_profile(request))
        },
    );
}

/// 数满足条件的文件，不要取值。
fn dispatch_text_count(
    app: &MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
    generation: u64,
    request: SearchRequest,
) {
    let counted =
        move |result| ShellMessage::Finder(FinderMessage::TextCounted { generation, result });
    spawn_service(
        app.services.as_ref(),
        context,
        "数搜索结果",
        move |error| counted(Err(error)),
        |services| {
            let query = services.repository_query.clone();
            move || {
                let found = request
                    .repo_id
                    .ok_or_else(|| "没有打开的资源库".to_string())
                    .and_then(|repo_id| {
                        query.load_facets(FacetRequest {
                            scope: EntryScope {
                                repo_id,
                                condition: request.query.condition,
                            },
                            fields: Vec::new(),
                            limit: None,
                        })
                    });
                counted(found.map(|found| found.total))
            }
        },
    );
}

/// 音频舞台出来以后读歌词。本地路径直接读文件；没有路径时读同级 `.lrc`。
/// 读失败或服务没起来交回空正文，舞台从「读取歌词...」换成「暂无歌词」，不把预览打成失败。
fn dispatch_lyrics(
    app: &MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
    repo_id: String,
    audio_path: String,
    generation: u64,
    lyric_path: Option<String>,
) {
    let fail_path = audio_path.clone();
    let failed = move |error| {
        eprintln!("Nana 读取歌词失败：{fail_path}：{error}");
        lyrics_message(fail_path.clone(), generation, String::new())
    };
    spawn_service(
        app.services.as_ref(),
        context,
        "歌词",
        failed,
        |services| {
            let query = services.repository_query.clone();
            move || {
                let hint = lyric_path.map_or(LyricHint::Absent, LyricHint::Local);
                let text = read_lyrics(&query, &repo_id, &audio_path, hint);
                lyrics_message(audio_path, generation, text)
            }
        },
    );
}

/// 读一条音频的歌词：准备播放源时给了文件就用它，再看同级 `.lrc`，最后是音频自带的。
pub(crate) fn read_lyrics(
    query: &RepositoryQueryService,
    repo_id: &str,
    audio_path: &str,
    hint: LyricHint,
) -> String {
    let file = |path: &str| FileReadRequest {
        repo_id: repo_id.to_string(),
        path: path.to_string(),
    };
    inspect_lyrics::text_for(
        hint,
        audio_path,
        |path| query.read_file(file(path)),
        || embedded_lyrics(&query.resolve_file_path(file(audio_path))?),
    )
}

fn lyrics_message(path: String, generation: u64, text: String) -> ShellMessage {
    ShellMessage::Inspect(InspectMessage::LyricsLoaded {
        path,
        generation,
        text,
    })
}

fn media_message(
    path: String,
    generation: u64,
    result: Result<crate::shell::MediaParts, String>,
    prep: SourcePrep,
) -> ShellMessage {
    let (result, pcm, frames) = match result {
        Ok(parts) => (Ok(parts.session), parts.pcm, parts.frames),
        Err(error) => (Err(error), None, None),
    };
    ShellMessage::Inspect(InspectMessage::MediaLoaded {
        path,
        generation,
        result,
        pcm,
        frames,
        prep,
    })
}

fn native_message(
    path: String,
    generation: u64,
    result: Result<crate::shell::NativeLoad, String>,
) -> ShellMessage {
    ShellMessage::Inspect(InspectMessage::NativeLoaded {
        path,
        generation,
        result,
    })
}

fn body_error(path: String, markdown: bool, generation: u64, error: String) -> ShellMessage {
    ShellMessage::Inspect(InspectMessage::BodyLoaded {
        path,
        markdown,
        generation,
        result: Err(error),
    })
}

fn saved_message(
    result: Result<(String, crate::backend::services::repository::AssetDetail), String>,
) -> ShellMessage {
    ShellMessage::Inspect(InspectMessage::MetadataSaved(result))
}

fn search_message(generation: u64, result: Result<Vec<SearchRow>, String>) -> ShellMessage {
    ShellMessage::Inspect(InspectMessage::SearchFinished { generation, result })
}

fn empty_source(repo_id: &str, path: &str) -> FilePreviewSourceResponse {
    FilePreviewSourceResponse {
        repo_id: repo_id.to_string(),
        path: path.to_string(),
        token: String::new(),
        local_path: None,
        media_type: "application/octet-stream".into(),
        size_bytes: 0,
        modified_at: None,
    }
}

#[cfg(test)]
mod tests;
