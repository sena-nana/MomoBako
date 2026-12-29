//! Plugin, cache, and API design operations.

use super::*;
use crate::services::mutsuki_host;
use std::path::Path;

mod api;
mod archive;
mod config;
mod data_dirs;
mod exporter;
mod helper_processes;
mod host_started;
mod identity;
mod manifest;
mod nearby;
mod ui;
mod ui_actions;
mod ui_call;
mod ui_relocate;
mod ui_repository;

pub(super) use api::*;
pub(crate) use archive::*;
pub(crate) use config::*;
pub(crate) use data_dirs::*;
pub use exporter::{export_formats, ExportFormat};
pub(crate) use exporter::{exporter_of, ExporterContribution};
pub(super) use helper_processes::shutdown_helper_state_dir;
pub(super) use host_started::{notify_host_started, plugins_told_at_start};
use identity::refuse_taken_aliases;
pub(super) use identity::{drop_contested_aliases, refuse_reserved_ids};
pub(crate) use manifest::*;
pub(super) use nearby::{nearby_files_of, NearbyFiles, ReferenceSyntax};
pub(crate) use ui::*;
pub(super) use ui_actions::apply as apply_ui_actions;
pub(super) use ui_call::call_plugin_ui;
pub use ui_call::{PLUGIN_UI_CALL_TIMEOUT, PLUGIN_UI_REQUEST_LIMIT};

const PLUGIN_PACKAGE_FORMAT_VERSION: u32 = 2;
const PLUGIN_PACKAGE_MANIFEST: &str = "momobako.package.json";

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PluginPackageEnvelope {
    format_version: u32,
    plugin_id: String,
    version: String,
    target_triple: String,
    deployment: String,
    product_manifest: String,
    #[serde(default)]
    runtime_manifest: Option<String>,
    #[serde(default)]
    artifacts: Vec<PluginPackageArtifact>,
}

#[derive(Debug, Deserialize)]
struct PluginPackageArtifact {
    role: String,
    path: String,
    sha256: String,
    #[serde(default)]
    executable: bool,
}
