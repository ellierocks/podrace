//! Slows down guessing room codes, exactly as the Worker does (Launcher/cloudflare/src/guesses.ts).
//! A code is 4 letters of 24, so 331,776 codes: without this, a script tries them all in minutes
//! and sits in the second seat of every open room.
//!
//! What counts is a join that names a room that doesn't exist. After MAX_WRONG_CODES different
//! ones from one address within WINDOW, joins by code from that address are refused for BLOCK,
//! the right code too, so nothing is learned meanwhile. Never counted and never refused: opening a
//! room, a join that gets in, a room that is full (the code was right, and its player may be
//! trying again while their seat is held), text that can't be a code, and taking a seat back with
//! its token (`Hello::resume`, which answers the same whether the room exists or not). The same
//! wrong code again doesn't count twice, so pressing Join over and over on a room that has closed
//! is free. Getting in doesn't clear the count either: a guesser could open a room of their own
//! and join it between tries.
//!
//! The numbers: someone who mistypes makes a few wrong codes, and nobody types ten different ones
//! in a minute, not even two players behind one address. A script gets 10 a minute from one
//! address however it paces them, instead of as many as it can open connections for: all 331,776
//! take 23 days, and with five rooms open it reaches one about every 4.6 days.
//!
//! The address is the connection's own. Behind a proxy on the same machine (docs/SELF-HOSTING.md)
//! every player has the proxy's, 127.0.0.1, and one guesser would shut everyone out, so this
//! machine's own connections are never limited. A header from the proxy isn't read: nothing tells
//! hosts to set one, and a proxy that passes on what the client sent would let anyone be refused
//! in someone else's name.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv6Addr};
use std::time::{Duration, Instant};

/// Different wrong codes from one address in WINDOW before its joins are refused.
pub(crate) const MAX_WRONG_CODES: usize = 10;
pub(crate) const WINDOW: Duration = Duration::from_secs(60);
/// How long joins by code are refused. TOO_MANY says it in words.
pub(crate) const BLOCK: Duration = Duration::from_secs(60);
/// Addresses remembered at once. More than these, and the one that had least time left goes.
pub(crate) const MAX_ADDRESSES: usize = 4096;
pub(crate) const TOO_MANY: &str = "Too many wrong room codes. Wait a minute and try again.";
pub(crate) const TOO_MANY_WATCH: &str = "Too many wrong watch codes. Wait a minute and try again.";

struct Entry {
    /// When this is forgotten: the end of the window, or of the refusals.
    until: Instant,
    /// The wrong codes of this window.
    codes: Vec<String>,
    refused: bool,
}

/// Wrong room codes by address. Only in memory, and an address is forgotten at the first join by
/// code after its time is over.
#[derive(Default)]
pub(crate) struct Guesses {
    entries: HashMap<IpAddr, Entry>,
    tidied: Option<Instant>,
}

impl Guesses {
    /// How many addresses are remembered.
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether joins by code from `address` are refused at `now`.
    pub(crate) fn refused(&mut self, address: IpAddr, now: Instant) -> bool {
        if self.tidied.is_none_or(|tidied| now.duration_since(tidied) >= WINDOW) {
            self.tidy(now);
        }
        self.entries.get(&address).is_some_and(|entry| now < entry.until && entry.refused)
    }

    /// `address` tried to join `code`, and there is no such room.
    pub(crate) fn wrong(&mut self, address: IpAddr, code: &str, now: Instant) {
        let known = self.entries.get(&address).map(|entry| now < entry.until);
        if known != Some(true) {
            if known.is_none() && self.entries.len() >= MAX_ADDRESSES {
                self.make_room(now);
            }
            let fresh = Entry { until: now + WINDOW, codes: Vec::new(), refused: false };
            self.entries.insert(address, fresh);
        }
        let entry = self.entries.get_mut(&address).unwrap();
        if entry.refused || entry.codes.iter().any(|c| c == code) {
            return;
        }
        entry.codes.push(code.to_string());
        if entry.codes.len() >= MAX_WRONG_CODES {
            entry.refused = true;
            entry.until = now + BLOCK;
            entry.codes = Vec::new();
        }
    }

    /// Forgets every address whose time is over.
    fn tidy(&mut self, now: Instant) {
        self.tidied = Some(now);
        self.entries.retain(|_, entry| now < entry.until);
    }

    fn make_room(&mut self, now: Instant) {
        self.tidy(now);
        if self.entries.len() < MAX_ADDRESSES {
            return;
        }
        let first = self.entries.iter().min_by_key(|(_, entry)| entry.until).map(|(address, _)| *address);
        if let Some(first) = first {
            self.entries.remove(&first);
        }
    }
}

