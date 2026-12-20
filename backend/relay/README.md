# EDMS Relay Server

The part of EDMS that talks to the cloud.

- **EDMS Backend:** data storage and processing.
- **Relay Server:** everything about communication, cloud <> local.

It has the same shape as EDMS (webserver, IPC, compute), runs in its own
Docker image on the same network, and keeps no data of its own.

It signs in to the cloud, and two EDMS installs can share a collection, repo or
WebView over WebRTC. Sharing goes through a **room on the signaling
server** (below). The older "Sharing through the cloud" routes are our own
draft, which `cloud-standin/` plays; the real cloud doesn't speak them.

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

## Sharing through a room (the signaling server)

This is how the real cloud team's signaling server works: no accounts. The
sender makes a random room (32 lowercase letters and digits) and gives it to the
receiver some other way (chat, email). Both Relays join that room on
`ws://<server>:8090/ws`, the server forwards their connection details
(`{"type":"signal","data":{"description":{"type":"offer"|"answer","sdp":..}}}`,
and `{"candidate":{..}}` messages, which we accept too), and the file goes
straight between the two Relays over WebRTC. TURN comes from the server's
`GET /api/ice` (a login valid for an hour), else from `turn.yaml`. The server
address changes whenever it is started, so it is part of every request.

| Method | Path | What it does |
|---|---|---|
| POST | `/rooms/send` | `{"type":"collection"\|"repo"\|"webview","name","server":"ws://host:8090","relay_only"?}`. EDMS exports it, the Relay waits in the room. **201** `{share_id, room, size_bytes}`: give `room` to the other side. **409** if a share is already going, **413** over `share.max_share_mb` |
| POST | `/rooms/join` | `{"room","server","relay_only"?}`. Typing in the room is the receiver's yes. **201** `{share_id}` |
| GET | `/rooms` | `{busy, shares:[{share_id, role, stage, code, error, type, name, size_bytes, file, room}]}` |
| POST | `/rooms/:id/confirm` | `{}`. The sender, once both sides show the same code |
| POST | `/rooms/:id/cancel` | `{}`. Stops it at any point before it is over |

`stage` is `preparing` (EDMS is exporting), `waiting` (for the other side),
`comparing` (the sender must confirm the code), `sending`, `receiving`,
`delivering` (into EDMS's import folder), then `done`, `failed` or `stopped`.

**Check code.** Once both sides have each other's connection details, each works
out eight digits from the two connection fingerprints and shows them (`code`).
They are the same on both sides unless someone sits in the middle. The room name
is the only secret and the signaling server isn't encrypted, so the sender
compares the two codes (by voice or chat) and only then confirms. Nothing is
sent before that. If they differ, cancel.

**One at a time.** A room holds two sides, so a Relay does one share at a time:
`/rooms/send` and `/rooms/join` answer **409** until the first is over.

**Limits.** Each side refuses a file over `share.max_share_mb` (2048 by default).
A receiver also refuses a type that isn't a collection, repo or WebView. The
received zip is put in EDMS's import folder and is **not** imported until the
user does so. Both sides write the outcome to EDMS's share log; the room name is
never logged.

A stand-in for the signaling server, with the same rules, for trying this
without the real one: `cargo run --example signaling_standin 8090` in
`compute/`, and use `ws://host.docker.internal:8090` from a container.

Step by step for two people trying a share: [SHARE_TESTING.md](SHARE_TESTING.md).

### Direct transfers from Docker

A Relay in Docker only sees the container's own address (`172.x`), which the
other PC cannot reach, so a share falls back to TURN (measured 0.5 to 0.7 MB/s
for 10.9 MB). Docker Desktop's "host networking" does not help on Windows: the
container then sees the Docker VM's network, not the PC's. What works is to
offer the PC's real address on a fixed UDP port that Docker publishes (measured
about 2.4 MB/s, path `Host <-> Host` or `Host <-> Prflx`):

- `RELAY_ADVERTISE_IP`: this PC's address on the network. It replaces the
  container's address in the offer (other candidates are left alone).
- `RELAY_UDP_PORT`: the fixed UDP port the Relay binds, so Docker can publish
  it. Without it the port is random and cannot be published.
- Windows needs an inbound firewall rule for that port, on both PCs.

`init/docker-direct.override.yml` sets the port to 50000 and publishes it, and
`init/start-direct.ps1` does the rest: finds the address, adds the firewall rule
(administrator window, once) and starts Docker with the override:

```powershell
.\init\start-direct.ps1          # start
.\init\start-direct.ps1 -Down    # stop
```

Both PCs must be on a network where they can reach each other. Across different
networks the path will usually still be TURN. On Linux, `network_mode: host`
gives the Relay the real addresses and none of this is needed. The log line
`[share] path:` says what was used: `Host`, `Srflx` or `Prflx` is direct,
`Relay` is TURN.

## Sharing through the cloud (our own draft)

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

- Try the rooms against the real signaling server, and between two computers over TURN.
- A way to pick the other user by account or email: the signaling server has
  none, so the room name is handed over by hand.
- "Cloud Connect" / "Share" in the UI, behind an nginx proxy (a browser page
  can't call the Relay directly).
- `wss://` once the signaling server has TLS.
