//! Repository persistence constants and SQL schema.

pub(super) const REGISTRY_FILE_NAME: &str = "repositories.db";
pub(super) const REPO_META_DIR: &str = ".momo";
pub(super) const LEGACY_REPO_META_DIR: &str = ".meta";
pub(super) const REPO_TRASH_DIR: &str = "trash";
pub(super) const REPO_TRASH_MANIFEST_FILE_NAME: &str = "trash.json";
pub(super) const REPO_METADATA_FILE_NAME: &str = "repository.json";
pub(super) const REPO_DB_FILE_NAME: &str = "metadata.db";
pub(super) const REPO_SCHEMA_VERSION: i64 = 7;
pub(super) const THUMBNAIL_SIZE: u32 = 256;
pub(super) const MAX_REMOTE_THUMBNAIL_BYTES: u64 = 10 * 1024 * 1024;

pub(super) const REGISTRY_SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS repositories (
  repo_id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  path TEXT NOT NULL UNIQUE,
  backend_plugin_id TEXT NOT NULL,
  backend_config_json TEXT NOT NULL DEFAULT '{}',
  status TEXT NOT NULL,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);

-- 原来的位置上现在是别的资源库，登记先收在这里，列和 `repositories` 一样，回来了再接上。
CREATE TABLE IF NOT EXISTS displaced_repositories (
  repo_id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  path TEXT NOT NULL,
  backend_plugin_id TEXT NOT NULL,
  backend_config_json TEXT NOT NULL DEFAULT '{}',
  status TEXT NOT NULL,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  library_id TEXT,
  library_created_at TEXT,
  library_db_created_at TEXT,
  library_volume TEXT,
  library_volume_path TEXT
);

CREATE TABLE IF NOT EXISTS schema_version (
  component TEXT PRIMARY KEY,
  version INTEGER NOT NULL
);

-- 盯着这台电脑上的哪些文件夹，有新文件就收进来。
CREATE TABLE IF NOT EXISTS watch_rules (
  rule_id TEXT PRIMARY KEY,
  repo_id TEXT NOT NULL,
  folder_id TEXT NOT NULL,
  source_path TEXT NOT NULL,
  tags_json TEXT NOT NULL,
  move_original INTEGER NOT NULL,
  paused INTEGER NOT NULL,
  created_at TEXT NOT NULL
);

-- 收过的，和建规则时已经在那儿的（collected 是 0）。
CREATE TABLE IF NOT EXISTS watch_seen (
  rule_id TEXT NOT NULL,
  path TEXT NOT NULL,
  size_bytes INTEGER NOT NULL,
  modified_at TEXT NOT NULL,
  collected INTEGER NOT NULL,
  -- 是库里的哪一件。
  asset_id TEXT,
  -- 收好了，原文件还没移走。
  leaving INTEGER NOT NULL,
  -- 收过以后又变，重收了几次。
  rewrites INTEGER NOT NULL,
  seen_at TEXT NOT NULL,
  PRIMARY KEY (rule_id, path)
) WITHOUT ROWID;

INSERT INTO schema_version(component, version)
VALUES ('registry', 1)
ON CONFLICT(component) DO UPDATE SET version = excluded.version;
"#;

pub(super) const LOCAL_FILESYSTEM_PLUGIN_ID: &str = "momobako.local-filesystem";
pub(super) const LEGACY_LOCAL_FILESYSTEM_PLUGIN_ID: &str = "builtin.local-filesystem";
pub(super) const NETEASE_CLOUD_MUSIC_PLUGIN_ID: &str = "momobako.netease.source";
pub(super) const LEGACY_NETEASE_CLOUD_MUSIC_PLUGIN_ID: &str = "momobako.source.netease-cloud-music";
pub(super) const AUDIO_PLAYER_PLUGIN_ID: &str = "momobako.player.audio";
pub(super) const LEGACY_AUDIO_PLAYER_PLUGIN_ID: &str = "momobako.preview.media";
pub(super) const NETEASE_CLOUD_MUSIC_PROVIDER_ID: &str = "netease-cloud-music";
pub(super) const PLUGIN_SDK_VERSION: &str = "2";