/// What an address is counted under: an IPv4 address, or an IPv6 address's /64, since one network
/// has all of those. None for this machine itself, which is never limited.
pub(crate) fn key(address: IpAddr) -> Option<IpAddr> {
    match address.to_canonical() {
        address if address.is_loopback() => None,
        IpAddr::V6(v6) => Some(IpAddr::V6(Ipv6Addr::from(u128::from(v6) & !u128::from(u64::MAX)))),
        v4 => Some(v4),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(address: &str) -> IpAddr {
        key(address.parse().unwrap()).unwrap()
    }

    /// As `addresses` in the Worker's test/guesses.mjs.
    #[test]
    fn addresses() {
        let same = |a: &str, b: &str| key(a.parse().unwrap()) == key(b.parse().unwrap());
        assert!(same("203.0.113.5", "203.0.113.5"));
        assert!(!same("203.0.113.5", "203.0.113.6"));
        // An IPv6 /64 is one address.
        assert!(same("2001:db8:1:2::1", "2001:db8:1:2:ffff:ffff:ffff:ffff"));
        assert!(same("2001:db8:1:2::1", "2001:0DB8:0001:0002:0:0:0:9"));
        assert!(!same("2001:db8:1:2::1", "2001:db8:1:3::1"));
        // An IPv4 address written as IPv6.
        assert!(same("::ffff:203.0.113.5", "203.0.113.5"));
        assert!(same("::ffff:cb00:7105", "203.0.113.5"));
        // This machine is never limited.
        for own in ["127.0.0.1", "127.8.9.1", "::1", "::ffff:127.0.0.1"] {
            assert_eq!(key(own.parse().unwrap()), None, "{own}");
        }
        assert!(key("::2".parse().unwrap()).is_some());
    }

    /// As `the limit` in the Worker's test/guesses.mjs.
    #[test]
    fn the_limit() {
        let mut guesses = Guesses::default();
        let (a, b) = (at("203.0.113.5"), at("203.0.113.6"));
        let start = Instant::now();
        let secs = |s: u64| start + Duration::from_secs(s);
        let code = |i: usize| format!("AAA{}", (b'A' + i as u8) as char);

        // One short of the limit, with repeats that don't count.
        for i in 0..MAX_WRONG_CODES - 1 {
            guesses.wrong(a, &code(i), secs(0));
            guesses.wrong(a, &code(0), secs(1));
            assert!(!guesses.refused(a, secs(1)));
        }
        // The window ends, and the count starts over.
        guesses.wrong(a, "BBBB", secs(60));
        for i in 0..MAX_WRONG_CODES - 2 {
            guesses.wrong(a, &code(i), secs(61));
        }
        assert!(!guesses.refused(a, secs(61)));
        // The tenth different code within the minute.
        guesses.wrong(a, "CCCC", secs(119));
        assert!(guesses.refused(a, secs(119)));
        assert!(!guesses.refused(b, secs(119)));
        // More tries meanwhile don't make it longer.
        guesses.wrong(a, "DDDD", secs(150));
        assert!(guesses.refused(a, secs(178)));
        assert!(!guesses.refused(a, secs(179)));
        // And afterwards it counts from nothing.
        for i in 0..MAX_WRONG_CODES - 1 {
            guesses.wrong(a, &code(i), secs(180));
        }
        assert!(!guesses.refused(a, secs(180)));
        guesses.wrong(a, "CCCC", secs(181));
        assert!(guesses.refused(a, secs(181)));
    }

    /// As `the addresses remembered are bounded` in the Worker's test/guesses.mjs.
    #[test]
    fn the_addresses_remembered_are_bounded() {
        let mut guesses = Guesses::default();
        let start = Instant::now();
        let secs = |s: u64| start + Duration::from_secs(s);
        let address = |i: usize| at(&format!("198.{}.{}.{}", 18 + (i >> 16), (i >> 8) & 255, i & 255));

        // The first is refused, so it has the most time left.
        for i in 0..MAX_WRONG_CODES {
            guesses.wrong(address(0), &format!("AAA{}", (b'A' + i as u8) as char), secs(1));
        }
        for i in 1..MAX_ADDRESSES + 50 {
            guesses.wrong(address(i), "AAAA", secs(0));
            assert!(guesses.len() <= MAX_ADDRESSES);
        }
        assert_eq!(guesses.len(), MAX_ADDRESSES);
        // The ones with least time left went: their counts start over.
        assert!(guesses.refused(address(0), secs(5)));
        // Once their time is over they are all forgotten, at the next join by code.
        assert!(!guesses.refused(address(1), secs(70)));
        assert_eq!(guesses.len(), 0);
    }
}
