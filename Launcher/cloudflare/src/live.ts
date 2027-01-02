// Live watching: passes a run from the launcher playing it to the launchers watching it. `/live?code=CODE`
// opens a WebSocket to the object that has that run, so nothing here touches a room (index.ts). What is said is
// in Launcher/proto/src/live.rs, and podrace-server (Launcher/server/src/live.rs) does the same.
//
// The run itself goes through as binary messages that aren't read or stored. The player's launcher keeps all of
// it and sends a part again when a watcher asks, so this object can sleep, move or restart at any time. All it
// stores is who may be here, in a row written when someone joins, gets ready or leaves.

import { DurableObject } from "cloudflare:workers";
import { addressKey, Guesses, TOO_MANY_WATCH } from "./guesses";

const PROTOCOL = 1;
const CODE = /^[ABCDEFGHJKLMNPQRSTUVWXYZ]{4,6}$/;
const MAX_WATCHERS = 100;
const MAX_TEXT = 8 * 1024;
/** Who it's for and where in the run it is (u32, u64), then at most 32 KB of the run. */
const PIECE_HEAD = 12;
const MAX_PIECE = PIECE_HEAD + 32 * 1024;
const HELLO_TIMEOUT_MS = 10_000;
/** A code is given up this long after the last of its run was heard. */
const KEEP_MS = 30 * 60_000;
/** Messages one connection may send in 10 seconds. A player sends one a second, and more for someone who was away. */
const PLAYER_RATE = 200;
const WATCHER_RATE = 20;
/** Minutes of runs watched in a day, for everyone together: 150 hours. The free plan's daily limits stop the rooms
 * too when they're used up, and an hour takes at most 330 of 100,000 requests. */
const MAX_MINUTES_A_DAY = 150 * 60;
/** They're counted this many at a time, so a run that is soon started again takes no more than it needs. */
const STEP = 5;
const STEP_MS = STEP * 60_000;

export interface LiveEnv {
  LIVE: DurableObjectNamespace<Live>;
}

/** What a watcher has to match, and what is shown of the run. The launchers read it, not this. */
type About = Record<string, unknown>;

interface Watcher {
  token: string;
  name: string;
  ready: boolean;
}

interface Run {
  token: string;
  about: About;
  started: boolean;
  ended: boolean;
  last: number;
  next: number;
  watchers: Record<number, Watcher>;
}

/** A socket's state. Watcher 0 is the player. */
interface Seat {
  opened: number;
  /** What the client's address is counted under (guesses.ts). Left out for a client that is never limited. */
  from?: string;
  /** Normalized watch code from the request URL. */
  code?: string;
  /** It asked to watch, and the answer waits for the "guesses" object. */
  joining?: boolean;
  id?: number;
}

export async function handleLive(request: Request, env: LiveEnv): Promise<Response | null> {
  const url = new URL(request.url);
  if (url.pathname !== "/live") return null;
  const code = (url.searchParams.get("code") ?? "").toUpperCase();
  if (request.headers.get("Upgrade")?.toLowerCase() !== "websocket" || !CODE.test(code)) {
    return new Response("Watch a run from the Podrace launcher.\n", { status: 400 });
  }
  return env.LIVE.getByName(`run:${code}`).fetch(request);
}

export class Live extends DurableObject<LiveEnv> {
  private run: Run | undefined;
  /** Messages in the current 10 seconds. Forgotten when the object sleeps, which takes as long. */
  private rates = new WeakMap<WebSocket, { from: number; count: number }>();
  /** Wrong watch codes by address, on the "guesses" object. In memory only, as in Rooms. */
  private guesses = new Guesses();

  constructor(ctx: DurableObjectState, env: LiveEnv) {
    super(ctx, env);
    ctx.blockConcurrencyWhile(async () => {
      this.run = await ctx.storage.get<Run>("run");
    });
  }

