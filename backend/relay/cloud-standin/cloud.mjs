// A stand-in for the cloud server, to develop and test sharing without it.
// It signs Relays in, applies a size limit, and passes offers and answers
// along. No file ever comes here. Everything is kept in memory.
//
//   node cloud.mjs          (the messages are described in README.md)
//
// PORT (8080), API_KEY (test-key), MAX_SHARE_MB (100). TURN_URLS (comma
// separated), TURN_USERNAME and TURN_CREDENTIAL are handed to both sides of a
// share when set.

import { createServer } from "node:http";
import { randomUUID } from "node:crypto";

const PORT = Number(process.env.PORT ?? 8080);
const API_KEY = process.env.API_KEY ?? "test-key";
const MAX_BYTES = Number(process.env.MAX_SHARE_MB ?? 100) * 1024 * 1024;
const TURN = process.env.TURN_URLS
  ? {
      urls: process.env.TURN_URLS.split(","),
      username: process.env.TURN_USERNAME ?? "",
      credential: process.env.TURN_CREDENTIAL ?? "",
    }
  : null;
const ONLINE_MS = 15_000;
const BODY_LIMIT = 256 * 1024;

const sessions = new Map(); // session_id -> { instance_id, email, tag, token, seen }
const shares = new Map(); // share_id -> share

class Refused extends Error {
  constructor(status, message) {
    super(message);
    this.status = status;
  }
}
const need = (condition, status, message) => {
  if (!condition) throw new Refused(status, message);
};

function connect({ instance_id, api_key, email, tag }) {
  need(api_key === API_KEY, 401, "wrong API key");
  need(instance_id && email, 400, "instance_id and email are needed");
  // the same installation keeps its session id, so its shares carry on
  let [id, session] = [...sessions].find(([, s]) => s.instance_id === instance_id && s.email === email) ?? [];
  if (!session) {
    id = randomUUID();
    session = { instance_id, email };
    sessions.set(id, session);
  }
  Object.assign(session, { tag: String(tag ?? "EDMS").slice(0, 60), token: randomUUID(), seen: Date.now() });
  return { session_id: id, token: session.token };
}

function signedIn(request) {
  const token = request.headers.authorization?.replace(/^Bearer /, "");
  const found = token && [...sessions].find(([, s]) => s.token === token);
  need(found, 401, "sign in first");
  found[1].seen = Date.now();
  return found[0];
}

const online = (id) => Date.now() - sessions.get(id).seen < ONLINE_MS && sessions.get(id).token !== null;

// A share as one of its two sides sees it.
function view(share, me) {
  const sending = share.from === me;
  const other = sending ? share.to : share.from;
  return {
    share_id: share.id,
    role: sending ? "send" : "receive",
    state: share.state,
    attempt: share.attempt,
    type: share.type,
    name: share.name,
    size_bytes: share.size_bytes,
    peer_session: other,
    peer_tag: sessions.get(other).tag,
    has_offer: Boolean(share.signals.offer),
    relay_only: share.relay_only,
    error: share.error,
    turn: share.state === "accepted" ? TURN : null,
  };
}

function createShare(me, { to, type, name, size_bytes, meta, relay_only }) {
  need(sessions.has(to) && to !== me && online(to), 404, "that EDMS is not online");
  need(["collection", "repo", "webview"].includes(type), 400, "type is collection, repo or webview");
  need(typeof name === "string" && name, 400, "name is needed");
  need(Number.isInteger(size_bytes) && size_bytes >= 0, 400, "size_bytes is needed");
  need(size_bytes <= MAX_BYTES, 413, `too large: ${size_bytes} bytes, the limit is ${MAX_BYTES}`);
  const share = {
    id: randomUUID(),
    from: me,
    to,
    type,
    name,
    size_bytes,
    meta,
    relay_only: Boolean(relay_only),
    state: "offered",
    attempt: 1,
    error: null,
    signals: {},
  };
  shares.set(share.id, share);
  return { ok: true, share_id: share.id, state: share.state };
}

function shareFor(me, id) {
  const share = shares.get(id);
  need(share && (share.from === me || share.to === me), 404, "no such share");
  return share;
}

function act(me, share, action, body) {
  if (action === "accept" || action === "reject") {
    need(share.to === me, 403, "only the receiver answers a share");
    need(share.state === "offered", 409, `the share is ${share.state}`);
    share.state = action === "accept" ? "accepted" : "rejected";
  } else if (action === "retry") {
    need(share.state === "failed", 409, "only a failed share can be retried");
    Object.assign(share, { state: "accepted", attempt: share.attempt + 1, error: null, signals: {} });
  } else if (action === "result") {
    // a late report from an earlier try changes nothing
    if (body.attempt === share.attempt && share.state !== "done") {
      if (!body.ok) Object.assign(share, { state: "failed", error: String(body.error ?? "failed") });
      // only the receiver knows the file arrived whole
      else if (share.to === me) Object.assign(share, { state: "done", error: null });
    }
  } else {
    need(false, 404, "no such action");
  }
  return { ok: true, state: share.state };
}

function signal(me, share, kind, method, attempt, body) {
  need(kind === "offer" || kind === "answer", 404, "offer or answer");
  need(share.state === "accepted" && attempt === share.attempt, 409, "that try is over");
  if (method === "PUT") {
    need((kind === "offer" ? share.from : share.to) === me, 403, `not yours to ${kind}`);
    share.signals[kind] = body;
    return { ok: true };
  }
  need(share.signals[kind], 404, `no ${kind} yet`);
  return share.signals[kind];
}

function route(request, url, body) {
  const method = request.method;
  if (method === "GET" && url.pathname === "/health") return { ok: true };
  const [api, version, first, id, action, kind] = url.pathname.split("/").slice(1);
  need(api === "api" && version === "v1", 404, "not found");
  if (method === "POST" && first === "connect") return connect(body);

  const me = signedIn(request);
  if (method === "POST" && first === "disconnect") {
    sessions.get(me).token = null;
    return { ok: true };
  }
  if (method === "GET" && first === "peers") {
    const peers = [...sessions.keys()].filter((other) => other !== me && online(other));
    return { ok: true, peers: peers.map((session_id) => ({ session_id, tag: sessions.get(session_id).tag })) };
  }
  need(first === "shares", 404, "not found");
  if (!id) {
    if (method === "POST") return createShare(me, body);
    const mine = [...shares.values()].filter((s) => s.from === me || s.to === me);
    return { ok: true, shares: mine.map((s) => view(s, me)) };
  }
  const share = shareFor(me, id);
  if (action === "signal") return signal(me, share, kind, method, Number(url.searchParams.get("attempt")), body);
  need(method === "POST", 404, "not found");
  return act(me, share, action, body);
}

createServer((request, response) => {
  const chunks = [];
  let size = 0;
  request.on("data", (chunk) => {
    size += chunk.length;
    if (size > BODY_LIMIT) request.destroy();
    else chunks.push(chunk);
  });
  request.on("end", () => {
    let status = 200;
    let reply;
    try {
      const body = chunks.length ? JSON.parse(Buffer.concat(chunks)) : {};
      reply = route(request, new URL(request.url, "http://cloud"), body);
    } catch (error) {
      status = error.status ?? 400;
      reply = { ok: false, error: error.message };
    }
    response.writeHead(status, { "Content-Type": "application/json" });
    response.end(JSON.stringify(reply));
  });
}).listen(PORT, () => console.log(`cloud stand-in on :${PORT}, limit ${MAX_BYTES} bytes`));
