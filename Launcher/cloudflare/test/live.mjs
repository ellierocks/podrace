// Drives live watching through a room server and checks every reply. Runs against either server:
//   node test/live.mjs --dev ws://127.0.0.1:8787    (npm run dev)
//   node test/live.mjs ws://127.0.0.1:47800         (podrace-server)
import assert from "node:assert/strict";

const args = process.argv.slice(2);
const DEV = args.includes("--dev");
const URL = args.find((arg) => !arg.startsWith("--")) ?? "ws://127.0.0.1:8787";
const about = { players: ["Ellie", "Ada"], game: "pc-jp-1.0", revision: null, link: 1, version: "1.0.0", mods: [], delay: 0 };
const LATE = "It's too late to join: this run has started. You can watch the next one.";
const MAX_WRONG_CODES = 10;
const TOO_MANY = "Too many wrong watch codes. Wait a minute and try again.";
const NO_RUN = "Nobody is sharing a run with that code.";
const GONE = "You're no longer in this run.";
const letters = "ABCDEFGHJKLMNPQRSTUVWXYZ";
const newCode = () => Array.from({ length: 5 }, () => letters[Math.floor(Math.random() * letters.length)]).join("");
const rand = (n) => Math.floor(Math.random() * n);
const address = () => `198.${18 + rand(2)}.${rand(256)}.${1 + rand(254)}`;
const network = () => `2001:db8:${rand(65536).toString(16)}`;
function wrongCodes(n, ...taken) {
  const all = [...letters].flatMap((a) => [...letters].map((b) => `ZZZ${a}${b}`));
  return all.filter((code) => !taken.includes(code)).slice(0, n);
}

function piece(to, at, text) {
  const bytes = Buffer.alloc(12 + text.length);
  bytes.writeUInt32LE(to, 0);
  bytes.writeBigUInt64LE(BigInt(at), 4);
  bytes.write(text, 12);
  return bytes;
}

class Client {
  constructor(code, hello, from) {
    this.inbox = [];
    this.wake = () => {};
    const url = `${URL}/live?code=${code}`;
    this.ws = from ? new WebSocket(url, { headers: { "CF-Connecting-IP": from } }) : new WebSocket(url);
    this.ws.binaryType = "arraybuffer";
    this.ws.onopen = () => hello && this.send(hello);
    this.ws.onmessage = (e) => {
      this.inbox.push(typeof e.data === "string" ? JSON.parse(e.data) : Buffer.from(e.data));
      this.wake();
    };
    this.closed = new Promise((resolve) => (this.ws.onclose = resolve));
  }
  send(msg) {
    this.ws.send(Buffer.isBuffer(msg) ? msg : JSON.stringify(msg));
  }
  async next(ms = 3000) {
    const late = AbortSignal.timeout(ms);
    while (this.inbox.length === 0) {
      if (late.aborted) throw new Error("no message");
      await new Promise((resolve) => {
        this.wake = resolve;
        late.onabort = resolve;
      });
    }
    return this.inbox.shift();
  }
  async is(expected) {
    assert.deepEqual(await this.next(), expected);
  }
  async watchers(...expected) {
    const got = await this.next();
    assert.equal(got.t, "watchers");
    assert.deepEqual(got.list.map((w) => `${w.id} ${w.name}${w.ready ? " ready" : ""}${w.here ? "" : " away"}`), expected);
  }
  async quiet(ms = 250) {
    await new Promise((r) => setTimeout(r, ms));
    assert.deepEqual(this.inbox, []);
  }
  async close() {
    this.ws.close();
    await this.closed;
  }
}

// Connections don't wait for each other, so the start could overtake a watcher who is getting ready.
async function allReady(player) {
  for (;;) {
    const msg = await player.next();
    if (msg.t === "watchers" && msg.list.length > 0 && msg.list.every((w) => w.ready)) return;
  }
}

async function share(code = newCode(), from) {
  const player = new Client(code, { t: "open", protocol: 1, about }, from);
  const { t, token } = await player.next();
  assert.equal(t, "opened");
  await player.watchers();
  return { code, player, token };
}

async function watch(code, name, token, from) {
  const c = new Client(code, { t: "watch", protocol: 1, name, token }, from);
  const joined = await c.next();
  return Object.assign(c, { joined, token: joined.token });
}

