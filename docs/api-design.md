# Repository Service API

## Transport

- Primary transport: in-process calls. The Nana host (`src-nana`) starts one repository runtime (`RepositoryRuntime::start_at` on the service directory chosen in `src-nana/src/app_paths.rs`) and builds every application service of `momobako-backend` on it (`NativeServices`, `src-nana/src/services.rs`). The UI reaches the domain only through these services; long-running operations are Mutsuki tasks run through `TaskService::run::<P>` with a typed protocol `P` (`TaskProtocol`: protocol id such as `momobako.entry.gather`, request type and response type, `src-backend/src/services/mutsuki_runner/protocols.rs`). The call returns `TaskOutput { result, events }` with the response already decoded, so hosts never read task results as loose JSON. A failed task hands back the domain's own reason (the `message` evidence of its runtime error, for example the reason a Source plugin returned) as the error string, so hosts can show it as is; the protocol, route and full evidence stay in the task snapshot's `error`.
- The paths in this document (`GET /repositories`, `POST /repositories/{repoId}/files:move`, …) name operations of a REST-like contract; the host calls them in process. Only the external API below (`/external/v1/*`) is served over HTTP.
- Runtime execution: application service methods are synchronous. The host calls them on NanaUI task workers (`src-nana/src/dispatch/task_guard.rs`), never on the UI thread; repository reads run on the calling thread, writes behind the runtime-wide write lock (a whole-library sync takes it for each short step, see `POST /repositories/{repoId}:sync`), and writes that change the repository collection resync the file watcher afterwards (`services/runtime/executor.rs`).
- Host events: the runtime and the logger push `HostEvent` values (`LogRecorded`, `RepositoryStructureUpdated`, `ExternalClientsChanged`) into a `HostEventSink` (`src-backend/src/services/host_events.rs`); the Nana host receives them from `host_event_channel` and turns them into shell messages.
- External client transport: a loopback HTTP API bound to `127.0.0.1` on a fixed port range; every client is paired once by hand and signs each request. The external API is source-neutral; browser extensions, native tools and other local clients all call the same contract.
- Rust backend layering (`src-backend`, crate `momobako-backend`):
  - `app/repository/{management,query,browser,interaction}.rs`, `app/plugin.rs`, `app/system.rs`, and `app/task.rs` are the application service layer (`RepositoryManagementService`, `RepositoryQueryService`, `FileBrowserService`, `RepositoryInteractionService`, `PluginService`, `SystemService`, `TaskService`) for repository management, read/query flows, file browsing, repository interactions, plugin/cache operations, desktop-system helpers, and long-running tasks. The host's views and view models live in `src-nana`; this layer holds no UI state.
  - `services/repository/mod.rs` is the facade over the repository feature modules.
  - `services/repository/state.rs` owns the `RepositoryState` shell, initialization, and other cross-feature state entrypoints.
  - `services/repository/plugin.rs` now owns plugin manifest normalization, dependency resolution, plugin config storage, runtime plugin archive handling, and native library loading.
  - `services/repository/test_support.rs` carries repository-domain test seams and shared fixture setup used by centralized backend tests.
  - `services/runtime/` remains the runtime shell for execution, watcher refresh, and the loopback external API server.

## External Asset API

- Listening and discovery:
  - The server binds `127.0.0.1` on the first free port of `47630`–`47639`. Clients try that range in order and keep the port that answered last.
  - Several MomoBako processes on one service directory share one server: the first one holds `<serviceRoot>/external-api.lock` and serves, another takes over when it exits.
  - `external_clients` reports `service`: `listening`, `otherInstance` (another process on the same directory serves) or `unavailable` (no port could be bound, or the server just failed; it is retried every three seconds; when not even its thread could be started, the watcher thread, which runs as long as the host, retries it). While it is not `listening`, the open page 「连着的程序」 also reads it again every five seconds. Only a listening process hands out pairing codes; otherwise `code` is `null` and `begin_external_pairing` fails.
  - A failed accept is logged and retried after a growing pause. After eight failures in a row, or when the server itself fails, the port and the lock are released and claimed anew.
- Transport limits: HTTP/1.1, one request per connection. At most 64 connections are served at once, more wait in line. At most 16 collections run at once; a further `assets:add` gets `503 busy`. The head must arrive within 10 seconds (at most 64 KiB), the body within another 15 seconds (`408 timeout`) and hold at most 2 MiB; a larger declared or actual length gets `413 payloadTooLarge` and the connection is closed without reading on. Answers given before the key is known (`403`, `408`, `413`, `401 unauthorized`) are not signed.
  - Nothing about the connection is written for clients to read. The former `external-api.json` with its per-start token is removed at startup.
- Pairing:
  - The desktop page 「连着的程序」 creates a one-time code `momo-XXXX-XXXX-XXXX-XXXX-XXXX-XXXX-XX`: a random 128-bit key in Crockford base32 plus two check bits. The user carries it to the client by hand; it is never sent over the network. Only one code is open at a time. It dies after ten minutes, when a new one is made, or with its first use. Wrong attempts do not void it: 128 bits cannot be guessed, and counting them would let any local program void the user's code.
  - `POST /external/v1/pair`, signed with the code's key, body `{ app }` (what the client runs in, for example `Chrome`, at most 40 characters). Returns `{ clientId, salt, scopes }`. Both sides derive the lasting key as `HMAC(codeKey, "MOMO1-KEY\n{nonce of the pair request}\n{salt}")`, so the code is worthless afterwards. The code's key opens no other route.
  - When the answer got lost, the same origin may pair again with the same code until the first use of the resulting key: the new pairing replaces the unheard one, so no spare client is left behind.
  - The browser extension origin of the pair request is bound to the key. A request from another origin is refused even with a correct signature. Native clients have no origin and are bound to having none.
  - Keys live in `<serviceRoot>/external-clients.dat`, on Windows encrypted with the current user's data protection, elsewhere readable by the owner only. A file that cannot be read or decrypted is left alone: requests get an unsigned `503 clientsUnreadable`, so that a client can send the user to the settings instead of reporting that MomoBako was not found, and `external_clients` reports `unreadable: true` with no clients. Once that was reported, `begin_external_pairing` moves the file aside, still kept, and starts over with an empty list; before that it only reports. A file with broken content (on Windows also one that the data protection did not write, or reports as altered) is moved aside at once under a new name, never over an earlier one. Unknown scopes of a client are ignored and kept. They never enter a repository's `.momo`. This keeps web pages and ordinary programs out; it cannot stop a program that can already read all of the user's files.
  - Scopes: `collect`, `read`, `modify`, `delete`. A paired client gets `collect`. Disconnecting deletes the key.
- Signing. `HMAC` is HMAC-SHA256, hashes and signatures are lowercase hex, `keyId` is the first 16 hex digits of `HMAC(key, "MOMO1-ID")`:
  - Request headers: `X-Momo-Key` (key id), `X-Momo-Time` (Unix milliseconds), `X-Momo-Nonce` (32 hex digits), `X-Momo-Signature` = `HMAC(key, "MOMO1-REQUEST\n{METHOD}\n{path and query}\n{port}\n{time}\n{nonce}\n{SHA-256 of the body}")`.
  - The time may differ by 60 seconds, a nonce is accepted once, and requests signed before the server started are refused. The age of a request is compared with how long the server has been running, so setting the clock back does not lock clients out.
  - The answer carries `X-Momo-Signature` = `HMAC(key, "MOMO1-RESPONSE\n{port}\n{nonce of the request}\n{status}\n{SHA-256 of the body}")`. Both sides use the port they are really on, so a program that took the port and relays cannot pass. Clients drop an answer whose signature is missing or wrong.
  - Before sending content a client calls `POST /external/v1/health` and checks the signature of the answer.
- Who may connect: a `Host` other than `127.0.0.1` or `localhost` with the server's port is refused, and so is every web origin (`http`, `https`, `null`). Refusals are logged at most once a minute each, with the number left out and with host and origin cut to 100 characters. Preflights are answered for browser extension origins only; every request still needs its signature. `Access-Control-Allow-Origin` repeats that origin and is never `*`.
- Every route is a `POST`: browsers leave `Origin` off an extension's `GET`, and the binding above needs it.
- Routes are one table (`services/runtime/external_api/routes.rs`): name, path, scope, request template and handler. The API design snapshot is generated from it.
- Desktop operations on `SystemService`: `external_clients` lists the paired clients (`clientId`, `app`, `browserExtension`, `scopes`, `pairedAt`, `lastUsedAt`, `recentCollections[{ at, count }]` of the last day) the open code, `service` and `unreadable`; `begin_external_pairing` replaces the open code; `disconnect_external_client`, after which nothing of that client enters a library, not even a download already under way (a lock file shared by all processes on the directory orders the two); `sign_external_request` signs a request of the built-in playground with a key that lives only in this process. The host event `ExternalClientsChanged` tells the desktop to read the list again.
- `POST /external/v1/health`
  - Any paired client.
  - Returns `version`, `ready`, the key's `scopes`, and `capabilities`: the names of the routes the key may call, such as `assets.add`.
- `POST /external/v1/repositories:list`
  - Scope `collect`.
  - Returns `{ repoId, name }` of the ready local filesystem repositories that can accept external additions, and nothing about their content.
- `POST /external/v1/assets:add`
  - Scope `collect`.
  - Starts a collection and answers at once: `202 { requestId, status: "running" }`. The files are downloaded and imported afterwards; the client asks `assets:result` how it went. No answer waits for a download, because a browser ends an extension's worker that waits too long.
  - Request (at most 2 MiB):
    - optional `requestId`: 8 to 64 letters, digits and hyphens, chosen by the client before it sends. Sending the same `requestId` again, for example because the answer got lost, never starts a second collection: the answer is the state of the first one, whatever else the second request holds. The ids live in memory only: after a restart of MomoBako the same `requestId` starts a new collection. What the first one already stored is then found as a duplicate by content; when the site sends different bytes the second time (a picture compressed anew, a page with the time in it), the library holds two files. Ids are kept apart per client. Without one the server picks an id, and a repeated request is a new collection.
    - `repoId`
    - optional `parentPath`; a path into the repository's internal folder is refused however it is written, links and Windows short names included
    - `items[]` (1 to 100), currently supporting `{ kind: "remoteUrl", url, filename?, pageUrl?, frameUrl?, headers?, metadata? }`
    - `pageUrl` is the address of the page the item was found on, `frameUrl` that of the frame inside it when there is one. A browser extension always sends them. They decide whether an address in a private network may be reached (see Gather API). `pageUrl` is also written to the asset as `originReferrer` when `metadata` has none (see the origin fields in Gather API for what is left out of it).
  - Who collected is taken from the paired client the key belongs to (its `app`, at most 40 characters, and whether it is a browser extension). What a request says about itself is ignored.
  - Core recognizes input kinds, not client origins. It does not branch on browser, collector or other source-specific identities.
  - `filename` is a name the user can rely on: one that some system cannot store is refused with `invalidInput` (see 「文件名」 below). Without it the name comes from the URL and is cleaned instead. Two files whose names only differ in case count as the same name on Windows and macOS.
  - The files are collected by the gather pipeline like everything else (see Gather API, also for the size, time and address limits). A taken name gets a number. A file the library already has is not stored again: it is reported in `imported[]` with the path of the existing asset and `duplicate: true`; empty origin fields (`sourceUrl`, `originReferrer`, `originTitle`) and missing tags are filled in, any other `metadata` of the item is ignored.
  - A collection ends within about a second of the next data once the client is disconnected or MomoBako closes; nothing of it is kept then. Downloads run without the repository write lock; it is taken for the import, once the client is confirmed to be still paired.
  - `remoteUrl` supports `http` and `https`.
  - `metadata` is source-neutral and is written to the imported asset after sync. Clients may choose keys such as `sourceUrl`, `originTitle`, or `originReferrer`; Core treats them as ordinary metadata, except that they are all an asset the library already has takes over.
- `POST /external/v1/assets:result`
  - Scope `collect`. Request: `{ requestId }`.
  - Meant to be asked again every second or so while `status` is `running`. The state lives in memory: for an hour after the end, for at most 256 collections of each client, and not across a restart. An id that is not known (any more) gets `404 requestNotFound`; the files may be in the library all the same.
  - Response, `202` while running, otherwise `200`:
    - `requestId`
    - `status`: `running` (nothing else is sent then) | `success` | `partial` | `failed`
    - `imported[]`: `itemIndex`, optional `assetId`, `path`, `duplicate` (only when true)
    - `failed[]`: `itemIndex`, `code`, `message`, `retryable`, optional `details`
    - `summary`: `total`, `imported`, `failed`
  - Boundary error codes: `unauthorized` (unknown or revoked key, wrong signature; the answer is unsigned), `forbidden` (host or origin), `clockSkew`, `replayed`, `originMismatch`, `scopeMissing`, `payloadTooLarge`, `timeout`, `notReady`, `clientsUnreadable`, `requestNotFound`, `repoNotFound`, `repoUnavailable`, `unsupportedRepositoryBackend`, `invalidTargetPath`, `invalidInput`, `tooManyItems`, `assetTooLarge`, `batchTooLarge`, `downloadFailed`, `downloadTimeout`, `addressRefused`, `privateAddressRefused`, `busy`, `clientDisconnected`, `importRejected`, `internalError`.

## 文件名

同一套规则管所有入口（`services/repository/entry_names.rs`），按「哪个系统都存得下」定，不看现在跑在哪个系统上：不能有 `/ \ : * ? " < > |` 和控制字符，不能以点或空格结尾，不能是 `CON`、`NUL`、`COM1` 这类 Windows 保留的设备名（带扩展名也不行）。

- 用户、插件和外部程序写明的新名字（新建、改名、批量改名、`filename`）不合规时拒绝，并说清为什么。太长也算不合规，只有这一条看现在的系统：Windows 和 macOS 最多 255 个字（UTF-16 单元），别的系统最多 255 字节。
- 不是人起的名字（从网址、压缩包里来的，和从别处收进来的文件原来的名字）换成能用的，换完重名的编号。
- 已经在盘上的文件不受影响：Linux 和 macOS 上合法的旧名字照样能列出、打开、移动、复制、还原。
- 库内相对路径的每一段在 Windows 上不能带冒号（盘符、数据流名），也不能去掉末尾的点和空格以后变成空的，否则会指到库外面。

## Gather API

Everything that enters a library goes through one pipeline (`src-backend/src/services/repository/gather/`): the open dialog, files dropped from the system or a browser, paste, screenshots, the browser extension and other programs, watched folders, archives, Eagle libraries, downloads into another library and copies inside a library. An entry point only builds a request.

- Long task `momobako.entry.gather`: `{ repoId, parentPath?, method, archive?, onDuplicate?, items[] }`, cancellable, with live progress `{ phase, label, current, total, percent }`.
  - `method`: `picker`, `drop`, `webDrop`, `paste`, `screenshot`, `download` or `archive`. It is written to the asset as `collectedBy`; the host itself also writes `extension`, `app:<name>`, `watch` and `eagle`.
  - `items[]`: `{ source, name?, metadata?, tags? }`. `source` is one of
    - `{ kind: "path", path }`: an absolute path of a file or a folder outside the library. A path inside the same library is not collected again; it is reported as a duplicate of itself.
    - `{ kind: "staged", token }`: bytes stored before with `RepositoryFiles::stage_bytes(extension, bytes)`, for a pasted picture or a screenshot. The token is a plain file name in the host's own folder; it works once.
    - `{ kind: "url", url, headers?, fromPage? }`: downloaded by the host under the rules below. `fromPage` says that the address was found in a piece of a web page and not given by the user.
    - `{ kind: "archive", path, entries[] }`: files and folders of an archive, everything when `entries` is empty. `path` is absolute, or repository-relative with `//` for an archive inside an archive. A password must have been given before.
    - `{ kind: "library", path }`: a file or folder that is already in this library. Used to answer a duplicate with `keepBoth` or `replace`.
  - `onDuplicate`: `merge` (default), `keepBoth` or `replace`, for the whole request.
  - Response: `{ repoId, parentPath, collected[{ index, path, assetId?, isFolder }], duplicates[{ index, name, path, assetId?, thumbnailPath?, isFolder, merged, unmerged, replaced }], failed[{ index, name, code, reason, retryable }], operationId? }`. `index` is the position in `items`; one archive item may give several entries. A failed item never stops the others. Only a request that cannot start at all (no such library or folder, no items) is an error.
- Steps:
  1. **Take.** Every source is brought to `.momo/gather/<id>/` of the target library, on the same volume, without the write lock. Local files are hard linked when the volume allows it and copied otherwise, with their modification time; a watched file that stays where it is is always copied. A source that changes while it is read is read once more, then fails with `sourceChanged`.
  2. **Hash and compare.** Files are compared by size, then by SHA-256; empty files are never duplicates. A library file whose size or time differs from the index is hashed again before it is believed. A folder counts as one thing: it is a duplicate only when some library folder has exactly the same files at the same places. Two equal items of one request also meet here.
  3. **Name.** Names follow the rules of 「文件名」: what some system cannot store is replaced. A taken name gets a number: `a (2).png`, folders `深 (2)`. The check ignores case and covers the request itself.
  4. **Commit.** Under the write lock the plan is written to the staging folder and flushed, announced to the operation record, and every entry is moved in with a rename that never replaces anything. The index is then updated.
  5. **Origin and tags.** See below. They are part of the same operation.
- `merge` leaves the duplicate out, adds tags the existing asset does not have, fills empty origin fields and appends a further address to `moreSourceUrls`. A folder has no record that holds tags or an origin: for a duplicate folder nothing is merged, `unmerged` is true when there was something to merge, and the desktop says so. `keepBoth` collects it anyway. `replace` keeps the existing asset with its id, metadata, progress and history, and moves it to the place and name of the new one: the content is the same, so nothing else would change.
- Origin fields are ordinary metadata: `sourceUrl` (the address of the file), `originReferrer` (the page), `originTitle` (its title), `collectedBy`, `collectedAt`, `extractedFrom` (the archive). A login (`user:password@`) and the part after `#` are removed from the addresses before they are stored.
- Cancelling before the commit collects nothing. The commit itself is short and runs to the end.
- After a crash, a staging folder with a plan is finished the next time the library is opened, with the names, tags and origins it had; one without a plan is removed. The process that works on a staging folder holds a system lock on it, so another process leaves it alone.
- One request is one operation of kind `import` (a copy inside the library is `copy`), so all of it can be undone at once.
- Address rules, for dropped pages, pasted text, the extension and other programs alike. Only `http` and `https`. Where a download may go is decided by the address really connected to, again for every redirect (at most 10); a refused one fails with `addressRefused`:
  - Never: loopback, link-local, unspecified, multicast and reserved addresses.
  - Private networks (`10/8`, `172.16/12`, `192.168/16`, `100.64/10`, `fc00::/7`) only when the item's own URL leads there, for collecting from a NAS, and only when it was not a public page that asked for it: every page given (`originReferrer`, or `pageUrl` and `frameUrl` of an external item) must have the same host as the file, or be written with a private IP address itself (`http://192.168.1.5/…`). A page under a name is never looked up: what a name resolves to is up to its owner and can change between two questions, so it only leads to its own host; a NAS opened by name whose files sit on another private host is refused. Otherwise the item fails with `privateAddressRefused`; so does one that comes from a web page without saying which (the extension without `pageUrl`, `webDrop`, and `url` sources with `fromPage`). An address the user typed or pasted, or that a paired program on this computer sends without a page, is trusted. A private address may redirect to another private one; once a public address was visited, private ones are refused. What stays open: a name that resolved to a public address when the page was loaded and to a private one when the file is fetched counts as the same host, so its owner can have a file from a private address stored in the user's own repository. The page itself gets nothing back but the import status, and addresses of this computer stay refused.
  - An IPv6 address that carries an IPv4 one (mapped, compatible, NAT64, 6to4) is judged by the IPv4 one as well. `198.18/15` counts as public: local proxies hand out such addresses for public names.
  - The host resolves the name itself and connects to exactly the addresses it checked; a name is not looked up a second time.
  - When the host runs behind a proxy (the usual `HTTP_PROXY`, `HTTPS_PROXY`, `NO_PROXY`), private addresses are reached directly and never through it. For a public name the locally resolved addresses are checked first, then the proxy looks the name up on its own; which address it takes cannot be verified here, so what the proxy lets through is the proxy's decision. A name that only the proxy can resolve is allowed through it and logged.
- Of `headers` only `Referer`, `User-Agent`, `Cookie`, `Authorization`, `Accept` and `Accept-Language` are sent, the others are ignored (`Accept-Encoding` too: files are stored as they arrive). A redirect to another host or port, or from `https` to `http`, drops them all for the rest of the way.
- For something collected on a known page (`originReferrer` of the desktop) the host sends `Referer` as browsers do: the whole address without login and `#` part to the same origin, only the origin to another one, nothing from `https` to `http`.
- A file may be at most 512 MiB, all files of one request together 2 GiB. A download may be slow but not silent: it fails after 30 seconds without a single byte, and all downloads of one request end after an hour. A failed file is deleted at once.
- A file is named after its address; for picture types the right extension is added when the one in the name does not fit; for types that many formats share (zip, tiff, mp4, xml, pdf and other media) only when there is none or it is that of a web script such as `.php`. On Windows a downloaded file carries the 「来自网络」 mark (`Zone.Identifier`, `ZoneId=3`, no address), keeps it in the library, and copies take it along; so does what is taken out of an archive that has it.
- Error codes of downloads: `invalidInput`, `addressRefused`, `privateAddressRefused`, `downloadFailed`, `assetTooLarge`, `batchTooLarge`, `downloadTimeout`, `notAFile`.
- `RepositoryFiles::read_dropped_page(html)` returns the picture and link addresses of an HTML fragment as `{ images[], links[], title?, pageUrl? }`. The fragment is untrusted: it is only scanned for `src`, `srcset` and `href`; nothing is executed or rendered. Reading takes time proportional to its length: at most 4 MiB and 20,000 tags are read, addresses over 8 KiB are ignored, and it stops at a tag that is never closed. `pageUrl` comes only from the header of the Windows clipboard format (`Version:` … `SourceURL:`), on Windows; the same text elsewhere is content of the page and ignored. A `<picture>` gives one address, the largest, its `<img>` when equal. `read_dropped_text(text)` does the same for plain text and URI lists.

### Folder tags

- `folder_tag_rules` in the library database: `folder_id`, `tags_json`, `updated_at`. "Whatever is collected into this folder gets these tags" follows the folder id, so it survives renames and moves, and travels with the library. It applies to the folder itself and everything below it.
- `RepositoryFiles::folder_tags(repoId, path)` and `set_folder_tags({ repoId, path, tags[] })`. An empty list removes the rule. Existing assets are not touched.

### Watched folders

