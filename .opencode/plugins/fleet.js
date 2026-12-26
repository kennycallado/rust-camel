// .opencode/plugins/fleet.js — in-process fleet listener (replaces .fleet/listener.mjs)
//
// Hooks the server event bus directly: no SSE client, no reconnect races,
// no systemd transient unit. Loaded automatically by every opencode instance
// for this project; only the `serve` instance acts (clients would double-fire).
//
// Hardened 2026-09-12 after the silent-wake outage (root cause: fleet.json
// entries drifted from plain sid strings to rich mission objects, and
// `includes(sid)` never matches objects — every mission registered after the
// drift went silent). Changes vs previous version:
//   1. Roster check accepts BOTH entry shapes: "ses_…" strings and
//      { "session": "ses_…", … } mission objects (live-read per event).
//   2. Wake POST has a 10 s timeout (the old listener logged hung POST
//      TimeoutErrors; never let a wake hang unbounded).
//   3. Every WAKE event for an unidentified session is logged once per sid
//      (ev:"wake-event-miss") — during the outage, misses were invisible,
//      which made the plugin look dead when it was merely filtering.
//   4. Hardened 2026-09-30 (bd rc-d0whw, mission 305): (a) a session.idle
//      roster miss no longer drops the event — it appends the buzzer line
//      (marked roster:miss) and enqueues the master wake exactly like
//      error/parked buzzer lines do, so a stale fleet.json can no longer
//      strand an idle mission (class seen in missions 130/131/148). The
//      conductor's own session is exempt (self-wake loop). (b) buzzer
//      appends are atomic: write buzzer.tmp → rename, retry ×3, tmp
//      cleaned on every failure path, last-resort O_APPEND — no torn
//      lines for readers, no orphan buzzer.tmp, no lost wake line.
//
// State dir resolution (import.meta.url based — server cwd independent):
//   1. <repo>/.opencode/fleet/   (target home, post-migration)
//   2. <repo>/.fleet/            (current)
// where <repo> = two levels up from this file's directory.
//
// Wake POST target: env OPENCODE_SERVER || http://localhost:8080
// (the server always listens on its own port; loopback fetch is safe).
import { appendFileSync, existsSync, mkdirSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs";

const BASE = process.env.OPENCODE_SERVER || "http://localhost:8080";
const PLUGIN_DIR = new URL(".", import.meta.url).pathname; // <repo>/.opencode/plugins/
const REPO = new URL("../..", import.meta.url).pathname; // <repo>/

// only the serve instance acts; run/tui clients no-op (they load this too)
//
// 2026-11-04 (opencode 2.2.1): the argv shape changed. The nix 1.x binary
// exposed [runtime, script, 'serve', ...] so index 2 matched; the 2.2.1
// compiled binary exposes [bin, 'serve', '--hostname', ...] and the old check
// silently no-op'd the plugin for every server start. Match the subcommand
// wherever it sits and never treat a `run` client as the server.
const _argv = process.argv.slice(1);
const AM_SERVE = _argv.includes("serve") && !_argv.includes("run");

// opencode 2.2.1 event catalogue (GET /openapi.json, `types` enum, 94 types).
// Verified live on 2026-11-05 by tallying the plugin stream during a real turn:
// provider.updated model.updated session.step.started session.tool.*
// session.inbox.enqueued/delivered session.execution.started
// session.reasoning.* session.text.* session.step.ended session.usage.updated
// session.execution.succeeded — and NO `session.idle`. The idle type exists in
// the catalogue but is not emitted on the plugin stream (two probes went idle
// with time_idle set and nothing arrived). `session.execution.succeeded` is the
// turn-end signal here; `session.idle` stays in the set for versions that do
// emit it. `session.completed`/`session.error` are 1.x names and dead on 2.x.
// `permission.asked` is the stall mode with no turn end at all: a headless
// mission blocked on a prompt simply hangs, so the conductor must hear it.
const WAKE_EVENTS = new Set([
  "session.execution.succeeded",
  "session.idle",
  "session.deleted",
  "session.execution.failed",
  "session.execution.interrupted",
  "permission.asked",
  // 1.x names, kept for the V1 fallback path below.
  "session.completed",
  "session.error",
]);
// Turn ends that a roster miss must still enqueue (rc-d0whw). Not every wake
// event means "the mission stopped": permission.asked is mid-turn.
const TURN_END_EVENTS = new Set([
  "session.execution.succeeded",
  "session.idle",
  "session.execution.failed",
  "session.execution.interrupted",
  "session.completed",
  "session.error",
]);
const WAKE_DEBOUNCE_MS = 60_000;
// All conductor wakes share one endpoint. Per-mission debounce alone lets N
// missions idling in the same second inject N prompts into one conductor turn;
// coalesce globally and let the buzzer + selfwatch replay the rest.
const WAKE_COALESCE_MS = 20_000;
const lastWake = new Map();
let lastConductorWake = 0;
const loggedMiss = new Set(); // sids already logged as wake-event-miss (once each)

// Session id extraction. opencode 2.x wraps the payload in an `Event` envelope
// `{ id, created, type, location?, data }` — the 1.x `properties` object is
// GONE. Reading `properties` on 2.2.1 silently yields "" for every event, so
// the listener looked alive (plugin-loaded logged) while nothing ever fired.
// Verified against @opencode/protocol event.d.ts: session.idle and
// permission.asked both carry `data.sessionID`.
function sidOf(event) {
  const p = event?.data || event?.properties || {};
  const sid =
    p.sessionID ||
    p.session_id ||
    p.sessionId ||
    p?.permission?.sessionID ||
    event?.sessionID ||
    "";
  return typeof sid === "string" && sid.startsWith("ses_") ? sid : "";
}

function stateDir() {
  for (const d of [`${PLUGIN_DIR}../fleet/`, `${REPO}.fleet/`]) {
    if (existsSync(d + "fleet.json")) return d;
  }
  return `${REPO}.fleet/`; // default; logged on first event if missing
}

const log = (o) =>
  appendFileSync(`${stateDir()}events.log`, JSON.stringify({ t: new Date().toISOString(), src: "plugin", ...o }) + "\n");

// fleet.json entries may be plain sid strings ("ses_…") or mission objects
// ({ "session": "ses_…", … }). Normalize both to a Set of ids.
function rosterIds(dir) {
  try {
    const entries = JSON.parse(readFileSync(`${dir}fleet.json`, "utf8"));
    const ids = new Set();
    for (const e of entries) {
      const sid = typeof e === "string" ? e : e?.session;
      if (typeof sid === "string" && sid) ids.add(sid);
    }
    return ids;
  } catch {
    return new Set();
  }
}

function conductorSid(dir) {
  try {
    return JSON.parse(readFileSync(`${dir}conductor.json`, "utf8")).conductor || "";
  } catch {
    return "";
  }
}

// Atomic buzzer append (bd rc-d0whw): write the full replacement content
// to buzzer.tmp, then rename over buzzer — readers (selfwatch tail, master
// read-and-clear) see either the old or the new file, never a torn line.
// Retry ×3 with tmp cleanup on every failure path (no orphan buzzer.tmp);
// final fallback is O_APPEND so the wake line is never lost. The
// read-modify-write window is tight (sync, no awaits) and plugin rewrites
// are one-per-wake-event, so clobbering a concurrent mission-side `>>`
// append is vanishingly rare — and the selfwatch fallback covers it.
function appendBuzzerAtomic(dir, line) {
  const BUZZER = `${dir}buzzer`;
  const TMP = `${dir}buzzer.tmp`;
  for (let attempt = 1; attempt <= 3; attempt++) {
    let prev = "";
    try {
      prev = readFileSync(BUZZER, "utf8");
    } catch {} // missing buzzer = empty log
    try {
      writeFileSync(TMP, prev + line);
      renameSync(TMP, BUZZER);
      return;
    } catch {
      try {
        rmSync(TMP, { force: true }); // cleanup on failure — never orphan the tmp
      } catch {}
    }
  }
  appendFileSync(BUZZER, line); // last resort: line must survive
}

// 2026-11-20: `permission.asked` fires for EVERY external-directory evaluation,
// including the ones `opencode run --auto` and the opencode.json allow rules
// approve immediately — the event carries no outcome. Treating each one as a
// stall woke the conductor once per 20 s coalesce window while nothing was
// pending (`GET /api/session/{sid}/permission` answered `{"data":[]}`). So ask
// the server whether a request is still queued and wake only when it is.
// Fails OPEN (wake): a genuinely blocked mission must never go silent.
async function hasPendingPermission(sid) {
  try {
    // Settle first: the record is created before the event is published, but a
    // few hundred ms removes any enqueue race against `--auto` and keeps a
    // genuinely stuck mission from being read as auto-resolved.
    await new Promise((r) => setTimeout(r, 300));
    const auth = await serverAuthHeader();
    const res = await fetch(`${BASE}/api/session/${sid}/permission`, {
      headers: auth ? { Authorization: auth } : {},
      signal: AbortSignal.timeout(5_000),
    });
    if (!res.ok) return true;
    const body = await res.json();
    const list = body?.data ?? body;
    return Array.isArray(list) ? list.length > 0 : true;
  } catch {
    return true;
  }
}

// Basic-auth header for the local server (2026-09-20 it enforces auth). Read the
// password from the server process env first, then the canonical auth files.
async function serverAuthHeader() {
  try {
    const fs = await import("node:fs");
    let pass = process.env.OPENCODE_SERVER_PASSWORD || "";
    if (!pass) {
      try {
        pass = fs
          .readFileSync(`${REPO}.opencode/fleet/server-auth.env`, "utf8")
          .split("=")
          .slice(1)
          .join("=")
          .trim();
      } catch {
        pass = fs.readFileSync(`${REPO}.opencode/fleet/server-auth`, "utf8").trim();
      }
    }
    return pass ? "Basic " + Buffer.from("opencode:" + pass).toString("base64") : "";
  } catch {
    return "";
  }
}

async function wakeConductor(type, sid, dir, detail = "") {
  let conductor = "";
  try {
    conductor = JSON.parse(readFileSync(`${dir}conductor.json`, "utf8")).conductor;
  } catch {}
  if (!conductor) return log({ ev: "wake-skipped", reason: "no conductor id" });
  if (sid === conductor) return log({ ev: "wake-skipped", reason: "conductor session" });
  const now = Date.now();
  if (now - (lastWake.get(sid) || 0) < WAKE_DEBOUNCE_MS) {
    return log({ ev: "wake-debounced", sid: String(sid).slice(0, 24) });
  }
  // A still-pending permission is the one wake with no turn end behind it: the
  // mission emits nothing else, so coalescing this away strands it until a
  // human looks. Let stalls through the global window (they are rare now that
  // auto-resolved asks never reach here) while still resetting it.
  const isStall = type === "permission.asked";
  if (!isStall && now - lastConductorWake < WAKE_COALESCE_MS) {
    // The buzzer line is already written, so selfwatch still replays this
    // wake if the conductor never picks the earlier one up.
    return log({ ev: "wake-coalesced", sid: String(sid).slice(0, 24) });
  }
  lastWake.set(sid, now);
  lastConductorWake = now;
  if (lastWake.size > 200) {
    for (const [k, t] of lastWake) if (now - t > 3_600_000) lastWake.delete(k);
  }
  const text =
    `[SYSTEM-WAKE via fleet plugin — NOT the human. ` +
    `Event ${type} on fleet session ${sid}.${detail} ` +
    `Protocol: (1) read state-dir buzzer (clear processed lines), ` +
    `(2) read new files in inbox/, ` +
    `(3) act per conductor duties: verify PARKED reports, order landings ` +
    `(systemd-run opencode run --server ${BASE} --session <sid>), ` +
    `or inject continuation if a mission stalled mid-turn. ` +
    `(4) If nothing actionable, reply briefly and stop — do not spin.]`;
  try {
    // 2026-09-20: server enforces Basic auth; 2026-11-04: the canonical file
    // is server-auth.env (KEY=VALUE), the bare server-auth file is the older
    // fallback. Resolution lives in serverAuthHeader() (shared with the
    // pending-permission probe).
    const authHeader = await serverAuthHeader();
    // 2026-11-04 (opencode 2.2.1): the message-send route moved to
    // POST /api/session/{id}/prompt with { text }. The old
    // POST /session/{id}/message is GET-only now and answers 405, which
    // silently killed every fleet wake.
    const res = await fetch(`${BASE}/api/session/${conductor}/prompt`, {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        ...(authHeader ? { Authorization: authHeader } : {}),
      },
      body: JSON.stringify({ text, resume: true, delivery: "queue" }),
      signal: AbortSignal.timeout(25_000),
    });
    log({ ev: "wake-posted", to: conductor.slice(0, 16), http: res.status });
    if (res.status !== 200) {
      // 2026-09-13 incident: stale conductor.json id → silent 404, parked
      // mission invisible for hours. A failed delivery must scream at the
      // desktop so the human notices even when the conductor is deaf.
      log({ ev: "wake-lost", to: conductor.slice(0, 16), http: res.status });
      const note =
        `FLEET WAKE LOST (http ${res.status}) — fix .opencode/fleet/conductor.json`;
      try {
        const { execFileSync } = await import("node:child_process");
        execFileSync("notify-send", ["-u", "critical", "camel-fleet", note], {
          stdio: "ignore",
        });
      } catch {}
    }
  } catch (e) {
    log({ ev: "wake-error", err: String(e).slice(0, 150) });
  }
}

