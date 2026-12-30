// SPDX-License-Identifier: GPL-2.0-or-later
//! The PC game's logs: earlier runs' files, and what a run writes to its own.

use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::WINE;

/// Cap per-run PC logs on disk so repeated Wine/Xlib/trace errors cannot fill the drive.
const MAX_LOG_BYTES: usize = 4 * 1024 * 1024;
/// Cap any single piped line so a huge line without a newline cannot exhaust memory.
const MAX_LINE_BYTES: usize = 64 * 1024;
/// How long to wait after the child exits for stderr/stdout readers to finish flushing.
pub(super) const DRAIN_GRACE: Duration = Duration::from_millis(500);
pub(super) const RESET_GRACE: Duration = Duration::from_millis(30);

/// The PC game's logs in the data folder: solo, linked and replay runs.
pub const LOG_FILES: [&str; 3] = ["pc-game.log", "pc-run.log", "pc-replay.log"];
/// How many earlier runs each keeps. Above five, because a quick restart also starts a new log.
const KEPT_LOGS: usize = 10;

/// The number in an earlier run's file name (`pc-game.12.log`, or its `.dmp`) for `stem`.
fn log_number(name: &str, stem: &str) -> Option<u32> {
    let rest = name.strip_prefix(stem)?.strip_prefix('.')?;
    let number = rest.strip_suffix(".log").or_else(|| rest.strip_suffix(".dmp"))?;
    number.bytes().all(|b| b.is_ascii_digit()).then(|| number.parse().ok())?
}

/// Every file of these logs in `data`: this run's, earlier runs' and the game's minidumps.
pub fn log_files(data: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(data)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
            if WINE && name == "pc-wineboot.log" {
                return path.is_file();
            }
            LOG_FILES.iter().any(|log| {
                let stem = log.trim_end_matches(".log");
                name == *log || name == format!("{stem}.dmp") || log_number(name, stem).is_some()
            }) && path.is_file()
        })
        .collect();
    files.sort();
    files
}

/// Moves the last run's log and minidump aside as `pc-game.N.log`, with N going up, and deletes the
/// oldest. Returns where this run logs: `log`, or a numbered file if something holds `log` open.
pub fn rotate_log(log: &Path) -> PathBuf {
    let (Some(data), Some(stem)) = (log.parent(), log.file_stem().and_then(|s| s.to_str())) else {
        return log.to_path_buf();
    };
    let mut old: Vec<(u32, PathBuf)> = std::fs::read_dir(data)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter_map(|e| Some((log_number(e.file_name().to_str()?, stem)?, e.path())))
        .collect();
    let next = old.iter().map(|(n, _)| *n).max().unwrap_or(0).saturating_add(1);
    let mut this_run = log.to_path_buf();
    let mut newest = next;
    for ext in ["log", "dmp"] {
        let from = log.with_extension(ext);
        if !from.is_file() {
            continue;
        }
        let to = data.join(format!("{stem}.{next}.{ext}"));
        // An editor can hold a file so it can't be renamed, but can still be copied.
        if std::fs::rename(&from, &to).is_err() {
            let copied = std::fs::copy(&from, &to).is_ok();
            let writable = std::fs::OpenOptions::new().write(true).open(&from).is_ok();
            if ext == "log" && !(copied && writable) {
                newest = next.saturating_add(1);
                this_run = data.join(format!("{stem}.{newest}.log"));
            }
        }
        old.push((next, to));
    }
    let mut numbers: Vec<u32> = old.iter().map(|(n, _)| *n).collect();
    numbers.sort_unstable();
    numbers.dedup();
    let drop = numbers.len().saturating_sub(KEPT_LOGS);
    for (n, path) in &old {
        // One that's still open goes next time.
        if numbers[..drop].contains(n) && *n != newest {
            let _ = std::fs::remove_file(path);
        }
    }
    this_run
}

pub(super) struct BoundedLog {
    file: File,
    written: usize,
    limit: usize,
    truncated: bool,
    /// Written after that.
    reported: usize,
    previous: Option<String>,
    repeats: u64,
}

/// The runner's lines on how a run ended or hung (Launcher/pc/watch.c).
const REPORTS: [&str; 4] = [
    "Podrace PC: crash: ",
    "Podrace PC: freeze: ",
    "Podrace PC: last exception",
    "Podrace PC: game exited ",
];

impl BoundedLog {
    pub(super) fn create(path: &Path) -> std::io::Result<Self> {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        Ok(Self::with_limit(File::create(path)?, MAX_LOG_BYTES))
    }

    pub(super) fn with_limit(file: File, limit: usize) -> Self {
        Self {
            file,
            written: 0,
            limit,
            truncated: false,
            reported: 0,
            previous: None,
            repeats: 0,
        }
    }

    pub(super) fn write_line(&mut self, line: &str) {
        if WINE {
            if self.previous.as_deref() == Some(line) {
                self.repeats += 1;
                return;
            }
            self.flush_repeats();
            self.previous = Some(line.to_owned());
        }
        self.write_body(line);
    }

    fn flush_repeats(&mut self) {
        let count = std::mem::take(&mut self.repeats);
        if count != 0 {
            let plural = if count == 1 { "" } else { "s" };
            self.write_body(&format!("[Podrace] repeated {count} more time{plural}"));
        }
    }

