# Repository Architecture

## Registry

- Global registry lives in `MetaHub/repositories.db`
- Tracks `repoId`, `name`, `path`, `status`, timestamps

## Repository Layout

- User files remain untouched
- System data lives under `.momo/`
- Current implementation stores:
  - `repository.json`
  - `metadata.db`
  - `cache/`
  - `thumbnails/`
  - `logs/`
  - `indexes/`

## Storage Model

- SQLite with WAL
- Core tables:
  - `repositories`
  - `assets`
  - `metadata`
  - `tags`
  - `repository_actions`
  - `repository_action_steps`
  - `repository_action_runs`
  - `repository_action_run_steps`
  - `revisions`
  - `events`
  - `schema_version`

- 数据库结构版本比程序认识的新时拒绝打开，文件一个字节都不改；资源库仍留在列表里，提示先更新程序。

- `assets`、`metadata`、`tags` 只由 `asset_store` 写，`directories` 和 `folder_ids` 只由 `folders` 写。`directories` 是扫描结果，会整份重写；用户给文件夹加的东西认 `folder_ids` 里的编号
- 素材的 `modified_at` 是文件自己的修改时间，改元数据只动 `updated_at` 和版本

## Sync Model

- Full scan walks repository files excluding `.momo`
- Existing asset paths are reconciled against disk
- 旧路径没了、新路径多出来时先认搬家（`sync_moves`）：大小和内容哈希恰好一对一的，素材编号不变；过半文件到了同一个新文件夹的，算整个文件夹搬走，文件夹编号和里面的小文件一起跟过去。改名的两半分两批报来时，旧路径先报的十分钟内仍认得；新路径先报的认不出，算新文件。在程序里删掉的不参与
- Missing files are marked `deleted`
- New files create:
  - asset row
  - default metadata rows
  - filesystem event rows

## Revision Model

- Metadata writes produce a new `revisions` row
- Undo/Redo are implemented by replaying `before` / `after` metadata snapshots
- Asset version is incremented on every applied state transition

## Repository Actions

- Imported Eagle `actions.json` records live in repository-local action tables.
- Import never executes actions. It stores original action JSON, normalized steps, unsupported reasons and enabled state.
- Ready steps can be executed only when the user supplies explicit target asset IDs or paths. Supported metadata/tag steps reuse the normal metadata revision path.
- Unsupported or dangerous steps are preserved for auditability and keep the containing action disabled until a core executor can safely confirm and audit that class of write.

## Search Strategy

- Current implementation performs structured search across:
  - filename
  - path
  - status
  - tags
  - metadata values
- Inclusion filters run first. Exclusion filters then remove matching rows by text query, path prefixes, tags, formats, metadata key/value, numeric ranges, or date ranges.
- Core search and file browsing own common sorting behavior, including `random`; library-kind plugins only surface shortcuts that call these core sort fields.
- Indexed columns exist for:
  - `assets(repo_id, path)`
  - `assets(filename)`
  - `metadata(key)`
  - `tags(normalized_tag)`

## Cache Strategy

