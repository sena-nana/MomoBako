//! 第三方照着写的示例插件：仓库里的两份清单原样打包，走正常安装流程，装得上也调得动。

use serde_json::json;

use super::ui_call_tests::{write_package_files, Fixture};
use super::*;

#[test]
fn the_backend_example_installs_and_answers() {
    let manifest: Value = serde_json::from_str(include_str!(
        "../../../../External/Plugins/example/backend-rust/manifest.json"
    ))
    .unwrap();
    let guest = include_str!("../../../../External/Plugins/example/backend-rust/plugin.toml");
    let executable = manifest["entry"]["backend"]["executable"].as_str().unwrap();
    let _fixture = Fixture::with_package("example-backend-ping", |package| {
        write_package_files(package, &manifest, executable, guest)
    });
    let output = call_plugin("example.backend-ping", "ping", json!({})).unwrap();
    assert!(test_plugin::pid(&output) > 0);
}
