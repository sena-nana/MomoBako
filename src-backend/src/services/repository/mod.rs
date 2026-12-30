//! Repository domain service facade and module map.

use rusqlite::{params, types::Type, Connection, OptionalExtension, Transaction};
use serde::{Deserialize, Serialize};
use sha1::{Digest as Sha1Digest, Sha1};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    ffi::OsString,
    fs::{self, File, OpenOptions},
    hash::{Hash, Hasher},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use time::{format_description::well_known::Rfc3339, OffsetDateTime};

use crate::services::child_process;

mod action;
mod api_design;
mod archive_collage;
mod asset_group;
mod asset_kind;
mod asset_mutation;
mod asset_store;
mod atomic_io;
mod background;
mod browser;
mod cache_usage;
mod cancellation;
mod candidates;
mod collections;
mod conditions;
mod contracts;
mod deletion;
mod discovery;
mod duplicates;
pub mod eagle_import;
mod entry_list;
mod entry_names;
mod export;
mod external_assets;
mod facade;
mod field_values;
mod file_transfer;
mod filesystem_backend;
mod folder_info;
mod folders;
mod gather;
mod grouping;
#[cfg(test)]
mod internal_tests;
mod library_id;
mod library_mark;
mod library_place;
mod link_change;
mod lookup;
mod management;
mod metadata_origin;
mod opening;
mod operation;
mod organize;
mod pathing;
mod patience;
mod playback;
mod playlist;
mod plugin;
mod plugin_runtime;
mod progress;
mod query;
mod read_model;
mod records;
mod registry_store;
mod revision;
mod schema;
mod search_engine;
mod search_index;
mod smart_folder;
mod source_state;
mod state;
mod storage;
mod sync_defaults;
mod sync_disk;
mod sync_engine;
mod sync_gate;
mod sync_hardlink;
mod sync_incremental;
mod sync_metadata;
mod sync_moves;
mod sync_neighbours;
mod sync_reread;
mod sync_run;
mod sync_unchanged;
mod tags;
mod take;
#[cfg(test)]
mod test_plugin;
pub(crate) mod test_support;
mod thumbnail;
mod thumbnail_size;
mod trash;
mod utils;
mod volume;
mod web_mark;
mod whole_folder;

