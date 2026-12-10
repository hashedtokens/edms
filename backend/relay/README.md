# EDMS Relay Server

The part of EDMS that talks to the cloud.

- **EDMS Backend:** data storage and processing.
- **Relay Server:** everything about communication, cloud <> local.

It has the same shape as EDMS (webserver, IPC, compute), runs in its own
Docker image on the same network, and keeps no data of its own.

Files can be transferred over WebRTC. There is no cloud connection yet: the two
sides exchange their offer and answer through files, so for now both must use
the same work folder (one Relay).

```
compute/     relay-child: one process per task
webserver/   relay-server: routes, config, task queue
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

## File transfer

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

- Connect to the cloud: API key, user email and cloud URL from the UI, over
  REST, with the EDMS instance ID. The reply gives that session's WebRTC
  settings.
- Swap the signaling files for the cloud server.
- Bring a received zip back into EDMS and import it.