- Caches are files on disk under each repository's `.momo/`: `thumbnails/` and the subdirectories of `cache/` (Office preview PDFs, 网易云 playback cache, download staging). Metadata and queries are read from SQLite each time; there is no in-memory LRU.
- The Settings page shows the active repository's cache usage (file count and bytes per cache directory), measured on disk by `cache_usage.rs`.
- Thumbnail cache files use sha256 hex filenames. The backend generates thumbnails for images, videos and audio covers. An audio cover is the picture inside the file, read with lofty (`services/audio_tags.rs`), else a `cover`, `folder`, `front`, `albumart` or `album` picture in the same folder; no external tool is involved. Every image decode, thumbnail or desktop preview, goes through `services/image_codec`: `image` for bitmaps and an SVG rasterizer the desktop registers at startup. Formats it cannot open go to a process plugin that declares `contributes.imageDecoder` (`mutsuki_host/image_decoder.rs`), which writes an ordinary image file for `image_codec` to read; decoders that can crash the process therefore never run in the host. It applies orientation, reports a corrupt file as an error instead of panicking, and lays transparent pixels on a light or dark ground picked from the content, because thumbnails are JPEG and the full-screen viewer is always dark. Moving pictures are read frame by frame by `image_codec/animation.rs`: the frame table comes from the dependency-free crate `src-motion/` (`momobako-motion`, also used by `parser-image` to count frames), pixels from `gif`, `png` and `image-webp`, and one canvas composes them. Custom thumbnails (local file, remote URL or image bytes) are saved through the thumbnail API.
- Prepared preview and playback sources are local files; the Nana host reads their bytes in process through the query service (`RepositoryQueryService`), except audio and video, which playback opens by path (see [Streaming playback](#streaming-playback)). The runtime serves no preview URLs.

## Plugin Architecture

- Plugin source projects live under `External/Plugins/*`. All Rust plugins are members of the repository root Cargo workspace and share one `Cargo.lock`, dependency graph and `target/`; the build script submits selected native packages to Cargo in one invocation.
- Bundled runtime plugins live under `<serviceRoot>/plugins/builtin/*.momoplug`; installed user plugins live under `<serviceRoot>/plugins/user/*.momoplug`. Root-level archives are read only as legacy packages.
- The Nana release package (`nana-packager`, see [Nana 发布包](./nana-packaging.md)) carries the packaged plugins (`External/Plugins/.packages/*.momoplug`) in NanaUI's `runtime/plugins`. On startup `src-nana/src/plugin_host.rs` syncs the plugins listed in the package manifest into `plugins/builtin` through `momobako_backend::services::runtime::bundled_plugins` (in development it reads `External/Plugins/.packages`) and removes builtin packages that are no longer bundled, then loads them and installs the plugin host. `cargo check` and `yarn verify` never require a plugin build or package.
- New packages use `momobako.package.json` format v2. The envelope binds `pluginId`, `version`, `targetTriple`, deployment, product/runtime manifests and every executable artifact hash. The host computes the whole-package hash and owns `provenance`, `trustLevel` and `source` instead of trusting the product manifest.
- Plugin manifest includes the existing display fields plus taxonomy, runtime and contribution fields:
  - `pluginId`, `legacyPluginIds`, `name`, `version`, `type`, `kind`, `category`, `description`, `capabilities`, `enabled`
  - `sdk`: always `backend`
  - `runtime`: `native-dylib`, `process`, or `manifest-only`
  - `entry`, `source`, `permissions`, `requires`, `optional`, `contributes`, `compat`, `status`
- Plugins never ship UI code. The removed frontend plugins (`sdk: "frontend"`, `runtime: "vue-module"`) are rejected when a package is read; the host draws previews, players, tool pages, settings forms and library panels natively from the manifest declarations (see [API 设计](./api-design.md) Plugin API).
- `category` defines the plugin responsibility layer:
  - `source` provides repository IO such as list/read/write/move/delete/watch. Local filesystem, WebDAV and cloud drive are source plugins.
  - `library-kind` declares content semantics, metadata fields, search facets, default views and organization rules for resource types such as audio, ASMR, anime, manga, fonts and software.
  - `parser` declares file or container metadata extraction outputs by extension/MIME/probe result. Parser plugins only produce normalized candidates.
  - `preview` declares preview and playback capabilities, such as the playlist types the host plays. The host renders previews natively by file extension; library-kind plugins do not own preview rendering.
  - `service` provides shared external or background capabilities such as network search, metadata providers, download queues, OCR/ASR, vector search or filesystem watching.
- Playlist, PiP, progress, metadata candidates, batch organize, download queue and search live in the core. Plugins contribute data through `contributes` (parsers, providers, organize templates, library kinds); core owns state, confirmation and dangerous writes. There is no hook dispatcher, and a `hooks` array in an older manifest is ignored.
- Organizing files by template follows that split: library-kind plugins declare `contributes.libraryKind.organizeTemplates` as text, and core works out the preview, stores the plan, moves the files and takes them back. `services/repository/organize/` holds `template` (parsing and safe names), `preview`, `plan` (step order), `disk` (rename that never replaces), `store` and `execute` (running, resuming and undoing).
  - A step is recorded before it runs and settled together with the asset path, so after a crash the disk tells which of the two happened. `settle_interrupted_steps` runs before every sync for the same reason.
  - Asset ids are derived from the path a file is first seen at and stay with the file. When a new file appears at a path whose id has moved away, it gets another id; a deleted record in the way of a moved file is set aside under `.momo/displaced/` and put back when the place is free again.
- Parsers get file paths only when their manifest declares `readRepository`. Permissions limit what the host hands to a plugin, not what its process can do.
- Rich library-kind support follows that split: library-kind plugins declare search shortcuts through `contributes.libraryExtension` and draw their own facts through a `contributes.ui` inspector, while the group member list, metadata completion and cover saving are host features for every kind; parser or support plugins can provide non-destructive sync defaults through `metadata.defaults.batch`; source plugins can declare `contributes.source.metadataMirrorKeys` for system metadata mirroring; provider plugins expose manual candidate lookup through `provider.lookupMetadataCandidate`, or register as an online provider with `contributes.provider.action` (see Online lookup). The host owns only these generic extension points and metadata writes still flow through the normal revision path.
- Executable backend packages carry both the Momo-facing `manifest.json` and a native Mutsuki `plugin.toml`; their plugin IDs and versions must match.
- Trusted bundled backend plugins may export Mutsuki ABI v2 runners. User-installed native code must use `process` deployment; the first process pilot is `momobako.service.archive-preview`, using a JSONL request/response bridge. A process that exits or hits the hard timeout is started again by the next call, with backoff and a failure limit; failed calls are never replayed.
- Plugin UI calls (`ui.data`, `ui.event`) run on a separate lane with a 3 second deadline, and every call and host task is checked against the manifest `permissions` before it runs (see [API 设计](./api-design.md) Plugin API).

### Online lookup

- An online provider plugin turns a few metadata values into one request (a few when the service needs a search and then the details) and classifies the answer. Everything else is host work, in `src-backend/src/services/repository/lookup.rs` and its submodules: which manifests register (`contribution.rs`), which values may leave (`query.rs`), pacing and throttle waits (`pace.rs`), the 30-day answer cache in the plugin's data directory (`cache.rs`), retries, cancellation and storing.
- The host hands the plugin only the values of the declared fields. Paths, filenames and library names never cross that boundary. Because import seeds `title` with the filename, a title nobody has written counts as missing.
- Results are ordinary candidates in `providerCandidates`, so adoption, revisions and undo are the existing ones. Several candidates of one source are alternatives: batch adoption uses the first and never fills gaps from the others.
- The lookup is the built-in task `momobako.metadata.lookup`. It holds no write lock while asking and takes it once per file to store. Unlike the other tasks it publishes progress while it runs, through the report callback the task runtime gives the executor.
- Contracts: [API 设计](./api-design.md), `assets:lookupMetadata` and Plugin API. Desktop: `src-nana/src/shell/lookup.rs` (state and reducer), `shell/files_view/lookup.rs` (view), `dispatch/lookup.rs` (service calls).

### Gathering

- Everything that enters a library goes through `src-backend/src/services/repository/gather.rs` and its submodules: `take` (bring one source to staging), `net` (downloads), `address` (which addresses may be reached), `page` (addresses in a dropped HTML fragment), `duplicates`, `naming`, `rules` (tags a folder gives), `commit` (put everything in place under the write lock), `origin` (what is written about where it came from), `staging` (the folder, its lock and the plan) and `watch` (folders outside the library: `worker` one round, `listen` the background thread, `scan` which files are ready, `nesting` rules and libraries inside each other, `take_away` when an original may go). The external API (`external_assets.rs`), Eagle import, archives, downloads into a library and copies inside a library build a `Job` for the same pipeline; none of them writes files itself.
- Taking holds no lock and leaves nothing behind when it is cancelled. Committing writes the plan first and then renames; it can be run again from any point, which is how a crash is finished on the next start.
- Contracts: [API 设计](./api-design.md), Gather API. Desktop: `src-nana/src/shell/gather.rs` (what was offered, what came back), `shell/watch.rs` (rules of a folder), `dispatch/gather.rs` and `dispatch/watch.rs` (service calls), `screenshot.rs` and `global_keys.rs` (Windows only; elsewhere they say so).

### Cooperative cancellation for long tasks

- MomoBako's built-in long-task runner uses the Host-owned `NativeRunner` cancellation probe. Repository code only sees a read-only domain cancellation interface; no cancellation handle or registry is added to the wire schema.
- "Cancellation requested" means the probe is set. The worker may still be waiting for a repository write lock, finishing the current atomic batch item, synchronizing the watcher/index, or returning from an external plugin call.
- "Worker finalizing" is non-terminal. Core publishes the cancelled terminal state only after the worker has stopped and discards any result or progress events produced after cancellation was requested. The exception is `momobako.metadata.lookup`: a cancelled lookup completes with its normal result, marked `cancelled`, because what it found is already stored and the desktop has to show it.
- Batch operations use one item as the atomic boundary. Completed items remain on disk and in the index, while unstarted items have no side effects. Collecting files is one unit: nothing is in the library until all of it has been taken, and what was taken is renamed into place.
- Native filesystem loops check cancellation between items and I/O chunks. External plugin calls cannot be interrupted in-process; cancellation is observed as soon as the call returns, after any required repository consistency cleanup.
- Hosts request cancellation through `TaskService::cancel` and wait for the real terminal outcome. The Nana task popover shows a cancel button on every task whose snapshot is `cancellable`.

- The repository runtime caches a catalog snapshot and invalidates it from plugin directory/config metadata, so normal plugin calls no longer reopen every ZIP. It maps `callPlugin` methods to declared `momobako.*` protocols and target bindings.
- Executable artifacts are staged atomically into a whole-package-hash-isolated runtime cache. Candidate generations are fully loaded before swap; any load failure keeps the current generation, while a successful swap drains calls before disposing ABI sessions or terminating process runners. Companion artifacts such as the Office helper are declared in `plugin.toml` instead of extracted by product-specific host code.
- Plugin-owned persistent files live under `<serviceRoot>/plugin-data/<pluginSlug>` (the development fallback is `.service-data/plugin-data/<pluginSlug>`). The host creates the directory on demand when the plugin manager opens it and before native backend plugin calls, then passes it as `runtime.pluginDataDir` with the current `runtime.pluginConfig` key-value snapshot.
- Plugin configuration uses the same directory and plugin ID normalization path. `contributes.settings` declares optional schema fields and settings page metadata; the plugin manager opens one settings entry per plugin, renders the schema form, and stores host-managed key-value config in `config.json`.
- The runtime infers `category` for legacy manifests that only declare `kind`, normalizes legacy IDs such as `builtin.local-filesystem`, and reflects runtime plugin directory changes directly in `GET /plugins`.
- Filesystem backend `listFiles` responses carry both repository-relative paths and absolute local paths so the repository scanner can hash file content after plugin discovery. The runtime still resolves legacy responses that only include `relativePath`.

## UI Structure

- The desktop UI is the NanaUI shell in `src-nana` (crate `momobako-nana`). `ShellViewModel` is the single state source; messages are reduced, side effects go to the application services of `momobako-backend` through `NativeServices`, and `ShellView::sync` writes the results into resident views. See [Nana 壳层绑定式视图](./nana-shell-view.md) and [Nana 迁移边界](./nana-migration.md).
- Source files of `src-nana` sit where their module path says (`crate::shell::inspect::support` is `src-nana/src/shell/inspect/support.rs`); modules are not re-pointed with `#[path]`. Test modules live next to their parent as `tests.rs` or `*_tests.rs`, binary test fixtures in `src-nana/tests/fixtures/`.
- Offscreen acceptance scenes, acceptance documents and the compiled-component lock (`shell::acceptance`, `acceptance_document*`, `capability`) are compiled only for tests: unit tests through `cfg(test)`, integration tests through the `acceptance` feature that `src-nana`'s self dev-dependency turns on. Release builds do not carry them.
- The former Vue UI (page SFCs with `*ViewModel.ts` composables) and the Tauri command facade were removed; the Vue/Tauri sources last appear in commit `1948ed9`.

### Streaming playback

Audio and video are decoded while they play (`src-nana/src/shell/player/stream.rs` and `stream/`). Memory use does not grow with duration, so the old limits (16 MiB of frames, about 93 minutes of audio) do not apply here.

- **Session**: `StreamHandle` is all the UI holds. It sends play, pause, seek and volume, and reads position, duration and the current frame; each call only takes a short lock. The handle is opened in a service task, which waits until the first audio or frame is decoded, so a damaged file fails at load time.
- **Threads**: the decode thread owns the decoder and fills the buffers. Files with audio get a second thread that feeds the sound device. No lock is held while decoding or writing to the device. Dropping the last handle signals both threads and does not wait for them.
- **Decoders** (`decoder.rs`, trait `StreamDecoder`): WAV with the built-in parser; MP3, FLAC, Ogg, Opus, M4A (AAC and ALAC), AAC, AIFF and MKA with symphonia (Opus through `symphonia-opus`); WMA with Windows Media Foundation; video with Media Foundation or ffmpeg, all reading from the file path. For M4A, AAC, Opus and MKA Media Foundation goes first where it exists, because it decodes HE-AAC and multichannel AAC; symphonia is the fallback and handles mono and stereo AAC-LC only. The extension lists live in `shell/media_formats.rs`. A seek after the end reopens the file, because the MP4 reader yields no packets once it has reached the end. Video frames are scaled to the size the preview is painted at.
- **Video and subtitles** (`stream/ffmpeg.rs`, `stream/ffmpeg/`): Media Foundation draws no subtitles and cannot decode 10-bit H.264, so files with subtitles or more than one audio track and those files go to ffmpeg; other video stays with Media Foundation, and ffmpeg is the fallback. When ffmpeg has not been downloaded yet, whatever Media Foundation can play starts at once while the download runs in the background; only files it cannot play wait for it.
  - Picture and sound come from one ffmpeg process each, as raw RGBA at a fixed frame rate and 48 kHz stereo on standard output, so the frame count is the timestamp. Seeking, a larger display size and a new subtitle restart the process at the right position. Dropping the decoder kills the processes and waits for them, which also closes the file.
  - The subtitle is burned into the picture by libass. Text subtitles and attached fonts are extracted once into a temporary folder (reading them from the video would rescan the whole file on every seek); playback does not wait for that beyond 300 ms, and the picture switches over when it is done. That folder is the working directory, so filters only see short safe names. Files with the same name next to the video are converted to UTF-8 first. Bitmap subtitles are overlaid.
  - The choice is simplified Chinese, Chinese of unknown script, traditional Chinese, the default track, then the first; a file next to the video wins over a track of the same language, and signs-only (forced) tracks come last. With a Chinese dub only a default track or a file next to the video is shown.
  - Subtitles and audio tracks can be switched while playing (`stream/tracks.rs`, names in `ffmpeg/names.rs`). The selection lives in the shared state with a counter; the decode thread passes it to the decoder. A new subtitle only restarts the picture at the current position, so the sound keeps going and the last frame stays until the new one is ready; a text track that has not been extracted yet keeps the old subtitle until it is. A new audio track seeks to the current position. A subtitle that cannot be read is turned off and marked in the list. `player/tracks.rs` keeps the user's choice for the next files in the same folder during this run; it is not saved.
  - Track lists come from `backend::services::media_probe`, which reads what `ffmpeg -i` prints, so `ffprobe` is not needed; the thumbnail generator uses it for the duration and takes the picture one fifth into the film.
  - Tests and the offscreen acceptance build do not use ffmpeg unless a test asks for it.
- **Clock** (`clock.rs`): the number of samples the device has played is the master clock. Without an audio track or a device, and after the audio track ends, system time takes over from the current position.
- **Sound** (`output.rs`, trait `AudioOutput`): WASAPI shared mode on Windows (`wasapi.rs`). A removed device or a changed default device closes the stream and opens a new one. Other platforms have no output, and test builds never open a device.
- **Buffers** (`buffer.rs`): at most 2 s of audio, and 1 s or 128 MiB of video, whichever is reached first. Every seek starts a new generation and clears the buffers; results of an older seek are dropped.
- **Letting go of files** (`player/yield_files.rs`): an open file cannot be renamed or moved on Windows. Before a rename, move, delete or organize that touches the current item (or a folder above it) is sent, the player pauses, remembers the position and closes the session, waiting at most 300 ms. When the change succeeds the queue follows the new path, and Play continues from the same position. A load requested while the change is still running waits for its result, so the file is not opened again in between.
- **Pictures**: the frame that is due goes to the host texture slot `file-preview`, reusing the texture while the size stays the same, and is shown with NanaUI's `Video`.
- **Fallback**: when a session cannot be opened, the old path reads and decodes the whole file into memory (`wav_player.rs`, `inspect/support/video_preview.rs`), with its limits and error messages. It is deleted once [the Windows acceptance list](./nana-streaming-acceptance.md) passes.