  /** On the object that counts for all of them: whether today has room for another STEP. */
  async takeStep(asked: boolean): Promise<boolean> {
    const day = new Date().toISOString().slice(0, 10);
    const had = await this.ctx.storage.get<{ day: string; minutes: number }>("minutes");
    const minutes = had?.day === day ? had.minutes : 0;
    if (asked && minutes >= MAX_MINUTES_A_DAY) return false;
    await this.ctx.storage.put("minutes", { day, minutes: minutes + STEP });
    return true;
  }

  /** On the "guesses" object: whether joins by code from `address` are refused. */
  async guessRefused(address: string): Promise<boolean> {
    return this.guesses.refused(address, Date.now());
  }

  /** On the "guesses" object: `address` tried to watch `code`, and there is no such run. */
  async guessWrong(address: string, code: string): Promise<void> {
    this.guesses.wrong(address, code, Date.now());
  }

  async fetch(request: Request): Promise<Response> {
    if (this.ctx.getWebSockets().length >= MAX_WATCHERS + 20) {
      return new Response("Too many people are watching.", { status: 503 });
    }
    const pair = new WebSocketPair();
    this.ctx.acceptWebSocket(pair[1]);
    const from = addressKey(request.headers.get("CF-Connecting-IP"));
    const code = (new URL(request.url).searchParams.get("code") ?? "").toUpperCase();
    pair[1].serializeAttachment({ opened: Date.now(), code, ...(from === null ? {} : { from }) } satisfies Seat);
    await this.alarmBy(Date.now() + HELLO_TIMEOUT_MS);
    return new Response(null, { status: 101, webSocket: pair[0] });
  }

  private async alarmBy(at: number): Promise<void> {
    const set = await this.ctx.storage.getAlarm();
    if (set === null || set > at) await this.ctx.storage.setAlarm(at);
  }

  /** Closes who never said what they want, counts the run's minutes, and gives up a code nobody plays on. */
  async alarm(): Promise<void> {
    const now = Date.now();
    let next = Infinity;
    for (const ws of this.ctx.getWebSockets()) {
      const s = seat(ws);
      if (s.id !== undefined) continue;
      const due = s.opened + HELLO_TIMEOUT_MS;
      if (due <= now) refuse(ws, "No hello in time.");
      else next = Math.min(next, due);
    }
    const run = this.run;
    if (run) {
      if (this.socket(0)) {
        run.last = now;
        if (run.started && !run.ended && run.next <= now) {
          await this.budget().takeStep(false);
          run.next = now + STEP_MS;
        }
        if (run.started && !run.ended) next = Math.min(next, run.next);
        await this.save();
      } else if (run.last + KEEP_MS <= now) {
        return this.close("The player has gone.");
      }
      next = Math.min(next, now + KEEP_MS);
    }
    if (next !== Infinity) await this.ctx.storage.setAlarm(next);
    else await this.ctx.storage.deleteAll();
  }

  private budget(): DurableObjectStub<Live> {
    return this.env.LIVE.getByName("hours");
  }

  private guesser(): DurableObjectStub<Live> {
    return this.env.LIVE.getByName("guesses");
  }

  private async save(): Promise<void> {
    await this.ctx.storage.put("run", this.run!);
  }

  private async close(why: string): Promise<void> {
    for (const ws of this.ctx.getWebSockets()) refuse(ws, why);
    this.run = undefined;
    await this.ctx.storage.deleteAlarm();
    await this.ctx.storage.deleteAll();
  }

  private socket(id: number): WebSocket | undefined {
    return this.ctx.getWebSockets().find((ws) => seat(ws).id === id);
  }

