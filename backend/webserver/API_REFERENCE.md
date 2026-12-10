# EDMS Backend API Reference — Test View, Collections, Dashboard

Base URL: `http://localhost:3000` (same whether running via `cargo run` or Docker).

---

## Running it

### Option A — plain Docker
```bash
cd backend
docker build -f webserver/Dockerfile -t edms-local .
docker run -d --name edms-local -p 3000:3000 edms-local
```
No data persistence — every `docker run` starts fresh. Fine for quick checks.

### Option B — Docker Compose (recommended, persists data across restarts)
```bash
cd backend
docker compose up --build -d
```
Stop it with `docker compose down`. `edms.db` lands at `backend/webserver/data/edms.db` on your host — you can open it directly with any SQLite tool (Docker auto-creates that folder, no manual setup needed). `edms_data`/`edms_root` persist via named Docker volumes (not directly browsable as host folders — use `docker cp` to pull files out if you need to look at them).

To wipe everything and start fresh:
```bash
docker compose down -v
rm -rf webserver/data
```

> **Two things worth knowing if you're on an older checkout:**
> 1. `edms.db` used to be bind-mounted as a single file (`./webserver/edms.db:/app/edms.db`) rather than a directory. On Docker Desktop for Windows, single-file bind mounts don't reliably sync writes back to the host — the container ran fine, but the host-side copy silently stayed empty forever. Mounting a directory instead fixed it.
> 2. Separately, any endpoint that opens its own SQLite connection per request (not the app's shared one — e.g. collections, tags) could fail with `CannotOpen` under Docker specifically, even after fix #1. Docker Desktop for Windows bind mounts don't reliably support the shared-memory locking WAL mode needs for a second connection to the same file. Fixed by switching `journal_mode` to `DELETE` in `base.rs`.

### Option C — native (Rust toolchain required)
```bash
cd backend/webserver
cargo run --bin rust-webserver
```

### Inspecting the data directly (no SQLite CLI needed)
```bash
python -c "import sqlite3; c = sqlite3.connect('webserver/data/edms.db'); print(c.execute('SELECT * FROM endpoints').fetchall())"
```
Swap the table name (`endpoints`, `tags`, `bookmarks`, `history`, `collections`) or the db path as needed. For a collection's own file, pull it out of the volume first: `docker cp backend-webserver-1:/app/edms_root/storage/collections/<name>.sqlite .` then point the same command at it (table name is `membership` there).

---

## The one rule that matters for WebSocket routes

**WebSocket only notifies — REST delivers the actual data.** Every WS connection below streams messages shaped like:
```json
{ "type": "event", "event": { "type": "<EventName>", "payload": { ... } } }
```
Treat these as "something changed, go re-fetch," not as the final source of truth for anything except live progress (test timers).

---

## Views

Static, no-param metadata routes — mostly a place for the frontend to sanity-check which view it's on.

| Method | Path | Type | Notes |
|---|---|---|---|
| GET | `/home` | REST | `{"view":"home", ...}` |
| GET | `/test-view` | REST | `{"view":"test-view", ...}` |
| GET | `/list-view` | REST | `{"view":"list-view", ...}` |

---

## Instance ID

| Method | Path | Notes |
|---|---|---|
| GET | `/instance` | `{ok, instance_id, created_at}`. A UUID that tells the cloud which EDMS this is. Made on first start and kept in `instance.json` at the top of the storage folder, so it survives restarts and rebuilds; deleting that file gives a new ID. Not a secret and not a login. Takeouts and exports don't include it. **500** if the file is damaged (it is never overwritten) |

## Sharing

| Method | Path | Body | Notes |
|---|---|---|---|
| POST | `/share/prepare` | `{"type":"collection"\|"repo"\|"webview","name"}` | Exports it (the two-way format), zips it and sends the zip to the Relay Server's outbox. **202** `{job_id, file, endpoints, members_without_endpoint}`; follow `GET /jobs/:id` (op `share_prepare`), whose result has `file`, `bytes`, `size`, `files_in_zip` and `export` (`endpoints`, `missing_eqp_data`). Then send `file` with the Relay's `POST /share/send`. The temporary export is removed afterwards. **400** unknown or empty item; **503** the Relay isn't answering. An export job runs as part of it, so it also shows in `/jobs`. The Relay's address is `EDMS_RELAY_URL` (default `http://localhost:3001`) |

The zip holds the export's contents at the top, so the receiver imports it as it is: put it in `storage/imports/compressed/{collections,repo,webview}/` and call that type's import route with `{"zip": "<file>"}`.

The rest of these are called by the Relay during a share through the cloud (see `relay/README.md`):

| Method | Path | Notes |
|---|---|---|
| GET | `/share/meta?type=&name=` | `{ok, share}`: size, type, annotation, tags, segments and method counts, reported to the cloud before a share. **400** unknown name |
| POST | `/share/inbox/:type/:file` | A received zip, as `application/zip`, into `storage/imports/compressed/{collections,repo,webview}/`. It is not imported. **201**; **200** the same file again; **409** a different file of that name; **413** over 2 GB |
| POST | `/share/events` | A JSON object, added to `share-audit.log` at the top of the storage folder with the time |
| GET | `/share/audit` | The share log, newest first (last 200) |

## Endpoints

The only way endpoint definitions currently enter the system — Import (below) extracts files to disk but does not create DB rows yet.

| Method | Path | Body | Notes |
|---|---|---|---|
| POST | `/endpoints/create` | `{"endpoint_id","endpoint_str","annotation"?,"method"?}` | `method` optional — one of `GET/POST/PUT/PATCH/DELETE` if given; an endpoint created without one shows as unclassified in the CRUD Operations dashboard breakdown. Rejects a duplicate `endpoint_id` cleanly (400, not a 500) |
| POST | `/endpoints/:endpoint_id/delete` | — | Does **not** cascade — orphaned bookmarks, collection memberships, and history/request/response data can be left behind (see Known limitations) |
| POST | `/endpoints/:endpoint_id/annotation` | `{"annotation"}` | Sets/replaces the endpoint's annotation after creation (previously create-time-only). 404 if the endpoint doesn't exist. Broadcasts `EndpointAnnotationUpdated` on the shared WS channel (same one `/test-view/run` uses) so open List/Test Views know to re-fetch |
| GET | `/endpoints/lookup?endpoint_str=&method=` | — | Looks up an endpoint by its exact `(endpoint_str, method)` pair — lets a caller check "does this already exist" before deciding whether to pass an existing `endpoint_id` vs. let a fresh one get allocated. 404 if none exists |

## EQP report export

| Method | Path | Body | Notes |
|---|---|---|---|
| POST | `/reports/:endpoint_id/export` | `{"format":"pdf|html|md","output_filename"?}` | Reads the EID's request, response, and header JSON files from the configured `edms-data/storage/globalEQPData/` folder, combines them with endpoint metadata and tags, and sends the resulting payload to the compute converter. Missing, unreadable, or invalid QP JSON files become null in the affected field; available fields and other QPs still export. Returns `202 Accepted`; the timestamped file is written under `edms-data/takeout/PDF`, `HTML`, or `MD`. |

---

## Test View

| Method | Path | Type | Body / Notes |
|---|---|---|---|
| GET | `/test-view/endpoints/load` | WS | Sends a snapshot of all endpoints on connect, then streams events |
| GET | `/test-view/:collection/bookmarks/load` | WS | Same, for a specific collection's bookmark set — see the multi-collection redesign note below |
| GET | `/test-view/history/load` | WS | Same, for history — sends `{"type":"snapshot","history":[{"id","endpoint_id","action","details","timestamp","base_url"}]}` on connect, then streams events |
| GET | `/test-view/run` | WS | Send `{"type":"run_test","payload":{"endpoint_id"?,"endpoint_str","method","body","timeout_ms","tick_interval_ms","headers"?,"annotation"?}}` to start a test. **`endpoint_id` is optional as of 2026-09-08** — an endpoint is only created the moment it's tested: omit it to auto-allocate a fresh canonical EID, pass an existing one to re-test it (the common case), or a not-yet-existing one to create it with that exact id. `endpoint_str` is always required (used to create the row if it doesn't exist yet; ignored — the stored value wins — if it does). `annotation` is used only when this run creates a new endpoint. Streams `TestStarted` → `TimerTick`s → `TestFinished`/`TestTimeout` |
| POST | `/test-view/stop` | REST | Body `{"endpoint_id","request_number"}` — cancels the app's tracking of an in-flight test (does not kill the underlying HTTP call already running) |
| GET | `/test-view/history/cards` | REST | History card data in ONE response, aggregated in the backend (no per-card calls): `{"ok":true,"count","cards":[{"endpoint_id","method","endpoint_str","base_url","path","last_run","runs","qp_count","tag_count"}]}`. One card per endpoint (not per run), newest `last_run` first. `base_url` is scheme + host (+ port) of the endpoint, e.g. `https://api.microsoft.com` (`null` if the endpoint string is not an absolute URL); `path` is the rest of `endpoint_str`; `runs` = history entries, `qp_count` = QP pairs, `tag_count` = tags. `method`/`endpoint_str` are `null` only if the endpoint row is missing (deleting an endpoint removes its history, so its card goes too) |
| POST | `/test-view/save/history` | REST | Body `{"endpoint_id","action","details"}` — manual history entry (History also now auto-records on every completed test, no manual call needed for that case) |
| POST | `/test-view/save/bookmark` | REST | Body `{"collection","endpoint_id","notes"}` — bookmarks into the named collection. `collection` is required (400 if missing) — as of 2026-09-22 there's no more implicit "loaded" collection to fall back to |
| GET | `/test-view/:collection/add` | WS | Send `{"endpoint_id"}` — bookmarks into the named collection. `:collection` is always a real collection name now, no more `active` alias |
| GET | `/test-view/:collection/delete` | WS | Send `{"endpoint_id"}` — removes the bookmark entirely (does not touch collection membership) |
| GET | `/test-view/:endpoint_id/request/:request_number` | REST | Fetch a saved request body |
| GET | `/test-view/:endpoint_id/response/:request_number` | REST | Fetch a saved response body |
| GET | `/test-view/:endpoint_id/headers/:request_number` | REST | Fetch saved headers — body is `{"request_headers":{...},"response_headers":{...}}` |
| GET | `/test-view/:endpoint_id/qps` | REST | Lists every QP pair (test run) saved for this endpoint, oldest first: `{"ok":true,"qps":[{"request_number","method","timestamp","status_code","response_time_ms"}]}`. `status_code`/`response_time_ms` are `null` if the response hasn't landed yet |
| POST | `/test-view/:endpoint_id/qps/create` | REST | Creates a QP pair by hand — no real HTTP test runs. Body: `{"method","request_body","response_body"}` (the two bodies are JSON-encoded strings, same shape a saved file already round-trips as). Writes the request/response files directly, plus an empty headers file (`{"request_headers":{},"response_headers":{}}`) so `GET .../headers/:n` doesn't 404 for it. `status_code`/`response_time_ms` are left `null` — there's no real response. 404 if the endpoint doesn't exist. Response: `{"ok":true,"request_number"}`. Broadcasts `QpCreated` on the shared WS channel |
| POST | `/test-view/:endpoint_id/qps/:request_number/update` | REST | Overwrites an existing QP's request/response bodies in place. Body: `{"request_body","response_body"}`. Leaves `status_code`/`response_time_ms` and the headers file untouched. 404 if that QP doesn't exist. Broadcasts `QpUpdated` on the shared WS channel |
| POST | `/test-view/:endpoint_id/qps/:request_number/delete` | REST | Deletes one QP pair — its `request_metadata`/`response_metadata` rows and the three saved JSON files (request/response/headers). 404 if it doesn't exist. Broadcasts `QpDeleted` on the shared WS channel (same one `/test-view/run` uses) so open views know to re-fetch the list above |
| POST | `/test-view/:endpoint_id/qps/delete` | REST | Deletes several QP pairs of one endpoint in one call. Body: `{"request_numbers":[1,3,5]}`, the numbers as they are now. The remaining QPs are renumbered once, at the end, so every number means what the caller sees (one call per QP cannot do that: each delete renumbers the others). All or nothing: if any number does not exist the answer is a 404 with `missing` and nothing is deleted. 400 for an empty list or a number below 1. Response: `{"ok":true,"deleted":[1,3,5]}`. Broadcasts `QpDeleted` for each QP deleted |
| POST | `/test-view/history/delete` | REST | Deletes History cards in one call. Body: `{"endpoint_ids":["E0001-AAA","E0002-AAA"]}`. A History card is one endpoint and the QPs behind its ellipsis are that endpoint's runs, so this removes the endpoint's History rows **and all of its QPs** (rows, the three saved files each, collection sizes, duplicate memory). The endpoint itself stays. Only endpoints that have a History card are touched: an id with no History is listed in `not_in_history` and its QPs are left alone (not an error, so repeating the call is harmless). 400 for an empty list, a blank id or an unsafe id. Response: `{"ok":true,"deleted_rows","endpoints_cleared","qps_deleted","not_in_history":[...]}`. Broadcasts `QpDeleted` for each QP removed and one `HistoryUpdated` with the History rows left (nothing if no row was removed) |
| POST | `/test-view/history/clearall` | REST | Wipes all history |
| POST | `/test-view/:collection/bookmark/clearall` | REST | Wipes that collection's bookmark set only, not every collection's |

