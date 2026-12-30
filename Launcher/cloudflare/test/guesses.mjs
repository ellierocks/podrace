// The limit on wrong room codes (src/guesses.ts) by itself, with a clock that can be moved. Node
// runs the TypeScript as it is, from 22.18 on. podrace-server has the same tests in
// Launcher/server/src/guesses.rs, and test/protocol.mjs tries the limit through the Worker.
//   node test/guesses.mjs
import assert from "node:assert/strict";
import { addressKey, Guesses, BLOCK_MS, MAX_ADDRESSES, MAX_WRONG_CODES, WINDOW_MS } from "../src/guesses.ts";

const secs = (n) => 1_700_000_000_000 + n * 1000;
const code = (i) => `AAA${String.fromCharCode(65 + i)}`;

const tests = {
  addresses() {
    const same = (a, b) => addressKey(a) !== null && addressKey(a) === addressKey(b);
    assert.ok(same("203.0.113.5", "203.0.113.5"));
    assert.ok(!same("203.0.113.5", "203.0.113.6"));
    // An IPv6 /64 is one address.
    assert.ok(same("2001:db8:1:2::1", "2001:db8:1:2:ffff:ffff:ffff:ffff"));
    assert.ok(same("2001:db8:1:2::1", "2001:0DB8:0001:0002:0:0:0:9"));
    assert.ok(!same("2001:db8:1:2::1", "2001:db8:1:3::1"));
    // An IPv4 address written as IPv6.
    assert.ok(same("::ffff:203.0.113.5", "203.0.113.5"));
    assert.ok(same("::ffff:cb00:7105", "203.0.113.5"));
    // This machine is never limited.
    for (const own of ["127.0.0.1", "127.8.9.1", "::1", "::ffff:127.0.0.1"]) assert.equal(addressKey(own), null, own);
    assert.notEqual(addressKey("::2"), null);
    // Neither is what isn't an address. Cloudflare always sends one.
    for (const bad of [null, "", "unknown", "1.2.3", "1.2.3.256", "1:2:3", "1::2::3", "12345::", "1.2.3.4::", "g::1"]) {
      assert.equal(addressKey(bad), null, String(bad));
    }
  },

  "the limit"() {
    assert.equal(WINDOW_MS, 60_000);
    assert.equal(BLOCK_MS, 60_000);
    const guesses = new Guesses();
    const [a, b] = [addressKey("203.0.113.5"), addressKey("203.0.113.6")];

    // One short of the limit, with repeats that don't count.
    for (let i = 0; i < MAX_WRONG_CODES - 1; i++) {
      guesses.wrong(a, code(i), secs(0));
      guesses.wrong(a, code(0), secs(1));
      assert.ok(!guesses.refused(a, secs(1)));
    }
    // The window ends, and the count starts over.
    guesses.wrong(a, "BBBB", secs(60));
    for (let i = 0; i < MAX_WRONG_CODES - 2; i++) guesses.wrong(a, code(i), secs(61));
    assert.ok(!guesses.refused(a, secs(61)));
    // The tenth different code within the minute.
    guesses.wrong(a, "CCCC", secs(119));
    assert.ok(guesses.refused(a, secs(119)));
    assert.ok(!guesses.refused(b, secs(119)));
    // More tries meanwhile don't make it longer.
    guesses.wrong(a, "DDDD", secs(150));
    assert.ok(guesses.refused(a, secs(178)));
    assert.ok(!guesses.refused(a, secs(179)));
    // And afterwards it counts from nothing.
    for (let i = 0; i < MAX_WRONG_CODES - 1; i++) guesses.wrong(a, code(i), secs(180));
    assert.ok(!guesses.refused(a, secs(180)));
    guesses.wrong(a, "CCCC", secs(181));
    assert.ok(guesses.refused(a, secs(181)));
  },

  "the addresses remembered are bounded"() {
    const guesses = new Guesses();
    const address = (i) => addressKey(`198.${18 + (i >> 16)}.${(i >> 8) & 255}.${i & 255}`);

    // The first is refused, so it has the most time left.
    for (let i = 0; i < MAX_WRONG_CODES; i++) guesses.wrong(address(0), code(i), secs(1));
    for (let i = 1; i < MAX_ADDRESSES + 50; i++) {
      guesses.wrong(address(i), "AAAA", secs(0));
      assert.ok(guesses.size <= MAX_ADDRESSES);
    }
    assert.equal(guesses.size, MAX_ADDRESSES);
    // The ones with least time left went: their counts start over.
    assert.ok(guesses.refused(address(0), secs(5)));
    // Once their time is over they are all forgotten, at the next join by code.
    assert.ok(!guesses.refused(address(1), secs(70)));
    assert.equal(guesses.size, 0);
  },
};

let failed = 0;
for (const [name, test] of Object.entries(tests)) {
  try {
    test();
    console.log(`ok   ${name}`);
  } catch (e) {
    failed++;
    console.log(`FAIL ${name}\n     ${e.stack.split("\n").slice(0, 3).join("\n     ")}`);
  }
}
console.log(failed ? `${failed} failed` : "all passed");
process.exit(failed ? 1 : 0);
