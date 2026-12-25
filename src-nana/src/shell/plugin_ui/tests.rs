//! 装载内置插件的模板，以及谁来画、给什么数据。

use std::collections::BTreeMap;

use serde_json::json;

use super::*;
use crate::backend::services::repository::{PluginManifest, PluginUiBundle, PluginUiItem};

/// 仓库里内置插件的界面，按包里的内容拼出来。
pub(in crate::shell) fn bundled(name: &str) -> (PluginManifest, PluginUiBundle) {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../External/Plugins")
        .join(name);
    let read = |path: &str| std::fs::read_to_string(root.join(path)).expect(path);
    // 包里的清单不写装好以后才有的那几项。
    let mut raw = json!({ "enabled": true, "source": "official", "runtime": "manifest-only",
        "status": "ready" });
    let own: serde_json::Map<String, Value> =
        serde_json::from_str(&read("manifest.json")).expect("清单");
    raw.as_object_mut().expect("对象").extend(own);
    let manifest: PluginManifest = serde_json::from_value(raw).expect("清单");
    let items: Vec<PluginUiItem> =
        serde_json::from_value(manifest.contributes["ui"]["items"].clone()).expect("界面声明");
    let bundle = PluginUiBundle {
        plugin_id: manifest.plugin_id.clone(),
        plugin_name: manifest.name.clone(),
        official: true,
        templates: items
            .iter()
            .map(|item| (item.entry.clone(), read(&item.entry)))
            .collect(),
        items,
        ..PluginUiBundle::default()
    };
    (manifest, bundle)
}

#[test]
fn bundled_templates_load_and_read_only_declared_fields() {
    let mut plugins = Vec::new();
    let mut bundles = Vec::new();
    for name in [
        "library-anime",
        "library-asmr",
        "library-audio",
        "library-font",
        "library-model3d",
    ] {
        let (manifest, bundle) = bundled(name);
        plugins.push(manifest);
        bundles.push(bundle);
    }
    let uis = PluginUis::load(&bundles, &plugins, &PluginUis::default());
    for bundle in &bundles {
        assert_eq!(uis.problem(&bundle.plugin_id), None);
    }
    let none = Preferences::new();
    for kind in ["anime", "audio", "font", "model3d"] {
        let tile = uis.tile(Some(kind), &none);
        assert_eq!(tile.is_some(), !["font", "model3d"].contains(&kind));
        let inspector = uis.inspectors(Some(kind)).first();
        let views = uis.views(kind).iter().map(KindSource::ui);
        for ui in tile.into_iter().chain(inspector).chain(views) {
            for field in ui.reads.fields() {
                assert!(
                    uis.0.fields[kind].iter().any(|known| known == field),
                    "{kind} 没声明 {field}"
                );
            }
        }
    }
}

fn third_party(source: &str) -> PluginUiBundle {
    PluginUiBundle {
        plugin_id: "user.tile".into(),
        plugin_name: "用户插件".into(),
        items: vec![
            serde_json::from_value(json!({ "id": "t", "slot": "tile", "kinds": ["anime"],
                "capabilityId": "ui.tile.anime", "entry": "ui/t.vue" }))
            .expect("声明"),
        ],
        templates: BTreeMap::from([("ui/t.vue".to_string(), source.to_string())]),
        ..PluginUiBundle::default()
    }
}

#[test]
fn the_chosen_plugin_draws_the_card_then_the_official_one() {
    let (manifest, official) = bundled("library-anime");
    let mine = third_party("<template><Text>{{ asset.name }}</Text></template>");
    let uis = PluginUis::load(
        &[mine.clone(), official],
        std::slice::from_ref(&manifest),
        &PluginUis::default(),
    );
    let drawn = |chosen: &Preferences| {
        uis.tile(Some("anime"), chosen)
            .map(|ui| ui.plugin_id.clone())
    };
    let none = Preferences::new();
    assert_eq!(drawn(&none).as_deref(), Some("momobako.library.anime"));
    let chosen = Preferences::from([("ui.tile.anime".into(), "user.tile".into())]);
    assert_eq!(drawn(&chosen).as_deref(), Some("user.tile"));
    let alone = PluginUis::load(&[mine], &[manifest], &PluginUis::default());
    assert!(
        alone.tile(Some("anime"), &none).is_none(),
        "没选过的第三方画法不顶掉宿主的"
    );
}

#[test]
fn a_broken_template_is_reported_with_its_place() {
    let bad = third_party("<template>\n  <Button/>\n</template>");
    let uis = PluginUis::load(&[bad], &[], &PluginUis::default());
    let problem = uis.problem("user.tile").expect("要说明原因");
    assert!(problem.starts_with("ui/t.vue:2:"), "{problem}");
    assert!(uis.0.tiles.is_empty());
}

