// Slows down guessing room codes, exactly as podrace-server does (Launcher/server/src/guesses.rs).
// A code is 4 letters of 24, so 331,776 codes: without this, a script tries them all in minutes
// and sits in the second seat of every open room.
//
// What counts is a join that names a room that doesn't exist. After MAX_WRONG_CODES different
// ones from one address within WINDOW_MS, joins by code from that address are refused for
// BLOCK_MS, the right code too, so nothing is learned meanwhile. Never counted and never refused:
// opening a room, a join that gets in, a room that is full (the code was right, and its player may
// be trying again while their seat is held), text that can't be a code, and taking a seat back with
// its token (`hello.resume`, which answers the same whether the room exists or not). The same wrong
// code again doesn't count twice, so pressing Join over and over on a room that has closed is
// free. Getting in doesn't clear the count either: a guesser could open a room of their own and
// join it between tries.
//
// The numbers: someone who mistypes makes a few wrong codes, and nobody types ten different ones in
// a minute, not even two players behind one address. A script gets 10 a minute from one address
// however it paces them, instead of as many as it can open connections for: all 331,776 take 23
// days, and with five rooms open it reaches one about every 4.6 days.
//
// It is all kept in memory. Nothing is written to storage, whose daily writes on the free plan are
// what every room depends on. So the counts are lost when the object sleeps, after about 10
// seconds in which no launcher sends it anything. A guesser who waits for that between bursts gets
// about six times as many tries, and only while nobody else is using the server.

/** Different wrong codes from one address in WINDOW_MS before its joins are refused. */
export const MAX_WRONG_CODES = 10;
export const WINDOW_MS = 60_000;
/** How long joins by code are refused. TOO_MANY says it in words. */
export const BLOCK_MS = 60_000;
/** Addresses remembered at once. More than these, and the one that had least time left goes. */
export const MAX_ADDRESSES = 4096;
export const TOO_MANY = "Too many wrong room codes. Wait a minute and try again.";
export const TOO_MANY_WATCH = "Too many wrong watch codes. Wait a minute and try again.";

interface Entry {
  /** When this is forgotten: the end of the window, or of the refusals. */
  until: number;
  /** The wrong codes of this window. */
  codes: string[];
  refused: boolean;
}

export class Guesses {
  private entries = new Map<string, Entry>();
  private tidied = 0;

  /** How many addresses are remembered. */
  get size(): number {
    return this.entries.size;
  }

  /** Whether joins by code from `address` are refused at `now`. */
  refused(address: string, now: number): boolean {
    if (now - this.tidied >= WINDOW_MS) this.tidy(now);
    const entry = this.entries.get(address);
    return entry !== undefined && now < entry.until && entry.refused;
  }

  /** `address` tried to join `code`, and there is no such room. */
  wrong(address: string, code: string, now: number): void {
    let entry = this.entries.get(address);
    if (entry === undefined || now >= entry.until) {
      if (entry === undefined && this.entries.size >= MAX_ADDRESSES) this.makeRoom(now);
      entry = { until: now + WINDOW_MS, codes: [], refused: false };
      this.entries.set(address, entry);
    }
    if (entry.refused || entry.codes.includes(code)) return;
    entry.codes.push(code);
    if (entry.codes.length >= MAX_WRONG_CODES) {
      entry.refused = true;
      entry.until = now + BLOCK_MS;
      entry.codes = [];
    }
  }

  /** Forgets every address whose time is over. */
  private tidy(now: number): void {
    this.tidied = now;
    for (const [address, entry] of this.entries) {
      if (now >= entry.until) this.entries.delete(address);
    }
  }

  private makeRoom(now: number): void {
    this.tidy(now);
    if (this.entries.size < MAX_ADDRESSES) return;
    let first: string | undefined;
    let until = Infinity;
    for (const [address, entry] of this.entries) {
      if (entry.until < until) [first, until] = [address, entry.until];
    }
    if (first !== undefined) this.entries.delete(first);
  }
}

/** What an address is counted under: an IPv4 address, or an IPv6 address's /64, since one network
 * has all of those. Null for this machine itself and for text that isn't an address, which are
 * never limited: Cloudflare always sends a real one (CF-Connecting-IP), and `wrangler dev` sends
 * 127.0.0.1. */
export function addressKey(text: string | null): string | null {
  if (text === null) return null;
  const v4 = ipv4(text.trim());
  if (v4 !== null) return v4[0] === 127 ? null : v4.join(".");
  const groups = ipv6(text.trim());
  if (groups === null) return null;
  if (groups.slice(0, 5).every((g) => g === 0) && groups[5] === 0xffff) {
    // An IPv4 address written as IPv6 (::ffff:203.0.113.5).
    const mapped = [groups[6] >> 8, groups[6] & 0xff, groups[7] >> 8, groups[7] & 0xff];
    return mapped[0] === 127 ? null : mapped.join(".");
  }
  if (groups.slice(0, 7).every((g) => g === 0) && groups[7] === 1) return null;
  return groups.slice(0, 4).map((g) => g.toString(16)).join(":") + "::/64";
}

function ipv4(text: string): number[] | null {
  const parts = text.split(".");
  if (parts.length !== 4 || !parts.every((p) => /^\d{1,3}$/.test(p))) return null;
  const bytes = parts.map(Number);
  return bytes.every((b) => b <= 255) ? bytes : null;
}

/** The eight 16-bit groups of an IPv6 address. */
function ipv6(text: string): number[] | null {
  const halves = text.split("::");
  if (halves.length > 2) return null;
  const groupsOf = (half: string, last: boolean): number[] | null => {
    if (half === "") return [];
    const out: number[] = [];
    const parts = half.split(":");
    for (const [i, part] of parts.entries()) {
      // Only the end of an address can be written as IPv4.
      const tail = last && i === parts.length - 1 ? ipv4(part) : null;
      if (tail !== null) out.push((tail[0] << 8) | tail[1], (tail[2] << 8) | tail[3]);
      else if (/^[0-9a-fA-F]{1,4}$/.test(part)) out.push(parseInt(part, 16));
      else return null;
    }
    return out;
  };
  const head = groupsOf(halves[0], halves.length === 1);
  const tail = halves.length === 2 ? groupsOf(halves[1], true) : [];
  if (head === null || tail === null) return null;
  if (halves.length === 1) return head.length === 8 ? head : null;
  const gap = 8 - head.length - tail.length;
  return gap >= 1 ? [...head, ...new Array<number>(gap).fill(0), ...tail] : null;
}