/// 按内容找素材的索引，替掉只有哈希的那一个。
///
/// 大小和更新时间也排在里面：找「内容一样、最近改过的一件」时第一条就是，几万件内容相同也不用逐条看、再排序。
pub(super) const ASSET_CONTENT_INDEX_SQL: &str = r#"
DROP INDEX IF EXISTS idx_assets_repo_hash;
CREATE INDEX IF NOT EXISTS idx_assets_repo_content
ON assets(repo_id, hash, size_bytes, updated_at DESC);
"#;

pub(super) const REPOSITORY_SCHEMA_SQL: &str = r#"
PRAGMA foreign_keys = ON;

CREATE TABLE IF NOT EXISTS repositories (
  repo_id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  root_path TEXT NOT NULL UNIQUE,
  schema_version INTEGER NOT NULL,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  -- 整库同步第一次完整做完的时间，空着是从来没有做完过。
  first_synced_at TEXT
);

CREATE TABLE IF NOT EXISTS assets (
  asset_id TEXT PRIMARY KEY,
  repo_id TEXT NOT NULL,
  path TEXT NOT NULL,
  filename TEXT NOT NULL,
  extension TEXT NOT NULL,
  size_bytes INTEGER NOT NULL,
  created_at TEXT NOT NULL,
  modified_at TEXT NOT NULL,
  hash TEXT,
  status TEXT NOT NULL,
  version INTEGER NOT NULL DEFAULT 1,
  updated_at TEXT NOT NULL,
  last_accessed_at TEXT,
  thumbnail_path TEXT,
  is_virtual INTEGER NOT NULL DEFAULT 0,
  provider_id TEXT,
  provider_item_id TEXT,
  source_payload_json TEXT,
  local_absolute_path TEXT,
  -- 同步什么时候发现文件不见了；在程序里删掉的没有。认搬家要用（sync_moves）。
  missing_since TEXT,
  -- 默认元数据由谁补齐过，同步靠它认出不用再问插件的（sync_unchanged）。
  defaults_from TEXT,
  FOREIGN KEY(repo_id) REFERENCES repositories(repo_id)
);

