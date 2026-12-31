// The limits on one client (src/limits.ts) by themselves, with a clock that can be moved.
//   node test/limits.mjs
import assert from "node:assert/strict";
import { Allowance, MAX_ADDRESSES, MAX_WRITES, Rate, RATE_MS, ROOM_RATE, WRITE_MS } from "../src/limits.ts";

const start = 1_700_000_000_000;

const rate = new Rate();
for (let i = 0; i < ROOM_RATE; i++) assert.ok(!rate.tooMany(start + i));
assert.ok(rate.tooMany(start + RATE_MS - 1));
assert.ok(!rate.tooMany(start + RATE_MS));

const writes = new Allowance(MAX_WRITES, WRITE_MS);
for (let i = 0; i < MAX_WRITES; i++) assert.ok(writes.take("a", start));
assert.ok(!writes.take("a", start));
assert.ok(writes.take("b", start), "everyone else still can");
for (let i = 0; i < MAX_WRITES * 2; i++) assert.ok(writes.take(undefined, start), "this machine is never limited");
// One comes back at a time, and never more than there were.
assert.ok(!writes.take("a", start + WRITE_MS - 1));
assert.ok(writes.take("a", start + WRITE_MS) && !writes.take("a", start + WRITE_MS));
const later = start + 10 * MAX_WRITES * WRITE_MS;
for (let i = 0; i < MAX_WRITES; i++) assert.ok(writes.take("a", later));
assert.ok(!writes.take("a", later));

// Many addresses take no more memory, and don't bring a busy one its writes back.
for (let i = 0; i < MAX_ADDRESSES * 2; i++) writes.take(`x${i}`, later);
assert.equal(writes.size, MAX_ADDRESSES);
assert.ok(!writes.take("a", later));

console.log("limits: ok");
