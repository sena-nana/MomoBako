//! 装载内置插件的模板，以及谁来画、给什么数据。

use std::collections::BTreeMap;

use serde_json::json;

use super::*;

/// 仓库里内置插件的界面，按包里的内容拼出来。
fn bundled(name: &str) -> (PluginManifest, PluginUiBundle) {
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
    for name in ["library-anime", "library-audio"] {
        let (manifest, bundle) = bundled(name);
        plugins.push(manifest);
        bundles.push(bundle);
    }
    let uis = PluginUis::load(&bundles, &plugins);
    for bundle in &bundles {
        assert_eq!(uis.problem(&bundle.plugin_id), None);
    }
    let none = Preferences::new();
    for kind in ["anime", "audio"] {
        let tile = uis.tile(Some(kind), &none).expect("卡片");
        let inspector = &uis.inspectors(Some(kind))[0];
        for ui in [tile, inspector] {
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
    let uis = PluginUis::load(&[mine.clone(), official], std::slice::from_ref(&manifest));
    let drawn = |chosen: &Preferences| {
        uis.tile(Some("anime"), chosen)
            .map(|ui| ui.plugin_id.clone())
    };
    let none = Preferences::new();
    assert_eq!(drawn(&none).as_deref(), Some("momobako.library.anime"));
    let chosen = Preferences::from([("ui.tile.anime".into(), "user.tile".into())]);
    assert_eq!(drawn(&chosen).as_deref(), Some("user.tile"));
    let alone = PluginUis::load(&[mine], &[manifest]);
    assert!(
        alone.tile(Some("anime"), &none).is_none(),
        "没选过的第三方画法不顶掉宿主的"
    );
}

#[test]
fn a_broken_template_is_reported_with_its_place() {
    let bad = third_party("<template>\n  <Button/>\n</template>");
    let uis = PluginUis::load(&[bad], &[]);
    let problem = uis.problem("user.tile").expect("要说明原因");
    assert!(problem.starts_with("ui/t.vue:2:"), "{problem}");
    assert!(uis.0.tiles.is_empty());
}