-- 文件夹编号：说明、规则、条件认它，不认路径。directories 是扫描结果，会整份重写。
CREATE TABLE IF NOT EXISTS folder_ids (
  folder_id TEXT PRIMARY KEY,
  repo_id TEXT NOT NULL,
  path TEXT NOT NULL,
  last_seen_at TEXT NOT NULL,
  missing_since TEXT,
  FOREIGN KEY(repo_id) REFERENCES repositories(repo_id)
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_folder_ids_present
ON folder_ids(repo_id, path) WHERE missing_since IS NULL;
CREATE INDEX IF NOT EXISTS idx_folder_ids_path ON folder_ids(repo_id, path);

-- 在程序里删掉、又从回收站清掉了的文件夹：folder_ids 里那一行还在（从它里面删掉的东西要知道放回哪），
-- 但是同名的新文件夹不再认回它。
CREATE TABLE IF NOT EXISTS purged_folders (
  folder_id TEXT PRIMARY KEY
);

-- 从 Eagle 资源库收进来的素材在那边的编号，再导一次时认得出是同一件。
CREATE TABLE IF NOT EXISTS eagle_items (
  asset_id TEXT PRIMARY KEY,
  eagle_item_id TEXT NOT NULL
);

-- 「收进这个文件夹就加这些标签」，folder_id 为空的是资源库最外层。
CREATE TABLE IF NOT EXISTS folder_tag_rules (
  repo_id TEXT NOT NULL,
  folder_id TEXT NOT NULL,
  tags_json TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  PRIMARY KEY(repo_id, folder_id)
);

-- 合集：一组素材的名单，不动文件。删一个连里面的合集和名单一起删，由 `collections` 模块自己删，不靠外键。
CREATE TABLE IF NOT EXISTS collections (
  collection_id TEXT PRIMARY KEY,
  repo_id TEXT NOT NULL,
  parent_id TEXT,
  name TEXT NOT NULL,
  icon TEXT,
  color TEXT,
  note TEXT,
  manual_order INTEGER NOT NULL DEFAULT 0,
  sort_order INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_collections_parent ON collections(repo_id, parent_id, sort_order);

-- 素材在合集里（既是名单也是次序），或在文件夹里手动排的次序（只是次序，在不在看磁盘）。
-- container_id 是合集编号或文件夹编号，最外层是空的；rank 按字节排，没有排过的是空的。
CREATE TABLE IF NOT EXISTS placements (
  repo_id TEXT NOT NULL,
  container_kind TEXT NOT NULL,
  container_id TEXT NOT NULL,
  asset_id TEXT NOT NULL,
  rank TEXT,
  added_at TEXT NOT NULL,
  PRIMARY KEY(repo_id, container_kind, container_id, asset_id)
) WITHOUT ROWID;

CREATE INDEX IF NOT EXISTS idx_placements_rank
ON placements(repo_id, container_kind, container_id, rank);
CREATE INDEX IF NOT EXISTS idx_placements_asset ON placements(repo_id, asset_id);

-- 文件夹的说明、图标、颜色。source_* 是来源给的，同步只换它们；没有前缀的是用户写的，空着就用来源的，
-- 空文本是用户清掉了。folder_id 为空的是最外层。
CREATE TABLE IF NOT EXISTS folder_info (
  repo_id TEXT NOT NULL,
  folder_id TEXT NOT NULL,
  note TEXT,
  icon TEXT,
  color TEXT,
  manual_order INTEGER NOT NULL DEFAULT 0,
  source_note TEXT,
  source_icon TEXT,
  source_color TEXT,
  -- 来源自己给这个文件夹的编号，来源里改了名、挪了位置靠它认。
  source_folder_id TEXT,
  updated_at TEXT NOT NULL,
  PRIMARY KEY(repo_id, folder_id)
);

-- 标签自己的东西：写法、颜色，合并以后旧名字指向哪个。
CREATE TABLE IF NOT EXISTS tag_info (
  repo_id TEXT NOT NULL,
  normalized TEXT NOT NULL,
  name TEXT NOT NULL,
  color TEXT,
  merged_into TEXT,
  updated_at TEXT NOT NULL,
  PRIMARY KEY(repo_id, normalized)
);

-- 标签组的颜色。不放进 tag_groups：挂载的资源库同步时那张表整份重写。
CREATE TABLE IF NOT EXISTS tag_group_colors (
  repo_id TEXT NOT NULL,
  group_id TEXT NOT NULL,
  color TEXT NOT NULL,
  PRIMARY KEY(repo_id, group_id)
);

-- 没做完的标签改名、合并、删除。into_name 空着的是删除。
CREATE TABLE IF NOT EXISTS tag_changes (
  change_id TEXT PRIMARY KEY,
  repo_id TEXT NOT NULL,
  operation_id TEXT NOT NULL,
  from_json TEXT NOT NULL,
  into_name TEXT,
  failures_json TEXT NOT NULL DEFAULT '[]',
  updated_at TEXT NOT NULL
);

-- 用户说过不是重复的，两两一对，asset_a 小于 asset_b。kind 是 same 或 similar，内容变了就不算数。
CREATE TABLE IF NOT EXISTS duplicate_dismissed (
  repo_id TEXT NOT NULL,
  kind TEXT NOT NULL,
  asset_a TEXT NOT NULL,
  asset_b TEXT NOT NULL,
  content_key TEXT NOT NULL,
  PRIMARY KEY(repo_id, kind, asset_a, asset_b)
) WITHOUT ROWID;

-- 程序自己算出来的东西，可以整个扔掉重算；content_key 对不上文件的就是旧的。
CREATE TABLE IF NOT EXISTS analysis (
  repo_id TEXT NOT NULL,
  asset_id TEXT NOT NULL,
  analyzer_id TEXT NOT NULL,
  model_version TEXT NOT NULL,
  kind TEXT NOT NULL,
  payload TEXT NOT NULL,
  content_key TEXT NOT NULL,
  PRIMARY KEY(repo_id, asset_id, analyzer_id, kind)
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_assets_repo_path ON assets(repo_id, path);
CREATE INDEX IF NOT EXISTS idx_assets_repo_filename ON assets(repo_id, filename);
CREATE INDEX IF NOT EXISTS idx_assets_repo_status ON assets(repo_id, status);
CREATE INDEX IF NOT EXISTS idx_assets_repo_size ON assets(repo_id, size_bytes);

CREATE TABLE IF NOT EXISTS hardlink_groups (
  group_id TEXT PRIMARY KEY,
  repo_id TEXT NOT NULL,
  content_hash TEXT NOT NULL,
  size_bytes INTEGER NOT NULL,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  FOREIGN KEY(repo_id) REFERENCES repositories(repo_id)
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_hardlink_groups_repo_hash_size
ON hardlink_groups(repo_id, content_hash, size_bytes);

CREATE TABLE IF NOT EXISTS hardlink_members (
  group_id TEXT NOT NULL,
  repo_id TEXT NOT NULL,
  asset_id TEXT NOT NULL,
  path TEXT NOT NULL,
  link_state TEXT NOT NULL,
  linked_at TEXT NOT NULL,
  verified_at TEXT NOT NULL,
  PRIMARY KEY(repo_id, asset_id),
  FOREIGN KEY(group_id) REFERENCES hardlink_groups(group_id),
  FOREIGN KEY(asset_id) REFERENCES assets(asset_id)
);

CREATE INDEX IF NOT EXISTS idx_hardlink_members_repo_path
ON hardlink_members(repo_id, path);

CREATE TABLE IF NOT EXISTS hardlink_candidates (
  candidate_id TEXT PRIMARY KEY,
  repo_id TEXT NOT NULL,
  new_asset_id TEXT NOT NULL,
  new_path TEXT NOT NULL,
  existing_asset_id TEXT NOT NULL,
  existing_path TEXT NOT NULL,
  content_hash TEXT NOT NULL,
  size_bytes INTEGER NOT NULL,
  created_at TEXT NOT NULL,
  FOREIGN KEY(repo_id) REFERENCES repositories(repo_id)
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_hardlink_candidates_unique
ON hardlink_candidates(repo_id, new_asset_id, existing_asset_id);

CREATE TABLE IF NOT EXISTS asset_alias_groups (
  alias_group_id TEXT PRIMARY KEY,
  repo_id TEXT NOT NULL,
  source TEXT NOT NULL,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  FOREIGN KEY(repo_id) REFERENCES repositories(repo_id)
);

CREATE TABLE IF NOT EXISTS asset_alias_members (
  alias_group_id TEXT NOT NULL,
  repo_id TEXT NOT NULL,
  asset_id TEXT NOT NULL,
  path TEXT NOT NULL,
  role TEXT NOT NULL,
  created_at TEXT NOT NULL,
  PRIMARY KEY(repo_id, asset_id),
  FOREIGN KEY(alias_group_id) REFERENCES asset_alias_groups(alias_group_id),
  FOREIGN KEY(asset_id) REFERENCES assets(asset_id)
);

CREATE INDEX IF NOT EXISTS idx_asset_alias_members_group
ON asset_alias_members(repo_id, alias_group_id, path);

CREATE TABLE IF NOT EXISTS repository_shortcuts (
  shortcut_id TEXT PRIMARY KEY,
  repo_id TEXT NOT NULL,
  label TEXT NOT NULL,
  target_kind TEXT NOT NULL,
  target_path TEXT,
  target_id TEXT,
  sort_order INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL,
  FOREIGN KEY(repo_id) REFERENCES repositories(repo_id)
);

CREATE INDEX IF NOT EXISTS idx_repository_shortcuts_repo_order
ON repository_shortcuts(repo_id, sort_order, label);

CREATE TABLE IF NOT EXISTS tag_groups (
  tag_group_id TEXT PRIMARY KEY,
  repo_id TEXT NOT NULL,
  name TEXT NOT NULL,
  sort_order INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  FOREIGN KEY(repo_id) REFERENCES repositories(repo_id)
);

CREATE TABLE IF NOT EXISTS tag_group_members (
  tag_group_id TEXT NOT NULL,
  repo_id TEXT NOT NULL,
  tag TEXT NOT NULL,
  normalized_tag TEXT NOT NULL,
  sort_order INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY(tag_group_id, normalized_tag),
  FOREIGN KEY(tag_group_id) REFERENCES tag_groups(tag_group_id)
);

CREATE INDEX IF NOT EXISTS idx_tag_group_members_repo_tag
ON tag_group_members(repo_id, normalized_tag);

CREATE TABLE IF NOT EXISTS folder_metadata (
  repo_id TEXT NOT NULL,
  path TEXT NOT NULL,
  protected INTEGER NOT NULL DEFAULT 0,
  password_tip TEXT,
  updated_at TEXT NOT NULL,
  PRIMARY KEY(repo_id, path),
  FOREIGN KEY(repo_id) REFERENCES repositories(repo_id)
);

CREATE TABLE IF NOT EXISTS directories (
  repo_id TEXT NOT NULL,
  path TEXT NOT NULL,
  parent_path TEXT NOT NULL,
  name TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  PRIMARY KEY(repo_id, path),
  FOREIGN KEY(repo_id) REFERENCES repositories(repo_id)
);

CREATE INDEX IF NOT EXISTS idx_directories_repo_parent
ON directories(repo_id, parent_path, name);

CREATE TABLE IF NOT EXISTS entry_thumbnails (
  repo_id TEXT NOT NULL,
  path TEXT NOT NULL,
  kind TEXT NOT NULL,
  thumbnail_path TEXT NOT NULL,
  custom INTEGER NOT NULL DEFAULT 0,
  updated_at TEXT NOT NULL,
  PRIMARY KEY(repo_id, path, kind)
);

CREATE TABLE IF NOT EXISTS source_trash_entries (
  repo_id TEXT NOT NULL,
  trash_path TEXT NOT NULL,
  original_path TEXT NOT NULL,
  kind TEXT NOT NULL,
  deleted_at TEXT NOT NULL,
  shared_asset_id TEXT,
  PRIMARY KEY(repo_id, trash_path),
  FOREIGN KEY(repo_id) REFERENCES repositories(repo_id)
);

CREATE TABLE IF NOT EXISTS netease_directory_cache (
  repo_id TEXT NOT NULL,
  directory_path TEXT NOT NULL,
  total_entries INTEGER NOT NULL,
  refreshed_at TEXT NOT NULL,
  PRIMARY KEY(repo_id, directory_path),
  FOREIGN KEY(repo_id) REFERENCES repositories(repo_id)
);

CREATE TABLE IF NOT EXISTS netease_directory_entries (
  repo_id TEXT NOT NULL,
  directory_path TEXT NOT NULL,
  order_index INTEGER NOT NULL,
  path TEXT NOT NULL,
  name TEXT NOT NULL,
  kind TEXT NOT NULL,
  extension TEXT,
  size_bytes INTEGER,
  modified_at TEXT,
  is_virtual INTEGER NOT NULL DEFAULT 0,
  provider_id TEXT,
  provider_item_id TEXT,
  source_payload_json TEXT,
  local_absolute_path TEXT,
  PRIMARY KEY(repo_id, directory_path, order_index),
  FOREIGN KEY(repo_id) REFERENCES repositories(repo_id)
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_netease_directory_entries_repo_path
ON netease_directory_entries(repo_id, path);

CREATE TABLE IF NOT EXISTS smart_folders (
  smart_folder_id TEXT PRIMARY KEY,
  repo_id TEXT NOT NULL,
  parent_id TEXT,
  name TEXT NOT NULL,
  -- 旧写法的条件，只在升级时留下来备查；现在用的是 query_json。
  filter_json TEXT NOT NULL,
  query_json TEXT NOT NULL DEFAULT '{"version":2}',
  inherits INTEGER NOT NULL DEFAULT 1,
  detached_by_upgrade INTEGER NOT NULL DEFAULT 0,
  sort_order INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  FOREIGN KEY(repo_id) REFERENCES repositories(repo_id),
  FOREIGN KEY(parent_id) REFERENCES smart_folders(smart_folder_id) ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS idx_smart_folders_repo_parent
ON smart_folders(repo_id, parent_id, sort_order, name);

CREATE TABLE IF NOT EXISTS repository_actions (
  action_id TEXT PRIMARY KEY,
  repo_id TEXT NOT NULL,
  source TEXT NOT NULL,
  source_action_id TEXT,
  name TEXT NOT NULL,
  status TEXT NOT NULL,
  enabled INTEGER NOT NULL DEFAULT 1,
  raw_json TEXT NOT NULL,
  unsupported_reason TEXT,
  sort_order INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  FOREIGN KEY(repo_id) REFERENCES repositories(repo_id)
);

CREATE INDEX IF NOT EXISTS idx_repository_actions_repo_order
ON repository_actions(repo_id, sort_order, name);

CREATE TABLE IF NOT EXISTS playlists (
  playlist_id TEXT PRIMARY KEY,
  repo_id TEXT NOT NULL,
  name TEXT NOT NULL,
  player_type_id TEXT NOT NULL,
  player_plugin_id TEXT NOT NULL,
  player_label TEXT NOT NULL,
  file_class TEXT NOT NULL,
  sort_order INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  FOREIGN KEY(repo_id) REFERENCES repositories(repo_id)
);

CREATE INDEX IF NOT EXISTS idx_playlists_repo_order
ON playlists(repo_id, sort_order, updated_at DESC);

CREATE TABLE IF NOT EXISTS playlist_items (
  playlist_item_id TEXT PRIMARY KEY,
  repo_id TEXT NOT NULL,
  playlist_id TEXT NOT NULL,
  asset_id TEXT NOT NULL,
  sort_order INTEGER NOT NULL DEFAULT 0,
  added_at TEXT NOT NULL,
  FOREIGN KEY(repo_id) REFERENCES repositories(repo_id),
  FOREIGN KEY(playlist_id) REFERENCES playlists(playlist_id) ON DELETE CASCADE,
  FOREIGN KEY(asset_id) REFERENCES assets(asset_id)
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_playlist_items_unique_asset
ON playlist_items(playlist_id, asset_id);

CREATE INDEX IF NOT EXISTS idx_playlist_items_repo_order
ON playlist_items(repo_id, playlist_id, sort_order, added_at);

CREATE TABLE IF NOT EXISTS repository_action_steps (
  step_id TEXT PRIMARY KEY,
  action_id TEXT NOT NULL,
  repo_id TEXT NOT NULL,
  step_kind TEXT NOT NULL,
  label TEXT NOT NULL,
  status TEXT NOT NULL,
  config_json TEXT NOT NULL,
  raw_json TEXT NOT NULL,
  unsupported_reason TEXT,
  sort_order INTEGER NOT NULL DEFAULT 0,
  FOREIGN KEY(action_id) REFERENCES repository_actions(action_id) ON DELETE CASCADE,
  FOREIGN KEY(repo_id) REFERENCES repositories(repo_id)
);

CREATE INDEX IF NOT EXISTS idx_repository_action_steps_action_order
ON repository_action_steps(action_id, sort_order);

CREATE TABLE IF NOT EXISTS repository_action_runs (
  run_id TEXT PRIMARY KEY,
  action_id TEXT NOT NULL,
  repo_id TEXT NOT NULL,
  status TEXT NOT NULL,
  target_json TEXT NOT NULL,
  message TEXT,
  started_at TEXT NOT NULL,
  finished_at TEXT,
  FOREIGN KEY(action_id) REFERENCES repository_actions(action_id),
  FOREIGN KEY(repo_id) REFERENCES repositories(repo_id)
);

CREATE INDEX IF NOT EXISTS idx_repository_action_runs_action_time
ON repository_action_runs(action_id, started_at DESC);

CREATE TABLE IF NOT EXISTS repository_action_run_steps (
  run_step_id TEXT PRIMARY KEY,
  run_id TEXT NOT NULL,
  step_id TEXT NOT NULL,
  repo_id TEXT NOT NULL,
  status TEXT NOT NULL,
  message TEXT,
  started_at TEXT NOT NULL,
  finished_at TEXT,
  FOREIGN KEY(run_id) REFERENCES repository_action_runs(run_id) ON DELETE CASCADE,
  FOREIGN KEY(step_id) REFERENCES repository_action_steps(step_id),
  FOREIGN KEY(repo_id) REFERENCES repositories(repo_id)
);

CREATE TABLE IF NOT EXISTS metadata (
  asset_id TEXT NOT NULL,
  key TEXT NOT NULL,
  value_type TEXT NOT NULL,
  value_json TEXT NOT NULL,
  version INTEGER NOT NULL DEFAULT 1,
  updated_at TEXT NOT NULL,
  -- 填这一项的插件，空着是用户填的或者说不清；stale 是文件变了、还没等到那个插件重读。
  filled_by TEXT,
  stale INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY(asset_id, key),
  FOREIGN KEY(asset_id) REFERENCES assets(asset_id)
);

CREATE INDEX IF NOT EXISTS idx_metadata_key ON metadata(key);

-- 播放和阅读进度：不进修改历史，也不增加素材版本。
CREATE TABLE IF NOT EXISTS asset_progress (
  asset_id TEXT PRIMARY KEY,
  repo_id TEXT NOT NULL,
  status TEXT NOT NULL,
  percent REAL NOT NULL,
  position_ms INTEGER,
  duration_ms INTEGER,
  position_label TEXT,
  last_opened_at TEXT NOT NULL,
  FOREIGN KEY(asset_id) REFERENCES assets(asset_id)
);

CREATE INDEX IF NOT EXISTS idx_asset_progress_repo_opened
ON asset_progress(repo_id, status, last_opened_at DESC);

-- 操作记录：先登记要做什么，执行时逐项改状态，中断后据此做完或退回，做完的能整件撤销、重做。
-- undone_sequence：空的是没撤过，0 是撤过但不能再重做，其余越大越晚撤。
CREATE TABLE IF NOT EXISTS operations (
  operation_id TEXT PRIMARY KEY,
  repo_id TEXT NOT NULL,
  sequence INTEGER NOT NULL UNIQUE,
  kind TEXT NOT NULL,
  summary TEXT NOT NULL,
  note TEXT,
  detail TEXT,
  actor TEXT NOT NULL,
  session_id TEXT,
  state TEXT NOT NULL,
  undone_sequence INTEGER,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  FOREIGN KEY(repo_id) REFERENCES repositories(repo_id)
);

CREATE INDEX IF NOT EXISTS idx_operations_state ON operations(repo_id, state, sequence DESC);

CREATE TABLE IF NOT EXISTS operation_items (
  operation_id TEXT NOT NULL,
  position INTEGER NOT NULL,
  what TEXT NOT NULL,
  target TEXT NOT NULL,
  before_json TEXT,
  after_json TEXT,
  state TEXT NOT NULL,
  error TEXT,
  contents_json TEXT,
  PRIMARY KEY(operation_id, position),
  FOREIGN KEY(operation_id) REFERENCES operations(operation_id) ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS tags (
  asset_id TEXT NOT NULL,
  tag TEXT NOT NULL,
  normalized_tag TEXT NOT NULL,
  PRIMARY KEY(asset_id, normalized_tag),
  FOREIGN KEY(asset_id) REFERENCES assets(asset_id)
);

CREATE INDEX IF NOT EXISTS idx_tags_tag ON tags(normalized_tag);

CREATE TABLE IF NOT EXISTS revisions (
  revision_id TEXT PRIMARY KEY,
  repo_id TEXT NOT NULL,
  asset_id TEXT NOT NULL,
  timestamp TEXT NOT NULL,
  operation TEXT NOT NULL,
  before_json TEXT,
  after_json TEXT,
  source TEXT NOT NULL,
  -- 改之前和改之后每一项是谁填的。
  filled_by_json TEXT,
  FOREIGN KEY(repo_id) REFERENCES repositories(repo_id),
  FOREIGN KEY(asset_id) REFERENCES assets(asset_id)
);

CREATE INDEX IF NOT EXISTS idx_revisions_asset_time ON revisions(asset_id, timestamp DESC);

CREATE TABLE IF NOT EXISTS events (
  event_id TEXT PRIMARY KEY,
  repo_id TEXT NOT NULL,
  asset_id TEXT,
  event_type TEXT NOT NULL,
  path TEXT NOT NULL,
  payload_json TEXT,
  created_at TEXT NOT NULL,
  FOREIGN KEY(repo_id) REFERENCES repositories(repo_id)
);

CREATE INDEX IF NOT EXISTS idx_events_repo_time ON events(repo_id, created_at DESC);

CREATE TABLE IF NOT EXISTS schema_version (
  component TEXT PRIMARY KEY,
  version INTEGER NOT NULL
);

INSERT INTO schema_version(component, version)
VALUES ('repository', 3)
ON CONFLICT(component) DO UPDATE SET version = excluded.version;
"#;