pub use self::api_design::external_api_definitions;
use self::api_design::*;
use self::archive_collage::*;
use self::asset_group::*;
use self::asset_kind::*;
use self::asset_mutation::*;
use self::atomic_io::*;
pub use self::browser::is_archive_path;
use self::browser::locate;
pub(crate) use self::browser::{
    archive_file, archive_thumbnail, browse_archive, copy_entries, outer_archive, unlock_archive,
};
pub use self::cancellation::CANCELLED;
pub(crate) use self::cancellation::{CancellationCheck, NeverCancelled};
pub(crate) use self::candidates::ParsedCandidates;
use self::candidates::*;
pub use self::candidates::{candidate_field_vacant, writable_candidate_fields};
pub(crate) use self::collections::OrderTask;
pub use self::conditions::parse_query;
use self::conditions::*;
pub use self::contracts::*;
use self::discovery::*;
pub(crate) use self::eagle_import::import_eagle_library;
pub(crate) use self::entry_names::clean_entry_name;
use self::entry_names::*;
pub use self::entry_names::{entry_name_problem, is_forbidden_name_char, is_reserved_device_name};
use self::export::*;
pub(crate) use self::external_assets::{ExternalCollector, ExternalGate, ExternalRequestError};
use self::facade::read_records;
pub(crate) use self::facade::CoverFrom;
pub use self::field_values::date_bucket;
use self::file_transfer::*;
pub(crate) use self::file_transfer::{
    backend_summary_supports_local_root_access, backend_summary_supports_local_write_access,
};
use self::filesystem_backend::*;
use self::folders::*;
#[cfg(test)]
pub(crate) use self::gather::look_at_watched;
pub(crate) use self::gather::{read_dropped_page, read_dropped_text, start_watching, Gather};
use self::library_id::*;
use self::library_mark::*;
use self::library_place::*;
pub use self::lookup::{lookup_provider_serves, lookup_providers, LookupProvider};
pub(crate) use self::lookup::{Lookup, PluginLookupHost};
use self::metadata_origin::*;
pub(crate) use self::opening::Permit;
#[cfg(test)]
pub(crate) use self::operation::Alone;
pub(crate) use self::operation::WriteHold;
use self::operation::{Expected, Operation, Origin};
use self::pathing::*;
pub(crate) use self::patience::waiting_until;
#[cfg(test)]
pub(crate) use self::playback::download_playlist_with_progress;
pub(crate) use self::playback::download_playlist_with_progress_cancellable;
pub(crate) use self::plugin::extract_zip_plugin;
pub(crate) use self::plugin::plugin_data_dir;
pub(crate) use self::plugin::runtime_plugins_dir;
pub(crate) use self::plugin::ExporterContribution;
use self::plugin::{
    apply_plugin_settings, broken_plugin_manifest, defaults_need_same_folder,
    drop_contested_aliases, ensure_plugin_data_dir, ensure_repository_backend_runtime_available,
    is_source_plugin, load_plugin_config_values, load_plugin_settings,
    migrate_builtin_plugin_data_dirs, nearby_extensions_of, parse_plugin_manifest_with_source,
    parser_block_reason, plugin_legacy_ids, plugins_told_at_start,
    read_plugin_manifest_from_archive, refuse_reserved_ids, resolve_plugin_manifest_dependencies,
    shutdown_helper_state_dir,
};
pub(crate) use self::plugin::{
    archive_reader_of, asset_reader_of, design_reader_of, exporter_of, image_decoder_of,
    page_reader_of, text_reader_of, work_reader_of,
};
pub use self::plugin::{export_formats, ExportFormat};
#[cfg(test)]
use self::plugin::{is_repository_backend_plugin, parse_plugin_manifest};
pub use self::plugin::{PLUGIN_UI_CALL_TIMEOUT, PLUGIN_UI_REQUEST_LIMIT};
use self::plugin_runtime::*;
#[cfg(test)]
pub(crate) use self::plugin_runtime::{
    install_local_filesystem_test_plugin_archive, set_test_downloader_playback_hook,
    set_test_downloader_track_package_hook,
};
pub(crate) use self::plugin_runtime::{native_plugin_specs, NativePluginSpec};
use self::read_model::*;
use self::records::*;
use self::registry_store::*;
pub(crate) use self::registry_store::{is_internal_repository_dir, is_unlisted_name};
use self::revision::{open_repository, patch_asset};
use self::schema::*;
use self::search_engine::*;
use self::source_state::*;
pub use self::state::RepositoryState;
pub(crate) use self::state::RepositoryStructureRefreshRequest;
use self::storage::*;
use self::sync_defaults::*;
use self::sync_disk::*;
use self::sync_engine::*;
use self::sync_gate::*;
use self::sync_hardlink::*;
use self::sync_incremental::{
    sync_repository_changed_paths as sync_repository_changed_paths_incremental,
    upsert_changed_directory_records,
};
use self::sync_metadata::*;
use self::sync_moves::*;
use self::sync_neighbours::*;
use self::sync_reread::*;
pub(crate) use self::sync_run::Locked;
use self::sync_run::*;
use self::sync_unchanged::*;
pub use self::tags::tag_key;
pub(crate) use self::tags::TagChange;
pub(crate) use self::take::{clear_secret_staging, clear_staging, free_bytes, Take};
#[cfg(test)]
pub(crate) use self::test_plugin::{
    call_eagle_library, call_local_filesystem, call_test_source, disable_local_filesystem_adapter,
    enable_local_filesystem_adapter, local_filesystem_adapter_enabled,
};
pub use self::thumbnail::preview_media_type_for_extension;
use self::thumbnail::*;
pub(crate) use self::thumbnail::{draw_until_current, file_sha256};
use self::thumbnail_size::*;
use self::trash::*;
pub use self::utils::format_size_label;
pub(crate) use self::utils::only_read;
use self::utils::*;
use self::volume::*;
use self::whole_folder::*;
