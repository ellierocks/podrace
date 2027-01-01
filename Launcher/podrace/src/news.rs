//! What changed in each release, from GitHub's release notes. A stable release has notes written for
//! players in Markdown; a beta has GitHub's list of merged changes, titled `feat(gc): …`.

use crate::replays;
use crate::update::{parse_version, TAG_PREFIX};

/// The kinds of change a player can notice, in the order they're listed. The others (docs, CI, tests) are
/// left out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    New,
    Faster,
    Fixed,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    pub kind: Kind,
    /// The part of Podrace it's in, when its title says one.
    pub part: Option<&'static str>,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Heading(String),
    Text(Vec<Span>),
    Bullet(Vec<Span>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Span {
    Plain(String),
    Strong(String),
    Link(String, String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Notes {
    Changes(Vec<Change>),
    Written(Vec<Block>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: String,
    pub beta: bool,
    /// The day it came out here, as "29 December 2026".
    pub date: String,
    pub page: String,
    pub notes: Notes,
}

/// The releases worth showing, newest first: every stable one, and the betas since the last of those.
/// Its notes cover the betas before it. Without `beta`, only betas up to `current` are shown.
pub fn releases(json: &serde_json::Value, current: &str, beta: bool) -> Vec<Release> {
    let current = parse_version(current);
    let mut found: Vec<_> = json
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| r["draft"] != true)
        .filter_map(|r| {
            let version = r["tag_name"].as_str()?.strip_prefix(TAG_PREFIX)?;
            Some((parse_version(version)?, release(r, version)))
        })
        .collect();
    let stable = found.iter().filter(|(_, r)| !r.beta).map(|(v, _)| *v).max();
    found.retain(|(v, r)| !r.beta || (Some(*v) > stable && (beta || Some(*v) <= current)));
    // A beta with nothing to notice says nothing.
    found.retain(|(_, r)| !matches!(&r.notes, Notes::Changes(c) if c.is_empty()));
    found.sort_by_key(|(v, _)| std::cmp::Reverse(*v));
    found.into_iter().map(|(_, r)| r).collect()
}

fn release(json: &serde_json::Value, version: &str) -> Release {
    let text = |key: &str| json[key].as_str().unwrap_or_default();
    let body = text("body");
    // What GitHub writes when nobody has.
    let listed = body.trim_start().starts_with("## What's Changed") || body.trim_start().starts_with("**Full Changelog**");
    Release {
        version: version.into(),
        beta: json["prerelease"] == true,
        date: date(text("published_at")).unwrap_or_default(),
        page: text("html_url").into(),
        notes: if listed { Notes::Changes(changes(body)) } else { Notes::Written(blocks(body)) },
    }
}

/// "2026-12-29T10:04:14Z" as "29 December 2026", or the day it was here at that time.
fn date(iso: &str) -> Option<String> {
    const MONTHS: [&str; 12] = [
        "January", "February", "March", "April", "May", "June", "July", "August", "September", "October",
        "November", "December",
    ];
    let (year, month, day, ..) = replays::civil(replays::local(replays::from_iso(iso)?));
    Some(format!("{day} {} {year}", MONTHS[month as usize - 1]))
}

/// GitHub's list: "* feat(gc): make nametags a mod by @someone in https://…", in the order it was merged.
fn changes(body: &str) -> Vec<Change> {
    let mut found: Vec<_> = body
        .lines()
        .filter_map(|line| line.trim().strip_prefix("* "))
        .filter_map(|line| {
            let title = line.rsplit_once(" by @").map_or(line, |(title, _)| title);
            let (tag, text) = title.split_once(": ")?;
            let tag = tag.trim_end_matches('!');
            let (kind, scope) = match tag.split_once('(') {
                Some((kind, scope)) => (kind, scope.trim_end_matches(')')),
                None => (tag, ""),
            };
            let kind = match kind {
                "feat" => Kind::New,
                "fix" => Kind::Fixed,
                "perf" => Kind::Faster,
                _ => return None,
            };
            let part = match scope {
                "gc" => Some("GameCube"),
                "pc" => Some("PC"),
                "dol" => Some("Console recorder"),
                "replays" => Some("Replays"),
                "mods" => Some("Mods"),
                "loads" => Some("Loads"),
                // For whoever builds Podrace.
                "tools" | "ci" | "test" | "tests" | "build" | "agents" => return None,
                _ => None,
            };
            let mut letters = text.chars();
            let first = letters.next()?;
            Some(Change { kind, part, text: first.to_uppercase().chain(letters).collect() })
        })
        .collect();
    found.sort_by_key(|change| change.kind);
    found
}

/// The Markdown that release notes use: headings, bullets, paragraphs, bold, code and links.
fn blocks(body: &str) -> Vec<Block> {
    let mut out: Vec<Block> = Vec::new();
    // Text that goes on over several lines.
    let mut open: Option<(bool, String)> = None;
    let close = |open: &mut Option<(bool, String)>, out: &mut Vec<Block>| {
        if let Some((bullet, text)) = open.take() {
            let spans = spans(&text);
            out.push(if bullet { Block::Bullet(spans) } else { Block::Text(spans) });
        }
    };
    for line in body.lines().map(str::trim) {
        let bullet = line.strip_prefix("- ").or_else(|| line.strip_prefix("* "));
        if line.is_empty() {
            close(&mut open, &mut out);
        } else if line.starts_with('#') {
            close(&mut open, &mut out);
            out.push(Block::Heading(line.trim_start_matches('#').trim().replace(['`', '*'], "")));
        } else if let Some(text) = bullet {
            close(&mut open, &mut out);
            open = Some((true, text.into()));
        } else if let Some((_, text)) = &mut open {
            text.push(' ');
            text.push_str(line);
        } else {
            open = Some((false, line.into()));
        }
    }
    close(&mut open, &mut out);
    out
}

fn spans(text: &str) -> Vec<Span> {
    let mut out = Vec::new();
    let mut plain = String::new();
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let marked = if let Some((inner, after)) = between(rest, "**", "**") {
            Some((Span::Strong(inner.replace('`', "")), after))
        } else if let Some((inner, after)) = between(rest, "`", "`") {
            Some((Span::Strong(inner.into()), after))
        } else {
            link(rest)
        };
        if let Some((span, after)) = marked {
            if !plain.is_empty() {
                out.push(Span::Plain(std::mem::take(&mut plain)));
            }
            out.push(span);
            rest = after;
        } else if let Some((inner, after)) = between(rest, "*", "*").filter(|(t, _)| !t.starts_with(' ')) {
            plain.push_str(inner);
            rest = after;
        } else {
            plain.push(c);
            rest = &rest[c.len_utf8()..];
        }
    }
    if !plain.is_empty() {
        out.push(Span::Plain(plain));
    }
    out
}

/// What's between the marks `text` starts with, and what follows them.
fn between<'a>(text: &'a str, open: &str, close: &str) -> Option<(&'a str, &'a str)> {
    let (inner, after) = text.strip_prefix(open)?.split_once(close)?;
    (!inner.is_empty()).then_some((inner, after))
}

fn link(text: &str) -> Option<(Span, &str)> {
    let (label, after) = between(text, "[", "](")?;
    let (url, after) = after.split_once(')')?;
    // Only the web: a note must not open a file or start a program.
    (url.starts_with("https://") && !label.contains(']')).then(|| (Span::Link(label.replace('`', ""), url.into()), after))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn sample() -> serde_json::Value {
        let list = |lines: &str| format!("## What's Changed\n{lines}\n\n**Full Changelog**: https://example.org");
        let one = |version: &str, beta: bool, day: &str, body: String| {
            serde_json::json!({
                "tag_name": format!("podrace-v{version}"), "prerelease": beta, "draft": false,
                "published_at": format!("2026-12-{day}T10:04:14Z"),
                "html_url": "https://github.com/ellierocks/podrace/releases", "body": body,
            })
        };
        serde_json::json!([
            one("0.9.9", true, "28", list("* fix(launcher): retry update checks by @a in https://example.org/1")),
            one("0.9.10", true, "29", list(
                "* ci(server): stop releases when the room server is out of date by @a in https://example.org/2\n\
                 * fix: show the right day by @a in https://example.org/7\n\
                 * perf(replays): prepare GameCube replays faster by @a in https://example.org/4\n\
                 * feat(pc): save solo runs as replays by default by @a in https://example.org/3")),
            one("0.9.8", true, "28", list("* docs: say more by @a in https://example.org/5")),
            one("0.9.0", false, "28", "**Better replays and a Mods page for both games.** GameCube and PC now \
                share the same replay controls.\n\nYou and your partner both need 0.9.0.\n\n## Replays\n\n\
                - **The same controls in both games.** Play or pause with `Space`.\n\
                - **`podrace.dol` records your runs.** Read the [guide](https://example.org/guide) first, under \
                *Settings → Help*.".into()),
            one("0.8.52", true, "27", list("* feat(pc): add skip intro by @a in https://example.org/6")),
            one("0.8.1", false, "20", "Smaller fixes.".into()),
        ])
    }

    fn versions(current: &str, beta: bool) -> Vec<String> {
        releases(&sample(), current, beta).into_iter().map(|r| r.version).collect()
    }

    #[test]
    fn betas_show_only_since_the_last_stable_release() {
        assert_eq!(versions("0.9.0", true), ["0.9.10", "0.9.9", "0.9.0", "0.8.1"]);
        assert_eq!(versions("0.9.0", false), ["0.9.0", "0.8.1"]);
        // Someone on a beta who has turned betas off again still sees what they run.
        assert_eq!(versions("0.9.9", false), ["0.9.9", "0.9.0", "0.8.1"]);
    }

    #[test]
    fn a_betas_list_keeps_what_players_notice() {
        let beta = releases(&sample(), "0.9.10", true).remove(0);
        assert_eq!(beta.date, "29 December 2026");
        assert_eq!(
            beta.notes,
            Notes::Changes(vec![
                Change { kind: Kind::New, part: Some("PC"), text: "Save solo runs as replays by default".into() },
                Change { kind: Kind::Faster, part: Some("Replays"), text: "Prepare GameCube replays faster".into() },
                Change { kind: Kind::Fixed, part: None, text: "Show the right day".into() },
            ])
        );
    }

    #[test]
    fn written_notes_keep_their_shape() {
        let stable = releases(&sample(), "0.9.0", false).remove(0);
        let Notes::Written(blocks) = stable.notes else { panic!() };
        assert_eq!(blocks[2], Block::Heading("Replays".into()));
        assert_eq!(
            blocks[4],
            Block::Bullet(vec![
                Span::Strong("podrace.dol records your runs.".into()),
                Span::Plain(" Read the ".into()),
                Span::Link("guide".into(), "https://example.org/guide".into()),
                Span::Plain(" first, under Settings → Help.".into()),
            ])
        );
    }

    #[test]
    fn odd_marks_stay_as_text() {
        assert_eq!(spans("2 * 3 ** [x](file:///etc)"), [Span::Plain("2 * 3 ** [x](file:///etc)".into())]);
        assert_eq!(spans(""), []);
    }
}