- "Collect whatever appears in that folder of this computer" is stored in `repositories.db` on this computer: `watch_rules` (`rule_id`, `repo_id`, `folder_id`, `source_path`, `tags_json`, `move_original`, `paused`, `created_at`) and `watch_seen` (`rule_id`, `path`, `size_bytes`, `modified_at`, `collected`, `asset_id`, `leaving`, `rewrites`, `seen_at`).
- `RepositoryFiles::list_watch_rules(repoId)`, `save_watch_rule({ ruleId?, repoId, parentPath, sourcePath, tags[], moveOriginal, paused })`, `delete_watch_rule(ruleId)`. A rule is returned with `parentPath`, `collectedToday` (since midnight in this computer's time zone), `problem?` and `otherProcess`. The source must be an existing folder outside every library; two rules cannot watch the same folder or one inside the other.
- The nesting check runs again before every round and before an original is removed, against every registered library. A library whose drive is not connected is compared by its path, and a `.momo` folder in the source or above it counts as a library even when it is not registered. While a rule is nested with a library it collects nothing, removes nothing and says so in `problem`; creating, importing or relocating a library makes the rules look at once. A folder inside the source that has a `.momo` of its own is skipped.
- Files directly in the folder and below it are collected, keeping the subfolders they are in, not hidden and temporary ones. Unfinished downloads wait: names that end in `.part`, `.crdownload`, `.!qB`, `.!ut`, `.xltd`, `.td`, `.downloading`, `.aria2`, `.filepart`, `.tmp` and the like, and any file with such a companion next to it (`a.zip` beside `a.zip.aria2`), unless the companion has not been touched for seven days. Files that were there when the rule was made are taken as seen.
- A file is complete when its size and time have not changed for two seconds and, on Windows, when it can be opened while denying others to write. A file that stays in use is asked about after 2, 4, 8 seconds and so on up to every minute, and named in `problem` after ten minutes. What appears while the program is closed is collected at the next start. A file is remembered by path, size and time, and never collected twice; that is written before the staging folder is removed, also when a crash is finished later.
- A file that changes after it was collected waits longer: 30 seconds, then 60, then 120. After it was collected again three times, it is collected at most once a day, so that a log that is appended to all day leaves at most one old copy a day in the trash. `rewrites` counts this and survives a restart. When the asset collected before is still exactly the beginning of the file as it is now (a download that went on, a log that grew), the old copy goes to the trash and the new one takes its id, tags and history and the place and name it has now, in one operation that can be undone; the thumbnail generated from the old content is dropped, one chosen by the user stays. In every other case (the user edited or removed the asset, or the file has different content) it is collected as a new file with a number, and nothing in the library is touched.
- The folder is read completely at the start, when a rule changes, when the system reports lost notifications, every 10 minutes, and every minute where there are no notifications (network file systems on Linux count as such). The pause starts when the round has finished and is at least twenty times as long as the walk took, up to one hour. Otherwise only the reported paths and the files whose turn it is are looked at. A failed file is tried again after a pause that grows from one minute to one hour.
- Each rule has a system lock (`watch-<ruleId>.lock` in the service directory). With two running programs only the holder collects.
- `moveOriginal`: the original goes only after the library copy is on disk and its hash was read back and matches, the original still has the size and time it had, it is not in any library, and the two are not the same file by file identity. When they are hard links of one file only the original name is removed. File identity cannot tell when one file is seen through two shares or mounts, so the original is always renamed first (`.momobako-moved-<id>` next to it), then the folder of the library copy is listed again and the copy opened again; only when it is still there with the same size and time is the renamed original deleted, in any doubt it gets its name back. Before the rename a note with both names and the size and time of every file in it is flushed to `taking-away/` in the service directory; at the start of the program and before every round, what a crash left behind gets its name back (with a number when the name is taken). A confirmed deletion goes on only when every file still there is as it was before the rename; one that was changed or added since gives the name back, one that is missing does not. A note is dropped only when that is done, or when the deletion was confirmed in the note and the same drive (compared by volume number) no longer shows the renamed file, or 30 days after that confirmation (logged with both names). When it was not confirmed and the folder is readable on the same drive but holds neither name, that is reported once and the note dropped. When neither name can be seen otherwise (the drive is not connected, another one is in its place, the folder was moved away) the note stays and is tried again after one minute, then less and less often, up to one hour. Until then the rule says in `problem` what the file is called now; for Eagle it is logged. An unreadable note is kept as `*.unreadable`. Leaving the program stops the reading of both files and removes nothing. Otherwise the original stays, the rule reports it in `problem` for as long as it is there, also after a restart, and tries again later. Moving from an Eagle library uses the same steps with the folder of the item in place of the file; an item that stays gives a `sourceLeft` warning with the reason; an Eagle library nested with a MomoBako library can only be copied.

## Repository API

- Current repository-management implementation follows the backend MVVM split above:
  - repository-management orchestration lives in the dedicated application service
  - repository query, file-browser, playback/preview, plugin/cache, playlist/smart-folder/revision/action flows are routed through application services before entering the repository runtime
  - create/import/attach/delete/relocate/backend-config/cache-config/sync logic lives in the repository-management service module
  - snapshot/search/playback/file-browser logic lives in dedicated `services/repository/*` modules
  - repository-domain regression tests live in `src-backend/src/tests/repository/*` and `src-backend/src/services/repository/internal_tests.rs`; external asset import and playback preparation run from the centralized test tree

- `GET /repositories`
  - List registered repositories from `MetaHub/repositories.db`
  - Local filesystem repositories return `status: "ready"` when the registered path exists and `status: "missing"` when the local directory cannot be found.
  - A repository is still listed with `assetCount: 0` when its backend plugin is not registered (package removed or unreadable; `backend.kind` is then `"unavailable"`), or when its `.momo` storage needs a rebuild that cannot finish because the backend plugin cannot take calls (disabled, required dependency missing, native runtime unavailable) or the rebuild sync fails. One such repository never fails the whole list; the host logs one `listingDegraded` warning per repository and reason.
  - Storage rebuilds leave no "already rebuilt" markers behind when they cannot finish: `.momo/repository.json` is written only after the rebuild sync succeeds, a freshly created database is removed again, and a corrupted database is kept until the backend can rebuild it. The next open retries the rebuild once the plugin is back.
  - Account-backed repositories that require a local managed cache, currently 网易云音乐, include `localCache: { required, path, status }`.
  - 网易云 `localCache.required` is always `true`; `status` is `"ready"` when the configured cache directory exists, `"missing"` when a configured directory is gone, and `"unconfigured"` for legacy URI-style repositories that have not selected a local cache directory.
  - Repositories whose Source declares authentication include the public state `authentication: { required, loggedIn, loginExpired }`. This state is derived only from the persisted credential reference and last-known expiry flag; credentials are never returned. Logout sets `loggedIn=false` and `loginExpired=true` while preserving the repository and cache.
- `POST /repositories`
  - Create a new repository or import an existing folder with `.momo`
  - Request fields include `name`, `path`, optional `repoId`, optional `backendPluginId`, optional `backendConfig`, and optional `skipInitialSync`.
  - 一个资源库有两个编号，用途分开，互不影响：
    - 本机编号 `repoId`：登记表（`repositories.db`）的主键。接口、事件、任务、插件、监视规则、浏览器扩展、界面记住的和服务目录里的 `repositories/<repoId>/` 用的都是它，对外给出去的 `repoId` 一律是它
    - 库内编号：写在文件夹的 `.momo/repository.json` 和 `metadata.db` 里，和别的电脑、以前的版本共用。只在读写这两个文件和由它算出来的编号（素材、文件夹、播放集、别名组、缩略图文件名）时用，接口里只有 `RepositorySummary.library` 和删除请求的 `library` 带着它，用来核对要删的是哪一个库，不能拿它当 `repoId`。登记表的 `library_id` 列记着它，空着算等于 `repo_id`，以前登记的升级时补成这样
    - 多数资源库两个一样。宿主从不改文件夹里已经写着的编号，新建时盖在一个已有的 `.momo` 上也一样
    - 素材编号由库内编号和路径算出来，所以两个资源库里可能有完全一样的 `assetId`。认一件素材要 `repoId` 和 `assetId` 一起看
  - 本机编号会当文件夹名用，只收字母、数字、`-`、`_`、`.`，字母或数字开头，不以点结尾，不是 Windows 的设备名，最多 255 个。请求里的、来源插件起的都按这条核对，不合规的拒绝，什么也不写。没有写编号时用名字和路径里的字母数字；有别的文字的（中文会被丢掉）、超过 48 个的、和登记着的撞上的（那个资源库现在看不看得到都算）截到 48 个、接上路径的指纹，指纹也撞上就再加序号。编号比 80 个长的（请求里的、以前起的），`repositories/` 里的文件夹用它的指纹做名字，已经有同名文件夹的照旧用：Windows 上路径过长时数据库打不开。已经登记的编号不变。来源资源库（Eagle 这样的）的记录在服务目录里：`repositories/<以前规则起的编号，不限长的和截到 120 个的都算>/.momo/repository.json` 写的就是这个编号、`rootPath` 就是现在的位置，也照旧用，所以只删除记录以后再加回来，标签和评分还在；写着别的位置的不接，另起编号
  - 以前没有核对过，登记表里可能有不合规的编号。这样的资源库照样能打开和删除：还是单独一段文件夹名的照旧用，`a:b` 这样的在 `repositories/` 下面真有这个文件夹时也照旧用；带分隔符、盘符、`..` 之类会指到别处的，状态文件夹改用 `repositories/_<编号的 SHA-256>`，来源资源库的索引在那里重建，记日志 `repository.storage / stateFolderRenamed`。它以前指着的地方不读也不删，要找回写在那里的标签和评分只能手工搬
  - 导入和挂载时，库内编号照文件夹里写着的，写着什么都收，它不当文件夹名用。本机编号先用同一个，以前的版本起的也行，只要没有路径分隔符和控制字符、不是 `.` 和 `..`、最多 255 个字节；不行，或者已经被登记着的占了（不分大小写），就另起一个，规则同上一条。请求里的 `repoId` 不用。没有 `repository.json` 时看 `metadata.db` 里写着的，也没有才和本机编号一样，导入时把 `repository.json` 补上：名字用 `metadata.db` 里的，来源按路径认。挂载时两个文件有一个就算导入。新建用请求里的本机编号
  - 加入一个文件夹总能成功，不会因为编号撞上报错，也不提示：
    - 这个位置已经登记过（按真实位置比，链接、大小写和不同写法算同一个），返回登记着的那个，不多加一条，名字和来源照登记表。所以一个 `metadata.db` 不会同时登记给两个本机编号
    - 认得出是登记着的某个资源库搬了家的，更新那一条的位置，本机编号不变。要同时满足：是同一个资源库（见下一条），以前登记的没有记过创建时间就看元数据里的 `rootPath` 是不是登记的位置；原来的文件夹确定不在了；合得上的只有一个
    - 「原来的文件夹确定不在了」要看到原来那块盘：登记、换位置和同步时记下资源库所在的盘（`library_volume`：Windows 是卷序列号，Linux 是文件系统标识或 UUID，别的系统是盘根的文件编号和建立时间）和盘内路径（`library_volume_path`）。原位置往上还在的那一级就在这块盘上，文件夹却没了，算；新位置在这块盘上、盘内原来的路径也没了或就是这里（换了盘符、挂载点）也算。盘或挂载点看不到、挂载目录空了、网络共享连不上、读取报错、盘认不出标识（网络盘、有些文件系统），都不算，当另一个资源库加入。所以拔掉 U 盘以后加它的副本，不会顶掉 U 盘上那个
    - 认不准的、原来的位置还在的（复制出来的文件夹、以前的版本给不同文件夹起重的编号）、`repository.json` 丢了的，都当另一个资源库加入，不动登记着的，记日志 `repository.management / joinedBesideSameId`。新建一律不当搬家
  - 一条登记认的是「哪一个资源库」，不是「哪条路径」：库内编号加创建时间，两样都合得上才是同一个
    - 创建时间在两处：`repository.json` 的 `createdAt` 和 `metadata.db` 里 `repositories.created_at`，新建时一样。登记表把两个都记下（`library_created_at`、`library_db_created_at`），有一个合得上就是同一个。所以 `repository.json` 丢了、别的电脑或以前的版本补写成新的时间，靠 `metadata.db` 还认得出；认出来以后，读列表和同步时把登记里合不上的那一份换成现在的，下次换成 `metadata.db` 重建也认得出。只换成比原来晚的，补写不会写出更早的时间。登记的两份不一样时早的是原来的；文件夹里两份都变成后来记下的那个、原来的一份不剩，是同步盘先后送到了另一个同编号的资源库，当成换了库。宿主自己补写 `repository.json` 用登记表或 `metadata.db` 里的，都没有就不写 `createdAt`；重建 `metadata.db` 先用登记表记着的
    - 拿不准就当没换：没有 `repository.json` 也读不出 `metadata.db`、写到一半读不懂、有一边没有创建时间，`metadata.db` 在、却读不了（被占用、坏了、读取报错、只送到一半）而编号一样，或者 `repository.json` 写着的编号在 `metadata.db` 里没有（同步盘先送到了其中一个），都算对不出来，不改登记，等文件齐了再看
    - 没有 `.momo`，或者里面的东西对不出是哪一个：现在的盘就是登记过的 `library_volume`，当它自己的数据丢了或还没送到，照旧接着用、重建。不是那块盘、盘认不出标识（登记时就认不出的也算），当成没接上：状态是 `missing`，用它的请求报错，不打开、不重建、不同步、不收取，什么也不往文件夹里写，也不删。以前的登记没有记过盘，认出是它的时候才补记
    - 这样的位置再加一次：写着别的编号，或者确实没有数据的，当另一个资源库加入，原来那条收进 `displaced_repositories`；写着的编号和登记的一样、只是对不出来的，或者编号读不出来的，仍用原来那条，状态还是 `missing`
    - `repository.json` 在、却读不懂的，新建和添加已有文件夹都拒绝，报一样的错，不登记，也不盖掉它
    - 自动收取没有人看着，更严：对不出来就不收，等认得出来再收
    - 确定换成了别的资源库时，不改原来那条登记：整行挪进 `displaced_repositories`，本机编号、来源、监视规则和服务目录里的状态文件夹都留着，但不列出、不打开、规则停下不收，用它的 `repoId` 的请求报错。现在在那里的资源库是登记过、认得出的就接回它自己那条，不是就另起本机编号登记，名字和来源照它自己的元数据。不提示，记日志 `repository.storage / libraryReplaced`。列表里同一个位置只有现在真在那里的那个
    - 挪开的资源库回到原来的位置，读列表时自动接回原来那条；从别的位置加回来，按上面搬家的规则认。它的监视规则盯着的文件夹，这段时间里有别的启用中的规则也盯上了，接回来的那条停用
    - 接回、挪开和登记在一个事务里。启动时两张表里有同一个编号的只留还有效的那份，记日志 `repository.storage / duplicateEntryRemoved`
    - 已知限制：两份创建时间在本机没开的这段时间里都变了，会当成另一个资源库，标签和评分还在文件夹里，监视规则留在原来那条
    - 已知限制：盘认不出标识，`metadata.db` 又坏了，靠 `repository.json` 也对不出来的，会一直是 `missing`，再加一次仍是原来那条；先只移除登记再加进来，就成为新的登记
    - 已知限制：整盘克隆出来的盘，标识、编号和创建时间都一样，分不出是哪一块，当成同一个。两个同编号的资源库被同步盘掺在一起、其中一份元数据又被以前的版本补写过，也可能认成同一个
    - 记录放在服务目录里的来源（Eagle 这样的）文件夹里没有编号，不核对
  - 「重定向」把一条登记指到新位置：新位置要是同一个资源库，而且那个位置没有登记给别的资源库
  - 创建 Eagle Library 挂载仓库时，宿主显式传 `backendPluginId: "momobako.source.eagle-library"`，`path` 直接指向 Eagle `.library` 目录；该流程不走通用本地文件夹后端推断。
  - `skipInitialSync: true` creates the repository metadata and registry entry without running an inline first sync. This is intended for account-backed or slow virtual sources such as 网易云音乐 so the desktop login flow can finish first and trigger sync in the background.
  - Creating a 网易云 repository uses the selected local cache directory as `path`; `backendConfig` keeps account credentials and defaults, and stores a non-secret `sourceUri: "netease-cloud-music://account/{accountId}"` for provenance.
  - The UI receives only repository summaries and must not depend on the full persisted `backendConfig`; authentication Sources persist only public account state plus `credentialRef`, never raw cookies or other account secrets.
- `POST /repositories/{repoId}:delete`
  - Service: `RepositoryManagementService::delete_repository`
  - Request includes `repoId`, `mode` and, for the last two modes, `library: { libraryId, createdAt }`.
  - `library` 是确认框里那个资源库的，照列表里 `RepositorySummary.library` 原样带上。`deleteMetadata` 和 `deleteFolder` 没带的拒绝；带着的和登记的、和文件夹里现在写着的都要合得上，有一个合不上、对不出来就拒绝，什么也不删，登记也留着；没有 `.momo` 时只有确定是登记过的那块盘，`deleteMetadata` 才算没有要删的、只移除登记。列表里没有 `library`（文件夹里从来没有写过创建时间）的只能移除登记。界面用现有的报错提示，并重读一次列表
  - `mode: "recordOnly"` only removes the registry entry and keeps the repository folder, `.momo`, and any app-managed state.
  - `mode: "deleteMetadata"` removes the registry entry and deletes the repository metadata directory. Local-root repositories delete `.momo` and legacy `.meta`; managed repositories delete the service-side metadata directory for that repo. 本机的先核对：`.momo` 或 `.meta` 里至少一个 `repository.json` 写的是请求里那个资源库（编号和创建时间），而且没有写着别的的，不然不删，登记也留着
  - `mode: "deleteFolder"` removes the registry entry and recursively deletes the repository folder. Any extra app-managed state directory for the repo is also removed.
  - 连文件夹删以前先全部核对，有一处不对就一处也不删，登记也留着：文件夹里 `.momo/repository.json` 写的要是请求里那个资源库，文件夹本身不是链接；不能是整个磁盘，不能包住用户主目录或别的资源库，不能和服务目录互相包含。服务目录里的状态文件夹必须是 `repositories/` 下面的一层，而且不是链接
  - The last two modes first stop the background search indexing of that repository, then check the folder against `library` again right before deleting. If it does not stop within 15 seconds the call fails and nothing is deleted.
- `POST /repositories/{repoId}:relocate`
  - Repair a missing local filesystem repository by pointing the existing `repoId` at a new local folder.
  - Request includes `repoId` and `path`.
  - The selected folder must contain `.momo/repository.json` whose `repoId` matches the request; folders without metadata or with a different `repoId` are rejected.
  - A successful response returns the updated repository summary and preserves existing repository identity, metadata and smart folders.
- `POST /repositories/{repoId}:configureNeteaseCache`
  - Service: `RepositoryManagementService::configure_netease_repository_cache`
  - Request includes `repoId`, `path`, and optional `migrateLegacyCache` (the settings flow sends `true`).
  - Creates the selected cache directory, initializes the normal local repository structure under `.momo`, updates the registry path and repository metadata, and preserves `sourceUri`/account backend config.
  - Response includes `{ repository, migration }`; `migration` reports moved host-managed state files and identifiable old playback cache files, plus skipped and failed playback cache counts.
  - Legacy `.momo` state that was stored under service-managed repository storage is merged into the new cache directory. Old downloader temp files are migrated only when they can be matched to current indexed 网易云 song IDs and cache keys; unrecognized files are left for the existing cleanup path.
- `POST /repositories/{repoId}:backendConfig`
  - Update the persisted backend config for an existing repository without changing its `repoId`, path, or backend plugin.
  - Request includes `repoId` and `backendConfig`.
  - `backendConfig` must be a JSON object and is stored both in the registry row and repository metadata file when that metadata is host-managed.
  - Intended for account-backed remote sources such as网易云音乐 after re-login refreshes credentials.
  - For the 网易云 source/downloader pair, `backendConfig.apiBaseUrl` is an optional SDK domain override passed into `ncm-api-rs`; leaving it empty uses the SDK's built-in official domains instead of a separate HTTP wrapper service.
- `DELETE /repositories/{repoId}`
  - Remove a repository from registry without deleting user files.
  - Also clears application-managed state for that `repoId` when it lives under MomoBako's service storage.
- `POST /repositories/{repoId}/entries:take`
  - The one way things leave the library: copy, drag out, open with a program and export all describe what they want here. Task `momobako.entry.take`; it holds no write lock and never changes the library.
  - Request: `{ repoId, items?: [{ path, assetId?, download? }], groups?, convert?, picture?, target, urgent? }`
    - `items` keep their order. `path` is relative to the library; a folder means everything below it, `archive.zip//inner` a file inside an archive, and an empty `path` the whole library (`.momo` is never included).
    - `download: { pluginId, method, payload }` is the Source's own download action for an online entry. It is called with `destination: { kind: "localFolder", path }` pointing at a temporary folder, only when the entry (or part of the folder) is not on this machine, and the reported `paths` / `completed[].paths` are used. What a failed or empty download left there is deleted at once.
      - Plugins cannot be told to stop. A cancelled take ends within a moment; the plugin's call runs on by itself and its folder is deleted when it returns. A later download from the same plugin may have to wait for it. At most 4 calls per plugin run at a time, abandoned ones included; further downloads wait, and can be cancelled, until one returns.
    - `groups: { where, groupBy, title?, groupIds, sort? }` takes whole groups of a library view, after `items`. The members are looked up when the task runs, by the same rules as `browse_scope` (see Browse By Metadata API): groups in the order of `groupIds`, members by `sort`. A member that stands for a whole folder is taken as that folder, levels kept.
      - Everything is taken once: `items` first, then the groups in order; what already sits inside another chosen folder is not taken again.
      - `staging` answers the members one by one. A folder or ZIP target puts each group into a folder named after it, the same as a chosen folder, with taken names numbered; with a numbering `naming` a group counts as one item. A group that is just one whole folder is exported as that folder, without another level around it.
      - A group that has become empty is listed in `failed` under its name.
    - `convert: { format?, pluginId?, maxEdge?, quality? }`. `format` is `png`, `jpeg`, `webp`, `bmp`, or with `pluginId` a format of that plugin's `contributes.exporter`. Without `format` a picture keeps its own format and only `maxEdge` applies. Pictures are never enlarged. `quality` (1-100, 85 when left out) applies to JPEG and to plugin formats that ask for it; WebP is written lossless.
    - `picture: true` additionally writes the only item as an sRGB PNG (longer edge at most 8192) for the clipboard.
    - `target` is one of `{ kind: "staging" }`, `{ kind: "folder", path, naming, metadata }`, `{ kind: "archive", path, naming, metadata }`. `naming` is `original`, `numbered` (`01.jpg`) or `numberedOriginal` (`01 name.jpg`) and numbers the chosen items, not the files inside a chosen folder. `metadata: true` adds `素材信息.json` with each file's tags, rating, note and source.
  - Response: `{ output?, files: [{ source, path, converted, note? }], failed: [{ path, reason }], bytes, picture? }`. `output` is the folder or ZIP that was written. A folder or archive target counts one entry per file; `staging` one per item, and an item that needs no work is answered with its own place on disk instead of a copy. Files inside an archive are always copied for `staging`, because the archive's own temporary files go away with it. A folder inside an archive and an online folder are answered with the one folder that holds everything below it, levels kept.
    - Two exceptions for `staging`: with `convert` a folder is answered file by file, because each file has its own `converted` and `note`; and an online entry the Source delivers as several files has one entry for each.
    - Nothing is left out silently. An empty folder, an entry that was never downloaded, and one whose original is gone are listed in `failed`, also when they sit inside a chosen folder. Only when nothing at all could be taken does the task fail.
    - If `素材信息.json` cannot be written, the export still finishes and `failed` names that file.
  - Online entries are fetched one at a time, when it is their turn. An export writes and deletes each before fetching the next.
  - Progress: `{ phase, label, current, total, percent? }`. `phase` is `stage` or `export`, `label` the file being worked on; `percent` is left out when there is only one file.
  - Conversion turns pictures upright by EXIF, lays transparent ones on white for JPEG, takes the first frame of an animation (with a `note`), and keeps an embedded RGB or grey ICC profile where the format can carry one (BMP and the clipboard picture are converted to sRGB). A picture already in the wanted format and size is copied byte for byte. Files that are no pictures are copied unchanged with a `note`. One file that fails does not stop the others.
  - Nothing is ever overwritten: a taken name gets ` (2)`, also inside the ZIP and for the ZIP itself. Names are made safe for Windows (`<>:"/\|?*`, control characters, reserved device names, trailing dots and spaces, length); links to files elsewhere in the library are copied, links that lead out of the library, into its own data (`.momo`) or to a folder are reported as failed.
  - The destination must be an absolute path outside every registered library and outside every folder watched by an import rule, paused rules included: what is written there would be collected back into the library. Known sizes are checked against the free space of the destination and of the staging disk first, and an error says how much is needed and how much is left. When the disk fills up halfway or the task is cancelled, the unfinished file is removed: a folder keeps the files already written, a ZIP is removed as a whole. The error text says which.
  - Lanes: what `staging` needs decides where it queues, so that it waits neither for an export nor holds up playback and thumbnails.
    - A request that only looks up where files are (no `convert`, no `picture`, no `download`, nothing inside an archive; whole groups are always like this) writes nothing and has a lane of its own.
    - The rest writes files. At most two are prepared at once: one with `urgent: true` (someone is holding a drag or waiting for a window to open) and one without (a copy, which waits for a paste), so a slow copy never holds up a drag.
    - Folder and archive targets run in the background lane. A task that is still queued ends as soon as it is cancelled.
  - Staged files live in `take/` of the service root, one folder per request, made only when something has to be written.
    - Two running programs share `take/`. A folder holds a system lock (`in-use.lock`) while it is written; the lock file is removed when the files are handed over. A folder another program has locked is never touched. A lock file nobody holds is left from a crash, and the folder is removed at the next startup.
    - An export deletes its folder when it ends. Files handed to the clipboard, a drag or another program stay, because nobody says when they have been read.
    - One request may not stage more than 4 GB; it stops as soon as that is clear, before downloading the rest.
    - A new request that has to write makes room first: older folders go, oldest first, until at most 2 GB are left. Folders in use, folders handed over in the last 10 minutes and the most recent one are never removed for room, so the total can be above that for a while.
    - At startup folders older than a day are removed.
    - Copies out of a password-protected archive are plain text on disk. Their folder name ends in `-secret`, so that a half-deleted one is still recognised, and it stays locked until it is gone. They are removed one hour after being handed over, or at once when they were not handed over (tried again every 5 minutes while another program has them open), when the program exits, and at startup whatever their age (after a crash). Once the program is exiting, takes still running stop and cannot make their folder again.
- `POST /repositories/{repoId}:sync`
  - Trigger incremental scan and emit filesystem events
  - Response keeps the existing `SyncResult` counters: `scannedFiles`, `createdAssets`, `updatedAssets`, `deletedAssets`, `createdEvents`, plus `hardlinkCandidates`, and adds `unchangedAssets` and `changed`
    - `updatedAssets` counts assets this sync really rewrote. `unchangedAssets` counts files that were found and needed no write: `scannedFiles - createdAssets - updatedAssets`, never below 0. Before, every known file counted as updated.
    - `changed` is `true` when something a page shows is different: an asset was created, rewritten, moved or marked missing, the folder list changed, or the state a source manages (folder notes, quick access, tag groups, smart folders, actions, trash) changed. A client that already shows the library reads it again only then.
  - **Unchanged files are left alone.** No asset row, metadata, tag, event (`asset.scanned`) or search-index queue entry is written for a file when all of these hold:
    - Name, extension, size, modification time, `status`, `sourcePayload` (with `sharedAssetId`), provider ids and `localAbsolutePath` equal the stored row, the asset is not marked missing, and a content hash is stored. Content that changed under the same size is recognised by the modification time (or by a hash the caller already has), as before.
    - `tags` and `thumbnailLocalAbsolutePath`, when the source reports them, and the mirrored `metadataMirrorKeys` equal what is stored.
    - The asset's hardlink member record, if any, would come out the same.
    - Nothing on it waits to be read again (`metadata.stale`), and its default metadata is complete.
  - `assets.defaults_from` records that last point: a JSON list with `host@1` (the host's own defaults are in) and `<pluginId>@<version>:<action>` for every parser that has read the file or said it is not its kind, with `+sameFolder` at the end when that parser declares `metadataDefaults.sameFolder`. It is written in the same transaction as the defaults, so a half-done write leaves it empty. A parser that is missing from the list (new, upgraded, with a changed `sameFolder`, failed, without permission, or that reported the file in `unreadPaths`) is asked again at the next sync, only for those files; when it has nothing new only this column is written. Removing a metadata field, replacing them all, or renaming or moving the file inside the program empties it. Libraries from before this column go through every file once.
  - **Neighbours are asked again.** A parser may look at what lies beside a file (lyrics next to a track). When a local file is added, moved in or out, removed or restored, its folder is written to `folders_to_reask` in `metadata.db` no later than the change itself, and the next whole sync asks the parsers that declare `contributes.metadataDefaults.sameFolder: true` again about all files directly in that folder; the others keep their answers. When no such parser is installed the folder is crossed off without asking. For these files the `+sameFolder` marks in `defaults_from` no longer count, also those of parsers that are switched off at the moment: a parser that fails, or that comes back later, is asked again on its own. A folder is crossed off only after a round that left nothing unwritten, and only when nothing changed in it since. Files whose answer brings nothing new are not written. Incremental syncs and file operations only write the folder down.
  - A cover the user set (`entry_thumbnails.custom`) is never replaced or removed by a sync, and counts as equal whatever `thumbnailLocalAbsolutePath` says. A cover the source reported before and no longer reports is removed.
  - Files moved or renamed outside the program keep their asset, also when only the case changed on a disk that ignores case.
    - Before a move is written it is checked again. When a file is back at the old place, is gone from the new one, or its record became another asset, the whole move (a folder with everything in it) is held: nothing in it is marked missing or taken as new, and the records and ids of both folders stay as they are. The next round, or the next sync when all three rounds held something, recognises it again; such a sync does not count as the first finished one. After it the runtime syncs the whole library again by itself (after 1 s, then 2 s and 4 s, three times at most), and once before it takes in any change the watcher reports; reported changes that touch a move still held are left to the next whole sync. Only a sync that finishes replaces what is held: one that fails or is cancelled keeps it and adds the moves it held itself. After a failure the runtime tries again as above, and a reported change does not bring the next try forward. After the user cancels (also while waiting for such a sync by the runtime, which then stops too) or the library is removed, it does not try again. While it waits, has used up its tries on failures or was stopped, reported changes that touch a held move are left and the others are taken in, without a whole sync; the next sync the user asks for, or opening the library, starts over with three tries. Tags, ratings and other metadata changed in the meantime do not hold a move, they go with the asset.
  - Known limitation: files in a folder that is a link to another disk are marked missing by a sync while that disk is unplugged. They come back, with their tags and ratings, at the first sync after it is plugged in again.
  - Known limitation: the runtime repeats a sync for held moves on the one thread that takes in watcher changes, so changes in other libraries wait until it is done. Leaving a library whose own sync has already finished does not stop such a repeat; it ends by itself after three at most.
  - Folder records, source state, shared-asset relations and the 网易云 directory cache are rewritten only when they differ.
  - **Work is split.** Reading the disk, hashing, asking parsers and taking colours happen without the runtime-wide write lock and outside any transaction. Writes go in short transactions, each taking the lock for itself, so other writes get in between: one is committed after about 200 ms (about 1 s while the library was never synced to the end and nobody is looking at it) or 512 files (8192), whichever comes first. A folder moved outside the program is written together with everything in it, however long that takes. An interrupted sync keeps what is written; the next one does the rest.
    - Before a file is written its row is read again. When someone renamed, moved, deleted, restored, tagged or re-collected it since the sync looked, or the file is no longer there, it is left as it is and the library is scanned again at the end (three rounds at most, the watcher and the next sync do the rest). A file is marked missing only when its row is still the one that was read and it is still not on disk.
    - A source may skip entries that vanish while it lists them. When `filesystem.listFiles`, `filesystem.listTree` or the source state fails while the library folder is still there, someone is probably moving things: the scan starts over after 200 ms, within the same three rounds, whatever the error says. Refusals by the host itself (`插件调用失败（…）`) and libraries without a local folder are not retried, except when a paged listing was lost halfway (`momobako.page_lost`, see [分批交回](#分批交回)): every library then lists again from the start, within the same three rounds. Files a source skipped but that are still on disk are not marked missing.
    - Every write step checks again that the folder still holds this library; it stops with that error otherwise. Cancelling is possible between steps.
    - A sync that runs inside another write (after creating, importing or relocating a library, or after a file operation of a source) does the same work under the lock its caller holds.
  - One library runs one sync at a time. A second request while one is running makes it scan once more and gets the same result. Changes the watcher reports in the meantime wait until it is done.
- `RepositorySummary.synced` is `true` once a whole sync of the library has finished (`repositories.first_synced_at` in `metadata.db`). It is `false` for a library that was never scanned to the end, one that cannot be opened, and one that is away.
- **Order when a library is opened in the desktop client**: list → is it there and the same library (`status`) → when `synced`, snapshot → first folder page → sync in the background; when not `synced`, sync first, with the progress page, then snapshot and first page. Creating, importing, attaching and relocating a library, and refreshing by hand, sync first as before. After the background sync the client reads its lists again only when `changed` is `true`, without moving selection, scrolling, open previews, dialogs or drafts. It also does so once when the sync fails, because earlier steps may already have written something. Switching the library or closing the program cancels the background sync.
  - Desktop UI may expose local sync progress as phased client state (`scanning`, `writing`, `refreshing`, `complete`) without changing this transport contract
  - Sync updates repository indexes only; thumbnail generation is handled by the thumbnail API after content is visible
  - Newly discovered image assets automatically receive `metadata.thumbnailPalette`, up to five dominant `#RRGGBB` colors, primary first. Palette extraction failures are ignored so imports and syncs can continue.
  - Local filesystem scans store real `sha256:<hex>` content hashes on assets. When a newly discovered file has the same content hash as an existing active asset and is not already in a hardlink group, sync records a pending hardlink candidate instead of auto-linking it.
  - Source backends may attach `status`, `sharedAssetId`, `tags`, and `thumbnailLocalAbsolutePath` to discovered files. The host mirrors them into asset status, alias/shared-asset relations, searchable tags, and entry thumbnail caches.
  - After a source scan, the host may call `filesystem.describeRepositoryState` to refresh source-managed `folder_metadata`, `repository_shortcuts`, `tag_groups`, `smart_folders`, `repository_actions`, and `source_trash_entries`. The listing, the tree and this state are fetched in pages (see [分批交回](#分批交回)); the scan can be cancelled between pages, and nothing is marked missing until every page has arrived.
- File browser requests may include `specialLocation: "trash"` to browse `.momo/trash` without exposing internal repository directories in normal browsing. A deleted entry is stored as `<name>~<id>.<extension>`, so its place is never used again; `name` in the response is the original name and `path` the place in the trash. Older entries without an id keep working.
- Local filesystem `get_file_browser` responses are cache-first and include `cacheState: "warming" | "ready" | "refreshing"` plus `indexedAt`. Cold-cache reads return immediately and schedule background sync rather than blocking on filesystem tree scans.
- File browser requests may include optional `offset` and `limit` for incremental directory loading. Desktop首屏默认先请求首批结构，后续滚动再追加更多条目。
- File browser requests may include optional `sort: { field, direction }`. `field` is `name`, `modifiedAt`, `sizeBytes`, `extension` or `metadata.<key>`; `direction` is `asc` or `desc`. An unknown field or direction is an error.
  - Sorting runs before `offset`/`limit`, so every page of one listing must send the same `sort`. Directories always come before files; ties fall back to the name; entries without a value stay last in both directions. Metadata values compare as numbers when they are numbers (also when stored as text), then as timestamps, then as text; empty text, empty lists and `null` count as no value.
  - Without `sort` the listing keeps its default order (directories, then files, by name). Names compare case-insensitively with runs of digits by value, so `2.jpg` comes before `10.jpg`. Directories paged by the source plugin (`filesystem.listDirectoryPage`) ignore `sort`.
  - The response echoes the order it used as `sort` (`null` for the default order), so a client can drop a page requested before the user changed the order.
- File browser responses include `totalEntries`, `loadedCount`, optional `nextOffset`, and `hasMore` so the UI can append later batches without losing current selection or tree state.
- 网易云歌单目录在请求携带 `offset/limit` 时优先走分页链路：源插件内部方法 `filesystem.listDirectoryPage` 返回 `{ entries, totalEntries, nextOffset? }`（一次装不下时少交几条，宿主从 `nextOffset` 接着取），仓库层继续输出既有 `FileBrowserSnapshot`。
- 网易云分页目录缓存保存在仓库 `metadata.db` 的 `netease_directory_cache` 与 `netease_directory_entries` 表中，TTL 固定为 24 小时。缓存命中直接返回，缓存缺失、过期或当前页缺口会回源当前页并写回缓存。
- 网易云分页回源与全量同步都会把 `songId`、`songName`、`artists`、`albumName`、`coverUrl`、`durationMs`、`playlistId`、`playlistName`、`playlistCategory`、`provider`、`accountId` 镜像到资产 metadata，并同步更新 `assets.source_payload_json`。用户字段如 `rating`、`comment`、`link`、`tagGroups` 保持原行为。
- `get_repository_tree(repoId)` returns only `FileTreeNode[]`-style directory structure for background tree sync and does not include directory entries.
- Local filesystem `get_repository_tree` responses also include `cacheState` and `indexedAt`, and the tree is sourced from the SQLite `directories` cache.
- `RepositoryTreeSnapshot.tree[].fileCount` reports each directory's direct child file count and excludes nested descendants.
- Runtime emits the host event `HostEvent::RepositoryStructureUpdated` with `{ repoId, reason, indexedAt }` after watcher-driven or cold-cache refresh completes so the desktop can silently refresh the active directory and tree.
- Folders and files named `.git` or `node_modules` (any letter case) are never listed: the bundled filesystem plugin leaves them out of scans, trees and folder pages, and the host ignores them in watcher events, changed-path syncs and folder counts. They stay on disk, and moving, copying, deleting or exporting a folder still takes them along. Creating or renaming something to one of these names is refused. Files indexed there by an older version leave the library at the next full sync.
- The file watcher drains pending filesystem events as one batch and reads only the repository registry to map them to repositories; it never opens repository databases. Changes inside `.momo` (database and WAL writes) and events on a repository root itself do not queue a structure refresh, so a refresh cannot trigger itself again.
- Trash browser entries include `metadata.deletedAt` and `metadata.originalPath` when they were moved by MomoBako.
- `deleteEntry` moves files or recursive directory deletes to `.momo/trash` by default. Use `mode: "permanentDelete"` only for deleting entries already shown from the trash view.
- `mutateTrash` supports `action: "restore" | "restoreAll" | "empty"` to restore a selected trash item, restore all tracked trash items, or clear `.momo/trash`. An entry goes back to the folder it was deleted from, at the last path recorded for that folder, also when it was renamed, moved or deleted since (`folderId` in `.momo/trash.json`); entries without `folderId` go to `originalPath`. `metadata.originalPath` in the trash listing is that same place. A folder whose old place has a folder again is merged into it and leaves the trash, also when it is empty.
- Eagle imports collect `isDeleted: true` assets and put them in the trash in the same operation: the file goes under `.momo/trash`, `.momo/trash.json` stores `originalPath`, `trashPath`, `deletedAt` and `kind`, and the asset row keeps its original repository path with `status: "deleted"`.
- Eagle Library source mounts may keep deleted assets in the source itself. The host merges its local trash model with source-managed trash entries so Eagle `isDeleted` items appear in the existing trash UI without copying business data into `.momo/trash`.
- `POST /repositories/{repoId}/files:importEagleLibrary`
  - Request includes `repoId`, optional `parentPath`, `libraryPath`, and `mode: "copy" | "move"`.
  - Runs as the long task `momobako.eagle.import`; the host's built-in importer (`src-backend/src/services/repository/eagle_import/`) reads the library and hands its files to the gather pipeline (see Gather API), so names, duplicates, origins and undo work as for every other entry. There is no separate importer plugin.
  - `mode: "move"` removes an Eagle item only after its files are in the library and their hashes were read back.
  - Response includes the refreshed file-browser snapshot plus `summary` and structured `warnings`; report data is delivered through the API payload.
- `POST /repositories/{repoId}/files:move`
  - Request body includes repository-relative `sourcePaths`, target `parentPath` and optional `expected` (see Acting on a list)
  - Moving into the original parent directory is rejected as a no-op.
  - Directories cannot be moved into themselves or any descendant directory.
- `POST /repositories/{repoId}/files:batchRename`
  - Request body: `{ items: [{ path, newName }], expected? }`. Files only; every file stays in its directory. Asset ids, metadata and hard-link membership follow the file.
  - The whole request is rejected, with nothing renamed, when a name is invalid, a path is listed twice or two items end up with the same path (ignoring case).
  - Items may take each other's names, including swaps and cycles. An existing file is never overwritten: that item fails and keeps its name.
  - Response: `{ repoId, renamed: [{ path, newPath }], failures: [{ path, error }], operationId? }`. Items that already have the name are in neither list. `operationId` names the recorded operation (see Operation Record API) and is absent when nothing was renamed.
- `RepositoryFiles::preview_organize({ repoId, paths, template, expected? })`
  - Works out where each file would go; changes nothing. Local folder repositories only.
  - `template` is a relative path such as `音乐/{artist}/{year} {album}/{trackNumber} {title}`: `/` separates folders, `{key}` is a metadata key (also `extension`, `name` for the current name without extension, and `key:year` / `key:month` for dates). The file extension is kept and not written in the template. A list value uses its first item; keys ending in `Number` are padded to two digits.
  - Values never change the folder structure: separators and characters Windows forbids become `_`, control characters become spaces, leading and trailing spaces and dots are dropped, reserved names get a `_`, and each name is cut to 240 bytes. A value with nothing left after that counts as missing. Existing folders are matched ignoring case.
  - Response: `{ repoId, items: [{ path, status, toPath?, missingFields, reason?, sizeBytes, modifiedAt }] }` in request order. `status` is `move`, `conflict` (`reason` says why: the target name is taken, two files end up in the same place, both ignoring case; a file is in the way of a folder; the folder is a link out of the repository; the file is gone or not indexed), `missing` (`missingFields` lists the keys; the file stays) or `unchanged`. A target held by a file that itself moves away is not a conflict.
- Long task `momobako.organize.run`: `{ repoId, template, items: [{ path, toPath, sizeBytes, modifiedAt }] }`
  - `items` are the `move` items the user confirmed. The host works the preview out again under the write lock and moves only files whose size, time and target are unchanged; the others are returned in `failures`.
  - The plan is one operation of kind `organize` (see Operation Record API), so it is saved before the first move and can also be undone with Ctrl+Z; `planId` is its `operationId`. Files that swap names go through a temporary name (`~momobako-organize-…`), which is a step of its own.
  - Asset ids, metadata, tags, playlists, progress, history and hard-link membership follow the file. A step that fails leaves its file in place and does not stop the rest.
  - Response: `{ repoId, planId, status, moved: [{ path, newPath }], failures: [{ path, error }] }`. Cancelling stops between two steps and leaves the plan `running`.
- Long task `momobako.organize.plan`: `{ repoId, planId, action: "continue" | "undo" }`, same response
  - `continue` finishes a `running` plan. `undo` moves the files of a `running` or `done` plan back in reverse order; a plan stopped while going back (`undoing`) keeps going back for either action. A file whose original place is taken, or that was moved or renamed since, stays and is reported; the plan then stays `done` and can be undone again. Only folders this plan created that are now empty are removed.
- `RepositoryFiles::list_organize_plans(repoId)` returns `[{ repoId, planId, template, status, total, moved, createdAt, updatedAt }]`, newest first; `status` is `running`, `done`, `undoing` or `undone`. The host calls it when it opens a repository; it also finishes every other operation an earlier run left half done.
- `POST /repositories/{repoId}/files:copy`
  - Request body includes repository-relative `sourcePaths`, optional `parentPath`, optional `expected` (see Acting on a list), and optional `mode`: `hardlinkPreferred` | `copy`
  - Local filesystem repositories use `hardlinkPreferred` by default. File copies try to create hard links first and fall back to ordinary copies if the platform, filesystem, volume boundary, network location, or permissions reject the link.
  - Directory copies create the destination directory tree and apply the same per-file hardlink-preferred behavior recursively.
  - Successful hard links create or reuse `hardlink_groups` by content hash and record `hardlink_members`; fallback copies are recorded with `linkState: "copiedFallback"`.
- `GET /repositories/{repoId}/hardlinks:candidates`
  - Returns pending same-hash candidates discovered by sync.
- `POST /repositories/{repoId}/hardlinks:confirm`
  - Request body includes `candidateId`
  - Confirms a pending candidate and joins both assets into the same hardlink group only when their stored content hashes and sizes still match.
- `GET /repositories/{repoId}/snapshot`
  - `RepositorySnapshot` returns repository summary, folder summaries, indexed asset summaries, metadata field registry, overview, optional `playlists`, optional `quickAccess`, and optional `tagGroups`.
  - `assets[].lastAccessedAt` records the latest successful open, preview, or playback access time for each asset and powers the desktop "最近使用" category.
  - The repository runtime persists at most the latest 50 non-null `lastAccessedAt` values per repository; older access timestamps are cleared during access recording.
  - `overview.trashCount` returns the current deleted-asset count for the dedicated trash view and sidebar badge.
  - `playlists` returns repository-scoped playlist summaries for sidebar and workspace entry points; full queue contents are loaded from the playlist API.
  - `quickAccess` entries expose `shortcutId`, `label`, `targetKind`, optional `targetPath`, and optional `targetId`, and can point to files, folders, or smart folders imported from Eagle.
  - `tagGroups` expose repository-level tag grouping metadata for the desktop tag editor; they do not replace per-asset searchable tags.
- `GET /repositories/{repoId}/playlists`
  - Returns `PlaylistSummary[]` ordered by `sortOrder`, then `updatedAt`.
- `GET /repositories/{repoId}/playlists:memberships`
  - Returns a lightweight `PlaylistMembershipIndex` as `assetId -> playlistIds[]` for sidebar and context-menu checked states.
  - Does not resolve playlist item status, thumbnails, or file metadata; use `GET /repositories/{repoId}/playlists/{playlistId}` for full queue contents.
- `POST /repositories/{repoId}/playlists`
  - Creates a playlist with `name` and `playerTypeId`.
- `PATCH /repositories/{repoId}/playlists/{playlistId}`
  - Updates playlist display name and, when compatible, `playerTypeId`.
- `DELETE /repositories/{repoId}/playlists/{playlistId}`
  - Deletes the playlist and all membership rows only; repository files and assets are untouched.
- `GET /repositories/{repoId}/playlists/{playlistId}`
  - Returns `PlaylistDetail` including resolved item status, current file path, and thumbnail.
- `POST /repositories/{repoId}/playlists/{playlistId}:items`
  - Appends asset IDs to the end of the playlist, deduplicated within the same playlist.
- `POST /repositories/{repoId}/playlists/{playlistId}:itemsByPaths`
  - Request body includes repository-relative `paths[]` and optional `expected` (see Acting on a list).
  - File paths resolve to a single indexed asset.
  - Directory paths recursively expand to all playable files under that directory using current repository indexes, then append them to the playlist with the same deduplication rules as `:items`.
  - Supports mixed file and directory paths in one request.
- `PATCH /repositories/{repoId}/playlists/{playlistId}:itemsOrder`
  - Replaces item sort order using ordered `itemIds`.
- `DELETE /repositories/{repoId}/playlists/{playlistId}/items/{playlistItemId}`
  - Removes one playlist item without affecting the underlying asset.
- `POST /repositories/{repoId}/playlists:membership`
  - Atomically sets one asset's compatible playlist membership using the checked `playlistIds`.
  - Incompatible playlists are ignored and reported by omission; existing compatible memberships not present in the request are removed.
- `GET /repositories/{repoId}/actions`
  - Lists imported repository actions ordered by `sortOrder` and name.
  - Each action includes `source`, `sourceActionId`, `status`, `enabled`, steps, raw source JSON summary, unsupported reason, and last run.
- `GET /repositories/{repoId}/actions/{actionId}`
  - Reads one action and its steps.
- `PATCH /repositories/{repoId}/actions/{actionId}:enabled`
  - Enables or disables an action. Unsupported actions cannot be enabled.
- `POST /repositories/{repoId}/actions/{actionId}:run`
  - Request must explicitly include `assetIds` or repository-relative `targetPaths`, the latter with optional `expected` (see Acting on a list); actions are never run during import.
  - Only ready, enabled actions with supported steps execute. Unsupported or disabled actions, missing targets, and invalid target paths are rejected before mutation.
  - Supported native steps currently update metadata and tag groups through the same revision path as manual metadata edits. Dangerous file operations remain disabled unless a core executor implements confirmation and audit for them.
- `POST /repositories/{repoId}/thumbnails:ensure`
  - Request body includes repository-relative `path`
  - Reuse an existing valid thumbnail cache entry or generate one for supported local image/video files
  - The desktop calls `ensure` while browsing for listed local files that have no thumbnail yet, one request at a time (thumbnail work runs behind the runtime write lock, so parallel requests would only queue there); entries in the trash are skipped; a virtual source entry is skipped unless its payload or metadata has a real http(s) cover URL (`coverUrl` or `playlistCoverUrl`), in which case the desktop calls `save`
  - Optional `action`: `ensure`, `refresh`, `save`, `clear`
  - `refresh` regenerates the cached thumbnail from the source file for types that have a generator (local images, video frames, and audio covers embedded in the file or lying beside it as `cover`, `folder`, `front`, `albumart`, `album`, `jacket`, `封面`, `ジャケット` or `<work id>_img_main`; when there is none, also in the folders above it as `contributes.libraryKind.coverFolder` allows, or in the one above a disc folder such as `CD1`) and replaces the cache file only after the new one is written. A type without a generator keeps its existing thumbnail, a failed regeneration keeps the old thumbnail and returns the error, and an entry with a custom thumbnail (file or folder) keeps reporting the custom one
  - `save` accepts local `sourcePath`, remote HTTP(S) `sourceUrl`, or `imageBytes` for custom file/folder thumbnails; `sourceUrl` is downloaded by the backend
  - 下载封面和收集走同一份（`gather/net.rs`），取写锁以前做，能取消：一张最多 10 MB，总共 60 秒；回答是网页的不要。本机和链路本地的地址不连，每一步跳转都重新核对。局域网里的地址看是谁给的：用户自己粘贴的和收集时粘贴的地址一样，直接取；元数据、来源和候选带来的，只有素材记着的网页（`originReferrer`）也在那个主机上、或者那个网页的地址写的就是内网 IP 时才取，没有记网页的不取
  - 是谁给的不写在请求里，插件提交的任务一律按带来的算。宿主分两个入口：`ensure_thumbnail` 是带来的，浏览时预取和「保存封面」「用作封面」走它；`save_pasted_cover` 是用户自己粘贴的。界面里能自己给地址的只有「导入 JSON」，粘贴过的地址按素材记到程序关闭为止；候选存进元数据以后看不出是谁写的，重开以后按带来的算
  - `save + sourceUrl` 也能预取来源封面，例如网易云歌曲条目的 `sourcePayload.coverUrl`。删掉的 Vue 宿主这样预取过（当前页优先，下一页在空闲时预热）。Nana 浏览队列在没有本地文件、或本地 `ensure` 交回空时，对这条真实的 http(s) 地址发 `save`，存成自定义缩略图；回收站、空白和不是 http(s) 的地址不预取
  - Image formats are recognized by content, and photos are turned upright by their EXIF orientation before generated or saved thumbnails are scaled
  - Thumbnail cache files live under repository `.momo/thumbnails/` and use sha256 hex filenames
  - File thumbnails also backfill derived metadata such as `thumbnailPalette`
  - Response fields: `repoId`, `path`, `assetId`, `kind`, `thumbnailPath`, `thumbnailCustom`, optional `metadata`
- `POST /repositories/{repoId}/files:preparePreviewSource`
  - Request body includes repository-relative `path`
  - Response returns `token` (a content key over repository, path, size and modification time), `mediaType`, `sizeBytes`, optional `modifiedAt` and `localPath`. The host reads the bytes in process; there is no preview URL.
  - `mediaType` follows the lowercase file extension. Images are `image/png` (png), `image/jpeg` (jpg, jpeg), `image/webp`, `image/gif`, `image/bmp`, `image/tiff` (tif, tiff), `image/avif`, `image/heic`, `image/heif` and `image/svg+xml` (svg); video, audio, PDF, Office, Markdown, plain text, JSON and 3D formats map to their own types; any other extension is `application/octet-stream`. The desktop first asks an image decoder plugin (`contributes.imageDecoder`) when one covers the extension; otherwise it decodes a preview as an image only when `mediaType` starts with `image/`.
  - A successful preview-source preparation updates `assets.last_accessed_at` without creating a revision entry.
- In process only: `RepositoryQueryService::resolve_file_path`
  - Takes the same `FileReadRequest` (`repoId`, repository-relative `path`) as `read_file` and runs the same checks (readable backend, normalized path inside the repository, existing regular file), but returns the absolute local path instead of the bytes.
  - Streaming playback opens the file itself with it, so a long recording is never read into memory. It is read-only and does not record access; the host records access after playback has opened.
- `POST /repositories/{repoId}/entries:preparePlayback`
  - Mutsuki protocol `momobako.playback.prepare`. A plugin may only submit it for a local repository or for a repository of its own Source (see 任务能用谁的资源库).
  - Request body includes repository-relative `path`.
  - Real local assets reuse the existing local preview preparation path and may return a direct `localPath`.
  - Virtual assets delegate to their repository Source through `contributes.source.media.preparePlaybackMethod`; the Source may return `localPath`, optional `tempFilePath`, optional `expiresAt`, lyrics, and media metadata without exposing provider credentials to the player.
  - 网易云 virtual playback is rejected until `localCache.status === "ready"`. When ready, the core passes `managedCacheRoot` to `momobako.netease.source`, and all managed playback files are written under `{cacheRoot}/.momo/cache/netease-playback`.
  - Response carries `localPath`, optional `tempFilePath`, `lyricPath` and `wordLyricPath` as the Source returned them; `sourceUrl` is only set when the Source itself returns a remote address. The host decodes local files only, so it plays `localPath` (or `tempFilePath`); a Source that returns only a remote `sourceUrl` cannot be played.
  - A successful playback-source preparation updates `assets.last_accessed_at` without creating a revision entry. A failed preparation (the Source reports an error) leaves it unchanged.
  - The task reports `EntryPlaybackProgressEvent` phases for resolving the entry, downloading or reusing the temporary audio, preparing the preview source, and readiness; `TaskService::run` returns these events with the result, so a player can start only after the temporary source is ready.
  - Playback and virtual-source preview flows should prefer this endpoint over `files:preparePreviewSource` when a file may not exist locally.
- `POST /repositories/{repoId}/files:recordAccess`
  - Service: `RepositoryInteractionService::record_entry_access`
  - Request body includes repository-relative `path`
  - Response returns `{ repoId, path, recordedAt }`
  - Used by direct open flows that hand control to the host OS so the desktop can keep the "最近使用" category in sync without refreshing the whole snapshot. The Nana host also calls it after it reads a local file's bytes directly for preview or playback, because `read_file` and `resolve_file_path` do not record access.
- `POST /repositories/{repoId}/files:clearRecentAccessHistory`
  - Service: `RepositoryInteractionService::clear_recent_access_history`
  - Request body includes `repoId`
  - Response returns `{ repoId, clearedCount }`
  - Clears every non-null `lastAccessedAt` in the current repository so the desktop "最近使用" view becomes empty immediately.
- `POST /repositories/{repoId}/playlists:download`
  - Mutsuki protocol `momobako.playlist.download`.
  - Request body includes:
    - `sourceRepositoryId`: the repository whose Source owns the entries and credentials. A plugin may only name a repository of its own.
    - `playlistId`
    - optional `playlistName`
    - `tracks[]`: `{ songId, optional songName, optional sourcePayload }`
    - `destination`: `{ kind, path?, repoId?, parentPath? }`
    - optional `managedCacheRoot` for source repositories whose MomoBako-managed local state lives in a selected cache directory
    - optional playlist-level `sourcePayload`
    - optional `level`
  - The task reports `DownloaderPlaylistProgressEvent` progress events, returned with the result by `TaskService::run`, with:
    - `phase`: `start` | `track` | `complete`
    - `playlistId`
    - optional `playlistName`
    - `total`
    - `completed`
    - `failed`
    - optional `currentSongId`
    - optional `currentSongName`
    - optional `error`
  - The runtime resolves `downloadEntryMethod` from that repository's Source manifest, injects repository configuration only into the native Source call, and returns a partial-success summary when some tracks fail instead of aborting the whole playlist export.

## Nana host state contracts

- Desktop hosts expose one core-owned `PlaybackSessionState` for playlist playback. It carries the
  repository and playlist identity, current item, lifecycle status, position, duration, volume,
  capability flags, and an optional user-facing error. The host plays the media itself and owns
  session transitions and disposal; plugins only declare the playlist types.
- Long-running operations project `DomainEvent` progress into `TaskProgressSnapshot` values with a
  stable task ID, protocol, phase, label, current/total values, percentage, and terminal status.
  Cancellation remains `cancelling` until the worker exits; late events are ignored after the
  terminal snapshot.
- `ApplicationSettings` is persisted by the host and validated before activation. The stable fields
  are `theme`, `thumbnailCacheLimitMb`, `defaultPlaylistPlayerTypeId`, `closeBehavior`,
  and `shortcuts`. `shortcuts` maps a command id (`src-nana/src/shell/commands/table.rs`) to its
  keys, written `Ctrl+Alt+Shift+Key`. It holds only the commands the user changed; an empty list
  means the command has no key. `Key` is the key itself, not the character it types: `Ctrl+Shift+1`,
  not `Ctrl+Shift+!`. Unknown ids and unreadable keys are kept and ignored; a list with no readable
  key falls back to the defaults. A key two commands claim goes to the first in table order, with a
  diagnostic log.
  Settings writes are atomic and a corrupt file falls back to defaults with a diagnostic log.
## Managed Cache Layout

- Local filesystem repositories and configured 网易云 repositories use the same root layout: `.momo/repository.json`, repository indexes/databases, `cache`, `thumbnails`, `logs`, `indexes`, and `trash`.
- For 网易云, MomoBako-managed local data must stay inside the selected cache root. Playback audio, lyrics, reusable playback cache, thumbnail cache, indexes, and download-to-repository staging files live below `{cacheRoot}/.momo/...`; staging files only stay there until the host has imported them (see `contributes.source.entryActions[]`).
- User-selected “download to local folder” targets remain explicit export destinations. Those exports are not treated as managed cache, and existing files there are never overwritten (see `contributes.source.entryActions[]`).
- Source and service plugin data directories remain available for non-secret runtime state. 网易云 create/re-login stores only a public session reference there; raw Cookie values stay in the OS credential store, while media cache remains repository-scoped.
## Desktop Runtime State

- Workspace startup progress is a desktop UI state, not a repository service endpoint
- Startup progress fields: `status`, `stepLabel`, `currentStep`, `totalSteps`, `percent`, `error`
- Sync progress fields reserved for phased UI feedback: `phase`, `label`, `current`, `total`, `percent`

## Asset API

- `GET /repositories/{repoId}/assets/{assetId}`
  - Read asset summary, metadata and revision history
  - `canUndo` / `canRedo` tell whether `:undo` / `:redo` would find a snapshot right now. Clients enable their controls from these two fields and do not infer them from `revisions`.
  - File browser and asset detail payloads may include `tags`, `aliasPaths`, `hardlinkGroupId`, `hardlinkState`, and `folderMetadata`.
  - Asset/file browser/playlists may also include virtual-entry fields:
    - `isVirtual`
    - `providerId`
    - `providerItemId`
    - `sourcePayload`
    - `localAbsolutePath`
  - `assetKind` is the asset's primary kind, such as `image`, `audio` or `anime`. It is present on file browser entries, smart folder results, search hits and asset details; it is null for folders and for files no enabled kind claims.
    - It is computed on every read from the enabled `library-kind` plugins and never stored, so enabling a plugin or editing metadata takes effect on the next read without a migration.
    - Order: metadata `libraryKind` when it names an enabled kind; then the matching rule with the most filled-in `fields`; then a rule that only lists `extensions`; ties go to the earlier plugin. Users change an asset's kind by writing metadata `libraryKind`, and clear it by writing null.
    - A plugin may write `libraryKind` for files that belong to a work but are not its media, such as the cover and booklet in an ASMR work folder. They then count as that kind and join the work's group; the user can still restate the kind of a single file.
    - A rule must not rely only on `fields` that another bundled kind also declares for the same extensions; `episodeNumber` alone, for example, does not make a video an anime.
    - Assets of different kinds are listed together. The kind is an attribute to filter by, not a separate section of the repository.
  - `thumbnailSize` on file browser entries and smart folder results is the thumbnail picture's `[width, height]`, or null when unknown. Clients use it to lay out tiles before decoding. It is null when metadata already has `width` and `height`.
  - Asset summaries carry `addedToLibraryAt`, the time the asset was collected, or null.
  - `assetGroup` is the group of assets the file belongs to, such as an album or a season, or null. It has `{ key, label, title, subtitle, count, position, unit, noun, missing }` and appears on file browser entries, smart folder results and search hits.
    - Every member stays a normal asset with its own path, metadata and history. The host folds members with the same `key` into one tile in grid layouts; selecting the tile selects its members, so moving, tagging and undo work on the files.
    - Declared by `contributes.libraryKind.group`: `{ label, by[], title, subtitle?, memberTitle?, memberNote[]?, order[], unit?, noun? }`, all but `label`, `unit` and `noun` naming metadata fields. Assets of that kind belong together when all `by` fields are equal after trimming and ignoring case; an asset without the first `by` field is in no group. The bundled `video` kind puts `seasonNumber` first, so films stay single and episodes group by season.
    - Users can also put any files together by hand. That group is metadata `manualGroup`, `{ id, title }`, and wins over the declared one: assets of any kind and in any directory with the same `id` belong together, `label` is `组`, members follow path order, and `unit` is null. An asset has at most one group. Write it only through `group` of `assets:batchMetadata`; candidates and plugins that write candidate fields cannot touch it.
    - Scope is the list being read: the direct files of a directory, a smart folder's results, or a search's results. `count` and `position` cover the whole scope even when the page or `limit` returns fewer entries. A group with a single member is not reported.
    - `unit` is the counting word of a numbered group, such as `集`. A kind whose members are numbered in more than one way declares one word per `order` field instead (manga: `order: ["volumeNumber", "chapterNumber"]`, `unit: ["卷", "话"]`): each member is numbered by the last of those fields it has a value for, and the group's `unit` is the word all members share, or null with an empty `missing` when they differ. Declaring it says that the first `order` field numbers the members without gaps; `missing` then lists the whole numbers absent between the smallest and the largest one, at most 100. Unlike `count` and `position` it covers the whole repository (deleted assets excluded), so narrowing the list or splitting a season over two directories does not report the other members as missing. It is empty when `unit` is not declared or any member has no whole number there.
    - `position` starts at 1 and follows `order` (numbers compare as numbers, including `3/12`; other text compares in natural order, so `2.mp3` comes before `10.mp3`; missing values last), then path. `title` falls back to the first `by` value. `key` is opaque and stable while the kind and `by` values stay the same.
    - `RepositoryQueryService::list_group_members({ repoId, assetId })` returns `{ group, members[] }` for the whole repository, or null when the asset is in no group. Members are in `position` order: `{ assetId, path, extension, isVirtual, sizeBytes, title, note, modifiedAt, number, unit, durationMs, thumbnailPath, progress }`. `title` is the `memberTitle` field, else the file name without extension; `number` is the whole number of the `order` field the member is numbered by when `unit` is declared, else null, and `unit` is the counting word of that number, null without one; `note` lists the `memberNote` fields that have a value as `[field, value]`, in the declared order; `noun` is the word cards and headings count members with, such as `个版本`, and defaults to `unit`; `thumbnailPath` is the absolute path of the picture the file list would show for it, or null. Desktop lists them under the preview, as pictures when the file is a video; when the group has audio or video, lyrics, covers and documents in it are left out of the list, shuffle and add-to-playlist.
  - Virtual entries are indexed, searchable, and playlist-compatible even when there is no real source file under the repository root.
  - `aliasPaths` lists additional repository-relative locations for Eagle multi-folder aliases; every alias remains a normal asset row and may be linked by hardlink or fallback copy.
  - `folderMetadata` currently carries `protected` and optional `passwordTip` as migration hints only; MomoBako does not store Eagle plaintext passwords and does not block folder access.
- `canUndo` / `canRedo` on asset detail say whether the next operation Ctrl+Z / Ctrl+Y would take back or redo in this window touched this asset. There is no undo per asset; see Operation Record API.
- `POST /repositories/{repoId}/assets/{assetId}:restore`
  - Request body: `{ revisionId }`, one of the asset's `revisions` (the latest 30, newest first).
  - Sets the metadata to that revision's `after` snapshot and records a `metadata.restored` revision. It is a normal edit, recorded as an operation: it can be undone.
  - A revision of another asset is rejected.

## Operation Record API

Everything that changes files or metadata is recorded as one operation before it runs: move, rename, delete to trash, restore, create, import, copy, metadata edits, organize and confirmed plugin actions. The code is `src-backend/src/services/repository/operation/`; new entry points register through `Operation` (usage in the module comment of `operation.rs`).

- `operations`: `operation_id`, `repo_id`, `sequence`, `kind`, `summary` (the sentence shown to the user), `note`, `detail` (the template of an organize plan), `actor` (`ui`, `extension`, `app:<name>` or `watch`), `session_id` (one run of the program, only for `ui`), `state` (`running`, `done`, `undoing`, `undone`), `undone_sequence`, `created_at`, `updated_at`.
- `operation_items`: `operation_id`, `position`, `what` (`file`, `folder`, `emptyFolder`, `metadata`, `record`), `target` (the asset id, empty when there is none), `state`, `before_json`, `after_json`, `error`, `contents_json`. `before` and `after` are a place: `{ path: { path, stamp? } }` in the repository, `{ trash: { path, stamp?, folderId? } }` in the trash (`folderId` is the folder it was deleted from, absent at the top level), or `{ revision: { id } }` for metadata. Metadata values are not copied; `revisions` stays the source. `stamp` is the size and modification time, checked before the file is moved again. `contents_json` belongs to a folder that was imported, copied or put back from the trash: what was inside when it was done, `{ relativePath: [size, modifiedAt] | null }`, null for a folder; `.DS_Store`, `Thumbs.db` and `desktop.ini` are left out. When an undo splits that folder, it and the items made from it hold its position instead, so `total` still counts them as one.
- An operation that achieved nothing leaves no record.

Running and recovery:

- Items are written and flushed first. A file item is then recorded as `moving`, done on disk, and recorded as `done` in the same transaction that changes the asset path. Moves fail when the target exists, so nothing is overwritten. Imports write to a temporary name first; an item is done when its final name exists.
- An operation that ends, normally or with an error, checks on disk which announced files were written: those are done and can be undone, the rest is skipped. A move that could be neither recorded nor put back keeps the operation `running` or `undoing`, so the next recovery records it.
- After a crash an item is judged by what is on disk: still at the old place (not moved), at the new place (moved but not recorded), or at neither. An operation stopped going forward is finished, one stopped while undoing is undone. An `organize` operation keeps its state and waits for the user. Sync settles half-moved items before it scans, so a moved file is never taken for a deleted and a new one. A step that cannot be settled is logged and stays as it is until the next recovery; sync and other operations go on.
- One process at a time changes a repository: it holds a system lock on `operations.lock` next to `metadata.db`, and whoever holds it does the recovery. Others wait three seconds, then get an error. A crashed process releases it.

Undo and redo:

- Long task `momobako.operation.apply`: `{ repoId, action: "undo" | "redo", operationId? }`, cancellable between items, with live progress `{ phase, label, current, total, percent }`.
  - Without `operationId`: `undo` takes the latest operation the user made in this window and has not undone yet; `redo` takes the one undone last. Operations of the extension and other programs, of another window or an earlier run are never picked. A new operation in the window drops whatever could still be redone.
  - With `operationId`: that operation, whoever made it, even when later ones exist.
  - Response: `{ repoId, operation, changed, moved[{ path, newPath }], assetIds[], filesChanged, recordKinds[], failures[{ path, error }] }`. `recordKinds` are the kinds of the records that changed (see `record` below), so a client rereads only what shows them. For a record `path` in `failures` is the asset or folder it belongs to, or the name of a collection or tag. `operation` is null when there was nothing to undo or redo.
- Only what the operation did and nobody changed since goes back. A file is checked before it is moved: it must still be where the operation left it, and one that was imported, copied or put back from the trash must have the same size and time. One that was moved, changed or removed, or whose old place is taken, stays and is listed in `failures`, and the operation stays `done`.
- Metadata goes back to the values before the operation, only for the fields it changed. When one of those fields was edited since, that asset is left alone and reported. This writes a new `revision.undo` or `revision.redo` revision and never touches older ones.
- Undoing an import, copy or create moves the files to the trash. Undoing a delete restores from the trash; an entry deleted from there for good cannot come back. Emptying the trash is not an operation and is still confirmed first. A place in the trash is never used twice, and the asset record must still be deleted (at any path), so a later file of the same name is never taken for the first one. What comes back goes to the folder it was deleted from, found by `folderId`, at the last path recorded for that folder. When the folder itself was deleted too, it is made again there, so both come back to the same place. When a folder is renamed or moved, the records of what was deleted from it move along; records that went to the trash with an earlier folder of the same name stay, so that folder finds them again.
- A redo that achieved nothing, because it was cancelled first or every item failed, can be tried again, unless everything it needs has left the trash.
- Undoing an import, copy or restore of a folder takes the whole folder when nothing inside changed. Otherwise the item is split into the files that were in it: unchanged ones go to the trash, changed ones and files added later stay and are reported, and the folders go when they are empty. A folder that only holds the system files named above counts as empty; they are removed with it.
- Not recorded: deleting from remote sources (they have their own trash), cover changes, playlists, progress, and smart folder definitions edited by hand, including what an Eagle import brings along. Collections, tags and folder notes are recorded.
- `RepositoryFiles::peek_operation(repoId, action)` returns the operation an `undo` or `redo` without `operationId` would take, or null. The desktop asks it first, so a metadata undo does not interrupt playback.
- `RepositoryFiles::list_operations(repoId)` returns the latest 300, newest first, without the undone ones: `[{ repoId, operationId, kind, actor, own, summary, note?, state, canUndo, total, samples[{ path, isFolder, thumbnailPath? }], createdAt }]`. `own` marks what Ctrl+Z covers; `samples` has at most three entries.
- Operations older than 90 days, or beyond the latest 2,000, are removed. Unfinished ones and organize plans that can still go back are kept.

## Collections And Order API

A collection is a named set of assets that never touches files. An asset is in one folder on disk and in any number of collections; collections nest. The service is `RepositoryCollections` (`src-backend/src/app/repository/collections.rs`).

- `collections` in the library database: `collection_id`, `repo_id`, `parent_id`, `name`, `icon`, `color`, `note`, `manual_order`, `sort_order`, `created_at`, `updated_at`. Deleting one deletes the ones inside it and their placements, never an asset. A collection cannot be moved into itself or below itself. Sibling names may repeat.
- `placements`: `repo_id`, `container_kind` (`collection` or `folder`), `container_id` (a collection id, or a folder id, empty for the top level), `asset_id`, `rank`, `added_at`. For a collection a row is membership and order. For a folder it is only order: membership stays what is on disk, and a row whose asset is no longer in that folder is ignored and dropped when the folder is arranged next. `rank` is text that sorts bytewise and always leaves room for one in between, so moving one asset writes one row.
- An asset in the trash keeps its rows and comes back with them; they go when it is deleted for good. Assets follow their id through moves and renames.
- `list_collections(repoId)` returns `[{ collectionId, parentId?, name, icon?, color?, note?, manualOrder, sortOrder, count, samples[] }]`, ordered as shown. `samples` has the thumbnails of up to three members. How many folders the members come from is counted by the client from the rows of the list. `count` is its own assets outside the trash, without those of the collections inside.
- `save_collection({ repoId, collectionId?, parentId?, name?, icon?, color?, note?, position? })` creates (no `collectionId`) or changes the given fields and returns the collection. An empty text clears `icon`, `color` and `note`, and as `parentId` it means the outermost level. `position` is the index among its siblings, from 0; a new or moved collection without it goes last. `delete_collection(repoId, collectionId)`.
- `set_collection_members({ repoId, collectionId, add[], remove[] })` with asset ids. Adding what is there already changes nothing. New members go to the end. Returns `{ added, removed }`, the number that really changed.
- `asset_collections({ repoId, assetIds[] })` returns `[{ collectionId, count }]`: how many of these assets are in each collection.
- `arrange({ repoId, container: { kind, id }, move[], before?, sort, seed? })` puts `move` in front of `before`, or last without it, and turns `manualOrder` on. The `id` of a `folder` is its path, empty for the top level, since clients do not know folder ids; the host records the folder id. `sort` (with `seed` for a random one) is what the user was looking at. When it is not `manual`, the whole container first gets ranks in that order, also when some have ranks from before, so the drag keeps what the user saw, also when a filter hides part of it. When it is `manual`, only assets without a rank get one, at the end. An ordering of more than the moved assets is one `placementOrder` item. A card that stands for a group moves all its members, next to each other in their order. In a folder only what is directly in it is ordered.
- `set_manual_order({ repoId, container, on, sort?, seed? })` is what choosing the sort does, and gives missing ranks in the order of `sort`, after the ones that have one. Ranks stay when it is turned off, so turning it on again brings the order back.
- `list_entries` takes `collectionId` in the query, in place of a directory, and combines it with conditions as usual. The sort field `manual` orders by rank within that collection or directory; assets without a rank come last, oldest first. It is refused where there is no container. A smart folder cannot name a collection. A change of members or order changes the `revision` of all lists. `load_entries` takes the same `collectionId`: a file inside a folder that counts as one asset is listed on its own when it was put in the collection.
- Creating, changing and deleting collections, members and order are operations (see `record` below) and can be undone.

### Folder notes and icons

- `folder_info`: `repo_id`, `folder_id` (empty for the top level), `note`, `icon`, `color`, `manual_order`, and `source_note`, `source_icon`, `source_color` as given by the source of a mounted library. Sync replaces only the `source_*` columns; a value set by the user covers the one from the source field by field, an empty text covers it with nothing, null shows it.
- `set_folder_info({ repoId, path, note?, icon?, color? })`. Setting the same value as the source stores nothing, so it follows the source again. It returns the result after covering. `list_folder_info(repoId)` returns `{ [path]: { note?, icon?, color?, manualOrder } }` for all folders that have any of them, with the top level under the empty path; clients look folders up there for the tree, the tiles and the header. It follows the folder id. `icon` and `color` are keys of a fixed list, unknown ones are shown as the default.

### Records in an operation

Besides files and metadata an operation item can be `what: "record"`: something in the library database that is not an asset. `before` and `after` are `{ record: { value } }` with only the fields the operation changed, null when the row did not exist; a row that was made or deleted has all of its fields. `smartFolder` holds only the condition, not the order or the limit.

| `target` | Row |
| --- | --- |
| `collection/<collectionId>` | a collection |
| `placement/<containerKind>/<containerId>/<assetId>` | membership and place of one asset |
| `placementOrder/<containerKind>/<containerId>` | all ranks given by a first ordering |
| `folderInfo/<folderId>` | notes and icon, an empty id is the top level |
| `tagInfo/<normalized>`, `tagGroup/<groupId>`, `tagGroupMember/<groupId>/<normalized>` | tags |
| `smartFolder/<id>`, `folderTags/<folderId>`, `action/<actionId>` | conditions, folder tags, action steps |
| `playlistItem/<playlistId>/<playlistItemId>`, `shortcut/<shortcutId>`, `progress/<assetId>`, `cover/<assetId>` | what a duplicate hands over |
| `watchTags/<ruleId>` | tags of a watch rule on this computer |

- Undo compares and writes back only the changed fields, never `updated_at` or an order that another action owns. A field that somebody changed since makes the item fail and be reported, like a file that changed. In a `placementOrder` an asset that has left since is skipped, the others go back. Items written in one step never cover the same row twice.
- All record items of one step are written together with the rows they describe in one transaction. After a crash an item that is still `pending` is judged by the value in the row.
- What a mounted library keeps in its source (`tagGroup`, `tagGroupMember`, `smartFolder`, `action`, and the tags of an asset while a tag is changed) is recorded as `moving` before the source is written and becomes `done` in the transaction that follows. After a crash such an item is carried through again, which does nothing where it is already done. When the source cannot be written then, the item stays `moving` for the next recovery, and undo treats it as done. A run of record items is undone and redone together, and the source state is written once at its end; when that fails none of them counts.
- Items are undone in reverse. Rows that depend on another one are recorded so that the one they need comes back first.
- `watchTags` lives in `repositories.db`, another file, so it is written like a file on disk: the item is recorded as `moving`, the rule is changed, then the item is `done`. A rule that is not on this computer is skipped, which is not a failure.
- Undoing a change of tags takes back which tags were added and removed instead of comparing the whole field, so tags added later stay and do not block it. This goes for assets, `folderTags` and `watchTags`; of a `smartFolder` and an `action` only the cells that changed are compared. Of a rename or merge an old name only comes back where the new one still is, and a redo only adds the new name where an old one still is.
- When tags were merged or renamed since, undo first looks for the recorded name and then for its present one, and what comes back gets its present name; pointers that are older than the operation do not count. When the change can no longer be seen under the present names (`a` was renamed to `b`, then `b` to `c`, and the first is undone), or a tag would go back into a group under a name it no longer has, the item fails with 「后来又改了名，先撤那一次」 and the operation stays `done`, so it can be undone again after the later one.

## Tag API

The tags of an asset stay in its metadata (`tagGroups`). `tag_info` holds only what belongs to the tag itself: `repo_id`, `normalized`, `name`, `color`, `merged_into`. Groups stay in `tag_groups`; their colors are in `tag_group_colors` (`repo_id`, `group_id`, `color`), because sync rewrites the groups of a mounted library. The service is `RepositoryTags` (`src-backend/src/app/repository/tags.rs`).

- `list_tags(repoId)` returns `{ groups[{ groupId, name, color?, tags[] }], tags[{ name, count, groupId?, color? }], unfinished[{ changeId, operationId, from[], into, failures[{ assetId, path, error }] }] }`. `count` is assets outside the trash. A tag without its own color shows that of its group. A tag that no asset has is listed while it is in a group.
- `describe_tag(repoId, name)` returns `{ name, count, trashedCount, samples[], smartFolders[], folders[], watchRules[], actions[], oldNames[] }`: everything that names it.
- `resolve_tag(repoId, name)` returns `{ name, mergedInto? }`, for a name the user typed.
- `preview_tag_change({ repoId, from[], into? })` returns the counts `describe_tag` gives for all of `from`, plus `overlap` (assets that have both) and `result` (assets that will have `into`), both without the trash. Without `into` it is a deletion.
- Long task `momobako.tag.change`: `{ repoId, from[], into?, changeId? }`, cancellable between assets, with progress. It renames (`into` is new), merges (`into` exists) or deletes (no `into`) as one operation. Response: `{ repoId, operationId?, changeId?, changed, failures[{ assetId, path, error }] }`.
  - First every asset is changed, including those in the trash. Only when all of them are done, one transaction changes the conditions of smart folders, tag groups, folder tags and steps of repository actions and makes the old names point at `into`; then the watch rules of this computer follow. So nothing drops out of a smart folder half way.
  - Assets are changed in batches that each take the write lock for a fraction of a second. An asset that gets an old name from elsewhere meanwhile is changed as well, up to five times; then it is listed in `failures`.
  - A change that is cancelled, crashes or has assets that failed is kept in `tag_changes` (`change_id`, `repo_id`, `operation_id`, `from_json`, `into_name`, `failures_json`, `updated_at`) and listed in `unfinished`. Running it again with its `changeId` goes on in the same operation, so one undo takes all of it back. A change that is running right now is in the list as well. Another change of one of these names, `save_tag` and `keep_tag` included, is refused until then. Undoing it before it is finished drops the rest, and it cannot be redone.
  - In conditions `is` gets the new name. `contains` compares a piece of text that may be part of other tags as well, so when it is exactly an old name it keeps it and gets the new one next to it. A tag keeps its group: when `into` is in one already the old names leave theirs, otherwise it takes the place of the first of them. The original of an Eagle action in `raw` is changed along with the step.
  - `into` is dropped from `from`. When the names differ only in case, only the way it is written changes and there is no pointer.
  - Deleting leaves conditions as they are, so a smart folder shows nothing for that tag instead of suddenly everything; `preview_tag_change` lists them. Folder tags, watch rules and action steps lose the name, an action step whose tags are all gone is taken out of the action and of its `raw`, and an action without steps left is turned off (`enabled`); undo brings the steps back and turns it on again. A step that was empty before still clears the tags. There is no pointer, and names that pointed at the tag lose theirs.
  - A pointer is always one step: before anything is renamed to a name, the pointer of that name is removed, and names that pointed at the old one now point at the new one.
  - Old names are replaced in everything a program writes: collecting, sync, imports, the extension and other programs, adopted candidates, repository actions, and restoring a revision from before the merge. They are not replaced in what the user types in the desktop: the client asks `resolve_tag` and lets the user choose; `keep_tag({ repoId, name })` removes the pointer.
  - Undo removes the pointer first, then restores the rest.
  - In a mounted library each asset is written back to the source first and changed here only when that worked. Groups, conditions and actions are written back too, and a failure there, or at a watch rule, also leaves the change unfinished, as a failure with an empty `assetId`. Undoing writes the old name back. Colors and pointers stay in MomoBako. A group made in MomoBako is written back like the ones from Eagle. Group ids that start with `tag-group-` are kept as they are when the source is read, so a group stays the same one after it was written back. The tags a source reports are stored in the metadata as well as in the index.
- `save_tag({ repoId, name, color?, groupId? })`, `save_tag_group({ repoId, groupId?, name?, color?, position? })`, `delete_tag_group(repoId, groupId)`; tags of a deleted group stay. A field that is absent stays as it is, an empty text removes the color or takes the tag out of its group. `save_tag_group` without `groupId` creates one and needs a `name`, which no other group may have; `position` counts from 0. These and `keep_tag` answer `{ operationId?, groupId? }`, without `operationId` when nothing changed, and can be undone.

## Duplicates API

The service is `RepositoryDuplicates` (`src-backend/src/app/repository/duplicates.rs`).

- `list_same(repoId)` returns `{ groups[{ key, sizeBytes, kept, copies[{ <picture>, sameFile, addedAt?, rating?, collections[] }] }], freeable, similarCount? }`. A group is assets outside the trash with the same content hash and size. `<picture>` is `assetId`, `path`, `filename`, `sizeBytes`, `extension`, `width?`, `height?`, `tags[]`, `thumbnailPath?`. `kept` is the copy collected first, then the shortest path. `sameFile` means the copy is another name of the same file on disk (a hard link), which frees nothing. Empty files are left out, and so are the paths a mounted Eagle library shows for one item in several folders.
- Long task `momobako.duplicates.merge`: `{ repoId, groups[{ keep, drop[] , similar? }] }`, cancellable between groups, one operation. Every file is read again first and a group whose files are no longer identical is refused; for `similar` groups the files only have to be unchanged since they were listed.
  - `keep` gets the tags of the others, their rating, comment and link where it has none, further links as `sources`, their places in collections, playlists, shortcuts and hand-made groups, a cover the user chose, and the progress that was opened last. Where `keep` is in the same collection or playlist already, the earlier place stays and the other row goes. The others go to the trash.
  - A copy with `sameFile` leaves its place as a collection named like its folder, with the parents above it, holding `keep`.
  - Undo brings everything back. Space is freed when the trash is emptied.
- `keep_all({ repoId, assetIds[], kind: "same" | "similar" })` remembers every pair of these assets in `duplicate_dismissed` (`repo_id`, `kind`, `asset_a`, `asset_b`, `content_key`), as an operation. A group is hidden while all its pairs are remembered; one that comes later shows the whole group again. A pair is forgotten when the content of one of them changes.
- `list_similar({ repoId, closeness: "very" | "somewhat" })` returns `{ groups[{ key, members[<picture>], facts }], pending, total }`. `facts` says only what was read: `{ samePixels, sameRatio, sameFormat, secondsApart? }`. Every member of a group is close enough to its first one, the largest picture; closeness is never passed on from one to the next. `pending` counts pictures not looked at yet. Pictures that are identical files are not repeated here.
- Pictures are compared by a perceptual hash the host computes in the background from the thumbnail, only for assets whose thumbnail is their own picture, not a cover. Results are in `analysis`: `repo_id`, `asset_id`, `analyzer_id` (`momobako.picture-hash`), `model_version`, `kind`, `payload`, `content_key`. This is derived data: `content_key` tells whether it still fits the file, it can be dropped and rebuilt, and it is not part of the history.

## Metadata API

- `POST /repositories/{repoId}/assets:batchMetadata`
  - Request body: `{ assetIds[], rating?, addTags[], removeTags[], patches[{ assetId, metadata }]?, group?, link?, source? }`. At least one change is required; `rating` is 0–5.
  - `link` changes the address an asset came from: `{ replace: { from, to } }` replaces a part in every address that has it, `{ set: { address, addMissing? } }` writes one address, `"clear"` removes it; `addMissing` lets `set` also write to assets without one. The addresses are `link`, `sourceUrl`, `originReferrer` and `moreSourceUrls`; `set` writes only those of the first two that are there, and `link` when there is none. `RepositoryQueryService::preview_link_change({ repoId, assetIds[], link })` returns `{ changed, unchanged, refused, samples[{ assetId, before?, after?, more, error? }] }` with at most 50 samples and writes nothing. `more` is how many other addresses of that asset change besides the one shown. `from` is read by how it is written: starting with `http://` or `https://` it is the start of the address and has to end at a path boundary (`/`, `?`, `#`, `&` or the end); when it looks like a domain, with or without port and path, it is the whole host name (`a.test` leaves `data.test` and `www.a.test` alone, a port that is not given stays); anything else is plain text, replaced as it is. What stays of the address behind a start or a host is joined to `to` with exactly one `/` when neither side brings a `/`, `?`, `#` or `&` or both bring a `/`, so `https://old.test/` → `https://new.test` never runs the path into the host. Scheme and host ignore case. An address given in `set` that is not http(s) refuses the batch; an asset whose replaced address would not be one is left alone and listed in `failures`.
  - `patches` writes different fields to different assets in one batch, independent of `assetIds`. Only fields a candidate may write are accepted and values must not be empty; `providerCandidates` is also accepted as an array (possibly empty), so candidates that are used up leave in the same revision and come back on undo; one refused field rejects the whole batch before anything is written. The desktop app uses it to write a grouping field to every member of a group.
  - `group` is `{ id?, title? }` and changes hand-made groups. `title` alone puts `assetIds` (at least two) into a new group. `id` with `title` renames that group, and `id` alone takes it apart; both act on every member in the repository, on top of `assetIds`, and fail when the group has no members. `{}` takes `assetIds` out of the group they are in. When a change leaves a group with a single member, that member leaves too, in the same batch. A blank `title` is refused.
  - Tags are merged with the asset's current tags inside the write transaction (case-insensitive, legacy tag groups are flattened), so no `expectedVersion` is needed. A tag in both lists is kept. Merged names in `addTags` are written as they are when `source` is absent or `desktop.batch` (the user typed them) and replaced by the present name for every other `source`.
  - Every asset is its own transaction and revision: one failure does not roll back the others. The batch is one operation and is undone as a whole.
  - Response: `{ repoId, updated[{ assetId, revisionId }], unchangedAssetIds[], failures[{ assetId, error }], operationId? }`. Assets that already match write no revision.
- `POST /repositories/{repoId}/assets:collectCandidates`
  - Request body: `{ assetIds[] }`. Response: same as `assets:batchMetadata`, without `operationId`: stored candidates are suggestions, not something the user changed, so they are not recorded as an operation.
  - Asks every enabled parser plugin that declares `contributes.parser.action` and lists the file's extension to read the local file, and stores the results in each asset's `providerCandidates`. Nothing else is written. A new candidate replaces the stored one with the same `source`; a candidate whose writable fields all equal the asset's current values is not stored.
  - Files no parser recognises, or with nothing new, are in `unchangedAssetIds`. Assets without a local file and files a parser cannot read are in `failures`. A parser that cannot be called at all fails only the files it was asked to read. When a whole batch gets no answer, its files are asked again one by one so only the file that broke the parser fails; after three failures in a row the rest are not tried. A `process` plugin that crashed or timed out is started again for the next file, waiting out the restart backoff first; once the host has given up restarting it (six failures in ten minutes), the rest fail.
  - Parsing runs before the write lock is taken.
- `POST /repositories/{repoId}/assets:lookupMetadata`
  - Mutsuki protocol `momobako.metadata.lookup` (background lane), submitted with `TaskService::run::<MetadataLookup>`.
  - Request body: `{ pluginId, assetIds[], refresh? }`. `pluginId` names an online provider (`contributes.provider`, see Plugin API). `refresh: true` skips cached answers but still stores the new one.
  - Response: `{ repoId, pluginId, items[{ assetId, outcome, revisionId?, error? }], cancelled }`. `outcome` is one of:
    - `found`: candidates were stored in the asset's `providerCandidates`, in the parser candidate format, with `source` set to the provider's label by the host. `revisionId` is absent when nothing had to change.
    - `notFound`: the service answered and has no match.
    - `missingFields`: the asset lacks a field listed in `requiredFields`, or has none of the query fields. Nothing was sent.
    - `unsupported`: the file does not belong to the provider's library kinds. Nothing was sent.
    - `networkFailed`: the service could not be reached.
    - `throttled`: the service kept refusing (HTTP 429 or 503) after the retries.
    - `failed`: the plugin gave no usable answer, or the result could not be stored; `error` says why.
  - The host sends only the values of `queryFields` and `matchFields`. It never sends a path, a filename or a library name. A title recorded as the file name (`momobako.filename`, see [Metadata API](#who-filled-a-field-and-rereading-changed-files)) counts as missing, also after the file was renamed. So does any title that equals the full filename or path or ends with the extension of the file, whoever wrote it.
  - Files are asked one at a time, no faster than `requestsPerSecond` for the plugin across all running lookups. Reading and asking hold no write lock; each result is stored under the lock as soon as it arrives, one revision per asset with source `provider.candidates`.
  - `found` and `notFound` answers are cached for 30 days in `<pluginDataDir>/lookup-cache/`, keyed by a hash of plugin, action and field values. Expired files are ignored and deleted when the next lookup starts. Other outcomes are never cached.
  - On `throttled` the host waits (the service's `Retry-After`, 30 seconds when absent, at most 120) and asks again, at most three times. If that does not help, this file and the ones after it are `throttled` and the lookup ends. After three files in a row that end in `networkFailed` or `failed`, the rest get the same outcome without being asked.
  - Progress is published while the task runs, as `phase` (`lookup`, or `waiting` during a throttle wait), `label` (a sentence to show), `current`, `total` and `percent` (absent for a single file).
  - Cancelling stops before the next file or during a wait. A request already sent is allowed to finish and its result is kept. A cancelled lookup returns its normal response with `cancelled: true`; files that were not asked are not listed.

- `PATCH /repositories/{repoId}/assets/{assetId}/metadata`
  - Request body includes `expectedVersion`
  - Generic file metadata keys include `rating`, `addedToLibraryAt`, `fileCreatedAt`, `fileModifiedAt`, `comment`, `link`, `width`, `height`, `originalSizeBytes`, `thumbnailPalette`, and `tagGroups`
  - Eagle imports preserve original source and timing fields in generic metadata: `url` becomes `link`, `annotation` becomes `comment`, import/create/modified timestamps become `addedToLibraryAt`, `fileCreatedAt`, and `fileModifiedAt`, and dimensions/size become `width`, `height`, and `originalSizeBytes`
  - Reads remain backward compatible with legacy `note`; when `comment` is empty, desktop clients and repository migration may fall back to `note`.
  - When `metadata.tagGroups` is supplied, the backend also synchronizes the flattened values into the searchable `tags` table.
  - Assets that belong to the same Eagle alias group propagate metadata updates together so duplicate paths stay behaviorally aligned.
  - Outcomes: `success`, `conflict`, `merged`

## Conditions

Search, smart folders, groups, facets and scope lists all take the same condition tree and evaluate it with the same code.

- `EntryQuery` is `{ version: 2, where?, sort?: [{ field, direction }], limit? }`. Without `where` everything matches. `sort` is compared in order; ties fall back to the path. `limit` cuts after sorting; missing or 0 means no limit.
- A condition is one of `{ all: [...] }`, `{ any: [...] }`, `{ none: [...] }` or `{ field, op, value }`, nested freely. An empty `all`, `any` or `none` is no condition.
- Fields. Names starting with `asset.`, `media.` or `progress.` are reserved and listed here; `tags` is the tags; every other name is a metadata key. A date key may end in `:year` or `:month`.
  - `asset.text` (name, path, tags, repository name and all metadata as one lower-case text), `asset.name`, `asset.path`, `asset.extension`, `asset.status`, `asset.kind`, `asset.sizeBytes`, `asset.addedAt`, `asset.modifiedAt`, `asset.folder`
  - `media.color`, `media.shape` (`landscape`, `portrait`, `square`, `panorama`), `media.ratio` (width divided by height)
  - `progress.status`, `progress.percent`, `progress.lastOpenedAt`
- Operators
  - `is`: the whole value (one item of a list) equals one of the given values, ignoring case. `contains`: the text contains one of them.
  - `gt`, `gte`, `lt`, `lte`, `between` (`[from, to]`, both ends included): numbers or dates. A date without a time is that whole day in the time zone of this computer, so in UTC+8 `2026-03-05` starts at `2026-03-04T16:00:00Z`; a stored value that is also only a date is compared by its date, whatever the time zone. `withinDays`: the last N days.
  - `empty`, `present`: take no value. `asset.folder empty` is what lies directly in the repository; a file that stands for a folder lies where that folder does.
  - `within`: `asset.folder` only, the folder and everything below it, case-sensitive. An empty path is the whole repository.
  - `near`: `media.color` only. `#RRGGBB` matches an RGB distance up to 48 to any color in `color`, `palette` or `thumbnailPalette`; a hue name (`红色 橙色 黄色 绿色 青色 蓝色 紫色 粉色 黑色 白色 灰色`, their one-character forms or the English names) matches colors of that hue family.
- Several values in one leaf are alternatives. To require all of them write several leaves in `all`.
- A leaf the host cannot read (unknown reserved field, operator that does not fit the field, value of the wrong kind) is *unknown*, not false: `none` of unknown is unknown as well, and only assets that certainly match are returned. It is kept as written and returned in `unread`, so the user sees that the condition had no effect instead of getting a longer list.
- A missing number or date does not match a comparison, so `none: [{ field: "width", op: "lte", value: 640 }]` keeps files without a width.
- The folder being looked at is the innermost `asset.folder within` in the outermost `all`. Inside a folder that is shown as one asset the files are listed one by one; seen from above they are not.
- The fields that hold width and height come from the kind: `contributes.libraryKind.dimensions: [width, height]`, default `["width", "height"]`.
- Repositories up to schema 5 stored flat filters. They are converted once when the repository is upgraded (schema 6); the old text stays in `smart_folders.filter_json`. Sources that still return `filter` are converted when read. The converted query lists the same files, except where the old rule ignored what was written:
  - shapes also look at width and height, not only at the metadata text;
  - numbers stored as text can be compared;
  - a date without a time counts as that whole day, where it used to have no effect;
  - a date that cannot be read used to be ignored and is now an unread condition;
  - a folder that has both `sort` and `limit` may keep other files: names now sort by the numbers in them, files without the sorted field come last, and ties are broken by path;
  - below a parent whose old filter cannot be read a child keeps inheriting, so it lists nothing instead of more than before.

## Search API

- `POST /search`
  - Request shape: `{ repoId?, query: EntryQuery, offset?, limit?, seed? }`. `offset` and `limit` cut a window out of the results of all repositories put one after another; `query.limit` still applies to each repository. Without `repoId` every repository is searched. A query without conditions, sort and limit returns nothing. A `random` sort answers with the `seed` it used (null for any other sort); send it back with the next `offset`, so that the windows of one search neither repeat nor skip entries.
  - Response: `{ unread: string[], total, kind?, results }`. `total` counts all results, not only the window, and `kind` is their kind when they all share one. Sorting and `limit` apply to each repository.
  - `sort.field` accepts `name`, `path`, `extension`, `sizeBytes`, `modifiedAt`, `asset.addedAt`, `rating`, `random`, or `metadata.<key>` such as `metadata.width`. File lists accept the same fields.
  - Search results may include the same virtual-entry fields used by file browser and playlists:
    - `isVirtual`
    - `providerId`
    - `providerItemId`
    - `sourcePayload`
    - `localAbsolutePath`
  - Each result has `thumbnailPath`: the custom thumbnail if one is set, else the generated one, else null. Desktop result rows show it as the cover.

### Who filled a field, and rereading changed files

- Every stored metadata field records who filled it (`metadata.filled_by`): the id of the parser plugin whose default it was, the id of the source plugin whose value is mirrored, `momobako.host` for what the host reads off the picture itself (`color`, `palette`, `thumbnailPalette`), `momobako.filename` for the file name it seeds as `title`, or the Eagle importer for the facts it copies about the file (`width`, `height`, `originalSizeBytes`, `color`, `palette`). Empty means the user filled it or nobody knows. The host never overwrites an empty one on its own, with one exception: the fields a source mirrors onto its online items (`metadataMirrorKeys`) follow the source at every sync whoever filled them; the app offers no way to edit the metadata of an online item. The column is internal: no response carries it.
- Everything the user decides clears it: edits, batch edits, adopted candidates, plugin actions, metadata sent along by the browser extension. Saving exactly the stored value is not an edit and keeps it. The generic values seeded on import (empty `comment`, `rating` 0 and so on), launch counts and the origin of an extracted archive carry none either.
- A parser's `title` replaces the current one only while that is recorded as `momobako.filename`, never by comparing text: a user who types the file name as the title, or clears it, keeps that. When changed content no longer has a title of its own, the file name is seeded again the same way. The name of an Eagle item is always the user's, also when it equals the file name, and replaces a title a parser filled during the same import. Only an Eagle item without a name gets its file name as a seeded title, which does not replace what a parser read. When the library already has the file, only its empty fields are filled: the facts about the file are recorded as the Eagle importer's, the rest as the user's, and such a seeded title is not used. A `rating` of 0 means not rated and counts as empty, so the Eagle rating is filled in; a rating the user set back to 0 cannot be told apart and is filled as well. Importing the same library again therefore completes what an earlier version left out without storing any file twice.
- `revisions.filled_by_json` keeps `{ before, after }` maps from field to who filled it, so undo, redo and restoring a revision bring a value back together with it. Such a value may belong to older content, so it is checked again at the next sync; one whose filler is the same and whose value did not change is not. A revision from before the column existed has no record: values that do not change keep their filler, the others count as the user's. Moving or renaming, also outside the app, keeps the asset and with it all of this; a copied file is a new asset and is read from scratch.
- When a sync finds a different size or modification time and the content hash really differs, the fields with a recorded filler are read again; a file that was only touched is not. Default providers get such a file with `reread`, the fields they filled themselves, taken out of `metadata`; what the user and other plugins filled stays in `metadata`. In the transaction that updates the asset, a field the provider returned gets the new value, a field it no longer returns disappears, and fields without a filler stay. A file the provider has read but does not know, or finds broken, counts as read with no fields. Nothing is removed before there is an answer: when the provider reports the file in `unreadPaths`, or the whole call fails (timeout, crash), the old value stays, marked `metadata.stale`, and that provider is asked again at every sync until it answers. A read that breaks off halfway, for example because a network drive went away, is reported in `unreadPaths` as well; only content that was read and makes no sense counts as broken. A file may be in both `defaultsByPath` and `unreadPaths`: it was read only in part, usually because a file beside it broke off. What came back is stored, what is missing keeps its old value, and everything that provider filled stays marked `metadata.stale`, so it reads the whole file again at the next sync. A provider from before `unreadPaths` existed that leaves a file out gives no reason; the old values stay and it is not asked again until the content changes. When the provider is no longer there, its fields go once another provider has read fields from the changed content; while the content is unchanged they stay. When the host cannot decode the picture any more, `color` and `palette` stay.
- A generated thumbnail of changed content is dropped and drawn again when the file is next shown; a custom one stays. A thumbnail is drawn before the write lock is taken, so its file size and modification time are compared again before it is stored: one drawn from older content is thrown away and drawn again, at most three times per request.
- When a reread changes anything it raises the asset version and writes one revision (`metadata.reread`, source `sync`), like any other write. When the latest revision of the asset is a reread as well, that one is extended instead of adding another. It is not an operation: undo does not see it, and undoing an older edit of a field that was reread since reports that field as changed.
- An edit sent with an older version gets `conflict` and the current detail, also when only a reread raised the version. The desktop app merges the two and saves again on its own; it asks the user only when both sides changed the same field to different values.
- Repositories upgraded from before the column existed record no filler for what they already hold, so it counts as the user's. The one exception is a `title` that provably was never touched: still at version 1, equal to the current file name, and changed by no revision (undoing and restoring reset the version, but leave a revision). It becomes `momobako.filename`, so a file no parser has read yet can still get its title; any other title stays as it is, even if it looks like a file name.

## Browse By Metadata API

- These calls power the library-kind views and the search filter chips. A field is a metadata key or the built-in `extension` or `tags`; a date field may add `:year` or `:month` (`shotAt:month` groups as `2026-10`). List values count once for each item, and values that differ only in case are one value.
- `scope` is `{ repoId, where }` with a condition tree (see Conditions). Folders and trashed files are never listed.
- `RepositoryQueryService::load_facets({ scope, fields, limit? })`
  - Returns `{ repoId, total, facets }`; each facet is `{ key, values: [{ value, count }], distinct, missing }`. A facet is counted without its own `is` conditions in the outermost `all`, so another value can still be chosen; conditions nested deeper always count. `extension` and `asset.extension` are the same field.
- `RepositoryQueryService::load_field_profile({ scope, field, limit? })`
  - Describes one field for the condition editor. `field` is written as in a condition, so the reserved fields work too. Leave the condition being edited out of `scope`, or only its own values are seen.
  - Returns `{ repoId, field, total, values: [{ value, count }], distinct, missing, spread? }`. `values` are what `is`, `near` (hue families) and `within` (every ancestor folder) compare with, most common first; reserved number and date fields have none. `spread` is `{ bounds, counts, oneByOne, min, max }` for numbers: `counts[i]` files lie between `bounds[i]` and `bounds[i + 1]`. With `oneByOne` each step holds the single whole number `bounds[i]`. The steps are equal, or equal ratios when the largest is at least 50 times the smallest, or one per whole number when there are few. A metadata field gets a spread when at least 90% of its values are numbers. Unknown reserved fields are an error.
- `RepositoryQueryService::load_groups({ scope, groupBy, title?, subtitle?, sort?, offset?, limit? })`
  - The first `groupBy` field makes the groups; files without it are counted in `missing`. The other fields only keep same-named groups apart (two albums called 精选 by different album artists). `title` names each group after the most common value of another field, so groups can be made by a stable id; without a value the first `groupBy` field is used.
  - Returns `{ repoId, groups, totalGroups, total, missing }`; each group is `{ groupId, label, count, totalDurationMs, fields, extensions, coverPath, coverThumbnailPath }`. `extensions` are the distinct lower-case extensions in the group; the desktop app offers to play a group when it can play one of them. `fields` holds the most common value of each `subtitle` field and how many distinct values it has. `sort.field` is `name`, `count` or one of `subtitle`.
- `RepositoryQueryService::browse_scope({ scope, group?, sort?, offset?, limit? })`
  - Returns the files as a file browser snapshot. `group` is `{ groupBy, groupId }`; a null `groupId` lists the files counted in `missing`. `sort` is a list and is compared in order.
- `RepositoryQueryService::summarize_groups({ repoId, groups?, assetIds?, folder? })`
  - `assetIds` adds files chosen one by one, with `folder` from the list they were chosen in. Either part may be missing; a file chosen both ways counts once.
  - How much the chosen groups hold together. `groups` is `{ where, groupBy, title?, groupIds, sort? }`, the same value a take request carries: `where` and `groupBy` are those the cards were loaded with, so the members are exactly the files a card counts (the filter of the view applies, the trash does not count).
  - Returns `{ files, bytes, shapes: [{ extension, folder, width, height, files, bytes }] }`. A file in several chosen groups counts once. An asset that stands for a whole folder counts every file in that folder (`folder: true`). `shapes` merges files with the same extension and size in pixels and is only meant for estimating an export; no paths are returned.
  - Members are found through the search index by the values in the group ids, then checked one by one against `where` and the whole id. Metadata, progress and sort values are read for those candidates only. Which folders count as one asset is worked out from every file that states `folderLevels`, and while the index is still being built more files are read than needed; the answer is the same.

## Progress API

- Playback and reading progress is one row per asset in `asset_progress`: `status` (`inProgress` or `finished`), `percent`, `positionMs`, `durationMs`, `positionLabel`, `lastOpenedAt`. Writing it creates no revision and does not change the asset version.
- `RepositoryQueryService::record_progress({ repoId, assetId, percent, positionMs?, durationMs?, positionLabel?, finished? })` returns the stored progress; 95% and above counts as finished.
- `RepositoryQueryService::mark_progress({ repoId, assetIds, action })`: `finished` marks the files as done, `restart` clears their progress so they start over. After `restart` neither lists nor detail show the older progress: the metadata values themselves stay for one version, but `listeningProgress`, `lastListenedAt`, `trackPositionMs` and a `listeningStatus` of `listening` or `listened` are left out when metadata is read, until new progress is recorded. A status the user chose (see below) comes back after `restart`.
- `RepositoryQueryService::list_continue_entries(repoId)` returns `[{ entry, progress }]` for unfinished files, last opened first, at most 200. `list_continue_entries_limited({ repoId, limit? })` takes the limit; missing or 0 means 200. Files whose chosen status (see below) is still in effect are left out.
- `listeningStatus` is derived from progress only while it is empty, `listening`, `listened` or `unlistened`. Any other value, such as `postponed`, was chosen by the user, and the later of the two wins: choosing it after the last playback shows it and takes the file out of the continue list; `record_progress` or marking the file finished after that shows the progress again. Playback recorded before the upgrade always counts as earlier than the chosen status.
- Once a file has a progress row, `listening`, `listened` or `unlistened` written through the metadata API is stored but not shown. Use `mark_progress` to change that status.
- Asset detail carries `progress`, and its metadata entries for the older keys show the current progress. File entries, search, facets and sorting see it as the read-only metadata keys `progressStatus`, `progressPercent` and `lastOpenedAt`; files that still carry any of the older keys `listeningStatus`, `listeningProgress` or `lastListenedAt` see those overlaid as well, and a stored `trackPositionMs` follows `positionMs`. Reading only some of the fields gives the same values as reading all of them.
- Repository schema 5 adds `asset_progress`. Schema 6 replaces `organize_plans` and `organize_steps` with `operations` and `operation_items`; saved plans are converted and can still be undone. It also adds `metadata.filled_by`, `metadata.stale` and `revisions.filled_by_json` (see above). Schema 7 only adds tables: `collections`, `placements`, `folder_info`, `tag_info`, `tag_group_colors`, `tag_changes`, `duplicate_dismissed` and `analysis`. Opening an older repository first saves the whole database as `.momo/backups/metadata-v<version>.db`, then upgrades it in one transaction, copying `listeningStatus` and its companions into `asset_progress`; the metadata values stay. A position without a percentage is copied too, and 95% and above is copied as finished. A database that has files but no recorded version counts as version 0 and is backed up the same way. If the upgrade fails the old database is left as it was and opening the repository reports the error; the host never rebuilds the database in that case.
- The host rebuilds `.momo/metadata.db` from the backend only when it is missing or SQLite reports it as corrupt or not a database. The damaged file is kept next to it as `metadata.damaged-<time>.db`, together with its `-wal` and `-shm` files; if it cannot be renamed, opening the repository fails. Only one thread rebuilds a repository at a time and the others wait for it; opening an intact database does not wait for other opens. Any other error, such as a full disk or missing permission, is returned as is and leaves the file alone.

## Smart Folder API

- Smart folders are repository-scoped virtual filter templates stored under `.momo/metadata.db`; they never create or mutate real directories.
- `GET /repositories/{repoId}/smart-folders`
  - Returns nested `SmartFolderTreeNode[]` ordered by parent and `sortOrder`.
- `POST /repositories/{repoId}/smart-folders`
  - Creates a smart folder with `name`, optional `parentId`, `query` (an `EntryQuery`) and `inherits` (default true).
- `PATCH /repositories/{repoId}/smart-folders/{smartFolderId}`
  - Updates name, parent, `query` and `inherits`.
- `DELETE /repositories/{repoId}/smart-folders/{smartFolderId}`
  - Deletes the selected template and child templates only; repository files are untouched.
- `RepositoryInteractionService::list_smart_folder(repoId, smartFolderId, seed?)`
  - Returns file-list entries for the selected smart folder.
  - Response: `{ repoId, smartFolder, query, unread, list }`, `list` as in Result Lists; `query` is the whole condition including the parents.
  - With `inherits` a file must match the parent, which may inherit in turn, and then the folder's own conditions; `sort` and `limit` come from the nearest folder that sets them.
  - `detachedByUpgrade` marks a folder that inherited under the old rules in a way the tree cannot express (the parent's formats were widened, or the child's match mode covered the parent). It was converted to its full condition with `inherits: false`, so it lists what it listed before. Saving the folder clears the mark.
  - A smart folder saved in a mounted Eagle library is written back with its id, `parentId`, `query`, `inherits` and `detachedByUpgrade`, and read back unchanged. Eagle's own smart folders that MomoBako cannot read stay in the files as they are.
  - Smart folders from a Source may come in any order. One whose parent is missing moves to the top level and, if it inherited, gets an unread condition in place of the parent's.
  - Eagle smart folders are converted rule by rule: rule groups, `match` and `boolean` become `all`, `any` and `none`. A folder with a rule that cannot be converted is skipped and listed in the import report with the rule.
- `RepositoryInteractionService::list_entries(repoId, query, seed?)`
  - Runs a query that is not saved. Response: `{ repoId, query, unread, list }`. Desktop uses it to show a filtered library in the file grid.

## Result Lists

A result may hold a hundred thousand files, so listing and reading are two calls: the list gives ids in order plus what the layout needs, and entries are read by id for the part on screen.

- `RepositoryInteractionService::list_entries` and `list_smart_folder` return the `list`.
- `list` is `{ revision, progressRevision?, seed?, folder, total, kinds, groups, rows }`
  - `rows` are all matches, already sorted and cut to `limit`; the index in `rows` is the position. The order is decided once per call, so paging never reshuffles.
  - `seed` is what a `random` sort shuffled with. Send it back when the same query is listed again because something changed, and the files keep their order; leave it out when the user opens the list anew.
  - A row is `{ assetId, path, kind?, aspect?, pictured, sizeBytes, collectedAt, progress?, online?, workFolder?, group? }`
    - `kind` is an index into `kinds`, `group` is `{ index, position }` with an index into `groups`.
    - `aspect` is width divided by height of the original; without that, of the thumbnail. Thumbnails are measured for the first 1000 rows that need it and for 40 ms at most, the rest have no `aspect` until their entry is read (`thumbnailSize`).
    - `pictured` says whether there is a thumbnail. `collectedAt` is `addedToLibraryAt`, or the modified time when that is missing or unreadable. `progress` is the percentage once the file has been opened. `online` marks entries without a local file. `workFolder` is the path of the folder the file stands for.
  - `groups` are the groups (see `assetGroup`) with at least two members in the result, by first appearance, as `{ key, label, title, subtitle?, count, unit?, noun?, missing }`. `count` is the number of members in the result before `limit`; `title` and `subtitle` come from the member listed first; `missing` is counted over the whole repository.
  - `folder` is the folder being looked at (see Conditions), empty for the whole repository.
- `RepositoryInteractionService::load_entries({ repoId, folder, assetIds })` returns `{ repoId, folder, revision, progressRevision, entries }`: whole file-list entries in the order asked for. Pass the `folder` of the list, it decides whether a file stands for its folder; it comes back unchanged, so a late reply for another list can be told apart. Ids that are gone, in the trash or hidden inside a whole folder are left out, so match entries by `assetId`, not by position. `assetGroup` is empty here because it depends on the result; it is in the list. Ask for what is on screen plus some margin, a few hundred at most.
- **Snapshot.** A list is identified by its query and `revision`. `revision` is an opaque text that changes whenever a path, size, time, tag or metadata value of any file changes, a file comes or goes, or the kind declarations change. The host keeps no snapshot: the list is the snapshot and stays with the caller, so nothing expires.
  - Playback and reading progress is written every few seconds, so it does not count as such a change. It has its own `progressRevision`, which a list carries only when its conditions or sort use progress (`progress.*`, `progressPercent`, `lastOpenedAt`, `listeningStatus` and the like). Without it in the list, progress cannot change membership or order. Full-text conditions do not count as using progress.
  - Neither covers thumbnails, hard links or access times.
  - Both are null while the search index is behind, which means unknown, not changed.
- **When the repository changes while paging**
  - Entries are always read as they are now, so their content is never stale; a file that no longer matches keeps its place until the list is read again.
  - A missing id means the file is gone. Drop the row and its selection; do not wait for the next list.
  - A `revision` that differs from the list's means order and membership may have changed. Read the list again in the background once, with its `seed`, keep the scroll position by the first visible id and the selection by id. The same goes for a list without a `revision` once a page brings one, because the list may be older than what the index has caught up with. A page without a `revision` says nothing.
  - While revisions are null the caller relies on the change notifications of the host (sync, edits, file operations) and lists again after one, as it does for a directory.
  - A `progressRevision` that differs matters only to a list that has one. Never list again for it while something from the repository is playing or being previewed: a file whose progress is moving would jump away under the user. List again once after that ends.
- **Acting on a list.** A path in a list may meanwhile belong to another file. Requests that change or take files therefore accept what the list said, and the host compares before it touches anything.
  - `expected: [{ path, assetId }]` on copy, move, rename, `files:batchRename`, `preview_organize`, actions `:run`, playlists `:itemsByPaths` and the `batch` form of the delete task; `assetId` on each item of a take request. Leave out what has no asset, such as a directory. For an entry that stands for a folder, `path` is `workFolder` and `assetId` that of its lead file.
  - When any path no longer belongs to its asset, the whole request is rejected with nothing changed, and the error names the first five such paths and how many there are. Two calls report it per file instead: `preview_organize` as `conflict`, a take in `failed`, and the others go on.
  - A path without an expectation is not compared, which is right for a path the user typed or a file just listed from its directory. Reading, thumbnails, access records and progress change no file and are not compared.
- **What is done on the list alone, without reading entries**
  - Selecting all is the ids of `rows`, kept as "all except these" when the result is large; ranges, folding groups, jumping to a file, previous and next, and the play order all work on `rows`. Totals of a selection are sums of `sizeBytes`, counts by kind come from `kind`. Sizes in pixels, needed to estimate an export, come from `summarize_groups` with `assetIds`. Actions take ids or paths, both are in the row; an entry that stands for a folder acts on `workFolder`.
  - Exporting online entries needs what to download from the source, which is part of the entry (`providerId`, `sourcePayload`). Read the selected entries in batches first, then send the take request with a `download` for each.
  - Reading ahead: previous and next read the neighbours by id, a play queue reads each entry shortly before it plays.
- The list answers from the search index (`asset_rows`, derived data). Files the index is not certain about, changed since it was built, or standing for a folder are read and judged one by one. Without a usable index every file is, with the same result.

## Eagle Import Notes

- An Eagle item in several folders is imported as one asset: the first folder it is in becomes its folder on disk, every other one a collection of the same name and nesting, with the item in it. No link or copy is made. The id of such a collection is derived from the library and the Eagle folder id, so importing again adds to it instead of making another one. Libraries imported before this keep their hard links and copies (`asset_alias_groups` / `asset_alias_members`); the duplicates page can merge them.
- Notes, icons and colors of Eagle folders become those of the folder and of the collection.
- Eagle `quickAccess` is imported into repository shortcuts, and Eagle `tagsGroups` becomes repository-level tag groups.
- Eagle `actions.json` is imported into repository actions and steps. Recognized metadata/tag steps become MomoBako native steps; unknown or dangerous steps are preserved as `unsupported`, keep their raw payload, and disable the containing action by default.
- Eagle folder passwords are explicitly out of scope. MomoBako does not read, store, hash, export, or enforce Eagle plaintext `password`; it only stores `protected=true` and optional `passwordTip` for display as migration hints.

## Eagle Source Notes

- `momobako.source.eagle-library` mounts an Eagle `.library` directory as a source repository. The Eagle directory remains the business source of truth; host-managed repository state lives under the repository service data directory.
- Mounted Eagle assets keep source-native sidecars. File operations, asset metadata saves, undo/redo, and repository-level object edits call back into the source plugin so Eagle JSON stays in sync with the host read model.
- Eagle multi-folder membership is exposed as multiple logical file paths that share the same `sharedAssetId`. The host rebuilds alias relations from that shared asset id during sync.
- Mounted Eagle repository state comes from `metadata.json`, `tags.json`, `saved-filters.json`, `actions.json`, and `images/*.info/metadata.json`.

## System Log API

- 宿主维护统一日志总线，内存保留最近 500 条记录，同时把标准化日志落盘到 `<serviceRoot>/logs/system.current.jsonl`。
- 当前日志文件超过 `8 MiB` 时会轮转为 `system.1.jsonl` 到 `system.5.jsonl`；`clear_system_logs` 会同时清空内存缓存与全部归档文件。
- 磁盘文件固定使用 JSONL，不写 ANSI 颜色码；彩色级别、高亮来源和上下文展开都由宿主的日志页负责渲染。
- 下面三个操作是 `SystemService` 的同名方法。
- `list_system_logs`
  - Request shape: `{ query }`
  - `query` 支持 `limit`, `before`, `levels`, `sourceKinds`, `pluginId`, `repoId`, `query`
  - 默认首屏读取最近 200 条
- `write_system_log`
  - Request shape: `SystemLogWriteRequest`
  - 宿主补齐 `id`, `timestamp`, `source` 与 `location` 缺省字段
- `clear_system_logs`
  - 清空 JSONL 文件、轮转归档和内存环形缓冲
- 宿主事件 `HostEvent::LogRecorded`
  - Payload: `SystemLogRecord`
  - 新日志写入后立即经 `HostEventSink` 送给宿主，日志页实时追加
- 标准日志字段：
  - `level`: `debug | info | warn | error`
  - `source.kind`: `host | backend-plugin | helper`. Records written before the Vue host and the frontend plugins were removed may also carry `frontend-host` or `frontend-plugin`; the log page still labels and filters them.
  - `record`: `id, timestamp, level, category, action, message, source, location, context`

## Plugin API

- `GET /plugins`
  - List runtime-discovered plugin manifests and capabilities
  - Runtime discovery scans bundled packages under `<serviceRoot>/plugins/builtin` and user packages under `<serviceRoot>/plugins/user`; root-level packages remain a legacy compatibility input. Only bundled packages may use `momobako.` or `builtin.` ids; any other package or folder that does is listed as unreadable. When several plugins claim one legacy id, a bundled plugin gets it; without one, nobody does. Installing never replaces another package: a package whose `legacyPluginIds` names an installed user plugin is refused with a message that says to delete that plugin first.
  - Manifest fields include host-owned `packageFormatVersion`, `packageHash`, `provenance`, `trustLevel`, `deployment`, `targetTriple`, and the existing `pluginId`, `legacyPluginIds`, `name`, `version`, `type`, `kind`, `category`, `description`, `capabilities`, `enabled`, `sdk`, `entry`, `source`, `runtime`, `permissions`, `requires`, `optional`, `contributes`, `compat`, `status`, `dependencyStatus`, `disableReason`, `degraded`, and `degradationReason`.
  - Plugins only come in backend forms. `sdk` is always `backend`, and `runtime` is one of:
    - `native-dylib`: a Mutsuki ABI v2 library loaded in-process (bundled plugins only), package `deployment: "abi"`, entry `entry.backend.library`.
    - `process`: a Mutsuki runner started as an isolated process, package `deployment: "process"`, entry `entry.backend.executable`.
    - `manifest-only`: declarations only (taxonomy, contributions, settings); nothing executes, package `deployment: "manifest"`, `entry` is `{}`.
  - Plugins may ship UI as `.vue` templates without scripts (`contributes.ui`, below). Everything else, including players and any slot without a plugin template, is drawn by the host from the declarations. Plugins never ship executable UI code. A manifest with another form, including the removed frontend modules (`sdk: "frontend"`, `runtime: "vue-module"`, `entry.frontend`), is rejected when the package is read; the package is listed as a plugin that failed to load and never runs.
  - `category` is one of `source`, `library-kind`, `parser`, `preview`, or `service`; legacy manifests without `category` are inferred from `kind`.
  - `source` plugins are attachable repository IO backends. Existing `filesystem`, `webdav`, and `cloud` kinds remain accepted as source plugins for compatibility.
  - `momobako.source.eagle-library` is a source plugin with `type.layer="source"`, `kind="eagle-library"`, `sdk="backend"`, `runtime="native-dylib"`, `capabilities=["browse","read","write","sync"]`, and `contributes.source.operations=["list","read","write","move","delete","sync"]`. It does not declare `localRootPath`, so repository creation must select it explicitly.
- `contributes.source.metadataMirrorKeys[]` lets a source plugin declare which `sourcePayload` keys the host should mirror into system metadata during sync and virtual-entry cache hydration. The host applies the list generically and keeps overwrite rules identical to other metadata writes.
- `contributes.source.authentication` declares a host-rendered source authentication flow. QR providers name their create, poll, status, and clear methods plus repository provisioning rules; the plugin settings section creates or updates the repository after authentication without exposing backend credentials to the UI.
- `contributes.source.media` declares source-owned playback preparation, lyrics, download, and cache methods. Provider-specific network protocols and credentials stay inside the source plugin, while previews and players consume normalized playback-source responses.
- `contributes.source.entryActions[]` declares fixed `download-entry`, `download-directory`, `refresh-playback`, `clear-cache`, or `playlist-from-directory` operations for matching provider entries. The host owns destination selection, progress, import, and sync; declarations cannot execute scripts or arbitrary host commands.
  - Host payloads carry `songId` / `playlistId` from the entry's `sourcePayload` or metadata; when both lack them, only the entry's own identifier falls back to its `providerItemId` (a file's `songId`, a directory's `playlistId`). Downloads also carry `playlistName`, `level`, `managedCacheRoot`, the public `sourcePayload`, and `destination` (`{ kind: "localFolder", path }` or `{ kind: "repository", repoId, path }`).
  - For `download-directory` the host does not list the directory and sends no `tracks`: the source plugin resolves the playlist's current tracks from `playlistId` (it still accepts `tracks`, which the removed Vue host sent with the files it had listed). Results report downloaded files in `paths` / `completed[].paths` and per-entry failures in `failed[]` (`{ songId?, songName?, error }`); the call itself still succeeds when some entries fail. Failed entries carry `songName` from the payload's `tracks`, the playlist detail or the song detail whenever one of them has it. When the entries themselves cannot be resolved (no `tracks` / `trackIds` and the playlist detail cannot be read), or the login has expired, the call fails with the reason (network, timeout, expired login, missing playlist, rate limit, rejected request) instead of returning an empty batch.
  - Downloads never overwrite a file at a `localFolder` destination. A file whose name already exists there is kept as it is and not written again (an existing audio file is not even downloaded). The kept files are reported as absolute paths in `skippedEntries`, next to `paths` on a single-entry result and per entry in `completed[].skippedEntries` for directory downloads; the key is omitted when nothing was kept. `paths` lists only the files this call wrote, and an entry whose files were all kept still counts as completed. Within one directory download, entries whose file names collide (ignoring case) get a ` [songId]` suffix like the virtual directory names, so a download never skips its own files. Hosts tell kept files the same way as files the target library already had (`duplicates` of the Gather API).
  - Downloads to another repository are staged, then imported by the host. The host owns the staging directory and its cleanup: for each download it creates a fresh, empty directory and sends it as `destination.stagingPath` (`{ kind: "repository", repoId, path, stagingPath }`; below `{managedCacheRoot}/.momo/cache/download-staging/{targetRepoId}/` when the source has a managed cache root, otherwise below `{serviceRoot}/download-staging/{targetRepoId}/`). The source plugin writes everything for this download inside `stagingPath` (never overwriting, like a local folder) and reports the files in `paths` / `completed[].paths`. Once the import into the target repository has finished, including files it skipped as already existing, the host deletes exactly the reported files that lie inside `stagingPath`, then the folders under it that became empty and `stagingPath` itself; it never deletes anything outside `stagingPath`, and leaves alone files there it was not told about. When the import fails the staged files are kept and the host logs their location so they can be recovered. Without `stagingPath` (older hosts) the plugin stages below its own legacy directory and replaces what it staged there before; nothing cleans that directory.
  - `contributes.ui` declares templates the host loads at runtime: `{ version: 1, items: [{ id, slot, kinds?, capabilityId?, entry, aspect?, label?, order?, toolPageId?, state?, grid? }] }`. The template language, data and limits are in [the plugin UI contract](./plugin-ui-proposal.md).
    - `slot` is `tile`, `inspector`, `view`, `preview`, `settings` or `tool`. Hosts load all of them.
    - `tile`, `inspector`, `view` and `preview` require `kinds`; `settings` and `tool` must not have them. `tile` and `preview` require `capabilityId`; `tool` requires `toolPageId`. `aspect` (`width:height`, 5:9 to 12:5) is for `tile` only. An `inspector` shows `label` (default: the plugin's name) as its heading; an empty `label` shows none.
    - `grid` is for `view` only and says how the host lays out the template's `AssetGrid`: `{ layout?, fold?, only? }`. `layout` is `masonry`, `timeline`, `modular`, `adaptive`, `grid` or `list`, and without it the user's own layout applies; `fold: false` lists the members of a group one by one (default `true`; `list` never folds); `only` is `inProgress` (playback started and not finished) or `incomplete` (the group has `missing` numbers).
    - `state` names the template's local state and gives each its first value, `{ "tab": "info" }`: at most 64 names, each an identifier, 64 KB in all. Not allowed on `tile`.
    - `entry` is a `.vue` file listed in `momobako.package.json` `artifacts` with role `ui`. Images the templates use have role `ui-asset` (png, jpg, jpeg, webp, svg). The packaging script registers `contributes.ui` entries and everything else below `ui/`.
    - Limits: 256 KB per template and 2 MB for all templates, 2 MB per image, 16 MB of images and 32 items per plugin. A package that breaks these rules is rejected when read. An unknown `version` does not reject the package: the plugin works without its UI and the reason is reported.
    - The host reads the UI files of enabled plugins in one pass and hashes the bytes it hands to the template loader, so nothing is read from the package a second time. A plugin is official when the host-written `provenance` is `bundled` and `trustLevel` is `trusted`.
  - `library-kind` plugins are `manifest-only` declarations of content fields, facets, view presets and organization rules for content types (`contributes.libraryKind`). Each asset has one primary kind (`assetKind`, see Asset API), decided per asset by `contributes.libraryKind.match[]`: `{ extensions?, fields? }`, where a rule matches when the extension is listed (if `extensions` is given) and at least one of `fields` has a value (if `fields` is given). `contributes.libraryKind.label` is the name shown to users for the kind, such as in the type filter; without it the host shows the id. A rule with neither is ignored and logged. Two bundled kinds must not claim the same extension without `fields`. `fields` with a value become list columns (first four) and `sortFields` with a value become sort choices, both in declared order. `facets` are the fields offered as filter chips. A folder that states no `libraryKind` is shown as the kind most of its files belong to, counted by the extensions of the `match` rules without `fields`. `dimensions: [width, height]` names the two metadata fields that hold width and height for `media.shape` and `media.ratio`, default `["width", "height"]`. `preview` is declared but not read by the host yet.
    - `summary` lists the metadata fields written on one line under the name of a file card of that kind, in order, joined with ` · `; empty fields are skipped. The host writes the values the way list columns show them. `listeningStatus` follows the playback progress when there is one. A kind without `summary` has no such line.
    - `badge` lists what the corner of a tile of that kind says, as `[{ field, suffix?, only[]? }]`: the first entry whose field has a value is written the way list columns show it, followed by `suffix`; with `only`, other values are passed over. A number of 1 or less with a `suffix` says nothing. A tile that stands for a group says how many members it has instead, unless the lead's badge says something.
    - `unit` is the counting word for files of the kind, such as `首` (default `个`); `views[].unit` is what follows the number of groups, such as `张专辑` (default: `个` and the name of the first `groupBy` field). The host has no counting words of its own.
    - `coverFolder: { path?, name? }` says how far up an audio file of the kind may look for a cover when it has none of its own or beside it. Both name metadata fields: `path` holds the path of that folder in the repository; when it no longer matches, because the folder was renamed or moved, the first folder whose name contains the value of `name` is used. Pick a `name` field whose values are distinctive, such as a work id. A kind without it only looks one level up from a disc folder such as `CD1`.
    - `organizeTemplates[]` are the templates offered in the organize dialog: `{ id, label, template }`, with `template` written with metadata keys as described under `preview_organize`. They are text only; no plugin code runs. The dialog shows the Chinese field names and accepts either form.
    - `views[]` are the tabs next to the plain file list: `{ id, label?, groupBy?, title?, unit?, subtitle?, sort?: { field, direction }, itemSort?, missing?, layout }`. `layout` is `cards` (one card per group), `timeline` (files under one heading per group; `groupBy` ends in `:month` or `:year`) or `list` (files only). `title` is the field a group is named after (default: the first `groupBy` field). `itemSort` orders the files inside a group. `missing: true` lists the files that have no value for the first `groupBy` field. A new kind needs only its manifest. The older form, a list of names, is still accepted but shows no tab. These tabs only arrange the file list; a kind that draws its own page does it with `view` items in `contributes.ui`.
  - `contributes.libraryExtension` declares `libraryKind` and `searchShortcuts[]` for that kind. The host adds the shortcuts to the search filter bar while the current files or search results contain an entry whose `assetKind` is that kind. A shortcut is an object `{ id, label?, metadataFilters, sort?: { field, direction? } }` (`metadata` is accepted for `metadataFilters`; filters are `key=value` lines); entries without filters are skipped and logged. A kind shows its own facts through a `contributes.ui` `inspector`; the member list of a group, metadata completion and cover saving are host features shared by every kind.
  - `parser` plugins declare extraction targets and normalized candidate outputs for concrete file/container types; parser output enters the candidate queue rather than directly writing metadata.
  - A parser that is implemented declares `contributes.parser.action` (`metadata.candidates.batch`) next to `extensions`; a parser without `action` is a declaration only and is never called. Input: `{ entries: [{ path, absolutePath, extension }] }`, at most 64 entries. Output: `{ candidatesByPath: { [path]: { source, confidence?, fields } }, errorsByPath: { [path]: message } }`. Both maps are optional per path: a file with nothing to report is simply absent. The bundled `momobako.parser.audio` reads tags and stream properties.
  - Language fields (`audioLanguages`, `subtitleLanguages`) hold one spelling per language: `zh-Hans`, `zh-Hant`, `zh` when the script is unknown, otherwise the two-letter code (`ja`, `en`); codes the parser does not know are kept as written in the file. The host shows Chinese names for them.
  - `momobako.parser.release-name` reads only the path. For anime it fills `title`, `seasonTitle`, `episodeNumber` (may be fractional), `episodeTitle`, `fansubGroup`, `year` and `subtitleLanguages`, and `libraryKind: "anime"` when the name reads like an episode but names no fansub group. It fills nothing for names an ordinary video could have (`海边 - 02.mp4`). Any other name is then read as a film or a series: it fills `title`, `originalTitle`, `year`, `episodeTitle`, `audioLanguages` and `subtitleLanguages`, and for episodes also `seasonNumber` (1 when the name states none, 0 for specials), `seasonTitle` and `episodeNumber`. A film needs a year in brackets, a year with a release tag, or a source tag such as `BluRay` or 中字; an episode needs `S01E02` or 第02集 (also 回), or `EP02`, `1x02` or a bare number together with a season folder, a tag or a year. Trailers and samples get the name of the film and no episode number. It skips files that already have `fansubGroup`, `episodeNumber`, `libraryKind`, `seasonNumber` or `year`, and leaves a film whose `title` is no longer the file name.
  - `momobako.parser.asmr-folder` reads a work from the first path component that holds an RJ code (`RJ` and 6 to 8 digits). It fills `libraryKind: "asmr"`, `workId`, `rjCode`, `workRoot`, `workTitle`, `trackPath`, `trackTitle` and `sourceUrl`, and from the name also `circle` (a leading `[...]` that is not a date, a format or a language) and `voiceActors` (`(CV.甲、乙)`). For local files it looks into the work folder first: without anything playable, or with a game program such as an `.exe` in it, the folder is not a voice work and nothing is filled. `lyricStatus: "local"` goes to tracks with a lyric file beside them. Files that already have `workId` only get a missing `lyricStatus`, together with `asmrEntryKind` when that is missing too.
  - Backend parser or library-support plugins may contribute `metadataDefaults` with action `metadata.defaults.batch`. During full, incremental, or paged source sync, the host passes `{ entries: [{ path, absolutePath?, name, extension, kind, metadata?, reread?, providerId?, providerItemId?, sourceMetadata? }] }`; `sourceMetadata` contains only keys allowed by the active Source manifest's `contributes.source.metadataMirrorKeys`. `absolutePath` is present only for files stored locally. Entries arrive in batches of at most 64, and a full sync can be cancelled between batches. A batch that times out, crashes the plugin or returns something invalid is logged and its files are asked for one at a time once the plugin has restarted; a file that alone times out or crashes the plugin is skipped until it changes or the app restarts, and once syncing has made the process end three times within ten minutes the rest waits for a later sync, so that the plugin is not given up on; to avoid losing a whole batch, the SDK's `defaults_batch` stops after 20 seconds and returns what it has read, leaving the rest to the next sync; every sync sends every file again with its current `metadata`, so a plugin that opens files should skip those that already have what it reads. `sameFolder: true` next to `action` says that the answer also depends on which other files lie in the same folder (lyrics beside a track, the other volumes of an archive): when files are added to or removed from a folder, a whole sync asks this plugin again about the files directly in it (see **Neighbours are asked again**). Without it, or with `false`, the plugin is only asked again when the file itself changes. Declare it only when the plugin really looks: a folder may hold ten thousand files. It covers names coming and going in that one folder, not a neighbour whose content changes, and not subfolders or the folder above. A `sameFolder` that is not `true` or `false` makes the manifest invalid; hosts from before the field ignore it. `contributes.parser` (candidates, read when the user asks) has no such field. The plugin returns `{ defaultsByPath, unreadPaths }`. `unreadPaths` lists the files it could not read this time (locked, no permission, the drive went away, out of time) and wants to be asked about again; a file in neither has been read and has no fields, whether the plugin does not know it, finds nothing in it or finds it broken; a file in both was read in part: the fields are filled and it is asked about again. Always send `unreadPaths`, even when empty: without it the host cannot tell the two apart (see [Metadata API](#who-filled-a-field-and-rereading-changed-files)). An entry with `reread` is a file whose content changed: `reread` holds the fields this plugin filled before, which are not in `metadata`, so it has to be read again as if it were new. The SDK's `defaults_batch` does all of this, hands such an entry over with empty `metadata` (what others filled is in `kept`), and does not open a broken file again until it changes. It tells broken from unread by the kind of error, for files opened through the SDK's `disk` module: when the file itself could not be read, for whatever reason, it waits as a whole; a file beside it (a material, a volume, a repository's `HEAD`) that may not be read (no permission, blocked by security software) counts as missing, and one that broke off or is locked lets the fields through and puts the path in `unreadPaths` too. Files it did not finish last time are read last in their batch and only started during the first half of the time, so they do not hold up new ones. A file that breaks off three times in a row at the same place with an error not known to pass (a bad sector, say) is only tried again after ten minutes, then after twice as long each time, at most six hours, or as soon as either file changes; until then it stays in `unreadPaths`. Do not fail the whole call for a file the plugin does not know: when every file of a batch gets an error, that sync stops there and the files after it are not reached. Parser defaults take precedence over generic filename defaults, but the host inserts every returned key only when it is missing, so neither path can overwrite user or provider metadata. One exception: a `title` recorded as the file name the host seeded counts as missing. The host leaves such a title out of `metadata`, so a `title` a plugin sees there was written by the user or read by a plugin; never compare it with the file name. The bundled `momobako.parser.image` fills `width`, `height`, `orientation`, `frameCount`, `durationMs`, `shotAt`, `camera` and `lens` this way (and `gps` when the user has turned that on), so a photo reaches the timeline without the user reading it by hand; reading it by hand still goes through candidates. `frameCount` is written for GIF, PNG and WebP files, 1 for a still one; `durationMs` is one run of a moving picture. It treats a picture that has `orientation` (and, for those three, `frameCount`) as already read, so libraries made before get the frame counts at their next sync; frames of files over 64 MiB are only counted when read by hand; counting stops after 8 seconds or 256 MiB per call, and a file that did not get finished is counted after the others next time, so it cannot keep them waiting; during sync it takes only the size from non-JPEG files over 16 MiB. SVG files have no size fields. The bundled `momobako.parser.audio` fills `title`, `artist`, `album`, `albumArtist`, `trackNumber`, `discNumber`, `genre`, `year`, `durationMs`, `bitrate`, `sampleRate`, `channels` and `codec`, and treats a file that has `codec` as already read. GBK text mislabeled as Latin-1 is decoded; text in another legacy encoding, and ID3v1 text that fills its 30 bytes, is left out.
  - `preview` plugins declare preview and playback capabilities for file types, independently of library-kind semantics. They render nothing: the host draws previews natively by file extension and plays the playlist types they declare in `contributes.playlistPlayers`. The frontend preview registration `contributes.preview` (extensions drawn by a plugin's Vue component) is no longer part of the contract and the host ignores it.
  - `service` plugins expose shared capabilities such as metadata providers, network search, download queues, filesystem watching and vector search. External/network services are manual-trigger and candidate-only unless a future runtime implementation changes the contract.
  - Metadata provider plugins expose `provider.lookupMetadataCandidate` through `POST /plugins:call` (called without `repositoryId`; a provider is not the repository's source plugin). The input is `{ id, sourceUrl? }`; the output is `{ provider, id, sourceUrl, fetchedAt, candidate: { source, confidence?, fields } }` (the bundled DLsite and ASMR One providers); hosts also accept a bare `{ source?, confidence?, fields }` result. The desktop app offers such a plugin in the "补全" block of every asset whose main kind equals `contributes.provider.domain`, as long as `contributes.provider.lookup.action` is declared. `provider.label` is the name shown (default: the plugin name), `provider.source` is the `source` its candidates carry, `lookup.example` is the placeholder of the id field and `lookup.idFields` are the metadata keys that may already hold the id, first match wins. The id is passed on as typed; the plugin validates it. The bundled Bangumi provider serves `anime` this way, and can also be searched by name (see `action` below); a plugin may declare both. Provider results are candidate-only unless a user-confirmed host flow applies selected fields through the normal metadata API.
  - Candidates live in the asset's `providerCandidates` metadata: an array of `{ source, confidence?, fields }` (`fields` may also be read from `metadata` or the candidate object itself; the legacy key `asmrProviderCandidates` is read when `providerCandidates` is absent). Importing a candidate JSON or looking one up appends it to that array for the asset being edited and saves it (a lookup first drops the stored candidates of the same `source`); the lookup result is dropped if the user has moved to another file. Applying a candidate fills the fields that are empty on the asset (a `title` that is still the file name counts as empty) and replaces a field that already has a value only when the user ticked it. When a change touches a field in `contributes.libraryKind.group.by`, the desktop app offers to write those grouping fields to every local member of the group, on by default, so the file does not leave its group; the other fields only go to the file itself. Adopting an online lookup result ("联网查信息") follows the same rule. Whole-group writes go through `assets:batchMetadata` and can be undone together. Allowed fields are (`workId`, `title`, `workTitle`, `circle`, `creator`, `voiceActors`, `characters`, `series`, `scenarioTags`, `audioTraits`, `nsfw`, `ageRating`, `language`, `releaseDate`, `price`, `dlCount`, `sales`, `reviewCount`, `rateCount`, `rateAverage`, `rateCountDetail`, `rank`, `cover`, `coverUrl`, `coverSourceWorkId`, `sourceUrl`, `purchaseSource`, `artist`, `album`, `albumArtist`, `trackNumber`, `discNumber`, `genre`, `year`, `durationMs`, `bitrate`, `sampleRate`, `channels`, `codec`; the list lives in `candidates.rs` and both ends use it; and the fields declared in `contributes.libraryKind.fields` of enabled plugins are allowed too); they keep their original JSON types; `comment`, `rating` and the listening-progress keys are never written, other keys are listed as skipped, and empty values (null, blank text, empty array) are not written.
  - Several candidates of one source are alternatives (an online provider returns up to five). Batch adoption fills empty fields from the first candidate of each source only; when that one has nothing left to give, the source's other candidates are dropped with it. The detail card lets the user adopt from any of them.
  - A plugin that can look files up online declares `contributes.provider` with an `action`:
    - `{ action, label?, resultName?, libraryKinds[], queryFields[], requiredFields?, matchFields?, requestsPerSecond }`.
    - `label` is the service name shown to the user and the `source` of its candidates (default: the plugin name). `resultName` is what it looks up, such as `录音`, written in the message shown when nothing matches (default: `结果`). `libraryKinds` are the kinds it serves; a file is served when its primary kind (`assetKind`) is listed.
    - `queryFields` are the metadata keys whose values may be sent to the service. The notice shown before a lookup is generated from this list. Only generic candidate fields (the list below) and the fields that enabled kinds in `libraryKinds` declare in `contributes.libraryKind.fields` are accepted. `requiredFields` is the subset without which the plugin is not asked.
    - `matchFields` are values the plugin only compares locally to score results and must not send. Only `durationMs` and `episodeNumber` are accepted.
    - `requestsPerSecond` is between 0.01 and 10; the host enforces it.
    - The plugin must declare the `network` permission and be executable. A declaration that breaks any of these rules is refused: the provider is not registered and the reason is logged once (`metadata.lookup` / `providerRefused`); the rest of the plugin keeps working.
    - Input of `action`: `{ query: { [key]: value }, match: { [key]: value } }`. Output: `{ status, candidates?, retryAfterSeconds?, message? }` with `status` `found`, `notFound`, `networkError` or `throttled`, and `candidates[]` of `{ confidence, fields }` (0 to 1, best first, the host keeps at most five).
    - The older shape without `action` (`domain`, `fields`, `manualTrigger`, `candidateOnly`, or only `lookup`) still reads without error but does not register an online provider. The bundled `momobako.service.provider.musicbrainz`, `momobako.service.provider.tmdb` and `momobako.service.provider.bangumi` use the new shape.
    - `momobako.service.provider.bangumi` serves `anime`: it sends `title` and the season in `seasonTitle`, compares name and season separately (every season is a subject of its own there), and fills `bangumiId`, `title` without the season, `seasonTitle`, `originalTitle`, `airDate`, `year`, `episodeCount` and `cover`.
    - `momobako.service.provider.tmdb` serves `video`. The user enters their own TMDB key (`apiKey` in the plugin settings); without one every lookup is `failed` and says where to enter it. A file with a `seasonNumber` or `episodeNumber` is searched as a series (season 1 when only the episode is known), anything else as a film. It searches `title`, then `originalTitle`, films first with and then without the year, and stops at the first search with a good match; for a series it then asks for the season of the three best matches, so one call may send up to five requests. It fills `title`, `originalTitle`, `year`, `releaseDate`, `cover` (the poster address) and `sourceUrl`, and for an episode also `seasonNumber`, `seasonTitle` and `episodeTitle`; `year` and `cover` are then those of the season, and names that only repeat the number, such as `第 3 集`, are left out.
  - Process plugins may declare `contributes.imageDecoder: { action, extensions[] }` to decode image formats the host cannot open. Thumbnails, their palette and the full-screen preview all go through it.
    - Only `runtime: "process"` is accepted, and `readRepository` (or `filesystem:read`) is required: a damaged file may end the plugin process but never the host. A declaration that breaks a rule, or has no `action` or `extensions`, is not used; the reason is logged and shown as the plugin's degradation reason.
    - Extensions the host decodes itself (`png`, `jpg`, `jpeg`, `webp`, `gif`, `bmp`, `tif`, `tiff`, `ico`, `svg`) cannot be taken over. When several plugins cover one extension, a bundled plugin wins, then the lowest plugin ID.
    - Input of `action`: `{ absolutePath, maxEdge, outputPath }`. The plugin decodes `absolutePath`, turns it upright, shrinks it so the longer edge is at most `maxEdge` (never enlarges), and writes it to `outputPath` in a format the host reads (PNG recommended; at most 512 MB). `outputPath` is a host-owned temporary file without an extension; writing it needs no write permission, and the host deletes it after reading.
    - Output: `{ width, height }`, the upright size before shrinking (for camera RAW, of the embedded preview used, not of the sensor). When it is missing or smaller than the written image, the image's own size is used. A failure is an ordinary error with a reason the user can read.
    - A decoder that can read moving pictures also declares `frames: { action, extensions[] }`, `extensions` being the subset of its own extensions that may move. Without it such a file shows one frame. The host reads GIF, APNG (as `png` or `apng`) and animated WebP itself, frame by frame, so these cannot be declared.
      - Input of `frames.action`: `{ absolutePath, first, count, maxEdge, outputPath }`, `first` starting at 0. The plugin writes the frames `[first, first + count)`, each already composed to the whole picture and shrunk like a still one, to `outputPath` as one moving picture the host reads (APNG recommended), or as an ordinary picture when it is a single frame. Fewer than `count` may be written; the host asks again from where they end.
      - Output: `{ frameCount, delaysMs[], loopCount?, width?, height? }`. `frameCount` is the total; 1 means the file does not move. `delaysMs` holds one entry per written frame. `loopCount` is how many times the animation plays, 0 or missing meaning forever. `width` and `height` are the size before shrinking.
      - The first call asks for four frames, later ones for up to 32, fewer for large pictures. A call that fails ends the animation at the last frame that was read.
    - The ordinary 30 second call limit applies. The host remembers a file that failed and its reason, and does not send it again at that `maxEdge` for 10 minutes, unless the file changes, the user refreshes its thumbnail, or plugins are reloaded. A file that ended or timed out the process, or got an unreadable response, is not sent again at any size and does not expire, so one bad file cannot use up the plugin's restarts.
    - Palettes of plugin-decoded images are taken from the generated thumbnail (`thumbnailPalette`), not during sync.
    - The bundled `momobako.decoder.image` covers HEIC, HEIF, AVIF and camera RAW (the preview JPEG embedded in the RAW file, not a development of the sensor data).
  - Moving pictures are played by the host. `RepositoryQueryService::open_animation({ repoId, path }, maxEdge)` answers nothing for a still picture and otherwise a reader with `info` (`frames`, `width`, `height`, `delays`, `plays`) and `step(index)`, which moves at most one frame towards `index`: it answers either that composed, opaque frame or how far it has come, so a long jump can be stopped or redirected between steps. `read(index)` steps until it arrives. `prepare(index)` comes before each step and does the waiting that uses no host decoding, namely asking a plugin for its next batch.
    - The backdrop of transparent frames is chosen once for the whole animation, from the first frame with content, across plugin batches too. A WebP frame whose picture data states another size than its frame header, or that lies outside the canvas, ends the animation before it is decoded.
    - A reader may keep the file open. The desktop shell closes it as soon as all frames are kept, and before a rename, move, delete or their undo is sent for a file it touches.
    - `frameCount` and `durationMs` come from `momobako.parser.image`. One sync call counts at most 64 MB per file and 256 MB in all, and stops 8 seconds after it began to count; files it does not reach or finish by then keep both fields empty and are counted at a later sync. Only a file that goes over the 64 MB by itself gets `framesUncounted: true` instead and is not read again; reading it by hand still counts it.
    - One canvas is kept per reader. Reading forward continues from it; reading an earlier frame starts the file again. Callers keep the frames they need.
    - Frames are placed, blended and disposed of as the file says; the background color written in the file is not used and cleared areas are transparent. Transparent pictures are laid on one backdrop for the whole animation, chosen from its first frame that has content.
    - A frame of 10 ms or less, zero included, is shown for 100 ms, as browsers do. A GIF without a loop extension plays once.
    - A canvas over 16 megapixels is not played and shows as a still picture. A damaged file plays up to the damage, and the reason is logged.
  - Process plugins may declare `contributes.exporter: { action, extensions[], formats: [{ id, label, extension, quality? }] }` to write formats the host cannot. PNG, JPEG, WebP and BMP are the host's own.
    - The rules of `imageDecoder` apply: `runtime: "process"` only, `readRepository` required, a broken declaration is not used and its reason is logged and shown. `id` and `extension` are lower-case letters and digits, `id` is unique in the plugin and may not be one of the host's (`png`, `jpeg`, `jpg`, `webp`, `bmp`).
    - `extensions` are the files the plugin can read. When `png` is among them the host hands every picture it can open itself as an upright PNG, already shrunk, with its ICC profile; other files are handed as they are and only when their extension is listed.
    - Input of `action`: `{ absolutePath, format, quality?, outputPath }`. `quality` is sent when the format declares `quality: true`. The plugin writes the result to `outputPath`, a host-owned temporary file without an extension of at most 1 GB. The output value is ignored; a failure is an error the user can read. The ordinary 30 second limit applies.
    - The bundled `momobako.decoder.image` writes TIFF this way.
  - Process plugins may declare `contributes.pageReader: { listAction, extractAction, extensions[], archives[]? }` to open books made of pictures, one picture a page. The reading page, prefetching and covers all go through it.
    - The rules of `imageDecoder` apply: `runtime: "process"` only, `readRepository` required, a broken declaration is not used and its reason is logged and shown, and a bundled plugin wins over others.
    - `extensions` are always read as books (`cbz`). `archives` are ordinary containers (`zip`): one is a book only when its metadata has a `pageCount` above 0, which the plugin's own `metadataDefaults` fills when it recognises one. Other archives open as folders (`archiveReader`).
    - Input of `listAction`: `{ absolutePath }`. Output: `{ pages: [{ name, width?, height? }] }` in reading order. `width` and `height` are optional: the plugin reports what it could measure quickly, and clients assume an upright page until the picture is read.
    - `listAction` may also answer `outline: [{ title, level, page }]`, the book's own table of contents in reading order (`level` starts at 1, `page` at 0; entries pointing outside the book are dropped, at most 5000 are kept), and `direction: "ltr" | "rtl"` when the file itself says which way its pages turn.
    - A reader whose pages are drawn rather than stored (PDF, DjVu) declares `scalable: true`. `extractAction` then also receives `maxEdge`, the longer edge in pixels the host wants, and draws no larger than that. `width` and `height` of its listed pages mean the largest size the plugin can draw, and are required. The host asks again when a page is wanted larger than it was drawn.
    - Input of `extractAction`: `{ absolutePath, outputs: [{ index, outputPath }] }`, `index` starting at 0 in the order `listAction` gave. The plugin writes each page unchanged to `outputPath` and answers `{ pages: [{ index, name }] }`, with `error` instead of `name` for a page it could not read; one bad page does not fail the others. A page may be at most 256 MB.
    - The host decodes the pages itself and hands formats it cannot open to the `imageDecoder` plugins. Extracted pages stay in a temporary folder of the plugin's data directory while the book is open; at most two books stay open, and the folder goes with the book and at the next start.
    - Covers are the first page. Failures are remembered like those of `imageDecoder`, separately for listing, extracting and covers.
    - Services: `RepositoryQueryService::list_book_pages({ repoId, path }, retry)`, which answers the pages with `outline` and `direction`, and `read_book_pages({ repoId, path }, indexes, maxEdge, retry)`, which answers per page. A page that failed is not taken again unless `retry` is set. `maxEdge` only bounds what `scalable` readers, `imageDecoder` plugins and SVG pages are drawn at; clients shrink the rest themselves.
    - The bundled `momobako.reader.comic` covers CBZ, CBR, CB7 and CBT, and ZIP, RAR, 7z and TAR holding manga. It goes by the file header, so a RAR named `.cbz` opens. Its metadata defaults read `title`, `author`, `scanlationGroup`, `volumeNumber`, `chapterNumber` and `chapterTitle` from the file and folder names, and those plus `originalTitle`, `publisher`, `releaseDate` and `readingDirection` (`rtl` or `ltr`) from `ComicInfo.xml`, which wins. An ordinary archive counts as manga when its name states a volume or a chapter and nine tenths of its files are pictures. Files with a `pageCount` are not read again.
  - Process plugins may declare `contributes.textReader: { openAction, readAction, fileAction, extensions[] }` to open books made of text. The plugin hands over the table of contents, the paragraphs and the pictures; the host does the typesetting, so font, size, spacing and paper are the same for every format.
    - The rules of `pageReader` apply: `runtime: "process"` only, `readRepository` required, a broken declaration is not used and its reason is logged and shown, a bundled plugin wins over others. An extension claimed by both is read as text.
    - Input of `openAction`: `{ absolutePath }`. Output: `{ sections: [{ chars, continues? }], outline: [{ title, level, section, block }], language?, cover?, font? }`. A section is a stretch of the book read in one call, usually a chapter file; the plugin splits long ones so that each answer stays small, and marks the later parts `continues: true` so that they do not start a new page. `chars` is the number of characters of its text, used for progress. `outline` points at a block of a section, both starting at 0. `cover` and `font` are names for `fileAction`; `font` is the TrueType or OpenType face the book sets its body text in.
    - Input of `readAction`: `{ absolutePath, section }`. Output: `{ blocks: [{ kind, level?, align?, spans?, picture? }] }`. `kind` is `heading` (`level` 1 to 6), `paragraph`, `quote`, `item` (`level` is the depth, its bullet or number is part of the text), `pre`, `image` or `rule`; an unknown kind is read as `paragraph`. `align` is `center` or `end`. A span is `{ text, bold?, italic?, small?, ruby? }`. `picture` is `{ name, width, height }`, the size in pixels. Whitespace is already collapsed; `\n` inside a span is a forced line break.
    - Input of `fileAction`: `{ absolutePath, name, outputPath }`. The plugin writes the picture, cover or font unchanged to `outputPath`, a host-owned temporary file. At most 256 MB, fonts 8 MB.
    - A book the plugin cannot read, such as one with copy protection, fails `openAction` with a reason the user can read.
    - Covers come from `cover`; a book without one has no thumbnail. Failures are remembered like those of `pageReader`.
    - Services: `RepositoryQueryService::open_text_book({ repoId, path }, retry)`, `read_text_section({ repoId, path }, section)`, `read_text_picture({ repoId, path }, name, maxEdge)` and `read_text_font({ repoId, path }, name)`.
    - Progress of a text book is stored through the ordinary progress record: `percent` counts characters, `positionLabel` is `第 S 节第 B 段第 C 字` (all starting at 1) and names the first character shown, so it survives a change of font size.
  - The bundled `momobako.parser.ebook` implements both: PDF and DjVu through `pageReader`, EPUB, MOBI, AZW3 (also named AZW or PRC) and FB2 (also zipped as FBZ) through `textReader`. Its metadata defaults read `title`, `author`, `publisher`, `language`, `isbn`, `series`, `volumeNumber`, `publishedAt` and `description` from the file, fall back to the file name for the title, and add `pageCount` (pages) or `wordCount` (characters). A file that has either count is not read again.
  - Process plugins may declare `contributes.fontReader: { openAction, thumbnailAction, extensions[] }` to open font files. The plugin checks and unpacks the file and says what is in it; the host sets the sample text with exactly that font; characters it lacks are drawn with another font, and the page names them.
    - The rules of `pageReader` apply: `runtime: "process"` only, `readRepository` required, a broken declaration is not used and its reason is logged and shown, a bundled plugin wins over others.
    - Input of `openAction`: `{ absolutePath, outputPath }`. A file that already is plain TrueType, OpenType or a collection is only checked; anything else (WOFF, WOFF2) is written to `outputPath` as one. When nothing was written the host reads the original. At most 256 MB.
    - Output: `{ faces: [{ family, style, weight, width, italic, glyphs, axes, instances, sample, sets }] }`, one entry per face of a collection, in file order. `family` is the name stored in the file that the host's font library knows it by, `weight` is 1 to 1000, `width` is the percentage of the normal width (100 when normal; it tells the faces of a collection apart), `glyphs` the number of characters it covers. `axes` is `[{ tag, name, min, default, max }]`, empty for a font that is not variable; `instances` is `[{ name, weight }]`, the named weights of a variable font. `sample` is a short text the font can draw, chosen by what it covers. `sets` is `[{ title, blocks: [{ title, ranges: [[first, last]] }] }]`: the covered code points, grouped for the character page (`汉字`, `拉丁字母`, `标点和符号` and so on), each Unicode block with its own name.
    - Input of `thumbnailAction`: `{ absolutePath, maxEdge, outputPath }`, as for `imageDecoder`: the plugin draws a sample to `outputPath` as PNG. Colours are not taken from it: a black on white sample would match every search for those.
    - Services: `RepositoryQueryService::open_font({ repoId, path }, retry)`, which answers the faces and the font's bytes.
    - The bundled `momobako.parser.font` covers TTF, OTF, TTC, OTC, WOFF and WOFF2. Its metadata defaults read `family` (the typographic family first, so all weights of a family share it; the file name when the font has none), `style`, `weight`, `scripts`, `glyphCoverage` (the number of characters covered), `version`, `foundry`, `license` (a short name such as `OFL` or `Apache 2.0` when known, otherwise the start of the text; fonts whose `fsType` forbids embedding say so after it) and `variable` (`true` for variable fonts, absent otherwise) from the first face. A file that has `glyphCoverage` is not read again.
  - Process plugins may declare `contributes.modelReader: { openAction, thumbnailAction, extensions[] }` to open 3D models. The plugin reads the format, its nodes, materials and the files beside it; the host only draws triangles.
    - The same rules apply. Both are remembered separately when they fail, like opening and covers of a text reader.
    - Input of `openAction`: `{ absolutePath, outputPath }`. The plugin writes one self-contained binary glTF 2.0 to `outputPath`: triangles only, float positions, normals and texture coordinates of the same length, valid indices, no extensions, no skins or animations, node transforms already applied, base colour textures embedded as PNG or JPEG with the longer edge at most 1024. Triangles of a double-sided material are there twice, facing both ways. The axes and numbers are those of the source file. At most 256 MB. The host keeps one copy of a picture per primitive that uses it, so plugins merge equal materials and shrink pictures: pictures of more than 512 MB when unpacked and counted that way, or more than 16384 primitives, are refused. The bundled plugin stays below 256 MB.
    - Output: `{ triangles, vertices, materials, size: [x, y, z], up: "y" | "z", metres, front?, textures: [{ name, path?, missing? }], embeddedTextures, simplified? }`. `triangles` and `vertices` count the source, before anything was simplified. `size` is in the units of the file; `metres` is how many metres one of them is, null when the file does not say. `up` is the axis the format, or its usual use, points up. `front: "-z"` says the model faces away from +Z once upright, as VRM 0.x does; the host then starts from the other side. `textures` lists the picture files beside the model that it refers to, `path` absolute when found and `missing: true` when not; pictures inside the file are only counted in `embeddedTextures`. `simplified: true` means the model was too fine and a coarser one was written.
    - Files a model refers to are only read from the folder of the model and below, never through `..` or an absolute path.
    - Input of `thumbnailAction`: as for `fontReader`. The background is part of the picture. Its palette (`thumbnailPalette`) is taken from the picture like that of a decoded image.
    - Models are drawn by the host's own small reader only when no plugin claims them.
    - Services: `RepositoryQueryService::open_model({ repoId, path }, retry)`, which answers the reply, the bytes of the binary glTF and, for every texture found, its path in the repository and the asset at that path.
    - The bundled `momobako.parser.model` covers glTF, GLB, VRM, FBX, OBJ, STL, PLY and 3MF. Its metadata defaults read `format`, `polygonCount` (triangles), `vertexCount`, `materials` and `textures` (how many), `rigged`, `animations` (their names, or how many when they have none), `unit`, `title` and `license` when the file states them, and `dimensions`, a text such as `77 × 85 × 95 厘米` (width × depth × height), when the size of a unit is known. A file that has `polygonCount` is only looked at again after files came or went in its folder, and only for what a file beside it may supply: `textures` of an OBJ (from its MTL) and `dimensions` of a glTF whose geometry lies in a `.bin`. Models packed with Draco or meshopt cannot be opened, but these fields are still filled. An FBX file is read by `ufbx` (binary and text, versions 3000 to 7700) and turned to Y up; skins and shapes are drawn in the pose the file stores, hidden nodes and all but the most detailed level of a LOD group are left out of the picture and the counts, and a texture that is not where the file says is looked for by name in folders such as `textures/` and `<model>.fbm/` beside the model. An FBX file with only bones and animations has these fields but cannot be opened.
  - Process plugins may declare `contributes.archiveReader: { listAction, extractAction, cancelAction, extensions[] }` to open archives. The plugin only says what is inside and writes named files where the host asks; the host shows the archive as a folder and opens what was taken out with the previews of its type, so HEIC pictures, FBX models, fonts and books inside an archive work like those outside.
    - The rules of `pageReader` apply: `runtime: "process"` only, `readRepository` required, a broken declaration is not used and its reason is logged and shown, a bundled plugin wins over others. An archive that a page reader reads as a book (`pageCount` above 0) stays a book.
    - A volume counts as the format it splits: `a.7z.001` is `7z`, `a.r00` is `rar`, `a.z01` is `zip`. The plugin finds the other volumes beside the one it was given, and fails with a reason that names a missing one, such as `少第 3 卷，现在打不开`.
    - Both actions run in the background, because unpacking can take longer than one call may. The host makes up a `jobId` and repeats the same call; the plugin waits briefly and answers `{ pending: true, bytes }` until it is done, then the result, once. `cancelAction` takes `{ jobId }`. A job nobody asks about for a minute stops by itself.
    - Input of `listAction`: `{ jobId, absolutePath, password? }`. Output: `{ format, solid, entries: [{ index, path, directory, size, modifiedAt }] }`, at most 200000 entries. `format` is a short name such as `ZIP`. `solid: true` means every file taken out costs unpacking from the start, so the host takes many at once. `size` is null when the archive does not say. `modifiedAt` is RFC 3339, without an offset when the archive only stores local time. Names in old encodings are decoded, and system files such as `__MACOSX` are left out.
    - An archive holding anything encrypted answers `{ needPassword: true, wrongPassword, namesHidden }` until it is given the right password; `namesHidden` says that not even the names can be read. The host keeps a password in memory only while that archive is open, passes it with every call, and never writes it to the disk or a log.
    - Input of `extractAction`: `{ jobId, absolutePath, password?, outputs: [{ index, outputPath }], maxBytes }`. Output: `{ files: [{ index, error }] }`, `error` null for a file that was written; one bad file does not fail the others, unless the archive is solid. Symbolic links are not listed, and the host refuses an output that is not a plain file. A RAR entry stored as a reference to an equal file gives that file. The plugin stops with an error once it has written `maxBytes`. The folders of `outputPath` exist already.
    - The host cleans the paths before it uses them: characters and names some system refuses are replaced, `..` cannot lead out, and equal names get a number. What it shows is what it writes.
    - A path inside an archive is written `folder/a.zip//inside/b.png`; `folder/a.zip//` is its top, and an archive inside an archive adds another part (`a.zip//b.7z//c.txt`). `read_file`, `resolve_file_path`, `prepare_preview_file_source`, `decode_image`, the book, font and model services and `ensure_thumbnail` accept such paths. Entries have no asset: no tags, rating or progress, and nothing about them is stored. Opening one counts as opening the outermost archive.
    - Files are taken out when they are first needed, into a temporary folder of the plugin's data directory that mirrors the folders of the archive. A model brings the files of its folder and below, a solid archive everything when it is small (512 MB, 2000 files) and otherwise the files of the same folder within that limit. At most six archives stay open. One opened with a password, and whatever is open inside it, is closed as soon as the user leaves it (`FileBrowserService::close_locked_archives`), so its password and its files do not stay behind, copies handed to another program included. The folder goes with the archive, when the program ends and at the next start.
    - Services: `FileBrowserService::browse_archive({ repoId, path, query?, sort?, offset?, limit? })` answers `{ archivePath, locked, format, fileCount, totalSize, snapshot }`: `snapshot` is an ordinary directory page whose folders carry `metadata.fileCount`; with `query` it lists the files at that place and below whose path contains every word. When some archive on the way needs a password, `locked` is `{ wrongPassword, namesHidden }`, `archivePath` names that archive and the page is empty. `unlock_archive({ repoId, archivePath, password })` answers null once it is open, otherwise `locked` again. `resolve_file_path` also takes a folder of an archive and answers a copy of it with everything below, for dragging it into another program.
    - Files are taken out of an archive with an `archive` source of `momobako.entry.gather` (see Gather API). A chosen entry lands directly in the target folder, with its own folders below it; it names the archive in `extractedFrom`.
    - The thumbnail of an archive with `previewEntries` in its metadata is one large picture over three small ones, put together by the host. An archive without pictures has no thumbnail; its tile shows the packing list from `packingNames` and `packingDetails`.
    - The bundled `momobako.parser.archive` covers ZIP, 7z, RAR, TAR, ISO 9660 images, and single files packed with gzip, bzip2, xz or zstd, all of them also as volumes where the format has them. Disc images with nothing but UDF and a RAR cut into `.rar.001` pieces cannot be opened. Its metadata defaults fill `archiveFormat`, `entryCount`, `totalExpandedSize`, `mainEntry`, `coverCandidate`, `containsExtensions`, `hasPassword`, `contentKinds` (such as `图片`), `contents` (such as `35 张图`), `previewEntries`, `packingNames`, `packingDetails`, and for volumes `splitSet` (the name they share) and `splitNumber`. The number of the closing `.zip` is the one written in its own end record; it is left out while an earlier volume is visibly missing or the record cannot be read. Only the first volume says what is inside; an archive with hidden names only has `archiveFormat` and `hasPassword`.
  - Process plugins may declare `contributes.designReader: { openAction, drawAction, extensions[] }` to open design source files. The host shows the drawing on the ordinary picture page and lists what is in the file beside it.
    - The rules of `pageReader` apply: `runtime: "process"` only, `readRepository` required, a broken declaration is not used and its reason is logged and shown, a bundled plugin wins over others. Extensions the host decodes itself cannot be taken over.
    - Input of `openAction`: `{ absolutePath }`. Output: `{ format, tool?, width, height, colorMode?, dpi?, picture: "full" | "preview" | "none", reason?, boards: [{ name, x, y, width, height }], layers: [{ id, name, level, kind, blend?, opacity, visible, drawable, text? }], fonts: [{ name, family, style? }], links: [{ name, path?, missing? }] }`.
      - `width` and `height` are the pixels of the whole drawing, the size `drawAction` works in. `picture` is `preview` when only the smaller picture stored in the file can be shown, `none` when there is none; `reason` then says why, in words the user can read.
      - `boards` are in the order of the file, their positions in the same pixels, already moved so that the whole drawing starts at 0, 0. A file with a single unnamed page has none.
      - `layers` run from top to bottom as the file's own program lists them, `level` starting at 0; a group comes before what is in it. `kind` is `group`, `pixel`, `text`, `shape`, `adjustment` or `other`; `blend` is a Chinese name such as `正片叠底`, absent for normal; `opacity` is 0 to 100. `drawable` says that `drawAction` can draw it alone. At most 5000 are kept.
      - `fonts` lists each font once: `name` as written in the file (often the PostScript name), `family` the plugin's best reading of the family name. `links` are files placed by reference, looked for only in the folder of the design file and below: `path` is absolute when found.
    - Input of `drawAction`: `{ absolutePath, board?, layer?, maxEdge, outputPath }`. `board` is an index into `boards`, `layer` an `id`; with neither the whole drawing, all boards in their places on a transparent ground. A layer is drawn alone at its place on a transparent ground the size of the drawing, at full opacity, without the layers below. Output and the rest as for `imageDecoder`. Thumbnails are drawn the same way.
    - Both are remembered separately when they fail.
    - The bundled `momobako.parser.design` draws PSD, PSB, XCF, KRA, ORA and AI files saved with PDF content from their own data. When a PSD, PSB or XCF has no picture of the whole, it puts the layers together itself, without adjustment layers and layer styles. Sketch, XD, FIG, Affinity, CLIP, Procreate, INDD and EPS show the picture stored in the file; AEP and PRPROJ have none and only list `links`. Its metadata defaults read `format`, `width`, `height`, `tool`, `colorMode`, `artboards` (when there is more than one) and `requiredFonts` (family names), and `draftTitle` and `draftNumber` from the file name and the designs beside it. Files with a `width` or a `format` are not opened again.
  - Process plugins may declare `contributes.workReader: { openAction, thumbnailAction, kinds[] }` for things that are run or worked on instead of looked at: programs, games, code projects. One page shows them all; it shows the parts that the answer has.
    - The rules of `pageReader` apply, but the plugin is chosen by the kind of the asset, not by its extension: `kinds` names `libraryKind.id` values. Files another reader opens (archives, pictures) stay with that reader.
    - Input of `openAction`: `{ absolutePath, folder? }`. `folder` is the absolute path of the folder when the asset stands for a whole folder (see `wholeFolder`). Output, every part optional: `{ pictures: [path], cover?, readme?: { path, format: "markdown" | "text" }, documents: [{ title, path, count? }], launch: [{ path, label }], save?: { path, label }, signer?, requirement?, languages: [{ name, percent, color }], commit?: { message, branch, at }, skipped?: { names: [], bytes, files, listedBytes?, listedFiles? } }`.
      - Paths are absolute. The host drops every path outside the folder of the asset, except `save`, which it only shows and opens as a folder. `documents` may name a folder; `count` is the number of files in it.
      - `launch` lists what can be started, the best choice first; the user can choose another, kept in the metadata field `entryPoint` as a path relative to the folder. For an installer it is the file itself. `signer` is the name in the signature; nobody has checked the certificate and the page says so. `skipped` names folders of generated files, with their total size and number of files on disk; `listedBytes` and `listedFiles` are the part of that the library holds (without `.git` and `node_modules`, which it never lists), which the page takes off the totals of the folder. Without them the page takes off `bytes` and `files`.
    - Input of `thumbnailAction`: `{ absolutePath, folder?, maxEdge, outputPath }`, as for `fontReader`. An answer `{ none: true }` means there is nothing worth drawing; the tile then shows `title`, `summary` and `languages` from the metadata.
    - The bundled `momobako.parser.program` answers for `software`, `game` and `project`. Its metadata defaults read `title`, `vendor`, `version`, `platform`, `architecture`, `installerType`, `requirement` and `releaseDate` from EXE, MSI, MSIX, APK, DEB, RPM, AppImage and PKG files, title, platform and region from game cartridges and discs, and write `folderLevels` and `libraryKind` on the lead of a folder it recognizes, with `engine`, `language` and `developer` for games and `summary`, `language`, `languages`, `framework`, `packageManager`, `license` and `version` for projects. A file that has `folderLevels`, `platform`, or a `title` other than its file name is not read again. A folder with several unrelated programs, installers or mostly media stays an ordinary folder. A damaged or encrypted file is described by its name only. `commit.at` is RFC 3339 in UTC; `commit.branch` is the short commit ID when no branch is checked out.
    - `RepositoryQueryService::file_checksum({ repoId, path })` answers the lowercase hex SHA-256 of a file; the page asks for it by itself only for files up to 512 MB.
    - A plugin can never start a program. Only the user does, with the button on the page or with 「打开」 in the context menu or the details; when the repository was switched before the plugin answered, nothing starts. The host starts the file with its own folder as the working directory, or hands it to the system when it is not a program of this platform.
  - `contributes.libraryKind.launch` words the page of such a kind: `{ verb, icon, install?, editor?, readme?, state?, last?, documents? }`. Without it the button says 「打开」.
    - `verb` is the text of the main button, `icon` one of `play`, `download` and `code`. `install: { field, except[], verb }` replaces both, with the `download` icon, when metadata `field` has a value that is not in `except`; `{field}` in a verb stands for a metadata value, and is dropped with the space before it when there is none.
    - `editor: true` opens the folder in a code editor on the computer instead of starting a file; `entryPoint` then holds `editor:<id>`. With no editor installed the button opens the folder. `readme: true` shows the readme as the page instead of the icon and pictures.
    - `state: { field, options[] }` is a metadata field the user sets on the page. `last` begins the sentence with the time of the last start, `documents` heads the list of documents.
  - `contributes.libraryKind.wholeFolder: true` lets assets of the kind stand for the folder they are in.
    - The parser marks one file, the lead, with metadata `folderLevels`: how many folders up the thing begins, 1 for the folder of the file itself. A number survives renaming and moving the folder; when the lead alone leaves the folder the host removes the number, also from its history, and aliases of the lead (which share its other metadata) each keep their own. The parser decides by looking at the folder, must give the same answer whichever file of it is asked, never marks a file whose folder would be the top of the repository, and marks exactly one file.
    - The folder then appears once, as its lead with `workFolder: { path, fileCount }`: `path` is that of the lead, `name` the folder's name, `sizeBytes`, `modifiedAt` and `fileCount` cover everything in it. Its other files are left out of the whole-library lists, smart folders, searches, counts and the folder tree, until the user goes into the folder. Rating, tags and notes are those of the lead.
    - Moving, renaming, copying and deleting such an entry act on the whole folder. A folder inside another one that is already a whole counts as part of it. When two files claim the same folder the first path wins. Organizing never takes a file out of such a folder.
    - `AssetSummary` of a repository snapshot keeps the other files, marked `withinWork: true`.
    - Users turn it back into an ordinary folder, which writes the number negated (`-2` for `2`) so that turning it on again restores it; `0` and negative numbers fold nothing, and the parser does not overwrite them. Disabling the kind has the same effect while it is off.
  - `contributes.libraryKind.group.sameFolder: true` only puts files of the same folder into one group. The bundled `design` kind uses it for the drafts of one design.
  - Older manifests may still carry a `hooks` array. It is ignored: candidates, organize templates and progress each have their own contribution or service, and there is no hook dispatcher.
  - Plugins may declare `contributes.toolPages[]` to put a page on the extension page. Each page includes `toolPageId`, `label`, optional `description` and optional `order` (default 100). Plugins don't ship the page itself: the host draws its built-in pages natively for `momobako.tool.file-manager` (folder and ZIP import), `momobako.tool.eagle-importer` (Eagle import) and `momobako.tool.api-playground` (API Playground), and for any other `toolPageId` shows only the page header with a notice that it has no such page. The host lists the pages of enabled plugins whose status is not `disabled`, `unavailable` or `error`, ordered by `order`, `label`, then `toolPageId`, and does not branch on plugin IDs; the bundled `momobako.tool.*` plugins are `manifest-only` and exist to put the built-in pages there.
  - Backend plugins may declare `contributes.apiTests[]` so API Playground can discover plugin-provided API tests automatically. Each item includes `method`, optional `summary`, and either `payload` or `requestTemplate`; the host calls it through `POST /plugins:call` with the current plugin ID. The host also derives plugin-call tests from provider `lookup.action` and `metadataDefaults.action` contributions. Contract checks enumerate every runtime manifest rather than maintaining a plugin allowlist; native dispatch methods that are not declared contributions remain internal, while `manifest-only` contributions are listed but have no executable call target.
  - Backend plugins may declare `contributes.hostStarted: { method }`. The host calls the method with `{}` once per start, in the background, after the plugin host has loaded, for every enabled plugin that is ready; a failure is only logged. It is meant for cleaning up after an earlier version, not for work the user waits for. The host then leaves `helpers/*/` in that plugin's data directory alone, because the plugin stops its own old helpers.
  - Helpers of the other plugins are stopped by the host at start and at exit, through `helpers/*/pid.txt`, which the plugin writes right after starting the helper. The host stops the process only when its start time fits the time the file was written. A process that started later has merely inherited the number: only the state files are removed. When the start time cannot be read, or the clock was changed so that the two do not fit, nothing is stopped and the files stay for the plugin to judge.
  - Plugins may declare `contributes.playlistPlayers[]` to register playlist playback types. Each item includes `playerTypeId`, optional stable `capabilityId`, `label`, `fileClass`, `supportedExtensions`, `supportsSeek`, `supportsVolume`, `supportsPreviewNavigation`, and optional `description`. Plugins don't ship player code: the host plays the declared types with its own decoders and owns the session (see `PlaybackSessionState`), including slideshow timing and image/video fitting. Multiple plugins may implement one capability; the host stores an explicit global preferred plugin ID per capability, falls back to the official implementation when that selection is unavailable, and shows the fallback state in the settings page.
  - Plugins may declare `contributes.settings` with `fields[]` and optional `settingsPage`. Each field includes `key`, `label`, `type` (`string`, `number`, `boolean`, `select`, or `json`), optional `description`, `default`, `placeholder`, numeric bounds, and select `options`. `settingsPage` gives the `label` and `description` of the plugin's settings section; the plugin manager renders the fields as a form, and plugins cannot supply their own settings UI.
  - `dependencyStatus` resolves manifest `requires` and `optional` against current runtime-discovered plugins, including legacy plugin IDs. Missing or disabled required dependencies mark the plugin unavailable/disabled with `disableReason`; missing or disabled optional dependencies keep the plugin usable but set `degraded` with `degradationReason`.
  - `permissions` are enforced by the host: a call or host task that needs a permission the manifest does not declare is refused before it runs (see [插件权限](#插件权限)). What the host cannot control is listed there too.
    - A parser (`contributes.parser.action` or `contributes.metadataDefaults.action`) must declare `readRepository` (or the wider `filesystem:read`). Without it the host does not call the parser, so it never receives a file path: the reason is logged, reported for the files only that parser can read, and shown as the plugin's `degradationReason`.
    - An image decoder (`contributes.imageDecoder`), a page reader (`contributes.pageReader`), a text reader (`contributes.textReader`), a font reader (`contributes.fontReader`), a model reader (`contributes.modelReader`), an archive reader (`contributes.archiveReader`), a design reader (`contributes.designReader`), a work reader (`contributes.workReader`) and an exporter (`contributes.exporter`) must declare the same permission, for the same reason.
    - This limits what the host hands over. A plugin runs as its own process and can still read and write the disk or use the network by itself; the host cannot stop that, so only install plugins you trust.
  - Backend plugins that answer plugin UI calls declare `contributes.uiHandler` (see [插件界面调用](#插件界面调用)); it is independent of `contributes.ui`.
  - Backend plugin IDs are normalized to the `momobako.*` namespace; legacy `builtin.*` IDs remain accepted when reading existing repositories
  - Each plugin has a host-owned data directory under `<serviceRoot>/plugin-data/<pluginSlug>` for plugin settings files and plugin-owned cache. The host creates it on demand: before every native backend call and when the plugin manager opens it. Plugin key-value config is stored in that directory as `config.json` and accessed through the same normalized plugin ID path used by data-directory APIs and backend call runtime context.
  - Disabled or manifest-only source backends are displayed but not offered as usable repository backends until enabled with an available runtime
  - Filesystem backend `listFiles` responses include `absolutePath`, `relativePath`, `filename`, `extension`, `sizeBytes`, and `modifiedAt`; the runtime tolerates legacy responses without `absolutePath` by resolving `relativePath` under `repoRoot`
  - Source `listFiles` and `listDirectory` payloads may additionally include `status: "synced" | "deleted"`, `sharedAssetId`, `tags`, and `thumbnailLocalAbsolutePath`.
- `POST /plugins:install`
  - Request body includes `packagePath`
  - Only format-v2 `.momoplug` files are accepted. Installation verifies package identity, target triple, deployment and all declared artifact SHA-256 values before copying.
  - Install copies the archive to `<serviceRoot>/plugins/user`; the host forces `source=user`, `provenance=user-installed` and `trustLevel=untrusted` even if `manifest.json` claims otherwise.
  - User-installed in-process ABI packages are rejected; native user plugins must declare `process` deployment.
- `POST /plugins:call`
  - Request body includes `pluginId`, `method`, optional `repositoryId`, and arbitrary JSON `payload`. When `repositoryId` is present, the host verifies that the repository uses the requested source plugin and injects its backend config only into the native call envelope.
  - Methods named `ui.*` are refused here (`momobako.ui_invalid_request`); they only go through the plugin UI channel below.
  - Used by host flows (source authentication, source entry actions, metadata completion, API Playground) to invoke ABI or isolated process plugin capabilities without adding file-format-specific commands to the core runtime
  - Native plugin call envelopes include `runtime.pluginId`, `runtime.pluginDataDir`, `runtime.serviceRootDir`, and `runtime.pluginConfig`; `pluginDataDir` points to the plugin's own persistent directory and is created before dispatch, `serviceRootDir` points to the host service storage root, and `pluginConfig` is the current host-managed key-value config from `config.json`.
  - A plugin handler's own error reaches the caller verbatim as the call's error, so hosts can show the plugin's reason as is; runtime or host failures read `插件调用失败（{code}）：{route}`.
  - Source directory listings (`filesystem.listDirectory`, `filesystem.listDirectoryPage`) fail with the reason when a playlist's detail cannot be read, instead of returning an empty page that hosts would take for an empty playlist.
  - Plugins cannot call each other's backends. The only host service an in-process backend can call is the Mutsuki task gateway, which submits host tasks under the caller's own permissions (see [插件权限](#插件权限)).
  - 后端插件经 Rust SDK 的 `write_host_log_silently(runtime, level, action, message, context)` 写统一日志中心：SDK 把日志作为 `momobako.plugin.log` 事件（载荷 `{ level, action, message, pluginId, context }`）放进这次调用的结果，调用失败时也带着。宿主收下结果时先把它们写进系统日志（`src-backend/src/services/plugin_events.rs`）：分类 `plugin.backend`，来源 `backend-plugin`，插件标识取宿主加载的插件、不信载荷自报的，调用载荷里有 `repoId` 时记在这个资源库名下；级别只认 `debug | info | warn | error`（`warning` 当 `warn`，别的当 `info`）。插件调用是一次性请求，别的种类的事件宿主不处理，丢弃，每个插件的每种事件只记一次 `pluginEventDropped`。调用失败时宿主另记一条 `callFailed`（方法和原因），插件不必再自己记。
  - Source backends may expose:
    - `filesystem.describeRepositoryState`
      - Request: `{ repoRoot, config }`
      - Response: `{ directoryMetadataByPath, quickAccess, tagGroups, smartFolders, repositoryActions, trashEntries }`
    - `filesystem.writeAssetMetadata`
      - Request: `{ repoRoot, config, path, sharedAssetId?, metadata, previousMetadata?, operation? }`
      - Used by metadata saves plus undo/redo to write source-native sidecars before the host commits its own database transaction.
    - `filesystem.writeRepositoryState`
      - Request: `{ repoRoot, config, quickAccess, tagGroups, smartFolders, repositoryActions, directoryMetadataByPath }`
      - Used by repository-level edits to write source-native top-level objects before the host refreshes its synchronized read model.
    - `filesystem.writeRepositoryStatePart`
      - Request: `{ repoRoot, config, writeId, index, last, entries }`; replaces `filesystem.writeRepositoryState` when the state does not fit in one request (see [分批交回](#分批交回)).
  - `momobako.local-filesystem` uses plugin config `fileSearchMode` (`recursive`, `ntfs`, or `everything`) to choose the file-list enumeration strategy for all local filesystem repositories; unavailable indexed modes log a reason and fall back to recursive scanning without changing sync result contracts.
  - `momobako.service.archive-preview` exposes `archive.ensurePrepared`, `archive.listDirectory`, and `archive.prepareEntryPreview`. Payloads use `archivePath` for the local source archive and `directoryPath`/`entryPath` for normalized internal paths; responses are read-only and backed by session temporary extraction cache.
  - `momobako.service.office-convert` exposes:
    - `officeConvert.ensurePreviewPdf`
      - Request: `{ repoId, entryPath, extension, sourcePath?, sourceModifiedAt?, sourceSizeBytes? }`
      - Response: `{ pdfPath, cached, converter, cacheKey, mediaType: "application/pdf", sizeBytes, modifiedAt }`
      - When `sourcePath` is omitted, the service resolves the source file from `repoId + entryPath` inside the current repository root and keeps path traversal guarded on the relative `entryPath`.
      - Converts Office files to PDF, stores the result under `{repoRoot}/.momo/cache/office-preview`, and returns the cached PDF file path.
    - `officeConvert.getRuntimeStatus`
      - Response: `{ converterMode, microsoftOffice, libreofficeSystem, libreofficeBundle, daemon, autoDownloadLibreOffice, bundledDownloadUrl }`
      - `daemon` currently includes `running`, `busy` (a conversion is under way; the helper is not asked, so `pid` and what follows from its answer are `null`), `healthy`, `helperType` (`native-stdio` or `cli`), `pid`, `sofficeReady`, `sofficePid`, `unoAvailable`, `pythonValid`, `pythonPath`, `path`, `updatedAt`, `error`, `control`, and optional `lastConvert`.
      - `daemon.lastConvert` may include `conversionMode`, so the host settings page can distinguish `uno` and `cli-fallback` conversion paths.
      - `daemon.lastSelfCheck` may include `durationMs`, `converterPath`, `converterVersion`, `samplePath`, and `pdfSizeBytes` for runtime diagnostics.
      - The bundled helper talks to the plugin only over its own stdin/stdout, one JSON line each way (at most 64 KiB); it opens no port, so no other program or web page can reach it. The plugin keeps one helper for as long as the host runs. Without a bundled helper every conversion starts LibreOffice once from the command line.
      - `ensurePreviewPdf` source rule: an absolute path to an existing file inside the repository named by `repoId`. A path written on another network share is refused without touching it, and the resolved path is checked again: a link inside the repository may lead elsewhere on this computer, not to another share. Converters write only into a subdirectory of the plugin's own `temp/office-convert`; the plugin then copies the PDF next to its place in the repository cache and renames it. The cache folder must really lie inside the repository and the cached PDF must be an ordinary file: if a link was planted there, nothing is read or written through it.
      - Microsoft Office opens documents with macros force-disabled (`AutomationSecurity = 3`, checked before opening; when it cannot be set the document is not opened). The conversion may take 22 seconds. If the Office process that the conversion itself started is still there afterwards, whether the conversion failed, ran out of time or produced its PDF, it is stopped, but only if the windows it shows are dialogs at most and it has no second document window. When the user opened something in it meanwhile, it is kept: after its own document is closed, the changed settings (macros, alerts, events) are restored and the window shown; when the script was cut off before that, the settings are restored in a separate attempt of at most 3 seconds. An Office that is kept because its windows cannot be told, or cannot be stopped or restored, is logged. PowerPoint has only one instance, so while the user has it open the conversion goes to LibreOffice instead (in every converter mode), but only to one that is installed or already downloaded; nothing is downloaded at that moment, and without one the preview fails at once and says why.
      - A document with a password fails before any converter is started and says so: one named like an OOXML format (`docx`, `xlsx`, `pptx` and their relatives) whose content is an OLE file, and a `doc` or `ppt` that says in its own header that it is encrypted. An encrypted `xls` is left to the converter, because Excel also encrypts workbooks that open without asking. Word and Excel are given a password that fits nothing, so that they report a password at once instead of asking for it; documents without one ignore it.
      - One LibreOffice conversion may take 26 seconds (the host stops waiting for a plugin after 30); after that it is stopped and reported as failed. Conversions run one at a time; one that would have less than 8 seconds left after waiting for its turn is refused, the running one goes on. Waiting for an older helper to make room counts too.
      - The managed Headless LibreOffice ends with the helper: when the plugin closes the pipe or its process dies, when a reloaded plugin starts a new helper, after ten idle minutes, or on `shutdownDaemon`. On Windows a job object enforces this even if the helper crashes; elsewhere the plugin also stops LibreOffice's process group when it has to kill the helper. What the helper writes to its error output goes to the host log.
      - After an upgrade the plugin stops the older helper that listened on a local port (found through its `pid.txt`/`port.txt`). It does so on every call before anything else, and `officeConvert.hostStarted` (its `contributes.hostStarted` method; request and response `{}`) makes that happen when the host starts instead of when somebody first opens an Office preview.
      - Windows bundled helper prefers LibreOffice Python + UNO over a pipe name chosen anew for every start (it keeps trying to connect until LibreOffice answers or the time is up), selects PDF export filters by Office family, and keeps `soffice --convert-to` as a fallback path.
      - Reports current converter selection mode, converter probes, bundled LibreOffice status, and helper daemon state.
    - `officeConvert.clearPreviewCache`
      - Request: `{ repoId }`
      - Response: `{ repoId, removed }`
      - Removes PDF preview cache files generated by `office-convert` under the current repository cache namespace.
    - `officeConvert.runRuntimeSelfCheck`
      - Request: `{}`
      - Response: `{ ok, converter, converterPath, converterVersion?, conversionMode?, samplePath, pdfPath?, pdfSizeBytes?, durationMs, error? }`
      - Generates a temporary Office sample in the plugin helper workspace, runs one real conversion through the currently selected converter, and stores the latest self-check result under `daemon.lastSelfCheck`.
    - `officeConvert.shutdownDaemon`
      - Request: `{}`
      - Response: `{ stopped, pid?, reason? }`
      - Requests the current LibreOffice helper to stop and clears runtime state for the daemon process.
  - `momobako.service.downloader` exposes:
    - `downloader.ensureRuntime`
      - Request: `{}`
      - Response: `{ runtime, downloadsDir, helperDir, downloadUrl, aria2, queueSize }`
      - Ensures the aria2 helper runtime is available and returns the current runtime snapshot.
    - `downloader.enqueueDownload`
      - Request: `{ url, destinationPath, metadata? }`
      - Response: `{ taskId, gid, status, destinationPath }`
      - Creates or resumes a managed aria2 download task.
    - `downloader.awaitDownload`
      - Request: `{ taskId }`
      - Response: `DownloadTaskRecord`
      - Waits for a managed download task to finish and returns final task state. Terminal failures are returned as task records with `status="failed"` and an `error` message, so callers can inspect the final state without losing task metadata.
    - `downloader.removeDownload`
      - Request: `{ taskId }`
      - Response: `{ taskId, removed: true }`
      - Removes a managed aria2 task and deletes its persisted task record.
    - `downloader.getRuntimeStatus`
      - Request: `{}`
      - Response: `{ runtime, aria2, queueSize, downloadsDir, downloadUrl }`
      - Returns the current aria2 runtime status without forcing a new download task.
      - The downloader manifest registers API Playground samples for the generic `getRuntimeStatus` / `ensureRuntime` / `enqueueDownload` / `awaitDownload` / `removeDownload` task methods.
  - Runtime plugin calls resolve `requires` and `optional` before dispatch. Missing or disabled required dependencies reject the call with the plugin disable reason; missing or disabled optional dependencies keep the call usable and return `runtime.degraded`, `runtime.degradationReason`, and `runtime.dependencyStatus` alongside the plugin payload.
  - `momobako.netease.source` uses `ncm-api-rs` directly for login, playlists, song URLs, details, lyrics, downloads, and cache management; `momobako.service.downloader` remains provider-neutral.
- `GET /plugins/{pluginId}:data-directory`
  - Service: `PluginService::get_plugin_data_directory`
  - Creates and returns the plugin data directory as `{ pluginId, path }`
  - The plugin manager exposes this from the plugin settings entry and shows the returned directory in the system file manager.
- `GET /plugins/{pluginId}:config`
  - Service: `PluginService::get_plugin_config`
  - Creates the plugin data directory if needed and returns `{ pluginId, dataDirectory, schema, values }`
  - `schema` mirrors `manifest.contributes.settings`; `values` contains only stored key-value entries from `config.json`.
- `PUT /plugins/{pluginId}:config/{key}`
  - Service: `PluginService::set_plugin_config_value`
  - Request body includes `{ pluginId, key, value }`
  - The host validates primitive values against declared schema fields when a matching field exists, then writes the value to `config.json`.
- `DELETE /plugins/{pluginId}:config/{key}`
  - Service: `PluginService::delete_plugin_config_value`
  - Request body includes `{ pluginId, key }`
  - Removes the stored value from `config.json`; manifest defaults remain available to the plugin manager's schema form.
- `PATCH /plugins/{pluginId}:config`
  - Service: `PluginService::update_plugin_config`
  - Request body includes `{ pluginId, set: { key: value }, remove: [key] }`
  - Validates every value first and writes `config.json` once; nothing is written when any value is rejected.
- `GET /api-design:snapshot`
  - Returns the host API test contract consumed by API Playground
  - Each endpoint includes `group`, `transport`, `method`, `path`, `summary`, and optional `pluginId`, `pluginMethod`, `requiresAuth`, and `requestTemplate`
  - `transport` is `external-http` for loopback HTTP APIs or `plugin-call` for plugin-provided API tests. The in-process application service operations are not listed: no client outside the host can call them.
  - `tests/apiDesignContract.test.ts` checks that every route of `external_api/routes.rs` is documented here and that the backend plugins' call methods are declared in their `apiTests`

### 分批交回

进程内插件和宿主之间一次收发最多 4 MiB，一个列表或表最多 65536 项，最多套 64 层（Mutsuki 的线协议）。可能超过的来源方法分批交，进程插件没有这个限制，也用同一套写法。

- `filesystem.listFiles`、`listTree`、`listDirectory` 和 `describeRepositoryState` 的请求可以带 `page: { cursor?, maxBytes, limit }`。宿主每次都带，第一次没有 `cursor`；`maxBytes` 是 2 MiB，按序列化后的字节算，`limit` 是 20000 项。
- 插件看到 `page` 时答复 `{ entries, nextCursor? }`，没有 `nextCursor` 就是交完了。单独一项就超过 `maxBytes` 的自己占一批；连一次收发都装不下的，插件报错并写明是哪一项。
- 分批的 `listTree` 交平的列表：每项是 `{ path, label, fileCount?, children: [] }`，上级在下级以前，同级按显示的顺序；上级是 `path` 去掉最后一段。宿主拼成树。上级没有列出来就报错。
- 分批的 `describeRepositoryState` 每项是 `{ list, key?, value }`：`list` 是不分批时的字段名，`key` 只有 `directoryMetadataByPath` 用（文件夹路径）；同一个 `list` 里有的带、有的不带就报错。同一个 `list` 里按原来的顺序。
- `cursor` 只对这个插件有意义。第一次请求时插件列完整份留在内存里，后面的批从这一份里取，所以途中有增删也不会错位。交完、同一个请求又从头开始、放了 5 分钟没人取、或者留着的超过 8 份时它最久没人取，这一份就丢掉。游标认不出来时错误以 `momobako.page_lost` 开头，宿主从头再列：同步计入一次同步最多三遍的上限；别的地方最多也是三次。
- 旧写法照样能用。请求没有 `page` 的，插件整份交回，形状和以前一样；插件不认识 `page`、整份交回的，宿主照收。
- 宿主同一时间只让一处取同一份列表。取的途中能取消。已知情况：占着写锁的同步碰上别处正在取同一份列表时，要等那一份全部取完才轮到，这段时间别的写操作也跟着等。按路径去重，留先到的；游标没有前进、有下一批却没带来新内容、或者超过 10000 批，都报错。整份收齐以前不拿来判断文件丢没丢。
- `filesystem.listDirectoryPage` 不用 `page`，仍然按 `offset`、`limit`。插件装到 2 MiB 就停，`totalEntries` 照实报，并带 `nextOffset`；宿主接着取，直到凑满 `limit` 条。
- 写仓库状态时，装得进一次请求（2 MiB、每个列表 20000 项以内）的仍然整份发 `filesystem.writeRepositoryState`。装不下的发 `filesystem.writeRepositoryStatePart`：`writeId` 每次写都不同，`index` 从 0 起连续，`entries` 和分批的 `describeRepositoryState` 同形（没有 `trashEntries`），最后一批 `last` 是 `true`。插件把前面的放在内存里，收到最后一批才写文件；中途断了什么都没写。缺了批次、放了 5 分钟的报错。插件不支持这个方法时，宿主改为整份发一次，还是超限就把原因报给用户，这次修改不保存。
- Rust SDK 的 `pages` 和 `state` 模块做完了上面插件这边的事。任何方法的答复超过一次收发的上限时，SDK 交回写明方法和原因的错误，不会交一个空的答复。

### 插件权限

宿主按 `manifest.json` 的 `permissions` 放行，写在 `plugin.toml` 里的 `permissions.effects` 只用于和动态库的握手核对，不作放行依据。检查在调用发给插件以前做（`src-backend/src/services/plugin_permissions.rs`），所有插件一样，内置插件没有例外。缺权限时返回 `插件调用失败（momobako.permission_denied）：…`，写明缺哪个权限，同时记日志 `plugin.runtime / permissionDenied`；插件不会收到这次调用。

「任一」表示声明其中一个就够；一次调用命中多行时每行都要满足。

| 宿主给的能力 | 触发条件 | 需要的权限 |
| --- | --- | --- |
| 来源读取 | `filesystem.ensureAttachable`、`listFiles`、`listTree`、`listDirectory`、`listDirectoryPage`、`statEntry`、`describeRepositoryState` | `filesystem:read` |
| 来源写入 | 其余 `filesystem.*`，包括以后新增的方法 | `filesystem:write` |
| 资源库或本机文件路径 | 载荷有 `repoRoot`、`archivePath`、`sourcePath`、`absolutePath`，或 `entries[].absolutePath`；带 `repositoryId` 的调用会注入 `repoRoot`，同样算 | `filesystem:read` 或 `readRepository` 任一；只有 `archivePath` 时 `readArchive` 也可以 |
| 播放准备、歌词 | `contributes.source.media` 的 `preparePlaybackMethod`、`resolveLyricsMethod`，以及 `refresh-playback` 条目动作 | `filesystem:read` |
| 下载、清理缓存 | `contributes.source.media` 的下载和清缓存方法，以及 `download-entry`、`download-directory`、`clear-cache` 条目动作 | `filesystem:write` |
| 写入位置和宿主管理的缓存目录 | 载荷有 `destination`、`destinationPath` 或 `managedCacheRoot` | `filesystem:write` |
| 查看登录状态 | `contributes.source.authentication.statusMethod` | `credential:read` |
| 登录、退出、迁移凭据 | 其余认证方法和其余 `auth.*` | `credential:write` |
| 来源配置里的凭据 | 载荷 `config` 的任何一层（含数组里的对象）有非空的凭据字段：键名含 `cookie`、`password`、`secret`、`credential`，或以 `token` 结尾 | `credential:read` |
| 已有元数据 | `contributes.metadataDefaults.action` 和 `metadata.defaults.batch` | `readMetadata` |
| 元数据候选和默认值 | 上一行的方法、`contributes.parser.action`、`metadata.candidates.batch`、元数据查询方法 | `writeCandidates` |
| 元数据查询 | `contributes.provider.lookup.action` 和 `provider.*` | `useProvider` |
| 界面调用里的素材快照 | `ui.data`、`ui.event` 带素材 | `readMetadata` |
| 界面调用交回的候选动作 | `metadata.update`、`entry.rename`、`entry.move` | 依次是 `writeCandidates`、`suggestRename`、`suggestMove` |
| 宿主长任务：准备播放、生成缩略图 | 进程内插件经任务网关提交。资源库要合下面的「任务能用谁的资源库」 | `filesystem:read` 或 `readRepository` 任一 |
| 宿主长任务：存、清除自定义缩略图 | `momobako.thumbnail.request` 的 `action` 是 `save` 或 `clear` | 上一行的，加 `filesystem:write` |
| 宿主长任务：从网上取封面 | `momobako.thumbnail.request` 写了 `sourceUrl` | 上面两行的，加 `network` |
| 宿主长任务：收集 `momobako.entry.gather` | 同上，网址由宿主联网取，不论这次有没有网址都要。资源库要合「任务能用谁的资源库」 | `network` 和 `filesystem:write` |
| 宿主长任务：下载歌单 `momobako.playlist.download` | 同上，由宿主代为联网和写文件。`sourceRepositoryId` 只能是自己这个来源插件的资源库，写了别的、没写或找不到就整批拒绝 | `network` 和 `filesystem:write` |
| 宿主长任务：取用 `momobako.entry.take` | 同上。`items[].download` 只能写自己的插件编号，写了别的插件就整批拒绝 | （`filesystem:read` 或 `readRepository` 任一）和 `filesystem:write` |
| 宿主长任务：其余 `momobako.*` 任务（资源库和条目的增删改、导入、同步） | 同上，资源库要合「任务能用谁的资源库」。一批里有一个不允许就整批拒绝；宿主不认识的协议一律拒绝 | `filesystem:write` |
| 查询和取消宿主长任务 | 只能操作本插件提交的任务，别的任务返回 `momobako.permission_denied` | 不用声明 |
| 宿主资源网关（Mutsuki `PluginResourceGateway`） | 宿主没有提供，一律返回 `plugin.capability_unavailable` | 无 |
| 日志事件 `momobako.plugin.log` | 来源由宿主写，插件不能冒充别的插件；别的事件丢弃 | 不用声明 |
| 插件自己的数据目录和配置 | 每次调用都带 | 不用声明 |

#### 任务能用谁的资源库

来源资源库的读写由宿主带着它的配置和凭据去调来源插件，所以有权限也不能拿别人的来源资源库提交任务。任务网关在提交时照执行时的请求结构读载荷，有一个任务不合就整批拒绝，记日志 `plugin.runtime / permissionDenied`，`reason` 写明原因；读不懂的载荷和找不到的资源库也拒绝。宿主自己提交的任务（用户在界面里点的）不受影响。

新建、导入、挂载和换位置要看文件夹里的元数据，排队时可能被改掉，所以轮到执行、拿到写锁以后用同一个判断再查一次，不合的任务失败，日志同上。新建、导入和挂载查的就是接着要登记的那一份编号、路径和来源，查完文件夹再变也不影响这一次。

| 任务 | 能写谁的 |
| --- | --- |
| `playback.prepare`、`thumbnail.request`、`repository.sync`、`repository.relocate`、`entry.gather`、`eagle.import`、`entry.copy`、`entry.move`、`entry.delete` | `repoId` 是本机资源库（`momobako.local-filesystem`），或自己这个来源插件的资源库 |
| `repository.create`、`repository.import`、`repository.attach` | 打开这个位置会用到的来源插件是本机文件系统或自己：写明的 `backendPluginId`、没写时按路径推出来的、文件夹里 `.momo` 的元数据写着的，三处都看。这个路径已经登记，或者会当成某个资源库搬了家时，那个资源库也要合上一行。检查和执行用同一份算好的编号、路径和来源；`xxx://` 的地址先认来源，不当成本机文件夹 |
| `playlist.download` | `sourceRepositoryId` 只能是自己的来源资源库 |
| `entry.take` | `items[].download.pluginId` 只能是自己。没有下载的只读本机已有的文件，不用凭据，资源库不限 |
| `repository.action.run` | 只改宿主数据库里的元数据，不调来源插件，资源库不限 |

`preview:read`、`external-api:*`、`network:localhost`、`process` 没有对应的宿主能力，目前只展示。`readArchive`、`suggestRename`、`suggestMove` 只在表里写到的地方起作用；`manifest-only` 插件不执行，写了也没有东西可拦。

早先的几个任务已经去掉，再提交按不认识的协议拒绝：`momobako.entry.import` 和压缩包取出改用 `momobako.entry.gather`（`files` / `archive` 来源），资源库导出改用 `momobako.entry.take`（空路径是整个资源库）。清单里原来只写了 `filesystem:write` 的插件，改用收集时要补上 `network`。

批量流程遇到没有权限的插件时跳过它，不影响其他插件：同步补默认元数据时略过这个插件，解析器候选把原因记进这些素材的 `failures`。

**宿主拦不住的**。权限只管宿主交出去的数据和代插件做的事，不是沙箱：

- 独立进程和进程内动态库都以当前用户的身份运行，能自己联网、读写文件、起子进程、读系统凭据库。没有声明 `network`、`filesystem:*`、`process` 或 `credential:*` 不等于做不到。
- 调用信封里有 `serviceRootDir`。服务目录里有别的插件的数据、资源库登记信息和外部程序的钥匙（Windows 上按当前用户加密，但插件和主程序是同一个用户，解得开），宿主拦不住插件去读。
- 进程内动态库和宿主在同一个地址空间，理论上能绕过任何检查，所以只收内置插件。
- 宿主只看载荷里约定的字段。把路径或凭据放进自定义字段（例如素材元数据）时识别不出来。

界面上不能把没有声明的权限写成「不能联网」「不能读文件」。

### 进程插件的重启

`process` 插件的进程退出，或者因为一次调用超过 30 秒、响应不是合法的 JSON 响应、响应编号对不上被宿主结束后，不用整体重载，下一次调用会重新拉起进程。

- 正在执行的那次调用返回 `momobako.process_exited`、`momobako.process_timeout` 或 `momobako.process_invalid_response`。插件可能已经做了一部分，宿主不重放。
- 响应读不懂时也换进程，因为真正的响应可能还留在管道里，会被下一次调用读到。响应超出大小不换进程：那一行已经读完丢掉，收发没有错位。
- 当时在排队的调用没有发出去，返回 `momobako.process_queue_aborted`，由调用方决定要不要重试。
- 10 分钟内第 1 次失败后立即可以重启，之后依次要等 1、2、4、8 秒；等待期内的调用马上返回 `momobako.process_backoff`，不占线程。启动失败也算一次。
- 10 分钟内第 6 次失败后不再重启：插件列表里 `status` 是 `unavailable`，`disableReason` 写明原因，普通调用和界面调用都返回 `momobako.process_unavailable`。被禁用、依赖不满足的插件不算这一类：普通调用返回 `plugin call blocked by dependency status: …`，界面调用返回 `momobako.plugin_unavailable`。启停插件、改插件配置、安装或删除插件都会重载，重载后重新计数。
- 日志在 `plugin.runtime` 分类：`processExited`、`processRestarted`、`processRestartLimit`。

进程内插件和宿主在同一个进程，没有重启这回事。

### 插件界面调用

- `PluginService::call_plugin_ui(request, cancellation)`，只有宿主进程内能用，不经过 `POST /plugins:call`。它会阻塞到有结果、超时或取消，要在后台线程里调。
- 插件在清单里声明处理能力，写法和 `provider.lookup.action` 一样，方法名固定；没有声明的一种不能调。`manifest-only` 插件不能用。进程内插件还要在 `plugin.toml` 的协议里登记同名方法。

```json
{ "contributes": { "uiHandler": {
  "data": { "action": "ui.data" },
  "event": { "action": "ui.event" }
} } }
```

- 宿主的请求：`{ pluginId, kind: "data" | "event", repoId, uiId, instanceId, requestId, assetId?, query?, state?, event?: { name, args } }`。`event` 类必须有 `event`，`data` 类不能有。`open`、`play`、`select`、`filter`、`refresh` 由宿主自己处理，发到这里会被拒绝。
- 插件收到的载荷：`{ repoId, uiId, instanceId, requestId, asset?, query?, state, event? }`。`asset` 由后端按 `assetId` 从 `repoId` 的库里现查，不接受调用方传入：`{ id, kind, name, extension, size, modifiedAt, rating, tags, progress, fields }`，`name` 是去掉扩展名的显示名，`fields` 只含该类型在 `libraryKind.fields` 里声明而且有值的字段，字段名或值的任何一层有下一条列出的来源配置键或凭据键时，整个字段去掉。素材不在这个资源库里时拒绝。`progress` 取自 `listeningProgress`。
- 请求里没有来源配置和凭据：不接受 `repositoryId`，不注入 `config` 和 `repoRoot`；`query`、`state`、`event.args` 里任何一层出现 `config`、`backendConfig`、`sourceConfig`、`repoRoot` 或上表的凭据键就拒绝。例外是 `state` 最外层的凭据键：设置界面的草稿和配置字段同名，字段可以叫 `token`，宿主把这几项去掉再发，其余照常。插件自己的配置照旧在 `runtime.pluginConfig` 里。
- 插件的响应：`{ data?, actions?, error? }`。`error` 是文字或 `{ code?, message }`。`actions[]` 每项是 `{ kind, assetId, args? }`，`kind` 只有 `metadata.update`、`entry.rename`、`entry.move`，`assetId` 必须属于 `repoId`，一次最多 200 个。只有 `event` 的响应能带动作，`data` 的响应带了就整个作废，因为用户没有操作；这一步只校验、检查权限并对照现状，不执行（见下面「候选动作」）。插件可以在响应里带回 `instanceId` 和 `requestId`，对不上就当过期丢弃。
- 宿主的返回：`{ instanceId, requestId, data?, actions, error? }`，`actions` 是给用户确认的清单；调用本身失败时返回 `{ code, message }`。
- 事件的 `args` 是数组，按模板里写的次序。响应带 `data` 时直接换掉界面现在的数据；几个请求在途时以更晚发出的为准，先发出的后到不会盖回去。
- 查资源库只读，不重建也不升级：`.momo` 里的数据库或元数据文件缺失、数据库损坏或版本旧时返回 `momobako.ui_repository_unavailable`，要先在应用里打开这个资源库完成重建。
- 时限是 3 秒，从进入后端算起，含查素材、等数据库的锁和排队。查资源库前后和等锁期间都会检查取消和时限。超时或取消后立即返回，晚到的结果丢弃，不结束插件进程，也不重发。
- 请求和响应的 JSON 都有上限，分别是 256 KB 和 1 MB。进程插件的响应边读边数，超出部分不进内存。
- 界面调用不和普通调用共用通道，互不排队。每个插件最多两个界面执行单元，按需启动：进程插件是同一个可执行文件的另外的进程，进程内插件是同一个库的另外的会话。平时只用一个；它卡在已经超时或取消的调用上，或者队首的调用等了超过 300 毫秒，就开第二个，开了以后一直留着。两个都卡在超时或取消的调用上时新的界面调用马上返回 `momobako.ui_busy`。排队上限 32 个。
- 两个执行单元各自计失败次数。在退避或已经放弃重启的单元不取调用，由另一个来跑；没有能跑的单元时才返回 `momobako.process_backoff` 或 `momobako.process_unavailable`，不会为了绕过退避另开单元。

候选动作：

| `kind` | `args` | 限制 |
| --- | --- | --- |
| `metadata.update` | `{ fields: { 字段: 值 } }` | 只能写候选能写的字段：通用字段和库类型在 `libraryKind.fields` 里声明的；评分、标签、注释不行 |
| `entry.rename` | `{ name }` | 不带扩展名，扩展名不变 |
| `entry.move` | `{ directory }` | 资源库内的相对路径，根目录是空串；文件夹要已经存在 |

- 后端对照资源库现在的值做成清单 `{ kind, assetId, name, path, changes: [{ field, before, after }] }`，本来就是这样的动作去掉。改名的 `field` 是 `name`，移动的是 `directory`。有一个动作不合格，整个响应作废。
- 宿主列出「旧值 → 新值」请用户确认。确认后调 `PluginService::apply_plugin_ui_actions(repo_id, plugin_id, actions)`：执行前逐个核对现在的值，和 `before` 不一样的不动。挨着的改名合成一次批量改名，所以集数顺延（01→02、02→03）和互换名字都能做。返回 `{ done: [{ action, assetId, path }], failures, operationId? }`，一个失败不影响其他的。`assetId` 和 `path` 是做完以后的：非本地资源库改路径会换素材编号，同一素材的后续动作用新的。
- 整批是一件操作，撤销用 `operationId`，见 Operation Record API。

谁可以用：

| 来源（宿主写入的 `provenance` 和 `trustLevel`） | 条件 |
| --- | --- |
| 官方：`bundled` 且 `trusted` | 声明了处理能力；素材和动作按权限表检查 |
| 用户安装：`user-installed` | 同上，权限表已经执行，所以开放。它的进程没有沙箱，见上面「宿主拦不住的」 |
| 其他（插件目录根下的旧包、没打包的目录） | 不开放，返回 `momobako.ui_untrusted`。宿主没有校验过这些包，清单里自己写的 `provenance` 和 `trustLevel` 不算 |

限制：

- 界面进程和普通调用的进程不共享内存，插件不能靠内存里的状态在两边传东西，要写进自己的数据目录。进程内插件的两个会话共享静态变量，处理函数要能并发执行。
- 宿主不能中断已经开始的插件代码。进程插件的界面进程卡满 30 秒会被结束，下一次调用重新拉起，按上面的次数限制；进程内插件只能弃用那个会话、另开一个，卡住的线程留到它自己返回，10 分钟内弃用 6 次以后界面调用不可用，直到重载。

| 错误码 | 含义 |
| --- | --- |
| `momobako.ui_invalid_request` | 请求不合合同，或带了来源配置、凭据，或超出大小 |
| `momobako.ui_unsupported` | `manifest-only`，或没有声明这种处理能力 |
| `momobako.ui_untrusted` | 来源没有校验过 |
| `momobako.ui_asset_not_found` | 素材不在这个资源库 |
| `momobako.ui_repository_unavailable` | 资源库的存储缺失、损坏或版本旧，要先重建或升级；界面调用不做这件事 |
| `momobako.ui_timeout`、`momobako.ui_cancelled`、`momobako.ui_busy` | 超时、取消、没有空闲的执行单元 |
| `momobako.ui_stale_response`、`momobako.ui_invalid_response`、`momobako.response_too_large` | 响应过期、不合合同、超出大小 |
| `momobako.plugin_unavailable`、`momobako.plugin_call_failed`、`momobako.permission_denied`、`momobako.process_*` | 插件停用或未加载、插件自己报错、缺权限、进程问题 |

## Cache API

- `GET /repositories/{repoId}/cache`
  - Service: `RepositoryQueryService::get_cache_snapshot(repo_id)`; implementation `src-backend/src/services/repository/cache_usage.rs`
  - Returns `{ repoId, entries }`; each entry is `{ kind, label, path, files, bytes, modifiedAt }`, measured on disk: `thumbnails` is the repository thumbnail cache, `cache/<name>` is one subdirectory of `.momo/cache` (Office preview PDFs, 网易云 playback cache, download staging, …), and `cache` collects loose files directly under `.momo/cache`
  - There are no in-memory metadata or query caches to report