const tests = {
  async "join, get ready, start, and who isn't ready is out"() {
    const { code, player } = await share();
    const ada = await watch(code.toLowerCase(), " Ada ");
    assert.deepEqual({ ...ada.joined, token: "" }, { t: "watching", id: 1, token: "", about, ready: false, started: false, ended: false, player: true });
    await player.watchers("1 Ada");
    const bo = await watch(code, "x".repeat(40));
    await player.watchers("1 Ada", `2 ${"x".repeat(24)}`);
    ada.send({ t: "ready", ready: true });
    await player.watchers("1 Ada ready", `2 ${"x".repeat(24)}`);
    player.send({ t: "start" });
    await ada.is({ t: "started" });
    await bo.is({ t: "error", message: "The run started before you were ready." });
    await bo.closed;
    await player.watchers("1 Ada ready");
    assert.deepEqual((await watch(code, "Late")).joined, { t: "error", message: LATE });
    player.send(piece(0, 0, "the run"));
    await ada.is(piece(0, 0, "the run"));
    player.send({ t: "end" });
    await ada.is({ t: "ended" });
    player.send({ t: "close" });
    await ada.is({ t: "error", message: "The player stopped sharing." });
    assert.equal((await watch(code, "Ada")).joined.message, "Nobody is sharing a run with that code.");
  },

  async "drops on either side, and asking for what was missed"() {
    const { code, player, token } = await share();
    const [ada, bo] = [await watch(code, "Ada"), await watch(code, "Bo")];
    for (const c of [ada, bo]) c.send({ t: "ready", ready: true });
    await allReady(player);
    player.send({ t: "start" });
    await ada.is({ t: "started" });
    await bo.is({ t: "started" });
    await ada.close();
    player.send(piece(0, 0, "missed"));
    await bo.is(piece(0, 0, "missed"));
    const back = await watch(code, "Ada", ada.token);
    assert.deepEqual([back.joined.id, back.joined.started, back.joined.ready], [1, true, true]);
    back.send({ t: "from", at: 0 });
    let asked;
    do asked = await player.next();
    while (asked.t === "watchers");
    assert.deepEqual(asked, { t: "from", id: 1, at: 0 });
    player.send(piece(1, 0, "missed"));
    await back.is(piece(1, 0, "missed"));
    await bo.quiet();

    await player.close();
    await back.is({ t: "player", here: false });
    await bo.is({ t: "player", here: false });
    const thief = new Client(code, { t: "open", protocol: 1, about, token: "0".repeat(32) });
    await thief.is({ t: "error", message: "That code is taken." });
    const again = new Client(code, { t: "open", protocol: 1, about, token });
    await again.is({ t: "opened", token });
    await again.watchers("1 Ada ready", "2 Bo ready");
    await back.is({ t: "player", here: true });
    // A second connection takes the place of one that hasn't noticed that it's gone.
    const twin = await watch(code, "Ada", back.token);
    await back.closed;
    again.send(piece(1, 6, "more"));
    await twin.is(piece(1, 6, "more"));
    again.send({ t: "remove", id: 1 });
    await twin.is({ t: "error", message: "The player removed you." });
    assert.equal((await watch(code, "Ada", back.token)).joined.message, "You're no longer in this run.");
    again.send({ t: "close" });
  },

  async "watchers can't send the run or start it, and rubbish closes the connection"() {
    const { code, player } = await share();
    const ada = await watch(code, "Ada");
    ada.send({ t: "ready", ready: true });
    await player.watchers("1 Ada");
    await player.watchers("1 Ada ready");
    ada.send({ t: "start" });
    ada.send({ t: "end" });
    await player.quiet();
    ada.send(piece(0, 0, "fake"));
    await ada.closed;
    await player.watchers();
    for (const bad of [{ t: "ready", ready: true }, { t: "nonsense" }, { t: "watch", protocol: 99, name: "" }]) await new Client(code, bad).closed;
    const flood = await watch(code, "Flood");
    for (let i = 0; i < 40; i++) flood.send({ t: "ready", ready: i % 2 === 0 });
    await flood.closed;
    player.send(piece(0, 0, "x".repeat(33 * 1024)));
    await player.closed;
  },

  async "a hundred watchers, and one more is refused"() {
    const { code, player } = await share();
    const all = await Promise.all(Array.from({ length: 100 }, (_, i) => watch(code, `W${i}`)));
    assert.equal(new Set(all.map((c) => c.joined.id)).size, 100);
    assert.equal((await watch(code, "More")).joined.message, "Too many people are watching this run.");
    for (const c of all) c.send({ t: "ready", ready: true });
    await allReady(player);
    player.send({ t: "start" });
    for (const c of all) await c.is({ t: "started" });
    const from = performance.now();
    for (let i = 0; i < 50; i++) player.send(piece(0, i * 200, "x".repeat(200)));
    for (const c of all) for (let i = 0; i < 50; i++) assert.equal((await c.next()).readUInt8(4), (i * 200) & 255);
    console.log(`     50 seconds of a run to 100 watchers took ${(performance.now() - from).toFixed(0)} ms`);
    player.send({ t: "close" });
  },

  async "a connection takes one place, and none once it has closed"() {
    if (!DEV) return "needs --dev";
    const { code, player } = await share();
    // The server looks the address up before it gives a place. Meanwhile these ask again, or leave.
    const hello = { t: "watch", protocol: 1, name: "Many" };
    const [many, gone] = [new Client(code, undefined, address()), new Client(code, undefined, address())];
    await Promise.all([many, gone].map((c) => new Promise((resolve) => (c.ws.onopen = resolve))));
    for (let i = 0; i < 5; i++) many.send(hello);
    gone.send(hello);
    await gone.close();
    const closed = await Promise.race([many.closed.then(() => true), new Promise((r) => setTimeout(r, 1000))]);
    assert.ok(closed, "it took more than one place");
    const ada = await watch(code, "Ada", undefined, address());
    assert.equal(ada.joined.id, 1);
    player.send({ t: "close" });
  },

  async "too many wrong watch codes are refused for a while"() {
    if (!DEV) return "needs --dev";
    const [home, other] = [address(), address()];
    const { code, player, token } = await share(newCode(), home);
    const wrong = wrongCodes(MAX_WRONG_CODES + 1, code);
    for (const bad of wrong.slice(0, 3)) assert.equal((await watch(bad, "Guesser", undefined, home)).joined.message, NO_RUN);

    // Getting in works before the limit, and gives a reconnect token.
    const watcher = await watch(code, "Ada", undefined, home);
    assert.equal(watcher.joined.t, "watching");
    watcher.send({ t: "ready", ready: true });
    await allReady(player);

    // The tenth different wrong code is still answered. After it every fresh watch by code is refused.
    for (const bad of wrong.slice(3, MAX_WRONG_CODES)) {
      assert.equal((await watch(bad, "Guesser", undefined, home)).joined.message, NO_RUN);
    }
    for (const tried of [code, wrong[MAX_WRONG_CODES], wrong[0]]) {
      assert.equal((await watch(tried, "Guesser", undefined, home)).joined.message, TOO_MANY);
    }

    // Reconnecting watchers and the player's own launcher are never locked out, and a fake token
    // answers the same whether a run exists or not.
    const back = await watch(code, "Ada", watcher.token, home);
    assert.equal(back.joined.t, "watching");
    await watcher.closed;
    assert.equal((await watch(code, "Ada", "0".repeat(32), home)).joined.message, GONE);
    assert.equal((await watch(wrong[0], "Ada", "0".repeat(32), home)).joined.message, GONE);
    const playerBack = new Client(code, { t: "open", protocol: 1, about, token }, home);
    await playerBack.is({ t: "opened", token });
    await player.closed;
    const second = await share(newCode(), home);
    second.player.send({ t: "close" });

    // Everyone else gets in.
    const guest = await watch(code, "Bo", undefined, other);
    assert.equal(guest.joined.t, "watching");
    playerBack.send({ t: "close" });
  },

  async "only different wrong watch codes count"() {
    if (!DEV) return "needs --dev";
    const net = network();
    const [home, other] = [`${net}:2::5`, address()];
    const started = await share(newCode(), other);
    started.player.send({ t: "start" });
    const open = await share(newCode(), other);
    const wrong = wrongCodes(MAX_WRONG_CODES, started.code, open.code);

    for (const bad of wrong.slice(0, MAX_WRONG_CODES - 1)) {
      assert.equal((await watch(bad, "Guesser", undefined, home)).joined.message, NO_RUN);
    }
    // None of these is another wrong code: the same one again (any case), a started run, and getting in.
    for (let i = 0; i < MAX_WRONG_CODES; i++) {
      assert.equal((await watch(i % 2 ? wrong[0].toLowerCase() : wrong[0], "G", undefined, home)).joined.message, NO_RUN);
      assert.equal((await watch(started.code, "G", undefined, home)).joined.message, LATE);
    }
    const ok = await watch(open.code, "Ada", undefined, home);
    assert.equal(ok.joined.t, "watching");
    await ok.close();

    // Getting in didn't clear the count: the tenth different wrong code triggers the block.
    assert.equal((await watch(wrong[MAX_WRONG_CODES - 1], "G", undefined, home)).joined.message, NO_RUN);
    assert.equal((await watch(open.code, "G", undefined, home)).joined.message, TOO_MANY);
    // The rest of its /64 is the same address, and the next /64 isn't.
    assert.equal((await watch(open.code, "G", undefined, `${net}:2:9::1`)).joined.message, TOO_MANY);
    const neighbour = await watch(open.code, "Bo", undefined, `${net}:3:9::1`);
    assert.equal(neighbour.joined.t, "watching");
    // Loopback is never limited.
    for (const bad of wrongCodes(MAX_WRONG_CODES + 2, started.code, open.code)) {
      assert.equal((await watch(bad, "Local")).joined.message, NO_RUN);
    }
    started.player.send({ t: "close" });
    open.player.send({ t: "close" });
  },
};

let failed = 0;
for (const [name, test] of Object.entries(tests)) {
  try {
    const skipped = await test();
    console.log(`${skipped ? "skip" : "ok  "} ${name}${skipped ? ` (${skipped})` : ""}`);
  } catch (e) {
    failed++;
    console.log(`FAIL ${name}\n     ${e.stack.split("\n").slice(0, 14).join("\n     ")}`);
  }
}
console.log(failed ? `${failed} failed` : "all passed");
process.exit(failed ? 1 : 0);
