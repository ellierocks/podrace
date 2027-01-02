// Drives a room server through the Podrace protocol and checks every reply. Runs against either
// server, so the Worker can be checked against podrace-server:
//   node test/protocol.mjs --dev ws://127.0.0.1:8787    (npm run dev)
//   node test/protocol.mjs ws://127.0.0.1:47800         (podrace-server)
//
// `--dev` says the server is `wrangler dev`, which takes a client's address from the
// CF-Connecting-IP header it sends (Cloudflare sets that itself). Only so can one machine be many
// addresses, which the limit on wrong room codes needs. podrace-server has those tests of its own,
// with the same names (Launcher/server/src/lib.rs).
import assert from "node:assert/strict";

const args = process.argv.slice(2);
const DEV = args.includes("--dev");
const URL = args.find((arg) => !arg.startsWith("--")) ?? "ws://127.0.0.1:8787";
/** A server on this machine never limits this machine's wrong room codes. Another one would. */
const LOCAL = /^wss?:\/\/(127\.\d+\.\d+\.\d+|localhost|\[::1\])(:|\/|$)/.test(URL);
/** MAX_WRONG_CODES and TOO_MANY in src/guesses.ts and Launcher/server/src/guesses.rs. */
const MAX_WRONG_CODES = 10;
const TOO_MANY = { t: "error", message: "Too many wrong room codes. Wait a minute and try again." };
const player = (name, player_ports = false) => ({
  name,
  player_ports,
  version: "0.1.0",
  game: "GL5E4F",
  revision: 0,
  link: 1,
  mods: ["baby-menu:0123456789abcdef"],
});

class Client {
  /** `from` is the address to come from, for a server that takes it from the header. */
  constructor(from) {
    this.inbox = [];
    this.waiters = [];
    this.closed = new Promise((resolve) => (this.onClosed = resolve));
    this.ws = from ? new WebSocket(URL, { headers: { "CF-Connecting-IP": from } }) : new WebSocket(URL);
    this.ws.onmessage = (e) => {
      this.inbox.push(JSON.parse(e.data));
      this.waiters.splice(0).forEach((w) => w());
    };
    this.ws.onclose = (e) => {
      this.onClosed(e.code);
      this.waiters.splice(0).forEach((w) => w());
    };
  }
  open() {
    return new Promise((resolve, reject) => {
      this.ws.onopen = resolve;
      this.ws.onerror = () => reject(new Error(`can't reach ${URL}`));
    });
  }
  send(msg) {
    this.ws.send(typeof msg === "string" ? msg : JSON.stringify(msg));
  }
  async next(ms = 3000) {
    const deadline = Date.now() + ms;
    while (this.inbox.length === 0) {
      if (this.ws.readyState === WebSocket.CLOSED) throw new Error("closed while waiting for a message");
      const left = deadline - Date.now();
      if (left <= 0) throw new Error("no message");
      await new Promise((resolve) => {
        this.waiters.push(resolve);
        setTimeout(resolve, left);
      });
    }
    return this.inbox.shift();
  }
  async quiet(ms = 300) {
    await new Promise((r) => setTimeout(r, ms));
    assert.deepEqual(this.inbox, [], "unexpected message");
  }
  async closes(ms = 3000) {
    return Promise.race([this.closed, new Promise((_, rej) => setTimeout(() => rej(new Error("not closed")), ms))]);
  }
  close() {
    this.ws.close();
  }
}

async function client(hello, from) {
  const c = new Client(from);
  await c.open();
  if (hello) c.send({ t: "hello", protocol: 1, ...hello });
  return c;
}

/** What a join of `room` from `from` is refused with. */
async function refusal(room, from) {
  const c = await client({ room, player: player("Guesser") }, from);
  const reply = await c.next();
  await c.closes();
  return reply;
}

const noRoom = (code) => ({ t: "error", message: `There is no room ${code}. Check the code with the host.` });

/** `n` codes that are no room's, given the `rooms` these tests have open. */
function wrongCodes(n, ...rooms) {
  const letters = [..."ABCDEFGHJKLMNPQRSTUVWXYZ"];
  const all = letters.flatMap((a) => letters.map((b) => `ZZ${a}${b}`));
  return all.filter((code) => !rooms.includes(code)).slice(0, n);
}