#[test]
fn loading_the_same_packages_again_changes_nothing() {
    let (manifest, bundle) = bundled("library-anime");
    let plugins = std::slice::from_ref(&manifest);
    let first = PluginUis::load(
        std::slice::from_ref(&bundle),
        plugins,
        &PluginUis::default(),
    );
    let again = PluginUis::load(std::slice::from_ref(&bundle), plugins, &first);
    assert!(Arc::ptr_eq(&first.0, &again.0));
    let none = Preferences::new();
    let stamp = |uis: &PluginUis| uis.tile(Some("anime"), &none).expect("卡片").stamp;
    let mut changed = bundle;
    let entry = changed.templates.get_mut("ui/tile.vue").expect("模板");
    *entry = entry.replace("第 {{", "EP {{");
    let updated = PluginUis::load(&[changed], plugins, &first);
    assert_ne!(stamp(&first), stamp(&updated), "模板内容变了要换画法");
    assert_eq!(
        first.inspectors(Some("anime"))[0].stamp,
        updated.inspectors(Some("anime"))[0].stamp,
        "没变的那块沿用"
    );
}

/// 挂着的壳层里有没有写着 `text` 的节点。
pub(super) fn shows(window: &nana_ui::ApplicationWindow, text: &str) -> bool {
    let document = window.document.document();
    let world = window.document.context().world();
    world
        .nodes_of_component(document, crate::component_type::<nana_ui::runtime::Text>())
        .any(|node| world.text(node) == Some(text))
}

/// 按现在的模型同步一次并排版。
fn show(model: &crate::shell::ShellViewModel, window: &mut nana_ui::ApplicationWindow) {
    crate::shell::mount_shell(&mut window.document, model).expect("同步壳层");
    for _ in 0..4 {
        window
            .document
            .flush(
                nana_ui::runtime::LayoutViewport::new(1200.0, 800.0),
                &mut nana_ui::NanaTextShaper::default(),
            )
            .expect("排版");
    }
}

/// 目录先列出来、界面后装好；然后升级、停用：挂着的卡片都要跟着换画法。
/// 网格的卡片尺寸和谁来画无关，行的身份里不带画法就不会重建。
#[test]
fn cards_already_on_screen_follow_the_loaded_plugins() {
    use crate::shell::admin::AdminMessage;
    use crate::shell::{DisplayMode, ShellMessage, ShellViewModel};

    let mut model = crate::shell::acceptance_gap_models()
        .into_iter()
        .find(|(name, _)| *name == "live-files")
        .expect("文件页场景")
        .1;
    let mut row = model.files.rows[..]
        .iter()
        .find(|row| row.kind == "file")
        .expect("文件")
        .clone();
    row.asset_kind = Some("anime".into());
    row.metadata.insert("episodeNumber".into(), json!(7));
    model.files.rows = vec![row];
    model.files.display_mode = DisplayMode::Grid;
    let mut window = nana_ui::ApplicationWindow::new();
    window.document = crate::acceptance_document_for_model(model.clone()).expect("挂载壳层");
    show(&model, &mut window);
    assert!(!shows(&window, "第 7 集"));

    let (manifest, mut bundle) = bundled("library-anime");
    let load = |model: &mut ShellViewModel, bundles: &[PluginUiBundle]| {
        let previous = model.admin.plugin_uis.clone();
        let uis = PluginUis::load(bundles, std::slice::from_ref(&manifest), &previous);
        let request = model.admin.plugin_uis_request;
        model.reduce(ShellMessage::Admin(AdminMessage::PluginUisLoaded {
            request,
            result: Ok(uis),
        }));
    };
    load(&mut model, std::slice::from_ref(&bundle));
    show(&model, &mut window);
    assert!(
        shows(&window, "第 7 集"),
        "后装好的界面要画到已经列出的卡片上"
    );

    let entry = bundle.templates.get_mut("ui/tile.vue").expect("模板");
    *entry = entry.replace("第 {{", "EP {{");
    load(&mut model, std::slice::from_ref(&bundle));
    show(&model, &mut window);
    assert!(shows(&window, "EP 7 集"), "升级以后用新模板");

    load(&mut model, &[]);
    show(&model, &mut window);
    assert!(!shows(&window, "EP 7 集"), "停用以后退回宿主画法");
}

/// 只有第三方画法时要能选到它，选「默认」清掉偏好。
#[test]
fn third_party_tiles_can_be_chosen_in_settings() {
    use crate::shell::ShellViewModel;
    use crate::shell::admin::tile_choices;

    let mut model = ShellViewModel::default();
    let (manifest, official) = bundled("library-anime");
    let load = |bundles: &[PluginUiBundle]| {
        PluginUis::load(
            bundles,
            std::slice::from_ref(&manifest),
            &PluginUis::default(),
        )
    };
    model.admin.plugins = vec![manifest.clone()];
    model.admin.plugin_uis = load(std::slice::from_ref(&official));
    assert!(tile_choices(&model).is_empty(), "只有官方画法没得选");
    let mine = third_party("<template><Text>{{ asset.name }}</Text></template>");
    model.admin.plugin_uis = load(&[official, mine]);
    let choices = tile_choices(&model);
    assert_eq!(choices.len(), 1);
    assert_eq!(choices[0].options.len(), 2);
    assert_eq!(
        choices[0].options[1],
        ("user.tile".into(), "用户插件".into())
    );
    assert_eq!(choices[0].selected, "");
    model
        .player
        .preferences
        .insert("ui.tile.anime".into(), "user.tile".into());
    assert_eq!(tile_choices(&model)[0].selected, "user.tile");
}