**Bookmarks ↔ Collections — multiple collections at once (redesigned 2026-09-22):**

Previously, "active bookmarks" was the draft state of whichever single Collection was loaded into one shared server-side value (`active_collection`) — only one collection could ever be loaded anywhere, for every connected client at once, so opening a second collection in another tab silently evicted the first. Now every bookmark route takes the collection explicitly (path param or body field), and the central `bookmarks` table's `folder` column holds the real collection name directly instead of one shared `__active__` bucket. Two tabs can have two different collections open with no interference, and two tabs on the *same* collection both see the same live updates via `BookmarksUpdated`/`CollectionMembershipUpdated`, which now carry a `collection` field to filter by. There's no more "load a collection first" gate, and no more session-backup mechanism — nothing is shared, so nothing needs backing up when switching.

| Method | Path | Type | Notes |
|---|---|---|---|
| GET | `/bookmarks/:collection/load` | WS | Snapshot of that collection's bookmark count, then streams events. Pure read now — no wipe, no copy, no backup |
| POST | `/bookmarks/:collection/:endpoint_id/save` | REST | Persists a bookmarked endpoint's membership (EID + timestamp only) into the named collection. 400 if `:endpoint_id` isn't currently bookmarked there. Broadcasts `CollectionMembershipUpdated { collection }` — previously this emitted nothing at all, so no other tab could ever know a save/unsave happened |
| POST | `/bookmarks/:collection/:endpoint_id/unsave` | REST | Drops that endpoint's membership from the named collection — **stays bookmarked** afterward, only the collection membership is removed. Same new broadcast as save |

`GET /test-view/:collection/bookmarks/load`'s snapshot carries `"collection": <name>` and, per bookmark entry, `"in_collection": true/false` (cross-referenced against that collection's own membership set) and `"updated": <timestamp>`.

**Cascades that come with storing bookmarks centrally by folder name, not a per-collection file:** deleting a collection also deletes its bookmarks (`DELETE FROM bookmarks WHERE folder = ?`); renaming a collection also renames its bookmarks' folder value, so they stay attached; deleting an endpoint also deletes all of its bookmarks, across every collection it was bookmarked into. None of these existed before this redesign — a deleted/renamed collection, or a deleted endpoint, used to leave orphaned rows behind.

---

## Collections (per-collection files)

Each collection is its own real file (`storage/collections/{name}.sqlite`), holding just `endpoint_id` + `added_at`. The endpoint's actual data always stays in the central `endpoints` table — Collections never copies it. **A collection is always created empty** — the only way an endpoint becomes a member is the bookmark flow above (`/bookmarks/:collection/:endpoint_id/save`); there is no longer a direct "add any endpoint to any collection" route.

