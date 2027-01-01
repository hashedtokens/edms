# EDMS Relay Server

The part of EDMS that talks to the cloud.

- **EDMS Backend:** data storage and processing.
- **Relay Server:** everything about communication, cloud <> local.

It has the same shape as EDMS (webserver, IPC, compute), runs in its own
Docker image on the same network, and keeps no data of its own.

It signs in to the cloud, and two EDMS installs can share a collection, repo or
WebView over WebRTC. The real cloud server doesn't speak these messages yet:
`cloud-standin/` plays its part and describes them.

```
compute/       relay-child: one process per task
webserver/     relay-server: routes, config, task queue, cloud connection
cloud-standin/ a test version of the cloud, and the message format
config.yaml  settings
turn.example.yaml  TURN settings; copy to turn.yaml (never committed)
```

## Run

With Docker, from the repository root:

```
docker compose -f init/docker-compose.yml up -d --build relay
```

Without Docker:

```
cargo build --manifest-path compute/Cargo.toml
cd webserver
RELAY_CONFIG_PATH=../config.yaml cargo run
```

## Routes (port 3001)

| Method | Path | What it does |
|---|---|---|
| GET | `/health` | `ok` while the Relay is up |
| GET | `/status` | Whether EDMS was reachable at the last check, and how many tasks are running and queued |
| POST | `/tasks/ping` | Body `{}` or `{"wait_ms":2000}`. Runs an empty task in a child process. **202** `{job_id}`, or **503** when full |
| POST | `/share/outbox/:file` | The zip to send, as `application/zip`. EDMS calls this. **201**; **409** if it is already there, **413** over `share.max_upload_mb` |
| POST | `/share/send` | `{"session","file","relay_only"?}`. Sends `outbox/<file>`. **202** `{job_id}` |
| POST | `/share/receive` | `{"session","relay_only"?}`. Takes the file into `import/<session>/`. **202** `{job_id}` |
| GET | `/tasks/:job_id` | `{job_id, task, status, result, error}`; status is `queued`, `running`, `done` or `failed` |
| POST | `/internal/callback` | Used by `relay-child`; refused from other machines |

## Sharing through the cloud

These are for the EDMS UI. Bodies are JSON (`{}` where there is nothing to say).

| Method | Path | What it does |
|---|---|---|
| POST | `/cloud/connect` | `{"url","api_key","email","tag"?}`. Signs in with the EDMS instance ID. `tag` is the name others see. **401** wrong key |
| POST | `/cloud/disconnect` | Signs out |
| GET | `/cloud/status` | `{connected, session_id, tag, problem}` |
| GET | `/cloud/peers` | Who is online to share with |
| POST | `/cloud/shares` | `{"to","type","name","relay_only"?}`. Offers it: EDMS reports its size and type, and the cloud allows or refuses (**413** over the limit) |
| GET | `/cloud/shares` | Offers sent and received, each with `state` and what this side is doing (`local.stage`, `local.file`, `local.error`) |
| POST | `/cloud/shares/:id/accept` or `/reject` | The receiver's answer. Nothing is sent before an accept |
| POST | `/cloud/shares/:id/retry` | Tries a failed share again |

After the accept, each side does the rest on its own: the sender has EDMS
export it and sends it; the receiver checks it and puts the zip in EDMS's
import folder (`storage/imports/compressed/{collections,repo,webview}/`). It is
**not imported** until the user does so, with that type's import route and
`{"zip": local.file}`. Both sides write the outcome to EDMS's share log
(`GET /share/audit` on port 3000).

The API key and the cloud's token are kept in memory only, so after a restart
the user connects again. The Relay answers only to `localhost`, `127.0.0.1` or
a name on the Docker network. A browser page on another origin can't call it:
the UI will need to go through its own web server (an nginx proxy).

To try it on one machine, start the stand-in (`node cloud-standin/cloud.mjs`)
and connect with `"url": "http://host.docker.internal:8080"` and
`"api_key": "test-key"`. Sharing needs two EDMS installs, each with its Relay.

## File transfer by hand

For testing without a cloud: the two sides swap files instead, so both run on
one Relay.

1. Get the file into the outbox: EDMS does it with `POST /share/prepare` (port 3000),
   or copy one into `work/outbox/`. It is removed from there once sent.
2. `POST /share/send` with a session name (letters, digits, `-`, `_`) and the file name.
3. `POST /share/receive` with the same session.
4. `GET /tasks/:job_id` on either: the result is `{file, bytes, sha256, seconds}`.

In Docker:

```
docker cp my.zip hashedtokens-edms-relay:/app/work/outbox/
```

The file is checked with SHA-256 and only then moved out of `tmp/`; a failed
transfer leaves nothing behind. Nothing is mounted, so recreating the container
clears the work folder.

**TURN** is used when a direct connection isn't possible. Only UDP works: the
`webrtc` crate skips TCP and TLS TURN addresses. `"relay_only": true` forces the
traffic through TURN, to test it. In Docker:
`docker cp turn.yaml hashedtokens-edms-relay:/app/turn.yaml`.

Each transfer holds a task slot on each side it runs on, so `max_running` must
be at least 2 to send and receive on one Relay.

## Buffering

At most `tasks.max_running` tasks run at once and `tasks.max_queued` more wait.
Beyond that the Relay answers **503** and the caller tries again. A task that
runs longer than `tasks.timeout_seconds` is stopped. Jobs are kept in memory,
so a restart forgets them.

## Next

- The real cloud server implements `cloud-standin/README.md` (or we agree other
  messages: only `webserver/src/cloud.rs` and `compute/src/share/signaling.rs`
  would change).
- A test between two computers, over TURN.
- "Cloud Connect" in the UI.