    fn write_body(&mut self, line: &str) {
        let needed = line.len().saturating_add(1);
        if !self.truncated && self.written.saturating_add(needed) > self.limit {
            self.truncated = true;
            let _ = writeln!(
                self.file,
                "[Podrace] log limit reached ({} bytes); further output suppressed",
                self.limit
            );
            if !WINE {
                return;
            }
        }
        if self.truncated {
            // How the run went wrong still goes in, up to another tenth.
            let report = REPORTS.iter().any(|start| line.starts_with(start))
                || (WINE && line.starts_with("Podrace PC: summary "));
            if report && self.reported < self.limit / 10 {
                self.reported += line.len() + 1;
                let _ = writeln!(self.file, "{line}");
            }
            return;
        }
        if writeln!(self.file, "{line}").is_ok() {
            self.written += needed;
        }
    }

    /// Always writes a short closing line (such as the exit code) even if the log hit its cap.
    pub(super) fn write_footer(&mut self, line: &str) {
        self.flush_repeats();
        let _ = writeln!(self.file, "{line}");
        let _ = self.file.flush();
    }
}

/// Reads one line up to `MAX_LINE_BYTES` (discarding any overflow until `\n`) and decodes UTF-8
/// lossily so non-UTF-8 bytes from Wine, Xlib or Windows never terminate pipe reading.
pub(super) fn read_lossy_line(reader: &mut impl BufRead, buf: &mut Vec<u8>) -> std::io::Result<Option<String>> {
    buf.clear();
    let mut saw_any = false;
    loop {
        let available = match reader.fill_buf() {
            Ok([]) => {
                if !saw_any {
                    return Ok(None);
                }
                break;
            }
            Ok(bytes) => bytes,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        };
        saw_any = true;
        let (consume, done) = match available.iter().position(|&b| b == b'\n') {
            Some(pos) => (pos + 1, true),
            None => (available.len(), false),
        };
        let keep = available[..consume].len().min(MAX_LINE_BYTES.saturating_sub(buf.len()));
        buf.extend_from_slice(&available[..keep]);
        reader.consume(consume);
        if done {
            break;
        }
    }
    if buf.last() == Some(&b'\n') {
        buf.pop();
    }
    if buf.last() == Some(&b'\r') {
        buf.pop();
    }
    Ok(Some(String::from_utf8_lossy(buf).into_owned()))
}

fn format_exit(status: &ExitStatus) -> String {
    if let Some(code) = status.code() {
        if code < 0 {
            format!("[Podrace] process exited with code {code} (0x{:08x})", code as u32)
        } else {
            format!("[Podrace] process exited with code {code}")
        }
    } else {
        #[cfg(unix)]
        {
            use std::os::unix::process::ExitStatusExt;
            if let Some(sig) = status.signal() {
                return format!("[Podrace] process terminated by signal {sig}");
            }
        }
        "[Podrace] process exited without an exit code".to_string()
    }
}

// Wine services can hold stderr open past the runner's exit. Retire the
// file after the grace period so a late line can't overwrite the next run.
pub(super) fn finish_log(log: &Mutex<Option<BoundedLog>>, status: Option<&ExitStatus>) {
    if let (Some(mut file), Some(status)) = (log.lock().unwrap().take(), status) {
        file.write_footer(&format_exit(status));
    }
}

/// Why the game ended, if this line of its output says so.
pub(super) fn ended_because(line: &str) -> Option<String> {
    let status: serde_json::Value = serde_json::from_str(line.strip_prefix("lk ")?).ok()?;
    if status.get("status")? != "ended" {
        return None;
    }
    Some(status.get("detail")?.as_str()?.to_string())
}

pub(super) fn drain_pipe(
    reader: impl Read + Send + 'static,
    log_file: Arc<Mutex<Option<BoundedLog>>>,
) -> Receiver<()> {
    drain_lines(reader, log_file, |_| {})
}

pub(super) fn drain_lines(
    reader: impl Read + Send + 'static,
    log_file: Arc<Mutex<Option<BoundedLog>>>,
    on_line: impl Fn(&str) + Send + 'static,
) -> Receiver<()> {
    let (done_tx, done_rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(reader);
        let mut buf = Vec::new();
        while let Ok(Some(line)) = read_lossy_line(&mut reader, &mut buf) {
            // Never log signalling payloads if any ever appear on a stream.
            if line.starts_with("lk ")
                && serde_json::from_str::<serde_json::Value>(&line[3..])
                    .map_or(true, |v| v.get("signal").is_some())
            {
                continue;
            }
            on_line(&line);
            if let Some(file) = log_file.lock().unwrap().as_mut() {
                file.write_line(&line);
            }
        }
        let _ = done_tx.send(());
    });
    done_rx
}

pub(super) fn drain_until_exit(pipes: &[Receiver<()>]) {
    drain_until(pipes, DRAIN_GRACE);
}

pub(super) fn drain_until(pipes: &[Receiver<()>], grace: Duration) {
    let deadline = Instant::now() + grace;
    for done in pipes {
        let _ = done.recv_timeout(deadline.saturating_duration_since(Instant::now()));
    }
}