// Subagent (worker) sessions are spawned via the task tool and carry
// parent_id in the session DB. They are roster:miss BY DESIGN — their idles
// must NOT wake the conductor (echo flood seen 2026-10-03 with w_fast-first
// worker volume). Top-level sessions (missions) have no parent and keep the
// rc-d0whw wake-on-miss protection. Fails OPEN: on any lookup error the
// session is treated as top-level (wake), never stranding a parked mission.
//
// 2026-11-04 (opencode 2.2.1): the table moved. 1.x wrote `session`; 2.x
// writes `session_v2`. Verified against the live DB: 4124 rows in both, 71
// only in session_v2 (every session since 2026-11-02), and 0 only in
// `session`. Reading `session` alone therefore returned no row for EVERY new
// session, so isSubagent() was false for all subagents and each worker idle
// woke the conductor — the exact echo flood this guard exists to stop.
// Probe both tables, preferring the new one, and cache the one that answers.
let _sqlite = null; // { db, table } once opened
let _sqliteRetryAt = 0;
async function sessionsDb() {
  if (_sqlite) return _sqlite;
  if (Date.now() < _sqliteRetryAt) return null;
  _sqliteRetryAt = Date.now() + 60_000;
  try {
    const sqlite = await import("bun:sqlite");
    const home = process.env.HOME || "/home/kenny";
    const db = new sqlite.Database(
      `${home}/.local/share/opencode/opencode.db`,
      { readonly: true }
    );
    let table = "";
    for (const t of ["session_v2", "session"]) {
      try {
        db.query(`SELECT count(*) AS n FROM ${t}`).get();
        table = t;
        break;
      } catch {} // table absent on this schema
    }
    if (!table) {
      try {
        db.close();
      } catch {}
      return null;
    }
    _sqlite = { db, table };
    return _sqlite;
  } catch {
    return null; // bun:sqlite unavailable (plain Node host) — fail open
  }
}