// Addresses nobody has, new in every run: the server remembers the last run's for a minute.
const random = (n) => Math.floor(Math.random() * n);
const address = () => `198.${18 + random(2)}.${random(256)}.${1 + random(254)}`;
const network = () => `2001:db8:${random(65536).toString(16)}`;

const tests = {
  // Each game has its own number (podrace-proto). The launchers compare them, so that a server never has to be
  // updated for one.
  async "the co-op number is passed on unread"() {
    const games = [
      ["GL5E4F", 0, 183, 184],
      ["pc-jp-1.0", null, 184, 183],
      ["pc-jp-1.0", null, 0xffffffff, 183],
    ];
    for (const [game, revision, mine, theirs] of games) {
      const as = (name, link) => ({ ...player(name), game, revision, link });
      const a = await client({ room: null, player: as("Ellie", mine) });
      const { room } = await a.next();
      const b = await client({ room, player: as("Ada", theirs) });
      await b.next();
      assert.deepEqual((await b.next()).player, as("Ellie", mine));
      assert.deepEqual((await a.next()).player, as("Ada", theirs));
      a.send({ t: "ready", ready: true });
      b.send({ t: "ready", ready: true });
      a.send({ t: "chat", text: "still here" });
      assert.deepEqual(await b.next(), { t: "peer_ready", ready: true });
      assert.deepEqual(await b.next(), { t: "chat", text: "still here" });
      a.close();
      b.close();
    }
  },

  async "host, join, ready, start, run messages, leave"() {
    const a = await client({ room: null, player: player("Ellie") });
    const joined = await a.next();
    assert.equal(joined.t, "joined");
    assert.match(joined.room, /^[ABCDEFGHJKLMNPQRSTUVWXYZ]{4}$/);
    assert.equal(joined.seat, 0);
    assert.match(joined.id, /^[0-9a-f]{16}$/);
    a.send({ t: "ready", ready: true });
    await a.quiet();

    const typed = ` ${joined.room.slice(0, 2).toLowerCase()}-${joined.room.slice(2)} `;
    const b = await client({ room: typed, player: { name: "x".repeat(40), version: "0.1.0" } });
    const bj = await b.next();
    assert.match(bj.resume, /^[0-9a-f]{32}$/);
    assert.notEqual(bj.resume, joined.resume);
    assert.deepEqual({ ...bj, id: "", resume: "" }, { t: "joined", room: joined.room, seat: 1, id: "", player_ports: true, room_settings: true, fast_loads_supported: true, mod_options: true, resume: "" });
    assert.deepEqual(await b.next(), { t: "peer", seat: 0, id: joined.id, player: player("Ellie") });
    assert.deepEqual(await b.next(), { t: "peer_ready", ready: true });
    assert.deepEqual(await a.next(), {
      t: "peer",
      seat: 1,
      id: bj.id,
      player: { name: "x".repeat(24), version: "0.1.0", game: null, revision: null, link: 0, player_ports: false, mods: null },
    });

    b.send({ t: "start", delay: 2 });
    assert.deepEqual(await b.next(), { t: "error", message: "Both players must be in the room and ready." });
    a.send({ t: "start", delay: 2 });
    assert.deepEqual(await a.next(), { t: "error", message: "Both players must be in the room and ready." });
    b.send({ t: "ready", ready: true });
    assert.deepEqual(await a.next(), { t: "peer_ready", ready: true });
    a.send({ t: "start", delay: 9 });
    const sa = await a.next();
    const sb = await b.next();
    assert.equal(sa.t, "start");
    assert.equal(sa.fast_loads, false);
    assert.equal(sa.delay, 6);
    assert.match(sa.run, /^[0-9a-f]{16}$/);
    assert.deepEqual(sb, sa);
    // Starting cleared both ready flags.
    a.send({ t: "start", delay: 2 });
    assert.equal((await a.next()).t, "error");
    b.send({ t: "ended", reason: "stopped" });
    assert.deepEqual(await a.next(), { t: "peer_ended", reason: "stopped" });
    // Delay 0 (adaptive) passes through.
    a.send({ t: "ready", ready: true });
    assert.deepEqual(await b.next(), { t: "peer_ready", ready: true });
    b.send({ t: "ready", ready: true });
    assert.deepEqual(await a.next(), { t: "peer_ready", ready: true });
    a.send({ t: "start", delay: 0 });
    assert.equal((await a.next()).delay, 0);
    assert.equal((await b.next()).delay, 0);

    a.send({ t: "signal", data: { ice: ["candidate"], n: 1 } });
    assert.deepEqual(await b.next(), { t: "signal", data: { ice: ["candidate"], n: 1 } });
    b.send({ t: "chat", text: "  " });
    b.send({ t: "chat", text: "é".repeat(400) });
    assert.deepEqual(await a.next(), { t: "chat", text: "é".repeat(300) });
    b.send({ t: "ended", reason: "r".repeat(250) });
    assert.deepEqual(await a.next(), { t: "peer_ended", reason: "r".repeat(200) });
    await a.quiet();
    await b.quiet(0);

    b.close();
    assert.deepEqual(await a.next(), { t: "peer_left" });

    // The seat is free again, and ready flags were reset.
    const c = await client({ room: joined.room, player: player("Third") });
    assert.equal((await c.next()).seat, 1);
    assert.equal((await c.next()).t, "peer");
    assert.equal((await a.next()).t, "peer");
    await c.quiet();
    a.close();
    assert.deepEqual(await c.next(), { t: "peer_left" });
    // The host's seat opens to the next to join.
    const d = await client({ room: joined.room, player: player("Fourth") });
    assert.equal((await d.next()).seat, 0);
    assert.equal((await d.next()).t, "peer");
    c.close();
    d.close();
    await d.closes();
  },

  async "only the host can swap ports and start"() {
    const host = await client({ room: null, player: player("Host", true) });
    const { room } = await host.next();
    const guest = await client({ room, player: player("Guest", true) });
    assert.equal((await guest.next()).seat, 1);
    await guest.next();
    await host.next();

    host.send({ t: "ready", ready: true });
    assert.equal((await guest.next()).t, "peer_ready");
    guest.send({ t: "ready", ready: true });
    assert.equal((await host.next()).t, "peer_ready");
    // Guest cannot swap ports.
    guest.send({ t: "set_player_ports", swapped: true });
    await Promise.all([host.quiet(), guest.quiet()]);
    // Host can swap ports, which clears ready flags.
    host.send({ t: "set_player_ports", swapped: true });
    for (const c of [host, guest]) {
      assert.deepEqual(await c.next(), { t: "player_ports", swapped: true });
    }
    host.send({ t: "start", delay: 2, swapped: true });
    assert.equal((await host.next()).t, "error");
    guest.send({ t: "ready", ready: true, swapped: false });
    await host.quiet();

    host.send({ t: "ready", ready: true, swapped: true });
    assert.equal((await guest.next()).t, "peer_ready");
    guest.send({ t: "ready", ready: true, swapped: true });
    assert.equal((await host.next()).t, "peer_ready");
    guest.send({ t: "start", delay: 2, swapped: true });
    assert.equal((await guest.next()).t, "error");
    host.send({ t: "start", delay: 2, swapped: true });
    const start = await host.next();
    assert.equal(start.t, "start");
    assert.equal(start.swapped, true);
    assert.deepEqual(await guest.next(), start);

    host.send({ t: "set_player_ports", swapped: false });
    await Promise.all([host.quiet(), guest.quiet()]);
    guest.send({ t: "ended", reason: "stopped" });
    assert.equal((await host.next()).t, "peer_ended");
    host.send({ t: "set_player_ports", swapped: false });
    for (const c of [host, guest]) {
      assert.deepEqual(await c.next(), { t: "player_ports", swapped: false });
    }
    host.send({ t: "set_player_ports", swapped: true });
    for (const c of [host, guest]) {
      assert.deepEqual(await c.next(), { t: "player_ports", swapped: true });
    }

    guest.close();
    assert.equal((await host.next()).t, "peer_left");
    const old = await client({ room, player: { name: "Old", version: "0.3.5" } });
    await old.next();
    await old.next();
    await host.next();
    host.send({ t: "set_player_ports", swapped: true });
    host.send({ t: "ready", ready: true });
    assert.deepEqual(await old.next(), { t: "peer_ready", ready: true });
    old.send({ t: "ready", ready: true });
    assert.deepEqual(await host.next(), { t: "peer_ready", ready: true });
    host.send({ t: "start", delay: 2 });
    assert.equal((await host.next()).swapped, false);
    assert.equal((await old.next()).swapped, false);
    old.close();
    host.close();
  },

  async "host room settings sync to guest and reset ready"() {
    const settingsAre = (reply, settings) => assert.deepEqual(reply, { t: "room_settings", settings });
    const host = await client({ room: null, player: player("Host", true) });
    const { room } = await host.next();
    const initial = {
      pause_rollback_on_dropout: true,
      dual_core: true,
      fast_loads: false,
      codes_ini: "[Gecko]\n$Baby Menu\n04001234 00000001\n[Gecko_Enabled]\n$Baby Menu\n",
      code_names: ["Baby Menu"],
      mods: [
        { id: "baby-menu", name: "Baby menu", version: "1.0", hash: "0123456789abcdef" },
        { id: "timer", name: "Timer", version: "1.1", hash: "ff", options: { size: -5, on: false, tint: "#ffd200" } },
      ],
    };
    // What can't be an option's id or value is left out, and so are options without any.
    const bad = { "Bad id": 1, long: "x".repeat(81) };
    const sent = structuredClone(initial);
    sent.mods[0].options = bad;
    Object.assign(sent.mods[1].options, bad);
    // 1.0.0 still sends these, and nothing reads them.
    Object.assign(sent, { spectator: false, nametags: true, baby_menu: false });
    host.send({ t: "set_room_settings", settings: sent });
    settingsAre(await host.next(), initial);

    // A joining guest receives the host's current settings automatically.
    const guest = await client({ room, player: player("Guest", true) });
    assert.equal((await guest.next()).seat, 1);
    assert.equal((await guest.next()).t, "peer");
    settingsAre(await guest.next(), initial);
    assert.equal((await host.next()).t, "peer");

    // Guest cannot change room settings.
    guest.send({
      t: "set_room_settings",
      settings: { pause_rollback_on_dropout: false, dual_core: false, fast_loads: true, codes_ini: null, code_names: [] },
    });
    await Promise.all([host.quiet(), guest.quiet()]);

    // Updating settings while both are ready broadcasts to both and clears ready.
    host.send({ t: "ready", ready: true });
    assert.equal((await guest.next()).t, "peer_ready");
    guest.send({ t: "ready", ready: true });
    assert.equal((await host.next()).t, "peer_ready");
    // What a launcher leaves out comes back off.
    const updated = {
      pause_rollback_on_dropout: false,
      dual_core: false,
      codes_ini: null,
      code_names: [],
    };
    host.send({ t: "set_room_settings", settings: updated });
    const echoed = { ...updated, fast_loads: false, mods: [] };
    settingsAre(await host.next(), echoed);
    settingsAre(await guest.next(), echoed);
    host.send({ t: "start", delay: 0 });
    assert.equal((await host.next()).t, "error");

    host.send({ t: "ready", ready: true });
    assert.equal((await guest.next()).t, "peer_ready");
    guest.send({ t: "ready", ready: true });
    assert.equal((await host.next()).t, "peer_ready");
    const fast = { ...echoed, fast_loads: true };
    host.send({ t: "set_room_settings", settings: fast });
    settingsAre(await host.next(), fast);
    settingsAre(await guest.next(), fast);
    host.send({ t: "start", delay: 0 });
    assert.equal((await host.next()).t, "error");
    host.send({ t: "ready", ready: true });
    assert.equal((await guest.next()).t, "peer_ready");
    guest.send({ t: "ready", ready: true });
    assert.equal((await host.next()).t, "peer_ready");
    // The same settings again change nothing: nobody hears of them, and both stay ready.
    host.send({ t: "set_room_settings", settings: fast });
    await Promise.all([host.quiet(), guest.quiet()]);
    host.send({ t: "start", delay: 0 });
    const start = await host.next();
    assert.equal(start.t, "start");
    assert.equal(start.fast_loads, true);
    assert.deepEqual(await guest.next(), start);

    guest.close();
    host.close();
  },

  async "a seat dropped mid-run is held and taken back"() {
    const host = await client({ room: null, player: player("Host", true) });
    const hj = await host.next();
    const guest = await client({ room: hj.room, player: player("Guest", true) });
    const gj = await guest.next();
    await guest.next();
    await host.next();
    guest.send({ t: "ready", ready: true });
    assert.deepEqual(await host.next(), { t: "peer_ready", ready: true });
    host.send({ t: "ready", ready: true });
    assert.deepEqual(await guest.next(), { t: "peer_ready", ready: true });
    host.send({ t: "start", delay: 2 });
    assert.equal((await host.next()).t, "start");
    assert.equal((await guest.next()).t, "start");

    // Mid-run, a drop holds the seat: no one else gets it, and signals wait for its player.
    guest.close();
    assert.deepEqual(await host.next(), { t: "peer_away" });
    const other = await client({ room: hj.room, player: player("Other") });
    assert.deepEqual(await other.next(), { t: "error", message: `Room ${hj.room} is full.` });
    host.send({ t: "signal", data: { n: 1 } });
    host.send({ t: "signal", data: { n: 2 } });
    await new Promise((r) => setTimeout(r, 200));
    const wrong = await client({ room: hj.room, resume: "0".repeat(32), player: player("Guest", true) });
    assert.deepEqual(await wrong.next(), { t: "error", message: "The room server no longer holds your seat." });
    await wrong.closes();

    const back = await client({ room: hj.room, resume: gj.resume, player: player("Guest", true) });
    assert.deepEqual(await back.next(), { ...gj });
    assert.deepEqual(await back.next(), { t: "peer", seat: 0, id: hj.id, player: player("Host", true) });
    assert.deepEqual(await back.next(), { t: "signal", data: { n: 1 } });
    assert.deepEqual(await back.next(), { t: "signal", data: { n: 2 } });
    assert.deepEqual(await host.next(), { t: "peer_back" });
    host.send({ t: "signal", data: { n: 3 } });
    assert.deepEqual(await back.next(), { t: "signal", data: { n: 3 } });

    // A launcher that noticed the drop first takes over the old connection.
    const again = await client({ room: hj.room, resume: gj.resume, player: player("Guest", true) });
    assert.deepEqual(await again.next(), { ...gj });
    assert.equal((await again.next()).t, "peer");
    assert.deepEqual(await host.next(), { t: "peer_back" });
    await back.closes();
    await host.quiet();
    again.send({ t: "chat", text: "hi" });
    assert.deepEqual(await host.next(), { t: "chat", text: "hi" });

    // After the run, a drop gives up the seat.
    again.send({ t: "ended", reason: "done" });
    assert.deepEqual(await host.next(), { t: "peer_ended", reason: "done" });
    again.close();
    assert.deepEqual(await host.next(), { t: "peer_left" });
    host.close();
    await host.closes();
  },

  async "who was away when the run ended hears it on the way back"() {
    const host = await client({ room: null, player: player("Host", true) });
    const hj = await host.next();
    let guest = await client({ room: hj.room, player: player("Guest", true) });
    const gj = await guest.next();
    await guest.next();
    await host.next();
    const start = async () => {
      guest.send({ t: "ready", ready: true });
      assert.equal((await host.next()).t, "peer_ready");
      host.send({ t: "ready", ready: true });
      assert.equal((await guest.next()).t, "peer_ready");
      host.send({ t: "start", delay: 2 });
      assert.equal((await host.next()).t, "start");
      assert.equal((await guest.next()).t, "start");
    };
    const back = async () => {
      guest = await client({ room: hj.room, resume: gj.resume, player: player("Guest", true) });
      assert.equal((await guest.next()).t, "joined");
    };
    const peer = { t: "peer", seat: 0, id: hj.id, player: player("Host", true) };
    await start();

    // The host resets the run and gets ready while the guest's seat is held.
    guest.close();
    assert.deepEqual(await host.next(), { t: "peer_away" });
    host.send({ t: "ended", reason: "reset" });
    host.send({ t: "ready", ready: true });
    await host.quiet();
    await back();
    assert.deepEqual(await guest.next(), peer);
    assert.deepEqual(await guest.next(), { t: "peer_ended", reason: "reset" });
    assert.deepEqual(await guest.next(), { t: "peer_ready", ready: true });
    assert.deepEqual(await host.next(), { t: "peer_back" });
    guest.send({ t: "ready", ready: true });
    assert.deepEqual(await host.next(), { t: "peer_ready", ready: true });
    host.send({ t: "start", delay: 2 });
    assert.equal((await host.next()).t, "start");
    assert.equal((await guest.next()).t, "start");

    // The last run's end isn't this one's.
    const old = guest;
    await back();
    assert.deepEqual(await guest.next(), peer);
    assert.deepEqual(await host.next(), { t: "peer_back" });
    await old.closes();
    await guest.quiet();

    // The host is gone for good before the guest is back.
    guest.close();
    assert.deepEqual(await host.next(), { t: "peer_away" });
    host.send({ t: "ended", reason: "stopped" });
    host.close();
    await new Promise((r) => setTimeout(r, 300));
    await back();
    assert.deepEqual(await guest.next(), { t: "peer_left" });
    guest.close();
  },

  async "mixed GameCube and PC players cannot start"() {
    const pcPlayer = (name) => ({ ...player(name), game: "pc-jp-1.0", revision: null });
    const host = await client({ room: null, player: player("GCHost") });
    const { room } = await host.next();
    const guest = await client({ room, player: pcPlayer("PCGuest") });
    await guest.next();
    await guest.next();
    await host.next();
    host.send({ t: "ready", ready: true });
    assert.equal((await guest.next()).t, "peer_ready");
    guest.send({ t: "ready", ready: true });
    assert.equal((await host.next()).t, "peer_ready");
    host.send({ t: "start", delay: 2 });
    assert.deepEqual(await host.next(), {
      t: "error",
      message: "Both players must run the same game (GameCube vs PC).",
    });
    await guest.quiet();
    guest.close();
    host.close();

    // Two PC players start cleanly.
    const pcHost = await client({ room: null, player: pcPlayer("PCHost") });
    const pcJoined = await pcHost.next();
    const pcGuest = await client({ room: pcJoined.room, player: pcPlayer("PCGuest") });
    await pcGuest.next();
    await pcGuest.next();
    await pcHost.next();
    pcHost.send({ t: "ready", ready: true });
    assert.equal((await pcGuest.next()).t, "peer_ready");
    pcGuest.send({ t: "ready", ready: true });
    assert.equal((await pcHost.next()).t, "peer_ready");
    pcHost.send({ t: "start", delay: 2 });
    const started = await pcHost.next();
    assert.equal(started.t, "start");
    assert.equal(started.delay, 2);
    assert.deepEqual(await pcGuest.next(), started);
    pcGuest.close();
    pcHost.close();
  },

  async "full room"() {
    const a = await client({ room: null, player: player("A") });
    const { room } = await a.next();
    const b = await client({ room, player: player("B") });
    await b.next();
    const c = await client({ room, player: player("C") });
    assert.deepEqual(await c.next(), { t: "error", message: `Room ${room} is full.` });
    await c.closes();
    a.close();
    b.close();
  },

  async "refusals close the connection"() {
    const bad = await client({ room: "AB1D", player: player("A") });
    assert.deepEqual(await bad.next(), { t: "error", message: "That isn't a room code." });
    await bad.closes();
    // An emptied room is gone.
    const a = await client({ room: null, player: player("A") });
    const { room } = await a.next();
    a.close();
    await a.closes();
    await new Promise((r) => setTimeout(r, 200));
    const late = await client({ room, player: player("B") });
    assert.deepEqual(await late.next(), { t: "error", message: `There is no room ${room}. Check the code with the host.` });
    await late.closes();
    const old = new Client();
    await old.open();
    old.send({ t: "hello", protocol: 2, room: null, player: player("A") });
    assert.deepEqual(await old.next(), {
      t: "error",
      message: "This room server speaks protocol 1, your launcher 2: update Podrace.",
    });
    await old.closes();
  },

  async "bad messages close the connection"() {
    const first = await client(null);
    first.send({ t: "ready", ready: true });
    await first.closes();
    const garbage = await client(null);
    garbage.send("not json");
    await garbage.closes();
    const a = await client({ room: null, player: player("A") });
    await a.next();
    a.send({ t: "chat", text: 5 });
    await a.closes();
    const big = await client({ room: null, player: player("A") });
    await big.next();
    big.send({ t: "chat", text: "x".repeat(65 * 1024) });
    await big.closes();
  },

  async "wrong room codes from this machine are never limited"() {
    if (!LOCAL) return "the server isn't on this machine";
    for (const code of wrongCodes(MAX_WRONG_CODES * 3)) assert.deepEqual(await refusal(code), noRoom(code));
  },

  // How the limit ends after a minute is in test/guesses.mjs, where the clock can be moved.
  async "a client that sends too much is dropped"() {
    const host = await client({ room: null, player: player("Host") });
    const { room } = await host.next();
    const guest = await client({ room, player: player("Guest") });
    await guest.next();
    await guest.next();
    await host.next();
    // ROOM_RATE in src/limits.ts and Launcher/server/src/lib.rs. Taken as they come, so no queue fills up.
    for (let i = 0; i < 300; i++) {
      guest.send({ t: "chat", text: `${i}` });
      if (i % 50 === 49) for (let n = i - 49; n <= i; n++) assert.deepEqual(await host.next(), { t: "chat", text: `${n}` });
    }
    guest.send({ t: "chat", text: "one more" });
    assert.match((await guest.next()).message, /too much/);
    assert.deepEqual(await host.next(), { t: "peer_left" });
    host.send({ t: "chat", text: "still here" });
    await host.quiet();
    host.close();
  },

  async "one address can't send more by opening more rooms"() {
    if (!DEV) return "needs --dev";
    const [home, other] = [address(), address()];
    // MAX_MESSAGES in src/limits.ts, from connections that each stay below ROOM_RATE.
    const hosts = [];
    for (let i = 0; i < 8; i++) {
      const host = await client({ room: null, player: player("Host") }, home);
      await host.next();
      hosts.push(host);
    }
    for (const host of hosts) for (let i = 0; i < 250; i++) host.send({ t: "chat", text: "x" });
    assert.match((await Promise.any(hosts.map((host) => host.next()))).message, /too much/);
    const elsewhere = await client({ room: null, player: player("Host") }, other);
    await elsewhere.next();
    elsewhere.send({ t: "chat", text: "x" });
    await elsewhere.quiet();
    for (const host of [...hosts, elsewhere]) host.close();
  },

  async "settings that change on and on are refused by address"() {
    if (!DEV) return "needs --dev";
    const [home, other] = [address(), address()];
    const change = async (host, i) => {
      host.send({ t: "set_room_settings", settings: { fast_loads: i % 2 === 0 } });
      return (await host.next()).t;
    };
    const hosts = [];
    for (const from of [home, home, other]) {
      const host = await client({ room: null, player: player("Host") }, from);
      await host.next();
      hosts.push(host);
    }
    // MAX_WRITES in src/limits.ts, between two rooms of one address. A few come back meanwhile.
    let refused;
    for (let i = 0; i < 230 && refused === undefined; i++) {
      if ((await change(hosts[i % 2], i >> 1)) === "error") refused = i;
    }
    assert.ok(refused >= 200, `${refused}`);
    assert.equal(await change(hosts[2], 0), "room_settings");
    for (const host of hosts) host.close();
  },

  async "too many wrong room codes are refused for a while"() {
    if (!DEV) return "needs --dev";
    const [home, other] = [address(), address()];
    // Two players behind one address: one opens a room, the other mistypes and then gets in.
    const host = await client({ room: null, player: player("Host") }, home);
    const hj = await host.next();
    const wrong = wrongCodes(MAX_WRONG_CODES + 1, hj.room);
    for (const code of wrong.slice(0, 3)) assert.deepEqual(await refusal(code, home), noRoom(code));
    const guest = await client({ room: hj.room, player: player("Guest") }, home);
    assert.equal((await guest.next()).seat, 1);
    assert.equal((await host.next()).t, "peer");
    guest.close();
    assert.deepEqual(await host.next(), { t: "peer_left" });

    // The tenth different wrong code is still answered. After it every join by code is refused,
    // whatever it names.
    for (const code of wrong.slice(3, MAX_WRONG_CODES)) assert.deepEqual(await refusal(code, home), noRoom(code));
    for (const code of [hj.room, wrong[MAX_WRONG_CODES], wrong[0], "AB1D"]) {
      assert.deepEqual(await refusal(code, home), TOO_MANY);
    }
    // A seat is taken back with its token all the same, a wrong token gets its usual answer, and a
    // room can be opened.
    const badToken = await client({ room: hj.room, resume: "0".repeat(32), player: player("Host") }, home);
    assert.deepEqual(await badToken.next(), { t: "error", message: "The room server no longer holds your seat." });
    const back = await client({ room: hj.room, resume: hj.resume, player: player("Host") }, home);
    assert.deepEqual(await back.next(), { ...hj });
    assert.deepEqual(await back.next(), { t: "peer_left" });
    await host.closes();
    const second = await client({ room: null, player: player("Host") }, home);
    assert.notEqual((await second.next()).room, hj.room);
    second.close();
    // Everyone else gets in.
    const next = await client({ room: hj.room, player: player("Guest") }, other);
    assert.equal((await next.next()).seat, 1);
    assert.equal((await back.next()).t, "peer");
    next.close();
    assert.deepEqual(await back.next(), { t: "peer_left" });
    back.close();
    await back.closes();
  },

  async "only different wrong codes count"() {
    if (!DEV) return "needs --dev";
    const net = network();
    const [home, other] = [`${net}:2::5`, address()];
    const a = await client({ room: null, player: player("A") }, other);
    const full = (await a.next()).room;
    const b = await client({ room: full, player: player("B") }, other);
    assert.equal((await b.next()).seat, 1);
    const c = await client({ room: null, player: player("C") }, other);
    const open = (await c.next()).room;
    const wrong = wrongCodes(MAX_WRONG_CODES, full, open);

    for (const code of wrong.slice(0, MAX_WRONG_CODES - 1)) assert.deepEqual(await refusal(code, home), noRoom(code));
    // None of these is another wrong code: the same one again, a full room, text that can't be a
    // code, and getting in. Getting in doesn't clear the count either.
    for (let i = 0; i < MAX_WRONG_CODES; i++) {
      assert.deepEqual(await refusal(wrong[0], home), noRoom(wrong[0]));
      assert.deepEqual(await refusal(full, home), { t: "error", message: `Room ${full} is full.` });
      assert.deepEqual(await refusal("AB1D", home), { t: "error", message: "That isn't a room code." });
    }
    const guest = await client({ room: open, player: player("Guest") }, home);
    assert.equal((await guest.next()).seat, 1);
    assert.equal((await c.next()).t, "peer");
    guest.close();
    assert.deepEqual(await c.next(), { t: "peer_left" });
    const last = wrong[MAX_WRONG_CODES - 1];
    assert.deepEqual(await refusal(last, home), noRoom(last));
    assert.deepEqual(await refusal(open, home), TOO_MANY);
    // The rest of its /64 is the same address, and the next /64 isn't.
    assert.deepEqual(await refusal(open, `${net}:2:9::1`), TOO_MANY);
    const neighbour = await client({ room: open, player: player("Guest") }, `${net}:3:9::1`);
    assert.equal((await neighbour.next()).seat, 1);
    for (const each of [a, b, c, neighbour]) each.close();
    await c.closes();
  },

  async "no hello in 10 seconds closes"() {
    // podrace-server just closes; the Worker says why first. A close from the Worker's alarm takes
    // about 10 s more to reach the client on Cloudflare (and never arrives under `wrangler dev`).
    const idle = await client(null);
    await idle.closes(25_000);
    assert.ok(idle.inbox.every((m) => m.t === "error"));
  },
};

let failed = 0;
for (const [name, test] of Object.entries(tests)) {
  try {
    const skipped = await test();
    console.log(`${skipped ? "skip" : "ok  "} ${name}${skipped ? ` (${skipped})` : ""}`);
  } catch (e) {
    failed++;
    console.log(`FAIL ${name}\n     ${e.stack.split("\n").slice(0, 3).join("\n     ")}`);
  }
}
console.log(failed ? `${failed} failed` : "all passed");
process.exit(failed ? 1 : 0);
