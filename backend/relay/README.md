# EDMS Relay Server

The part of EDMS that talks to the cloud.

- **EDMS Backend:** data storage and processing.
- **Relay Server:** everything about communication, cloud <> local.

It has the same shape as EDMS (webserver, IPC, compute), runs in its own
Docker image on the same network, and keeps no data of its own.

This is the skeleton: no cloud connection or WebRTC yet.

```
compute/     relay-child: one process per task
webserver/   relay-server: routes, config, task queue
config.yaml  settings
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
| GET | `/tasks/:job_id` | `{job_id, task, status, result, error}`; status is `queued`, `running`, `done` or `failed` |
| POST | `/internal/callback` | Used by `relay-child`; refused from other machines |

## Buffering

At most `tasks.max_running` tasks run at once and `tasks.max_queued` more wait.
Beyond that the Relay answers **503** and the caller tries again. A task that
runs longer than `tasks.timeout_seconds` is stopped. Jobs are kept in memory,
so a restart forgets them.

## Next

- Connect to the cloud: API key, user email and cloud URL from the UI, over
  REST, with the EDMS instance ID. The reply gives that session's WebRTC
  settings.
- WebRTC transfer as a `relay-child` task.
