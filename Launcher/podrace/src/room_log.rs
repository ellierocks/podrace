//! What the room shows under Chat, and what a saved report (export.rs) says in its place.

/// Reads as the lines on screen. Those that hold a chat message or a code have another text for the
/// report, which players post in public.
#[derive(Default)]
pub struct Log {
    shown: Vec<String>,
    /// As many as `shown`.
    reported: Vec<String>,
    /// When each run in a room started (seconds since 1970), and the id both players have for it.
    runs: Vec<(u64, String)>,
}

/// Lines kept. A room can stay open for days, and its page draws them all.
const MOST: usize = 1000;

impl Log {
    pub fn push(&mut self, line: String) {
        self.push_private(line.clone(), line);
    }

    /// A line with something in it that isn't for the report, and what the report says instead.
    pub fn push_private(&mut self, shown: String, reported: String) {
        if self.shown.len() >= MOST {
            self.shown.remove(0);
            self.reported.remove(0);
        }
        self.shown.push(shown);
        self.reported.push(reported);
    }

    pub fn push_chat(&mut self, name: &str, text: &str) {
        self.push_private(format!("{name}: {text}"), format!("{name}: (chat message left out)"));
    }

    /// Not shown in the room.
    pub fn note_run(&mut self, started: u64, id: String) {
        self.runs.push((started, id));
    }

    /// Empties it for the next room. The report still names the runs of earlier ones.
    pub fn clear(&mut self) {
        self.shown.clear();
        self.reported.clear();
    }

    pub fn for_report(&self) -> &[String] {
        &self.reported
    }

    pub fn runs(&self) -> &[(u64, String)] {
        &self.runs
    }
}

impl std::ops::Deref for Log {
    type Target = [String];

    fn deref(&self) -> &[String] {
        &self.shown
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_last_lines_are_kept() {
        let mut log = Log::default();
        for n in 0..MOST + 5 {
            log.push_chat("Ada", &n.to_string());
        }
        assert_eq!((log.len(), log.for_report().len()), (MOST, MOST));
        assert_eq!((log[0].as_str(), log[MOST - 1].as_str()), ("Ada: 5", "Ada: 1004"));
    }
}
