//! 设计稿页要的事：请设计稿插件打开文件、单独画一层，登记库里的字体。

use std::sync::Arc;

use nana_ui::RuntimeProgramContext;

use crate::MomoBakoApplication;
use crate::backend::services::mutsuki_host::DesignPart;
use crate::backend::services::repository::FileReadRequest;
use crate::dispatch::task_guard::spawn_service;
use crate::shell::design_page::{DesignEffect, DesignMessage, design_message};
use crate::shell::font_page::LoadedFont;
use crate::shell::{PREVIEW_MAX_EDGE, ShellMessage, plugin_preview_pixels, rgba_png_data_url};

/// 执行归约留下的请求。
pub(crate) fn effects(
    app: &mut MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
) {
    for effect in app.shell.designs.take_effects() {
        match effect {
            DesignEffect::Open {
                ask,
                repo_id,
                path,
                retry,
            } => {
                let name = path.clone();
                let done = move |result| {
                    let path = name.clone();
                    design_message(DesignMessage::Opened { ask, path, result })
                };
                let failed = done.clone();
                spawn_service(
                    app.services.as_ref(),
                    context,
                    "打开设计稿",
                    move |error| failed(Err(error)),
                    |services| {
                        let query = services.repository_query.clone();
                        move || {
                            let opened =
                                query.open_design(FileReadRequest { repo_id, path }, retry);
                            done(opened.map(Arc::new))
                        }
                    },
                );
            }
            DesignEffect::Layer {
                ask,
                repo_id,
                path,
                layer,
                thumb,
            } => {
                let request = FileReadRequest { repo_id, path };
                draw_layer(app, context, ask, request, layer, thumb);
            }
            DesignEffect::Font { ask, repo_id, path } => {
                let name = path.clone();
                let done = move |result| {
                    let path = name.clone();
                    design_message(DesignMessage::FontRead { ask, path, result })
                };
                let failed = done.clone();
                spawn_service(
                    app.services.as_ref(),
                    context,
                    "登记设计稿用的字体",
                    move |error| failed(Err(error)),
                    |services| {
                        let query = services.repository_query.clone();
                        move || {
                            let opened = query.open_font(FileReadRequest { repo_id, path }, false);
                            done(opened.and_then(LoadedFont::register))
                        }
                    },
                );
            }
        }
    }
}

/// 单独画一层：舞台用的照预览的上限画，小图画好直接编成 PNG。
fn draw_layer(
    app: &MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
    ask: u64,
    request: FileReadRequest,
    layer: String,
    thumb: Option<u32>,
) {
    let (fail, part) = (layer.clone(), DesignPart::Layer(layer.clone()));
    let failed = move |error| {
        let layer = fail.clone();
        design_message(match thumb {
            Some(_) => DesignMessage::ThumbDrawn {
                ask,
                layer,
                result: Err(error),
            },
            None => DesignMessage::LayerDrawn {
                ask,
                layer,
                result: Err(error),
            },
        })
    };
    spawn_service(
        app.services.as_ref(),
        context,
        "单独画一层",
        failed,
        |services| {
            let query = services.repository_query.clone();
            move || {
                let edge = thumb.unwrap_or(PREVIEW_MAX_EDGE);
                let drawn = query.draw_design(request, &part, edge);
                let pixels = drawn.and_then(|drawn| {
                    plugin_preview_pixels(drawn.image, (drawn.width, drawn.height))
                });
                design_message(if thumb.is_some() {
                    let result = pixels.and_then(|pixels| {
                        rgba_png_data_url(pixels.width, pixels.height, &pixels.rgba)
                            .ok_or_else(|| "小图编不成 PNG".to_string())
                    });
                    DesignMessage::ThumbDrawn { ask, layer, result }
                } else {
                    DesignMessage::LayerDrawn {
                        ask,
                        layer,
                        result: pixels,
                    }
                })
            }
        },
    );
}