async function isSubagent(sid) {
  const h = await sessionsDb();
  if (!h) return false; // fail open (wake)
  try {
    const row = h.db.query(`SELECT parent_id FROM ${h.table} WHERE id = ?`).get(sid);
    // No row = session not persisted yet (created milliseconds ago). Fail open.
    return Boolean(row && row.parent_id);
  } catch {
    return false;
  }
}

let _idleShapeLogged = false;
let _shapeLogged = false;
function logIdleShapeOnce(properties) {
  if (_idleShapeLogged || !properties) return;
  _idleShapeLogged = true;
  try {
    log({ ev: "idle-shape", keys: Object.keys(properties).join(",") });
  } catch {}
}

async function handleEvent(event, dir) {
  try {
    const type = event?.type || "";
    if (!WAKE_EVENTS.has(type)) return;
    const sid = sidOf(event);
    if (!sid) return;
    if (!_shapeLogged) {
      // One-shot envelope diagnostic: when the server renames `properties` to
      // `data` (or shifts a field), this line names the new shape instead of
      // leaving a silent listener.
      _shapeLogged = true;
      log({
        ev: "event-shape",
        type,
        keys: Object.keys(event || {}).join(","),
        payload: Object.keys(event?.data || event?.properties || {}).join(","),
      });
    }
    // 2026-11-20: an auto-approved permission is not a stall. `--auto` and the
    // opencode.json allow rules answer the request before anyone reads the
    // event, so waking on it is pure noise. Probe the server first: only a
    // request that is still queued wakes the conductor (hasPendingPermission
    // fails open, so a probe error keeps the wake).
    if (type === "permission.asked" && !(await hasPendingPermission(sid))) {
      log({
        ev: "permission-auto-resolved",
        sid: String(sid).slice(0, 24),
        action: event?.data?.action ?? "?",
      });
      return;
    }
    // Permission stalls carry the actionable detail (action + resources) in
    // `data`; pass it through so the conductor can diagnose without a prompt.
    const detail =
      type === "permission.asked"
        ? ` Action=${event?.data?.action ?? "?"}` +
          ` resources=${(event?.data?.resources || []).slice(0, 3).join(",")}` +
          (event?.data?.message
            ? ` message=${String(event.data.message).slice(0, 120)}`
            : "")
        : "";
    // live roster read (no restart needed to update fleet.json)
    const fleet = rosterIds(dir);
    if (!fleet.has(sid)) {
      if (!loggedMiss.has(sid)) {
        loggedMiss.add(sid);
        log({ ev: "wake-event-miss", type, sid: String(sid).slice(0, 24) });
      }
      // rc-d0whw: an idle roster miss must still enqueue a master wake,
      // exactly like error/parked buzzer lines do (selfwatch fires on
      // them). Dropping it strands a parked mission when fleet.json is
      // stale (missions 130/131/148). The conductor's own idle is
      // exempt BEFORE the buzzer append — its line would make selfwatch
      // wake the master every cycle (indirect self-wake loop).
      if (TURN_END_EVENTS.has(type) && sid !== conductorSid(dir)) {
        logIdleShapeOnce(event?.data || event?.properties);
        const subagent = await isSubagent(sid);
        appendBuzzerAtomic(
          dir,
          `${new Date().toISOString()} ${type} ${sid} roster:miss${subagent ? ":subagent" : ""}\n`
        );
        log({ ev: type, sid: String(sid).slice(0, 24), fleet: false, enqueued: !subagent });
        if (!subagent) await wakeConductor(type, sid, dir, detail);
      }
      return;
    }
    appendBuzzerAtomic(dir, `${new Date().toISOString()} ${type} ${sid}\n`);
    log({ ev: type, sid: String(sid).slice(0, 24), fleet: true });
    await wakeConductor(type, sid, dir, detail);
  } catch (e) {
    log({ ev: "plugin-error", err: String(e).slice(0, 200) });
  }
}