| Method | Path | Body | Notes |
|---|---|---|---|
| POST | `/collections/create` | `{"name","annotation"?}` | Creates the catalog row + the real file, empty. `annotation` is optional |
| GET | `/collections/list` | — | All collections, each with `annotation` (`null` if unset), `endpoint_count` and `size_bytes` (`null` if the collection has no file yet) |
| GET | `/collections/:name` | — | One collection's catalog row, including `annotation`, `endpoint_count` and `size_bytes`; 404 if missing |
| POST | `/collections/:name/rename` | `{"new_name"}` | Renames the catalog entry + moves the file; rejects a name collision cleanly, no data loss |
| POST | `/collections/:name/annotation` | `{"annotation"}` | Sets/replaces the collection's annotation. 404 if the collection doesn't exist |
| POST | `/collections/:name/delete` | — | Removes the catalog row + deletes the file |
| POST | `/collections/:name/endpoints/remove` | `{"endpoint_id"}` | Direct removal stays available — removal doesn't carry the same "must be deliberately curated via testing" risk as addition |
| GET | `/collections/:name/endpoints` | — | Lists members with `added_at` |
| POST | `/collections/:name/tags/import` | `{"tags":[...],"export_existing_tags"?}` | The "Add to Collection" move flow — finds every endpoint carrying any of the given tags (read-only against the central tags table), adds them as members of this collection, and — if `export_existing_tags` is true — copies each one's current tags into this collection's own per-endpoint tag record (capped at 25 tags/endpoint; excess is silently skipped and counted in `tags_skipped_cap`). Central tags table is never modified. Returns `{"endpoints_matched","endpoints_added","tags_exported","tags_skipped_cap"}` |
| GET | `/collections/:name/tags/endpoints` | — | Lists every `(endpoint_id, tag)` pair this collection carries from the import route above — distinct from the central tags table and from the collection-wide tag rollups below |
| POST | `/collections/:name/merge` | `{"sources":[...],"tags"?:[...]}` | **Merge collections** into `:name` (the *target*), as a job. The target is **created** if it doesn't exist, or **added to** if it does; the collections merged *from* are only read - never changed. Two modes, by what `sources` holds. **Collection level:** bare names, `{"sources":["C1","C2"]}` - everything in each. **Tag level:** `{"sources":[{"collection":"C1","tags":["T1","T2"]},{"collection":"C2","tags":["T3"]}]}` - only the endpoints carrying any of that source's tags; a top-level `"tags"` is used for every source named without tags of its own. Endpoints are matched by URL + method: one the target already has is *matched* (it gains the source's tags and QPs) and one it hasn't is *copied in* with a **fresh EID** and its QPs copied alongside, so editing the target never touches a source; the same endpoint reached twice (two sources, or two EIDs with one URL) lands once. **The QPs** are stored the way a Run stores them: the three files **and** the request/response rows the app lists a QP from (with the source's status code and timing), numbered after the endpoint's own. A QP the target's endpoint already has (same request, response and headers) is **not copied again**, so merging the same thing twice adds nothing. **Bookmark notes** come along (a note the target wrote itself is never replaced; an empty one takes the source's). **A target this merge creates** takes the annotation of the first source that has one; an existing target keeps its own. The target's stored `size_bytes` is set to what its members' QP files take, and every other collection holding a grown endpoint is told too. A whole-collection merge also carries the source's collection tags; a tag-level merge doesn't. Returns **202** `{job_id, status:"running", target, folder, target_exists, mode:"collection"|"tag", sources:[{collection,tags}]}`. The result arrives as a `ViewIoDone` event (`op:"merge"`, `view:"collections"`, `name` = the target) on `GET /jobs/ws` and on `GET /jobs/:id`: `result` has `target_created`, `target_existed`, `members_before`, `members_after`, `added`, `qps_added` (QPs stored under the target's endpoints), `qps_already_there` (QPs it already had, not copied again), `sources` (how many endpoints each offered) and `log` (the Activity Log). A merge that matches nothing is `done` with `target_created:false` and creates no collection. A write that can't happen (e.g. the target's file can't be opened) **fails the job** with the reason. **Answered at once:** **400** for no sources, a blank name, an illegal target name, or the target among its own sources; **404** `Collection 'X' does not exist` for a missing source; **409** if a merge into that target is already running |
| POST | `/collections/:name/duplicate` | `{"new_name"?}` | **Duplicate a Collection**: a new collection that is a full, independent copy of `:name`, as a job. Left out, `new_name` is `"<name> (copy)"`, or `"(copy 2)"`, `"(copy 3)"`... if that is taken; a `new_name` that exists (or is the source itself) is a `409`, an invalid one a `400`, an unknown source a `404`. Returns **202** `{ok, status:"running", job_id, source, target, folder}` (use `target` as the new collection's name, and URL-encode names in the path, e.g. `/collections/Users%20(copy)/duplicate`); nothing is in the list until the copy is complete, so reload the collection list on the `ViewIoDone` event (op `duplicate`); the result is also on `GET /jobs/:id`: `{endpoints, members, bookmarks, qps, files, size_bytes, collection_tags, skipped_missing_endpoints}`. The copy gets every endpoint under a **fresh EID** (URL, method, annotation, tags), every QP with the same numbers (the three files and the request/response rows with status code and timing), the collection's annotation, membership (and the tags carried in its file), bookmarks with their notes, collection tags and size. History is not copied. Endpoints that share a URL and method stay separate (unlike a merge). A member whose endpoint no longer exists is skipped and counted in `skipped_missing_endpoints`. Nothing is visible until the copy is complete, and a failure leaves nothing behind (files, rows and EIDs are taken back). The original is only read |
| POST | `/collections/:name/export` | `{"dest_name"?,"overwrite"?}` | **Export a Collection** (Ravi, 2026-11-16): the **two-way** format, the only one `/collections/import` reads. **A Collection has no takeout** (Ravi, 2026-11-17): the one-way copy is for RepoViews and WebViews. A job, the same way as a RepoView's export: **202** `{job_id, status:"running", destination, endpoints, members_without_endpoint}`, and `edms-child` copies the EQP data of every member out of `globalEQPData` into `storage/takeout/{dest_name}/globalEQPData/{eid}/`, next to `repoview-manifest.json` (the same file and format a RepoView's export has, with `repoview.kind:"collection"` and no `source`). A Collection has no index of its own, so the manifest is built from the central tables: the collection's name, annotation and its own tags (`membership-tags`), and per endpoint its URL, method, annotation, tags, QP status codes/timings and created / updated dates. No SQLite file is ever in an export, every JSON file is pretty-printed, and there is no `Tables-meta.md` (a Collection has no Tables). `dest_name` defaults to the collection's name. The result arrives as a `ViewIoDone` event (`op:"export"`, `view:"collections"`) and on `GET /jobs/:id`; its `result` is the same as a RepoView's (`endpoints`, `eqp_folders_copied`, `eqp_files_copied`, `missing_eqp_data`, ...). A member whose endpoint no longer exists (deleting an endpoint doesn't remove it from every collection's file) can't be described or copied: it is left out and listed in `members_without_endpoint`. **Not carried:** a collection's own per-endpoint tag record (what `tags/import` fills in) - only the central endpoint tags and the collection's own tags travel. **Answered at once:** **409** `{conflict:true, options:["overwrite","rename"]}` if that folder exists; **400** for an unknown collection, a bad `dest_name`, or a collection with no endpoints to take out |
| POST | `/collections/import` | `{"folder"?,"zip"?,"name"?,"replace_extracted"?}` | **Import a Collection** from an **export**, as a job (**202** `{job_id, status:"running"}`). Give exactly one of `folder` (an unzipped export under `storage/imports/uncompressed/collections/`) or `zip` (a `.zip` under `storage/imports/compressed/collections/`, unzipped first with the same strict extractor as a RepoView's). Every endpoint gets a **fresh EID** ("IE always have their own unique EIDs"), so importing the same takeout twice under two names gives two independent collections; `edms-child` copies the EQP files renamed to the new EID, then the webserver writes each endpoint's central row, its QP rows (only for a QP whose request file is in the takeout) and tags, and creates the Collection: a bookmark row for every member (a member has to be bookmarked into its collection first, as when added by hand), its membership file `storage/collections/{name}.sqlite`, its catalog row with the annotation, and the collection's own tags. `name` defaults to the manifest's. The job's `result` has `name`, `endpoints_imported`, `mapping` (old to new EID), `skipped` (endpoints that couldn't be imported, with reasons; `ok` is `false` if any) and `collection_tags_restored`; a failure part-way rolls that endpoint back, and if none can be imported nothing is created. **Answered at once:** **409** `{conflict:true, options:["rename"]}` if the name is taken (retry with `name`); **409** `{options:["replace"]}` if the zip is already unzipped (retry with `replace_extracted:true`); **400** for a missing folder or zip, both or neither given, a folder with no manifest (it isn't an export: the message points to `POST /collections/:name/export`), a manifest that isn't ours / repeats an EID / has an id that isn't a real EID, a **takeout of another kind** (the message names the route that takes it, e.g. a RepoView takeout is pointed at `/repoview/import`), or a name that breaks the file-name rules or is one of `list`, `create`, `import`, `tags`, `by-tag` (fixed `/collections` routes). Anything found only after unzipping fails the job, with the reason in its `error`. Emits `CollectionMembershipUpdated` when the collection is created |

**Tag rollups** (global count per tag, not per-collection membership):

| Method | Path | Body |
|---|---|---|
| POST | `/collections/tags/create` | `{"name","endpoint_ids"}` |
| POST | `/collections/tags/delete` | `{"names"}` |
| POST | `/collections/tags/rename` | `{"old_name","new_name"}` |
| GET | `/collections/tags/list` | — |

**Membership-tags** (a different concept — tracks which tags a collection has, used for merge classification, not endpoint membership):

| Method | Path | Body |
|---|---|---|
| POST | `/collections/:name/membership-tags/add` | `{"tag"}` |
| POST | `/collections/:name/membership-tags/remove` | `{"tag"}` |
| GET | `/collections/:name/membership-tags` | — |
| GET | `/collections/by-tag/:tagname` | — |

---

## Data View (folder management)

Manages "folders" under `edms_data`/`edms_root` — a separate, older filesystem-folder concept from Collections above. All fire-and-forget except `active`.

| Method | Path | Type | Notes |
|---|---|---|---|
| POST | `/dataview/:folder/delete` | REST | Deletes the folder from disk immediately (not fire-and-forget — this one's synchronous) |
| POST | `/dataview/:folder/merge` | REST | The same as `POST /collections/:name/merge` above (`:folder` is the target collection; body `{"sources":["C1","C2"]}`) - it is the path the UI's Merge dialog calls. It used to start an `export_merge` zip export that ignored `sources`, so a "merge" reported success and changed nothing |
| GET | `/dataview/:folder/active` | WS | Marks the folder active (in-memory + spawns a child to sync it to disk), broadcasts `FolderBecameActive`, then streams events |

---

## Tags (per-endpoint)

A different table from Collections' tag rollups above — tracks tags directly on an `endpoint_id`.

| Method | Path | Body |
|---|---|---|
| GET | `/tags/popular` | — returns `[{"tag","count"}]` |
| GET | `/tags/:endpoint_id` | — returns `{"tags":[...]}` |
| POST | `/tags/:endpoint_id/add` | `{"tag"}` |
| POST | `/tags/:endpoint_id/remove` | `{"tag"}` |

---

## Webview

**v1.0 (Ravi, 2026-10-05/06): a WebView is the same list as a RepoView** ("UI is 99% identical for both"), so it has the same routes with `/webview` in place of `/repoview` and the same behaviour - see the Repoview section for what each one does. Its folder (`storage/webview/:name/`) holds the SQLite index (`webview.sqlite`) and `front-page.json` (an empty `{}` from the moment it is created, combined or imported, until the pop-up saves one), and no EQP data; row-level tags live in `webview_tag_memberships`, and `webview.source` records the Collection it was built from. The backend serves both from the same handlers (`handlers/view_flavor.rs`), so a fix to one is a fix to both, and a RepoView and a WebView with the same name don't interfere.

| Method | Path | Body | Notes |
|---|---|---|---|
| POST | `/webview/create` | `{"name","annotation"?,"source_collection","endpoint_ids"?}` | Builds the list from a Collection, exactly like `/repoview/create`. **Changed in v1.0:** it used to register an empty catalog row from `{"name"}` alone; `source_collection` is now required. It also writes the folder the static pages read, `data-new-2/`, and copies the template's pages into the folder (see `POST /webview/:name/data/generate`); a failure there is logged and the WebView is created anyway |
| GET | `/webview/list` | - | Same row shape as `/repoview/list` (camelCase UI fields plus the snake_case ones) |
| GET | `/webview/:name` | - | One WebView, same data as a list row |
| POST | `/webview/:name/rename` | `{"new_name"}` | Moves the folder (so `front-page.json` comes along) and carries its row tags |
| POST | `/webview/:name/annotation` | `{"annotation"}` | |
| POST | `/webview/:name/delete` | - | Removes the folder and its row tags |
| POST | `/webview/delete` | `{"names"}` | Bulk delete, one result per name |
| POST | `/webview/:name/duplicate` | `{"new_name"}` | Copies the folder (including `front-page.json`) and row tags |
| POST | `/webview/:name/convert-to-collection` | `{"collection","on_exists"?,"new_name"?}` | Same merge/rename 409 flow as RepoView |
| POST | `/webview/combine` | `{"name","sources"?,"tags"?,"annotation"?,"on_exists"?,"new_name"?}` | Combines WebViews (never mixes in RepoViews: a RepoView name is "not found" here). Same rules as `/repoview/combine` |
| POST | `/webview/:name/takeout` | `{"dest_name"?,"overwrite"?}` | Same as RepoView takeout (a job, 202, one-way: no manifest); the takeout folder holds the EQP data and `front-page.json`, and the SQLite index is stripped (which is what compute's `validate_webview_format` requires: JSON only, no SQLite) |
| POST | `/webview/:name/export` | `{"dest_name"?,"overwrite"?}` | Same as RepoView export: the takeout plus `repoview-manifest.json` (`"kind":"webview"`), the only format `/webview/import` reads. Job `op` `export` |
| POST | `/webview/import` | `{"folder"?,"zip"?,"name"?,"replace_extracted"?}` | Same as RepoView import (a job, folder or zip) but from `storage/imports/uncompressed/webview/` or `storage/imports/compressed/webview/` (compute's folders for it). `front-page.json` is restored (`front_page_restored`; an export without one gets the default `{}`), and so is the Full Preview page: the export's `index.html` is copied as is, so the imported WebView previews at once (`index_html_restored`). An `index.html` that is missing, blank, not text, over 10 MB or a symlink is skipped, not an error (an export made before Full Preview has none, and its preview stays a 404 until the front page is saved with `html`). A RepoView import has no such file and ignores one. An export of the other kind is refused, and so is a takeout (it has no manifest; the message points to `POST /webview/:name/export`) |
| POST | `/webview/:name/membership-tags/add` | `{"tag"}` | Row-level tags |
| POST | `/webview/:name/membership-tags/remove` | `{"tag"}` | |
| GET | `/webview/:name/membership-tags` | - | |
| GET | `/webview/by-tag/:tagname` | - | `{"webviews":[...]}` |
| GET | `/webview/:name/front-page` | - | **Modify Frontpage** (the pop-up's load): `{ok, name, exists, front_page, index_html}`; a new WebView returns `{}`. `index_html` says whether the folder has an `index.html` yet (so the UI knows whether Full Preview has anything to show). 404 if the WebView doesn't exist |
| POST | `/webview/:name/front-page` | `{"front_page": <any JSON>, "html"?: <string>}` | **Modify Frontpage** (save): replaces `front-page.json`. It holds the rich-text editor's JSON document (Shivanshu: `{"type":"doc","content":[...]}`); the backend only stores and returns JSON and does no HTML conversion - the frontend turns it back into editable content or into HTML. Any valid JSON value is accepted except `null` (400, it would read back as "no front page"). Up to 10 MB (editor documents can embed images); larger is refused with 413. **`html` (optional) is the rendered page for Full Preview**: the frontend renders the editor document to HTML (the backend can't) and sends it with the save, and it is written as `index.html` in the same folder, which is what `GET /webview/:name/preview` serves. Both files are written through temp files and renamed together, so a failed save changes neither. Leave `html` out and the existing `index.html` is kept; an empty or blank `html`, or one over 10 MB, is a 400 (nothing is written). The answer is `{ok, name, bytes, index_html, html_bytes}` (`index_html` is true when this save wrote one, `html_bytes` is `null` when it didn't) |
| GET | `/webview/:name/preview` | - | **307 redirect to `/webview/:name/preview/`** (the page has to be served from a folder URL, or its relative links and `./data-new-2/...` fetches would resolve against `/webview/:name/`). **400** for an invalid WebView name |
| GET | `/webview/:name/preview/` | - | **Full Preview**: the WebView folder's `index.html` (`text/html`). **404** if the WebView doesn't exist or the folder has no `index.html` (a new WebView has none until a front-page save sends `html`). Nothing is generated: this only points at the folder `storage/webview/:name/` |
| GET | `/webview/:name/preview/*path` | - | That file from the WebView's folder (`assets/site.css`, `front-page.json`, ...) with a `Content-Type` from its extension (unknown ones: `application/octet-stream`), up to 64 MB. **404** for an unknown WebView, a missing file, a directory (never a listing), and for the SQLite index (`*.sqlite`, `-wal`, `-shm`, `-journal`) and `.tmp` files, which are never served. **400** for a path that tries to leave the folder (`..`, `.`, empty segments, `\`, `:`, NUL, also percent-encoded); a symlink pointing out of the folder is a 404. Every answer carries `X-Content-Type-Options: nosniff`, `Cache-Control: no-store` and a `Content-Security-Policy` with `script-src 'none'` and `sandbox`, because a folder can hold HTML and this is the app's own origin (scripts in a previewed page do not run). **One exception: the template's own pages** (`Dashboard.html`, `listview.html`, `webview.html`, `Single-EQP.html`, only when they sit at the top of the folder, which is where EDMS copies them) get a policy that lets them run scripts (their own, inline ones, and Tailwind / jszip / Font Awesome from `cdn.jsdelivr.net` and `cdnjs.cloudflare.com`) and request only this server, with the sandbox kept (no forms, no top-level navigation). `index.html` is the user's page and is never one of them A RepoView has no preview route |
| POST | `/webview/:name/data/generate` | - | **(Re)builds `data-new-2/`** in the WebView's folder: the JSON the static template pages read (`./data-new-2/allEIDs/{EndpointIndex,EndpointGrouped,AllEndpointSegments,EndpointSegments_EID,AllTags,Tags_EID,meta-data}.json` and, per endpoint, `./data-new-2/EIDs/<eid>/<eid>.json` with `request-N.json`, `response-N.json` and `header-N.json`), so they are served by `GET /webview/:name/preview/data-new-2/...`. Read live from the WebView's members, their endpoint rows and saved QP files (not the index snapshot), so run it again after QPs are added. The whole folder is built next to the old one and swapped in. QPs are numbered 1..N by position (a deleted QP leaves no gap), `EndpointGrouped` is keyed by path then method (two endpoints with the same path and method keep the lowest EID there; both are in everything else), and `status` is always `active`. It also **copies the static template's pages and folders into the WebView's folder** (`Dashboard.html`, `listview.html`, `webview.html`, `Single-EQP.html`, `assets/`, `new-Scripts/`; never `index.html`, `front-page.json` or `data-new-2/`; a folder is replaced as a whole, symlinks are not followed) from `EDMS_WEBVIEW_TEMPLATE`, else `./webview-template`, `/app/webview-template` (the compose mount), `../../frontend/webview-template` or `../frontend/webview-template`. No template found: nothing is copied (`template_files: 0`) and a warning is logged. Answer: `{ok, name, endpoints, qps, files, template_files, path}`; **404** for an unknown WebView, **400** for an invalid name |
| POST | `/webview/tags/create` | `{"name","endpoint_ids"?}` | Central tag-count rollup |
| POST | `/webview/tags/delete` | `{"names"}` | |
| POST | `/webview/tags/rename` | `{"old_name","new_name"}` | |
| GET | `/webview/tags/list` | - | |

A WebView has **no `tables` routes** (those generate a RepoView's `Tables-*.md`; a WebView's folder holds `front-page.json` instead). Reserved names are the same as RepoView's (`list`, `create`, `delete`, `import`, `combine`, `tags`, `by-tag`).

---

## Jobs and the Import/Export table

Takeout, export, import, unzip and format check work on many files, so they run in `edms-child` and the request that starts one returns **202** with a `job_id` at once. The child reports back through `/internal/callback`; the webserver finishes the job and broadcasts the result. Quick checks (a name that is taken, a bad request) are still answered in the response itself, before any job exists.

| Method | Path | Notes |
|---|---|---|
| GET | `/jobs` | Recent jobs, newest first, running ones included. Kept in memory (last 200, resets on restart) |
| GET | `/jobs/:id` | `{id, op, view, name, status, progress, result, error, age_ms}`. `status` is `running`, `done`, `failed`, or `stalled` (running over 30 minutes: the child most likely died without calling back). `op` is `takeout`, `import`, `format_check` or `merge`. A **done** job can still carry problems in its `result` (`ok:false`, `skipped`, `missing_eqp_data`) - `failed` means nothing was produced |
| GET (WS) | `/jobs/ws` | On connect `{"type":"jobs","jobs":[...running...]}`, then only job events as `{"type":"event","event":{...}}`: `ViewIoProgress {job_id, op, view, name, progress:{step, done, total}}` while it runs, and `ViewIoDone {job_id, op, view, name, ok, result, error}` when it finishes (`ok` is whether the job completed; read `result` for what it found). Take the snapshot, then `GET /jobs/:id` for any job you started that isn't in it - it may already be done |
| GET | `/import-export/table` | What sits in `storage/imports/`, scanned live (nothing indexed), one row per zip or takeout folder: `{name, type:"Import", view:"compressed"\|"uncompressed", purpose, size, size_bytes, formatCheck:null, section, path, import_with}`. `purpose` comes from the folder the item is in (`repo/`, `webview/`, `collections/`). `import_with` says which route imports the row (`{route, folder}` or `{route, zip}`) |
| POST | `/import-export/check` | `{"section":"compressed"\|"uncompressed","path":"repo/name"}` (a row's `section` and `path`) -> **202** `{job_id}`. The job's `result` is `{passed, report:{passed, sqlite_status, edms_data_status, details}}` from compute's format check. A zip is unpacked with the strict extractor first. 400 for a path that isn't a listed row |

**Unzipping (`zip` imports and the format check).** The archive is untrusted, so the extractor refuses the *whole* archive if any entry could land outside the destination (`..`, absolute paths, backslashes, a `:` drive prefix, symlinks), or if it has over 100,000 entries or would unpack to over 20 GiB (declared and actual). It unpacks next to the destination and moves it into place only once it checks out (and holds a `repoview-manifest.json` at the top or inside the one folder that wraps everything), so a refused or failed zip leaves nothing behind.

**Not wired on purpose: compute's `move_item_to_view`.** It copies a raw folder to `storage/{repoview,webview,collections}/{name}`, and `storage/repoview` and `storage/webview` are where registered RepoViews and WebViews live, so a "move" could write into one - and it would create no catalog row, fresh EIDs or index. For RepoViews, WebViews and Collections, importing a row *is* the move (`POST /repoview/import`, `/webview/import`, `/collections/import`).

**Format check and takeouts.** Compute's format check for a RepoView expects a SQLite database, but a v1.0 takeout has the index stripped, so `check` reports `passed:false` ("No SQLite database found") for the RepoView takeouts this API makes. That is expected (Ravi, 2026-10-07): a takeout is a one-time handoff of data into an unmonitored, unindexed folder, not something checked afterwards. An export checks out the same way. WebView takeouts pass; a Collections takeout (no SQLite either) reports `passed:false` the same way as a RepoView's. The check is compute's existing behaviour and is reported as it is.


---

## Repoview

**v1.0 (Ravi, 2026-10-05/06): a RepoView is a list, not a copy of the data.** Its folder (`storage/repoview/:name/`) holds only a SQLite index (`repoview.sqlite`) and the generated `Tables-meta.md` / `Tables-NNN.md`. The index lists the members and snapshots, for each one, its endpoint row (URL, method, annotation), its tags, its QP metadata and the size of its EQP data - everything the list view shows, and everything Import/Export will need to know what to copy. **No EQP data is stored in a RepoView**; it is copied out of `globalEQPData` only at Import/Export (takeout) time, which also keeps `create` instant. Because the index describes itself, a RepoView's numbers and Tables files don't change when endpoints are later deleted from the central tables.

The UI shows statistics per row (endpoint count, QP count, method counts, tags in the data, endpoint segments) but never lists the EQP data itself, so there are **no routes to browse, add or remove a RepoView's endpoints, and no endpoint-level tag operations** - those only exist in Collections (Bookmark / Test View).

| Method | Path | Body | Notes |
|---|---|---|---|
| POST | `/repoview/create` | `{"name","annotation"?,"source_collection","endpoint_ids"?}` | Names that collide with a fixed route (`list`, `create`, `delete`, `import`, `combine`, `tags`, `by-tag`) are rejected. Builds the list from the chosen members of `source_collection` (all of them if `endpoint_ids` is omitted/empty): members, each one's current central tags, a snapshot of its endpoint row and QP metadata, and the size of its EQP data (measured, **not copied**). Returns `endpoints_added`, `tags_copied`, `qps_snapshotted`, `data_size_bytes`. **Name rules** (also enforced on `rename`, `duplicate`'s `new_name`, and the Collection names `convert-to-collection` creates): the name becomes a file/folder name, so it can't be empty, `.`/`..`, a fixed `/repoview` route word (`list`, `create`, `delete`, `import`, `tags`, `by-tag` - those routes would shadow it), longer than 100 characters, start/end with a space, end with a dot, or contain `/ \ : * ? " < > \|` or control characters. 400 if the name exists, the source collection doesn't, or a requested id isn't a member of it. **Changed from the first RepoView release:** `source_collection` is required, and `endpoints_with_data_copied` is gone (nothing is copied) |
| GET | `/repoview/list` | — | Every RepoView with **all the columns the UI table reads, in one call**: `id`, `name`, `annotation`, `source`, `tags` (the row's own tags), `dataTags`, `crud` (count per HTTP method), `segments` (distinct URL path pieces across its endpoints, sorted), `segmentCount`, `segmentFrequency` (each path piece and how many times it occurs across the endpoints' URLs, e.g. `/a/b/c` and `/z/a/c` give `{"a":2,"b":1,"c":2,"z":1}`; every occurrence counts, so `/a/a` adds 2 to `a`), `eidCount`, `qpCount`, `indexLists` (number of `Tables-NNN.md` files), `dateCreated`, `dataSizeBytes` - plus the earlier `file_path` and `created_at`. A RepoView whose index can't be read comes back with zeros and an `error` string instead of failing the whole list. The UI's field names are camelCase; the rest of the API is snake_case |
| GET | `/repoview/:name` | — | One RepoView, same data in snake_case: `eid_count`, `qp_count`, `data_size_bytes`, `tags_in_data`, `crud_types`, `segments`, `segment_count`, `segment_frequency`, `index_lists`, `source`, `tags`, `annotation`, `created_at`. Computed from the RepoView's own index, never the central tables. 404 if it doesn't exist |
| POST | `/repoview/:name/rename` | `{"new_name"}` | Renames the catalog entry and moves the whole RepoView folder to match |
| POST | `/repoview/:name/annotation` | `{"annotation"}` | |
| POST | `/repoview/:name/duplicate` | `{"new_name"}` | Clones the whole folder (index, generated Tables files) under a new name, plus the row's annotation, source and tags. 400 if `new_name` exists or the source doesn't |
| POST | `/repoview/:name/delete` | — | Removes the catalog row and the whole folder |
| POST | `/repoview/delete` | `{"names":[...]}` | Multi-select delete - each name independently, so one bad name doesn't block the rest. Always `200`; check each entry's own `"ok"` in `results`; top-level `"ok"` is `true` only if every name succeeded |
| POST | `/repoview/:name/convert-to-collection` | `{"collection","on_exists"?,"new_name"?}` | The RMB "convert to Collection" pop-up. If `collection` doesn't exist it is created. If it **does** exist and no `on_exists` is given: **409** `{conflict:true, options:["merge","rename"]}` and nothing changes - this is the warning. Retry with `on_exists:"merge"` to add to the existing Collection, or `on_exists:"rename"` plus `new_name` to create a new one (a `new_name` that also exists is another 409). Only endpoints that **still exist in the central tables, and are still the same URL+method**, are added; the rest come back in `skipped` with a reason (top-level `ok` is then `false`). 400 if none of them exist (no empty Collection is created) |
| POST | `/repoview/:name/takeout` | `{"dest_name"?,"overwrite"?}` | **Takeout**, as a job. **One-way (Ravi, 2026-11-16): a takeout has no `repoview-manifest.json`, so it can't be imported** - `POST /repoview/:name/export` (next row) is the two-way one. Returns **202** `{job_id, status:"running", destination, endpoints}` and `edms-child` does the copying; the result arrives as a `ViewIoDone` event on `GET /jobs/ws` (and on `GET /jobs/:id`), with `ViewIoProgress` events while it runs. It copies the EQP data of every listed endpoint out of `globalEQPData` into `storage/takeout/{dest_name}/globalEQPData/{eid}/`, next to the `Tables-*.md`. **The Tables are regenerated first** (Ravi, 2026-11-12): a RepoView takeout always contains a current `Tables-001.md` (and more files past 100 endpoints) and `Tables-meta.md`, whether or not `tables/generate` was ever called, in the approach the RepoView already uses (read from `Tables-meta.md`), else `endpoint_segments`; the RepoView's own folder is refreshed too. If the Tables can't be written the request answers **400** and no takeout starts. The SQLite index is **never** included (stripped by the existing `compute::table_view::takeout_item`), so the folder is git/web friendly. (What an import needs to rebuild the index travels in an export's manifest, below.) `dest_name` defaults to the RepoView's name. If that takeout folder exists: **409** `{conflict:true, options:["overwrite","rename"]}` straight away, no job. The job's `result` has `endpoints`, `eqp_folders_copied`, `eqp_files_copied`, `index_files_stripped`, `missing_eqp_data` (endpoints that have QPs listed but no data on disk; `result.ok` is `false` if any) - what this route used to return directly. An endpoint with no QPs has no EQP folder, which is normal. **Readable by people (Ravi, 2026-10-18):** every JSON file in the takeout (the EQP request, response and headers files, the manifest, `front-page.json`) is pretty-printed with a 2-space indent; a file that isn't valid JSON is left untouched. The view's own annotation and tags are near the top of `Tables-meta.md`, and the takeout's own facts go into it under a `## Takeout` heading: `created` (UTC), `author` (`hashedtokens-edms`), `version` (`1.0`), `size`, `EQP file count` and `Tables` (the number of `Tables-NNN.md` files). A RepoView always gets that file; a WebView has no Tables, so it gets none. The job's `result` also reports `json_files_formatted` and `tables_meta_written` |
| POST | `/repoview/:name/export` | `{"dest_name"?,"overwrite"?}` | **Export** (Ravi, 2026-11-16): the **two-way** format, the only one Import reads. Exactly the takeout (same body, same job, same **202** answer, same 409 on a name that exists, same regenerated Tables, same `storage/takeout/{dest_name}/` folder) **plus `repoview-manifest.json`**, which carries what the SQLite would have: the RepoView's name/annotation/source/tags and, per endpoint, its URL, method, annotation, tags, QP status codes/timings and when it was created and last changed (`created_at` / `updated_at`, left out when unknown) - a real EQP folder holds only request/response/header files, so an import couldn't rebuild the index without it. The job's `op` is `export` (a takeout's is `takeout`) and its `result.manifest` is the file's name (`null` for a takeout). The format is unchanged from what the takeout wrote before the split |
| POST | `/repoview/import` | `{"folder"?,"zip"?,"name"?,"replace_extracted"?}` | **Import** of an **export**, as a job (**202** `{job_id, status:"running"}`). A takeout has no manifest and is refused (see the 400s). Give exactly one of `folder` (an unzipped export under `storage/imports/uncompressed/repo/`) or `zip` (a `.zip` under `storage/imports/compressed/repo/`, unzipped first into `uncompressed/repo/{zip name}/` - see the strict rules under Jobs below). Every endpoint gets a **fresh EID** from the allocator - "IE always have their own unique EIDs even if the same endpoint exists in a different EID", so an existing endpoint with the same URL is not reused. Three parts: (1) the webserver validates, checks the name and allocates the EIDs; (2) `edms-child` copies the EQP files **renamed to the new EID** (`E0001-AAA-request-1.json` becomes `E0042-AAA-request-1.json`; a leftover folder at that EID from a deleted endpoint is cleared first); (3) the webserver writes the central endpoint, QP and tag rows, builds the index (same code as `create`), restores the tags and regenerates the Tables with the same approach, since the takeout's Tables name EIDs that no longer exist. The imported endpoints get the dates of the import as their Created / Updated (the manifest carries the originals, so keeping them is a small change if it is wanted); a takeout made before the dates were recorded imports the same way. `name` defaults to the manifest's. The job's `result` has `mapping` (old to new EID, with QP counts), `skipped` (endpoints that couldn't be imported, with reasons; `ok` is `false` if any), `tables_regenerated`. If none can be imported nothing is created and the job fails; a failure part-way rolls that endpoint back. **Answered at once:** **409** `{conflict:true, options:["rename"]}` if the name is taken (retry with `name`); **409** `{options:["replace"]}` if the zip is already unzipped (retry with `replace_extracted:true`); **400** for a missing folder/zip, both or neither given, **a takeout** (no manifest: the message says it is one-way and points to `POST /{repoview|webview}/:name/export`), an export of the other kind, or a manifest that isn't ours, has an unsupported version, repeats an EID, or has an id that isn't a real EID. **Found after unzipping** (not a takeout, bad manifest, the manifest's name is taken) fails the job, with the reason in its `error` |
| POST | `/repoview/combine` | `{"name","sources"?,"tags"?,"annotation"?,"on_exists"?,"new_name"?}` | **Combine** (the list-level tag op: "combines data from two or more folders, nothing comes from Collections"). A RepoView is only an index, so this merges indexes - members, each endpoint's snapshot row, QP metadata and tags - and touches no EQP data or central table. Pick the inputs by `sources` (RepoView names; an unknown one is a 400, nothing partial) and/or `tags` (every RepoView carrying any of those row tags). If `name` is new, a RepoView is created from at least two inputs (to copy one, use `duplicate`). If `name` exists: **409** `{conflict:true, options:["merge","rename"]}`, nothing changes; retry with `on_exists:"merge"` (merge the inputs into it, keeping rows it already has; its Tables are regenerated with the same approach if it had any) or `on_exists:"rename"` + `new_name`. The same EID in several inputs is kept once. Inputs are never changed. The new RepoView's `source` lists the Collections its inputs came from and it gets the union of their row tags. Returns `name`, `created`/`merged`, `sources`, `endpoints_added`, `endpoints_total`, `tables_regenerated` |
| POST | `/repoview/:name/membership-tags/add` | `{"tag"}` | Tags on the RepoView itself (the list-level tag ops) - separate from `dataTags`, the tags of the endpoints inside it |
| POST | `/repoview/:name/membership-tags/remove` | `{"tag"}` | |
| GET | `/repoview/:name/membership-tags` | — | |
| GET | `/repoview/by-tag/:tagname` | — | Returns `{"repoviews":[...]}` |
| POST | `/repoview/tags/create` | `{"name","endpoint_ids"?}` | Central tag-count rollup, same as Collections/Webview |
| POST | `/repoview/tags/delete` | `{"names"}` | |
| POST | `/repoview/tags/rename` | `{"old_name","new_name"}` | |
| GET | `/repoview/tags/list` | — | |
| POST | `/repoview/:name/tables/generate` | `{"batch_size"?,"approach"?}` | Generates the Index Table files (Ravi's Index Table wiki) from the RepoView's own index. `approach` is `"endpoint_segments"` (default; one row per endpoint, sorted by URL path (Ravi, 2026-10-25, 2026-11-13): **EID, CRUD Type, Endpoint, Query Parameter, QP Count, Annotation, Data Size, Created, Updated**. *Endpoint* is the URL's path and *Query Parameter* what follows the `?`: **the host never appears** in a list view (the full URL is kept in the index's `endpoint_str` and in an export's manifest (a takeout has none), which import needs to rebuild the endpoint). *QP Count* is how many QPs the endpoint has; there is no per-QP status or timing, no status summary and no tags column. *Data Size* is the size of the endpoint's QP files when the view was made; *Created* is when the endpoint was created and *Updated* when it last changed: the newest of its own row (which an annotation edit now moves), its newest QP and its newest tag. *Annotation* comes from the view's own index. The view's own annotation and tags are written under the `Approach:` line of `Tables-meta.md` as `Annotation:` and `Tags:` (`-` if it has none), and below the file table a `## Segments` section (Ravi, 2026-11-13): `Segments: N` (distinct path pieces) and a `Segment | Count` table, sorted by segment, each count being how many times the piece occurs across the endpoints' URLs, the same list as `segmentFrequency` in `/repoview/list` (`/a/b/c` and `/z/a/c` give a 2, b 1, c 2, z 1) or `"sorted_tags"` (tag to segment-count pivot, untagged last); only one is active at a time since both write the same `Tables-NNN.md` / `Tables-meta.md`, and `Tables-meta.md`'s first line names which. `batch_size` (default 100) counts whole rows; a tag's breakdown is never split across files. Replaces every existing `Tables-*.md` on each call and isn't run automatically. A JSON body is always required, even `{}`. 400 on an unknown `approach` |
| GET | `/repoview/:name/tables` | — | Which generated files exist and which approach produced them: `{generated, approach, files:[{name,size_bytes}]}` |
| GET | `/repoview/:name/tables/:file` | — | One generated file's markdown as `{ok, file, content}` - what the UI's "Endpoint Data table" loads. Only `Tables-meta.md` and `Tables-<number>.md` are ever served (400 otherwise); 404 if not generated |

**Removed in v1.0** (they shipped briefly in the first RepoView release; nothing in the frontend called them): `GET /repoview/:name/endpoints`, `POST .../endpoints/add`, `POST .../endpoints/remove`, `POST .../tags/import`, `GET .../tags/endpoints`, and `POST .../export-to-collection` (replaced by `convert-to-collection`).

**Not built yet:** live-update events for the quick list operations (create, rename, combine, convert...), which stay synchronous because they only touch indexes.

---

## Repo Export / Import

**Superseded for Collections:** these two routes predate the takeout/import jobs and are kept as they were. A Collection is taken out with `POST /collections/:name/takeout` and brought back, with fresh EIDs and its database rows, by `POST /collections/import`; both run as jobs (see Jobs and the Import/Export table) and show up in `GET /import-export/table` like a RepoView's.

| Method | Path | Notes |
|---|---|---|
| GET | `/repo/:collection/:filename/export` | Returns markdown immediately (built from the endpoints already fetched for the collection); also fires `export_collection` (zip packaging) and `generate_markdown` child tasks in the background — result arrives via `ExportReady` |
| POST | `/repo/:collection/:filename/import` | 202 immediately; unzips the file at the path `export` writes to (`edms_root/exports/:filename`) back into the path `export` reads its source from (`edms_root/endpoints/reports/:collection`). Result arrives via `/internal/callback` → `ImportReady`. **Only extracts files to disk — does not parse them back into the DB** (no endpoint/bookmark rows are created from an import; that reconciliation isn't built yet) |

---

## Dev API

Lets a backend developer push one QP for one endpoint (endpoint, request, response, headers, plus EDMS data) without the UI. The routes are write-only: they check the body, start a compute op in `edms-child` and answer **202** with a `transaction_id`. The final code arrives over the WebSocket, so the caller keeps a socket open and waits for it (about 15 seconds). When an op stores something, the webserver sends the events the app's own routes send, so open pages reload (see below).

| Method | Path | Notes |
|---|---|---|
| POST | `/hashedtokens/edms/api/history/` | `ops: "test"`. Also served without the trailing slash |
| POST | `/hashedtokens/edms/api/collections/` | `ops: "test_and_insert"` or `"insert"`. Also served without the trailing slash |
| GET (WS) | `/hashedtokens/edms/api/ws` | On connect `{"type":"transactions","transactions":[...still running...]}`, then each result as `{"type":"event","event":{"type":"DevApiResult","payload":{transaction_id, op, result}}}`. `result` is the result below. A transaction that finished before the socket connected is read with `GET /jobs/:id` (`result` holds the same thing) |

**Request** (JSON object; the mandatory params are provisional until the schema is confirmed). `ops` and `endpoint_str` are always required; `test` and `test_and_insert` also need `method` and an `http(s)` URL; the collections routes also need `collection` (a valid collection name; a missing collection is created); `insert` also needs `request_body` and `response_body`. Optional: `body`, `headers`, `tags`, `collection_tags`, `return_response`, `timeout_ms` (1 to 120000; both ops wait at most 25 seconds, so a slow target ends with `106` before the 30-second stall timer), `annotation`, `collection_annotation`, `notes`, `endpoint_id`, `request_headers`, `response_headers`.

**Answers.** `202 {ok, transaction_id, ops}` once the op has started. A request that is wrong or can't start gets a `4xx`/`5xx` with `{ok:false, status:{code, name, message}, detail}` and no transaction. If the compute process reports a failure the transaction closes with `109`; if it never reports back it closes with `108` after 30 seconds.

**Compute ops** (Hemang for history, Manorath for collections) are `edms-child` tasks named `api_history_test`, `api_collections_test_and_insert` and `api_collections_insert`. The payload is the validated request plus `job_id` (the transaction id), `db_path` and `storage_root` (where the op finds the database and the storage folder; in Docker they are not in the same folder). The op replies on `/internal/callback` with `result = {job_id, status, ...}`, where `status` is a code from the list below (a number or `{code}`) and the other fields are the ones the result carries. Until an op exists, its calls end with `108`. All three ops exist: collections in `compute/src/collections_ops.rs`, history in `compute/src/devapi/history.rs`.

**What a collections call leaves behind** (`insert` and `test_and_insert`): what a Run, a Bookmark and a Save leave behind.
- **The collection**, created empty (its file, its catalog row and `collection_annotation`) if it is new; an existing one is used as it is and keeps its annotation. `collection_created` says which.
- **The endpoint**, found by `(endpoint_str, method)` or created with a fresh EID from the allocator (`endpoint_created`). An `endpoint_id` that exists is used as given; one that doesn't is created with that exact id (it must be a canonical EID). An `insert` without a `method` uses `GET`.
- **One QP**: the three files under `storage/globalEQPData/{EID}/` and the request/response rows, numbered after the endpoint's last QP. An `insert` records no status code or timing (nothing was sent); a `test_and_insert` records the tested API's. Bodies given as strings are the text of a body: JSON if it parses, otherwise a JSON string (as the QP routes of Test View do).
- **History**, for `test_and_insert` only (`"404 in 120ms"`, with the base URL), like any completed Run. An `insert` is not a run and adds none.
- **Bookmark and membership**: the endpoint is bookmarked into the collection (with `notes`) and saved as a member, and the collection's stored `size_bytes` grows by the endpoint's data (and every other collection holding the endpoint grows by the QP's bytes).
- **Tags**, when given. `tags` (a list of strings) go on the endpoint, as `POST /tags/:endpoint_id/add` would put them (the `tags` table); `collection_tags` go on the collection, as `POST /collections/:name/membership-tags/add` would (`collection_tag_memberships`). Tags are trimmed, blanks and repeats are dropped, and a tag that is already there is left as it is. A duplicate QP (`104`) still gets its tags: the endpoint still joins the collection and carries the tags the caller asked for. The result lists the tags it put on (`tags`, `collection_tags`). A tag that couldn't be written does not fail the call; the problem is in `detail` and that list is left out of the result. At most 100 tags per list, each at most 100 characters (`103` otherwise).

**What a history call leaves behind** (`ops: "test"`): the same as a `test_and_insert` without a collection: the endpoint (found or created), one QP with the tested API's status and timing, and a History row with the base URL (`"404 in 120ms"`). There is no bookmark or collection, so `notes` is accepted and not stored. A call with no body is stored with the body `{}` (as a Run from the UI does), the same as in the collections ops, so the same call through either op is recognised as a duplicate. Every collection that already holds the endpoint grows by the QP's bytes. The result carries `target_status`.

**Open pages.** The compute process can't send UI events, so when a call ends with `0` (or `104` for a collections call) the webserver sends them: `CollectionMembershipUpdated` and `BookmarksUpdated` for the collection, `QpCreated` for a new QP, `HistoryUpdated` for a test, and `CrudOperationsUpdated` plus a dashboard recount when an endpoint or QP was added, plus one `ViewRefresh` (from the result's `view_type`) that the Test View tabs reload on. A call that stored nothing sends none.

A **404 (or any status) from the tested API is a completed test**: it is stored like a 200 and the call ends with `0`. Only no answer is a failure, and then nothing is created: `106` for a timeout, `105` for an unreachable target. An identical QP (the same fingerprint as a Run's duplicate check) ends with `104` and `duplicate_of`; nothing is stored, but the endpoint **still joins the collection**. The duplicate check, the request number and the creation of the collection and of the endpoint are each atomic, so parallel calls don't take the same number, store the same QP twice, or make two endpoints for one URL. `return_response: true` on a `test_and_insert` puts what the tested API answered in the result's `response` (`{status, headers, body, time_ms}`), also when the QP was a duplicate. An `insert` sends nothing, so it has no answer to return and the flag is ignored there. `tags`, `collection_tags` and `return_response` are for the collections route; the history route doesn't take them.

### Status codes

The codes are linear: `0` is all good, `-1` is unknown (not assigned yet), and everything else counts up from `100` in the order it was added. A new code goes at the end and keeps its number. The one list for every language is [`pkg/status_codes.md`](../../pkg/status_codes.md); the Rust side is `compute/src/api_status.rs`, and a test fails if they differ.

A result carries the status as `{code, name, message}` plus the fields that apply (`endpoint_id`, `request_number`, `duplicate_of`, `endpoint_created`, `collection_created`, `target_status` (the HTTP status the tested API answered with, test ops only), `tags`, `collection_tags`, `response` (collections ops, as above), `detail`). Only the codes a route can raise before any work starts get an HTTP status instead of `202`: `100` to `103` are `400`, `109` is `500`, `107` is `503`. Every other code only arrives in the WebSocket result.

---

## Logs

| Method | Path | Notes |
|---|---|---|
| GET | `/logs` | Plain-text tail of `app.log` (last 500 lines) |

---

## Internal — not for frontend use

| Method | Path | Notes |
|---|---|---|
| POST | `/internal/callback` | edms-child → webserver callback channel. Every `ipc::spawn_child` task's result lands here and gets routed to a task-specific handler internally |

---

## Dashboard

| Method | Path | Notes |
|---|---|---|
| GET | `/dataview/dashboard` | Live counts: `{active_folder, endpoints, bookmarks, history}` |
| GET | `/dashboard/snapshot` | Latest periodic snapshot (endpoint/bookmark/tag counts, db size, storage size) |
| GET | `/dashboard/snapshot/history` | Every retained snapshot, oldest first (30-day rolling window) — for trend charts |
| GET | `/dashboard/static` | Config-driven static info: limits, stability/commit info, links |
| GET | `/dashboard/crud-operations` | Breakdown by entity type + HTTP method; 404 until the first refresh runs |
| POST | `/dashboard/crud-operations/refresh` | Fire-and-forget — triggers a recompute, result lands via internal callback |
| GET | `/dashboard/compare?from=YYYY-MM-DD&to=YYYY-MM-DD` | Day-over-day comparison between two daily snapshots |

**Known gap:** Dashboard has no WebSocket connection of its own yet — none of the above pushes live updates. Poll, or re-fetch after triggering a refresh.

---

## Known limitations worth knowing before integrating

- Bookmark actions don't validate that an endpoint exists before bookmarking it (Collections does).
- No size limits enforced anywhere (Collections count, endpoints-per-list, History/Bookmarks caps).
- Deleting an endpoint now cascades its bookmarks correctly (2026-09-22), but **not** collection memberships or history/request/response data — those can still be left behind, orphaned, referencing a dead endpoint.
- A QP (request/response pair — see Test View above) is normally generated by a test run, but one can also be created by hand and have its saved request/response overwritten in place (`qps/create`, `qps/:request_number/update`). Those hand-made or edited QPs record no real HTTP call, so their status code and timing are whatever was sent.
- The older Import (`/repo/:collection/:filename/import`) only extracts a zip to disk — it does not create/update endpoint, bookmark, or collection-membership DB rows from the imported files. For a real Collection import use `POST /collections/import` with a takeout made by `POST /collections/:name/takeout`.
- WebView's "formatted data" is the rich-text editor's JSON document, stored in `front-page.json` and returned as is (Shivanshu, 2026-10-07); the backend does no HTML conversion. The editor JSON isn't validated beyond being valid JSON. A WebView takeout reuses the RepoView manifest file name (`repoview-manifest.json`, with `"kind":"webview"`).
- A RepoView is a point-in-time list: it doesn't follow its source Collection or the central tables afterwards (an endpoint renamed or deleted centrally keeps its old row in the index), and the generated `Tables-*.md` are a snapshot until `tables/generate` is called again. Its `source` is the Collection it was created from.
- A RepoView's name, annotation, source and row tags still live in the central database's `repoview*` tables, not in its folder, so a RepoView folder copied to another instance isn't recognized on its own. Takeout and import are the way across instances: a takeout carries that metadata in its manifest and an import re-registers the view there (with fresh EIDs).
- RepoViews created before 2026-10-04 have no endpoint snapshot in their index, so their stats and Tables files come out empty; re-create them. Ones created between 2026-10-04 and v1.0 still have a leftover `globalEQPData/` folder inside, which is now ignored (it is removed with the RepoView).
- A RepoView made before 2026-10-25 has no Created / Updated in its index (they show `-` until it is created again, since the index can't recover them). Its Endpoint and Query Parameter columns are filled in from the stored URL the first time it is opened, so its Tables come out right at once.
- An endpoint's central `updated_at` is only set when its own row is written: creating it, or editing its annotation (that edit now sets it; before, nothing ever did). Running a test or changing a tag doesn't touch it, which is why a view's *Updated* also looks at the endpoint's newest QP and tag.
- `(endpoint_str, method)` is only a plain index centrally, not a unique one, so nothing in the DB itself stops two endpoints sharing a URL+method; the frontend should use `GET /endpoints/lookup` first.
- Takeout, export, import, unzip and format check are jobs (see Jobs above). The job list is in memory only. If `edms-child` dies without calling back, its job stays `running` (shown as `stalled` after 30 minutes); for an import that also leaves the EIDs it allocated unreleased (the orphan audit/purge tools can clean them up), and the request-side rollback only runs when the child reports a failure. Imported QPs get new timestamps, not their original ones. The webserver finds the child binary relative to its working directory and prefers `target/release`: a stale release build of `edms-child` from before these tasks existed answers "unknown task", so rebuild it (`cargo build --release --bin edms-child` in `compute/`) after pulling.
- RepoView and WebView folders live under `storage/repoview/{name}/` and `storage/webview/{name}/`, the folders the folder manager creates (Ravi's schema). RepoViews created before this change sit under `storage/repoviews/` and aren't found any more; re-create them (they hold no data of their own, only the index).
