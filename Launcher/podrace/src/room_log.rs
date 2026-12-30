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

impl Log {
    pub fn push(&mut self, line: String) {
        self.push_private(line.clone(), line);
    }

    /// A line with something in it that isn't for the report, and what the report says instead.
    pub fn push_private(&mut self, shown: String, reported: String) {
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