function prepareState() {
  const dir = stateDir();
  for (const d of [dir, dir + "inbox/"]) if (!existsSync(d)) mkdirSync(d, { recursive: true });
  return dir;
}

// V2 plugin entrypoint (opencode 2.x). `Plugin.define` only validates and
// returns this same shape, so a plain object with `id` + `setup` loads
// without importing the packaged helper (the local plugin dir has no
// @opencode/plugin dependency).
//
// Subscription contract (verified against @opencode/plugin + @opencode/client
// 2.0.x, 2026-11-05):
//   - `ctx.event.subscribe()` takes NO arguments and returns an Effect
//     `Stream<Event>` (async-iterable), so `for await` works. The old call
//     passed `{ signal }`, which the implementation ignores.
//   - Event envelope is `{ id, created, type, location?, data }`. The 1.x
//     `properties` object does not exist; reading it made every event look
//     like a session-less one and the listener silently dropped them all.
//   - `abort()` therefore cannot cancel the stream; the loop checks the signal
//     between events, and reconnects after 2 s if the stream ends or throws
//     (buzzer + selfwatch cover the gap).
const fleetPlugin = {
  id: "fleet",
  async setup(ctx) {
    if (!AM_SERVE) return; // run/tui clients no-op
    const dir = prepareState();
    log({ ev: "plugin-loaded", api: "v2", base: BASE, dir });
    const controller = new AbortController();
    let lastErrLog = 0;
    void (async () => {
      while (!controller.signal.aborted) {
        try {
          for await (const event of ctx.event.subscribe()) {
            if (controller.signal.aborted) break;
            await handleEvent(event, dir);
          }
        } catch (e) {
          // Rate-limit: a permanently broken stream must not append a line
          // every 2 s for the life of the server.
          const now = Date.now();
          if (now - lastErrLog > 60_000) {
            lastErrLog = now;
            log({ ev: "plugin-error", err: String(e).slice(0, 200) });
          }
        }
        if (controller.signal.aborted) break;
        await new Promise((r) => setTimeout(r, 2000));
      }
    })();
    // setup's return value is the cleanup function.
    return () => controller.abort();
  },
};

// V1 compatibility (opencode 1.18.29 still supported by the fleet docs).
// V2 loaders ignore the extra `server` key; V1 loaders call it.
fleetPlugin.server = async () => {
  if (!AM_SERVE) return {};
  const dir = prepareState();
  log({ ev: "plugin-loaded", api: "v1", base: BASE, dir });
  return {
    event: async ({ event }) => handleEvent(event, dir),
  };
};

export default fleetPlugin;
export const FleetPlugin = fleetPlugin;