  async webSocketMessage(ws: WebSocket, message: string | ArrayBuffer): Promise<void> {
    const { id, joining } = seat(ws);
    if (this.tooMany(ws, id === 0 ? PLAYER_RATE : WATCHER_RATE)) return drop(ws, 1008);
    if (typeof message !== "string") {
      if (id !== 0 || message.byteLength <= PIECE_HEAD || message.byteLength > MAX_PIECE) return drop(ws, 1008);
      const to = new DataView(message).getUint32(0, true);
      for (const other of this.ctx.getWebSockets()) {
        const at = seat(other).id;
        if (at && (to === 0 || to === at)) send(other, message);
      }
      return;
    }
    const msg = message.length <= MAX_TEXT ? parse(message) : null;
    if (!msg) return drop(ws, 1003);
    if (id === undefined) {
      // One connection is one watcher.
      if (joining) return unseat(ws);
      if (msg.protocol !== PROTOCOL) return refuse(ws, "The room server has another version of live watching. Update Podrace.");
      if (msg.t === "open") return this.open(ws, msg);
      if (msg.t === "watch") return this.watch(ws, msg);
      return drop(ws, 1008);
    }
    const run = this.run;
    if (!run) return drop(ws, 1008);
    if (id === 0) {
      if (msg.t === "start" && !run.started) {
        run.started = true;
        run.next = Date.now() + STEP_MS;
        // Who isn't ready misses this one.
        for (const [key, watcher] of Object.entries(run.watchers)) {
          if (watcher.ready) continue;
          const late = this.socket(Number(key));
          delete run.watchers[Number(key)];
          if (late) refuse(late, "The run started before you were ready.");
        }
        await this.save();
        this.toWatchers({ t: "started" });
        this.tellPlayer();
        await this.alarmBy(run.next);
      } else if (msg.t === "end" && !run.ended) {
        run.ended = true;
        await this.save();
        this.toWatchers({ t: "ended" });
      } else if (msg.t === "close") {
        await this.close("The player stopped sharing.");
      } else if (msg.t === "remove" && typeof msg.id === "number" && run.watchers[msg.id]) {
        const gone = this.socket(msg.id);
        delete run.watchers[msg.id];
        await this.save();
        if (gone) refuse(gone, "The player removed you.");
        this.tellPlayer();
      }
      return;
    }
    const me = run.watchers[id];
    if (!me) return drop(ws, 1008);
    if (msg.t === "ready" && typeof msg.ready === "boolean" && !run.started && me.ready !== msg.ready) {
      me.ready = msg.ready;
      await this.save();
      this.tellPlayer();
    } else if (msg.t === "from" && Number.isSafeInteger(msg.at) && (msg.at as number) >= 0) {
      const player = this.socket(0);
      if (player) send(player, { t: "from", id, at: msg.at });
    }
  }

  private async open(ws: WebSocket, msg: Msg): Promise<void> {
    const run = this.run;
    if (run) {
      if (msg.token !== run.token) return refuse(ws, "That code is taken.");
      // A connection that dropped may not have closed yet.
      const old = this.socket(0);
      if (old) unseat(old);
      run.last = Date.now();
      await this.save();
    } else {
      if (typeof msg.about !== "object" || msg.about === null || Array.isArray(msg.about)) return drop(ws, 1003);
      if (!(await this.budget().takeStep(true))) {
        return refuse(ws, "Live watching has been used too much today. It works again after midnight UTC.");
      }
      if (this.run) return refuse(ws, "That code is taken.");
      const now = Date.now();
      this.run = { token: random(), about: msg.about as About, started: false, ended: false, last: now, next: 0, watchers: {} };
      await this.save();
      await this.alarmBy(now + KEEP_MS);
    }
    ws.serializeAttachment({ opened: seat(ws).opened, id: 0 } satisfies Seat);
    send(ws, { t: "opened", token: this.run!.token });
    this.tellPlayer();
    this.toWatchers({ t: "player", here: true });
  }

