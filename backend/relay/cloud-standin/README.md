# Cloud stand-in, and the messages the Relay expects

`cloud.mjs` plays the cloud server's part so sharing can be built and tested
without it. It signs Relays in, applies a size limit, and passes offers and
answers along. **No file ever comes here.** Everything is kept in memory.

It is a test tool, not the real server. What follows is what the real one needs
to do for the Relay to work with it. All of it is our own first draft, so it
can change.

```
node cloud.mjs
```

| Variable | Default | |
|---|---|---|
| `PORT` | `8080` | |
| `API_KEY` | `test-key` | the one key it accepts |
| `MAX_SHARE_MB` | `100` | the size limit per share |
| `TURN_URLS`, `TURN_USERNAME`, `TURN_CREDENTIAL` | unset | handed to both sides of an accepted share |

## Rules

- The Relay starts every request: the cloud can't reach it. It asks for news
  (`GET /api/v1/shares`) every 2 seconds.
- Bodies and answers are JSON. A refusal is
  `{"ok": false, "error": "..."}` with a 4xx status; the message is shown to
  the user as it is.
- Everything after `connect` needs `Authorization: Bearer <token>`. A 401 makes
  the Relay sign out.

## Messages

All paths start with `/api/v1`.

| Method | Path | Body | Answer |
|---|---|---|---|
| POST | `/connect` | `{instance_id, api_key, email, tag}` | `{session_id, token}`. The same instance and email keep their session id |
| POST | `/disconnect` | `{}` | |
| GET | `/peers` | | `{peers: [{session_id, tag}]}`: who is online, not counting the caller |
| POST | `/shares` | `{to, type, name, size_bytes, meta, relay_only}` | `{share_id, state}`. 413 over the limit, 404 if `to` is not online |
| GET | `/shares` | | `{shares: [share]}`: the caller's, both directions |
| POST | `/shares/:id/accept` or `/reject` | `{}` | the receiver only |
| POST | `/shares/:id/retry` | `{}` | either side, a failed share only: `attempt` goes up and the signals are cleared |
| PUT | `/shares/:id/signal/offer?attempt=n` | session description | the sender only |
| PUT | `/shares/:id/signal/answer?attempt=n` | session description | the receiver only |
| GET | `/shares/:id/signal/{offer,answer}?attempt=n` | | the description; 404 until it is there, 409 if that try is over |
| POST | `/shares/:id/result` | `{attempt, ok, error, details}` | from each side when it finishes |

`type` is `collection`, `repo` or `webview`. `meta` is the share metadata
EDMS reports (size, type, annotation, tags, segments, method counts).

A **session description** is what WebRTC produces,
`{"type": "offer" | "answer", "sdp": "..."}`, with the ICE candidates already
inside the SDP, so there are no separate candidate messages.

A **share** in `GET /shares`:

```json
{
  "share_id": "…",            "role": "send | receive",
  "state": "offered | accepted | rejected | done | failed",
  "attempt": 1,               "type": "repo",
  "name": "My repo",          "size_bytes": 12345,
  "peer_session": "…",        "peer_tag": "bob",
  "has_offer": false,         "relay_only": false,
  "error": null,
  "turn": { "urls": [], "username": "…", "credential": "…" }
}
```

`turn` is optional. Without it a Relay uses its own `turn.yaml`.

A share is `done` when the **receiver** reports `ok`; either side reporting
`ok: false` makes it `failed`.

## What the stand-in does not do

The real server needs these; the stand-in leaves them out: real accounts and
per-user API keys, quotas over time (it only limits one share's size), HTTPS,
and keeping anything across a restart. The size is what the sender reports.
