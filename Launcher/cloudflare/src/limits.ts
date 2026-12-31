// Keeps one client from using up what the free plan gives in a day, which would stop the rooms for everyone until
// midnight UTC: 100,000 requests, of which 20 messages are one, and 100,000 storage writes. Kept in memory like
// the wrong room codes (guesses.ts), so it's forgotten when the object sleeps. It can't stop somebody who sets out to
// flood the Worker with plain requests: those count before any of this runs.

/** Messages one connection may send to a room in a minute. Setting up a link takes a few dozen, and one that
 * can't be made up to 100 a minute. As ROOM_RATE in Launcher/server/src/lib.rs. */
export const ROOM_RATE = 300;
export const RATE_MS = 60_000;
export const TOO_MUCH = "Your Podrace sent too much at once. Wait a minute, then join again.";
/** Messages one address may send, on all its connections together: this many at once, and one more every MESSAGE_MS.
 * Held all day that is 345,600, or 17,280 requests. */
export const MAX_MESSAGES = 1500;
export const MESSAGE_MS = 250;
/** Storage writes that messages from one address may cause, counted the same way. */
export const MAX_WRITES = 200;
export const WRITE_MS = 5_000;
/** Addresses remembered at once. */
export const MAX_ADDRESSES = 4096;

/** Counts one connection's messages. */
export class Rate {
  private from = -Infinity;
  private count = 0;

  /** Whether another message at `now` is one too many. */
  tooMany(now: number): boolean {
    if (now - this.from >= RATE_MS) [this.from, this.count] = [now, 0];
    return ++this.count > ROOM_RATE;
  }
}

/** What each address has left of its messages or writes: `most` at once, and one more every `ms`. */
export class Allowance {
  /** When each address has all of them again. */
  private full = new Map<string, number>();
  private most: number;
  private ms: number;

  constructor(most: number, ms: number) {
    this.most = most;
    this.ms = ms;
  }

  get size(): number {
    return this.full.size;
  }

  /** Takes one, or says that there is none left. An `address` left out is never limited. */
  take(address: string | undefined, now: number): boolean {
    if (address === undefined) return true;
    const full = Math.max(this.full.get(address) ?? now, now) + this.ms;
    if (full - now > this.most * this.ms) return false;
    if (!this.full.has(address) && this.full.size >= MAX_ADDRESSES) this.makeRoom(now);
    this.full.set(address, full);
    return true;
  }

  /** Forgets those that have them all, and if there are none, the one that is nearest to it. */
  private makeRoom(now: number): void {
    let first: string | undefined;
    let least = Infinity;
    for (const [address, full] of this.full) {
      if (full <= now) this.full.delete(address);
      else if (full < least) [first, least] = [address, full];
    }
    if (this.full.size >= MAX_ADDRESSES && first !== undefined) this.full.delete(first);
  }
}