  private async watch(ws: WebSocket, msg: Msg): Promise<void> {
    if (msg.token !== undefined && msg.token !== null && typeof msg.token !== "string") return drop(ws, 1003);
    let run: Run | undefined;
    let id: number | undefined;
    if (typeof msg.token === "string") {
      run = this.run;
      if (!run) return refuse(ws, "You're no longer in this run.");
      id = Object.keys(run.watchers).map(Number).find((key) => run!.watchers[key].token === msg.token);
      if (id === undefined) return refuse(ws, "You're no longer in this run.");
      const old = this.socket(id);
      if (old) unseat(old);
    } else {
      // Guessing codes is slowed down: guesses.ts says what counts.
      const { from, code } = seat(ws);
      if (from !== undefined) {
        ws.serializeAttachment({ ...seat(ws), joining: true } satisfies Seat);
        const refused = await this.guesser().guessRefused(from);
        // It closed meanwhile, or was closed.
        if (!seat(ws).joining) return;
        if (refused) return refuse(ws, TOO_MANY_WATCH);
      }
      run = this.run;
      if (!run) {
        if (from !== undefined && code) await this.guesser().guessWrong(from, code);
        return refuse(ws, "Nobody is sharing a run with that code.");
      }
      if (run.started) return refuse(ws, "It's too late to join: this run has started. You can watch the next one.");
      const taken = Object.keys(run.watchers).map(Number);
      if (taken.length >= MAX_WATCHERS) return refuse(ws, "Too many people are watching this run.");
      const name = typeof msg.name === "string" ? Array.from(msg.name.trim()).slice(0, 24).join("") : "";
      id = 1;
      while (taken.includes(id)) id++;
      run.watchers[id] = { token: random(), name, ready: false };
      await this.save();
    }
    ws.serializeAttachment({ opened: seat(ws).opened, id } satisfies Seat);
    const { token, ready } = run.watchers[id];
    send(ws, { t: "watching", id, token, about: run.about, ready, started: run.started, ended: run.ended, player: !!this.socket(0) });
    this.tellPlayer();
  }

  async webSocketClose(ws: WebSocket): Promise<void> {
    await this.left(ws);
  }

  async webSocketError(ws: WebSocket): Promise<void> {
    await this.left(ws);
  }

  private async left(ws: WebSocket): Promise<void> {
    const { id } = seat(ws);
    unseat(ws);
    const run = this.run;
    if (id === undefined || !run) return;
    if (id === 0) {
      run.last = Date.now();
      await this.save();
      return this.toWatchers({ t: "player", here: false });
    }
    // Once it runs they can come back to where they were. Before that they just join again.
    if (!run.started && run.watchers[id]) {
      delete run.watchers[id];
      await this.save();
    }
    this.tellPlayer();
  }

  private tellPlayer(): void {
    const player = this.socket(0);
    if (!player || !this.run) return;
    const here = new Set(this.ctx.getWebSockets().map((ws) => seat(ws).id));
    const list = Object.entries(this.run.watchers).map(([id, { name, ready }]) => ({ id: Number(id), name, ready, here: here.has(Number(id)) }));
    send(player, { t: "watchers", list });
  }

  private toWatchers(msg: object): void {
    for (const ws of this.ctx.getWebSockets()) if (seat(ws).id) send(ws, msg);
  }

  private tooMany(ws: WebSocket, most: number): boolean {
    const now = Date.now();
    let rate = this.rates.get(ws);
    if (!rate || now - rate.from >= 10_000) this.rates.set(ws, (rate = { from: now, count: 0 }));
    return ++rate.count > most;
  }
}

type Msg = Record<string, unknown> & { t: string };

function parse(text: string): Msg | null {
  try {
    const v: unknown = JSON.parse(text);
    return typeof v === "object" && v !== null && typeof (v as Msg).t === "string" ? (v as Msg) : null;
  } catch {
    return null;
  }
}

function seat(ws: WebSocket): Seat {
  return (ws.deserializeAttachment() as Seat | null) ?? { opened: 0 };
}

function send(ws: WebSocket, msg: object | ArrayBuffer): void {
  try {
    ws.send(msg instanceof ArrayBuffer ? msg : JSON.stringify(msg));
  } catch {
    // Already closing.
  }
}

function drop(ws: WebSocket, code: number, reason = ""): void {
  try {
    ws.close(code, reason);
  } catch {
    // Already closed.
  }
}

/** Says why and closes, so that this socket no longer counts as anyone's. */
function refuse(ws: WebSocket, message: string): void {
  send(ws, { t: "error", message });
  unseat(ws);
}

function unseat(ws: WebSocket): void {
  ws.serializeAttachment({ opened: 0 } satisfies Seat);
  drop(ws, 1000);
}

function random(): string {
  return Array.from(crypto.getRandomValues(new Uint8Array(16)), (b) => b.toString(16).padStart(2, "0")).join("");
}
