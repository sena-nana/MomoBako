//! 看 3D 模型的对照场景：页面上的一把椅子，和开着单子、画着尺寸的全屏。
//!
//! 椅子是夹具 `chair.glb`，和插件交出来的一样是自足的 GLB，尺寸按米写。

use serde_json::json;

use super::super::image_view::{ImageViewMessage, image_message};
use super::super::model_page::{ModelEffect, ModelMessage, Show, model_message};
use super::super::{ShellMessage, ShellViewModel};
use super::group_scenes::load_plugin_uis;
use super::player_scenes::preview_scene_with;
use crate::backend::services::mutsuki_host::{ModelFile, ModelInfo, ModelTexture};
use crate::model_view::LoadedModel;

const CHAIR: &[u8] = include_bytes!("../../../tests/fixtures/chair.glb");
/// 找到了的贴图，都在模型旁边。
const TEXTURES: [&str; 3] = ["木纹.png", "坐垫.png", "坐垫凹凸.png"];

pub(super) fn models() -> Vec<(&'static str, ShellViewModel)> {
    let full = vec![
        model_message(ModelMessage::Show(Show::Plain)),
        model_message(ModelMessage::Sides(true)),
        image_message(ImageViewMessage::EnterFull),
        image_message(ImageViewMessage::MenuToggled(true)),
    ];
    let wires = vec![
        model_message(ModelMessage::Show(Show::Wire)),
        image_message(ImageViewMessage::EnterFull),
    ];
    vec![
        ("live-model", scene(Vec::new())),
        ("live-model-full", scene(full)),
        ("live-model-wires", scene(wires)),
    ]
}

fn scene(messages: Vec<ShellMessage>) -> ShellViewModel {
    let mut model = preview_scene_with(
        "橡木扶手椅.gltf",
        19_293_798,
        &[
            ("libraryKind", json!("model3d")),
            ("polygonCount", json!(12_480)),
            ("materials", json!(2)),
            ("rigged", json!(false)),
            ("format", json!("glTF 2.0")),
            ("license", json!("署名后可用（CC BY 4.0）")),
        ],
    );
    load_plugin_uis(&mut model);
    answer_models(&mut model);
    for message in messages {
        model.reduce(message);
        answer_models(&mut model);
    }
    model
}

/// 替后台任务打开模型。
pub(in crate::shell) fn answer_models(model: &mut ShellViewModel) {
    for effect in model.models.take_effects() {
        let ModelEffect::Open { ask, path, .. } = effect else {
            continue;
        };
        let result = LoadedModel::read(chair());
        model.reduce(model_message(ModelMessage::Opened { ask, path, result }));
    }
}

/// 模型插件会交出来的样子。
fn chair() -> ModelFile {
    let mut textures = TEXTURES
        .map(|name| ModelTexture {
            name: name.into(),
            path: Some(name.into()),
            missing: false,
            asset_id: Some(name.into()),
        })
        .to_vec();
    textures.push(ModelTexture {
        name: "textures/oak_rough.png".into(),
        missing: true,
        ..ModelTexture::default()
    });
    ModelFile {
        info: ModelInfo {
            triangles: 12_480,
            materials: 2,
            metres: Some(1.0),
            textures,
            ..ModelInfo::default()
        },
        glb: CHAIR.into(),
    }
}
