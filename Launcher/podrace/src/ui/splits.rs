//! A run on the Replays page: whether it's complete, and its chapters with their times.

use super::*;
use crate::checks::Outcome;
use crate::replays::{format_ms, RoomSplit};
use crate::runs::{self, Best, Category, Run, Verdict};

/// What a card needs to show of a run.
#[derive(Clone, Copy)]
pub(super) struct Shown<'a> {
    pub run: &'a Run,
    pub check: Option<Outcome>,
    pub best: Option<&'a Best>,
    /// How to find out what the recording doesn't have, or nothing.
    pub find_out: &'static str,
}

/// A difference to the best time, as "+1.23" or "-0:12.00".
fn difference(ms: u32, best: u32) -> String {
    let sign = if ms < best { "-" } else { "+" };
    let off = ms.abs_diff(best);
    if off < 60_000 {
        format!("{sign}{}.{:02}", off / 1000, off % 1000 / 10)
    } else {
        format!("{sign}{}", format_ms(off))
    }
}

/// The time on a run's card: how long the run took if it's complete, or else how long the recording is.
pub(super) fn main_time(ui: &mut egui::Ui, complete: Option<(&str, u32)>, length: String, hint: &str) {
    let (time, what, colors) = match complete {
        Some((category, ms)) => (format_ms(ms), category, (GOOD, GOOD)),
        None => (length, "length", (TEXT, WEAK)),
    };
    ui.label(RichText::new(time).font(display(23.0)).color(colors.0)).on_hover_text(hint);
    ui.label(RichText::new(what).small().color(colors.1)).on_hover_text(hint);
}

/// What a time without loads is.
const LOADLESS: &str = "That leaves out what LiveSplit's Game Time does.";

/// What the main time counts, to say on hover.
pub(super) fn time_hint(shown: Option<Shown<'_>>) -> String {
    match shown {
        Some(s) if s.run.verdict() == Verdict::Complete && s.run.untimed => {
            format!("{}{}", runs::UNTIMED, s.find_out)
        }
        Some(s) if s.run.verdict() == Verdict::Complete => {
            let time = "How long the run took in real time, with loads. The recording can go on after that.";
            match s.run.complete().first().and_then(|(category, _)| s.run.loadless(*category)) {
                Some(ms) => format!("{time}\n{} loadless. {LOADLESS}", format_ms(ms)),
                None => time.into(),
            }
        }
        _ => "How long the recording is. A complete run shows its time here.".into(),
    }
}

/// Whether the run is complete, or why not. What that rests on is under the pointer.
pub(super) fn verdict_line(ui: &mut egui::Ui, shown: Shown<'_>, watch_for: &[String]) {
    let (text, color) = match shown.run.verdict() {
        Verdict::Complete => {
            let mut text = "Complete".to_string();
            for (i, (category, ms)) in shown.run.complete().into_iter().enumerate() {
                if i > 0 {
                    text.push_str(&format!("   ·   {} {}", category.name(), format_ms(ms)));
                }
                if let Some(ms) = shown.run.loadless(category) {
                    text.push_str(&format!("   ·   {} loadless", format_ms(ms)));
                }
            }
            if shown.run.untimed {
                text.push_str("   ·   Times can be some seconds short");
            }
            (text, GOOD)
        }
        Verdict::NotComplete(why) => (format!("Not complete   ·   {why}"), WEAK),
        Verdict::Practice(why) => (format!("Practice   ·   {why}"), WEAK),
        Verdict::CantTell(why) => (format!("Can't tell   ·   {why}"), ACCENT),
    };
    let label = ui.add(egui::Label::new(RichText::new(text).color(color)).wrap());
    let evidence = evidence(shown);
    if !evidence.is_empty() {
        label.on_hover_text(evidence.join("\n"));
    }
    if !watch_for.is_empty() {
        let text = format!("Had {} on. Check that the rules allow it.", watch_for.join(", "));
        ui.add(egui::Label::new(RichText::new(text).small().color(ACCENT)).wrap());
    }
}

fn evidence(shown: Shown<'_>) -> Vec<String> {
    let mut lines = shown.run.evidence();
    // Once is enough.
    if let Some(line) = lines.iter_mut().rfind(|l| [runs::NOT_IN_IT, runs::UNTIMED].contains(&l.as_str())) {
        line.push_str(shown.find_out);
    }
    match shown.check {
        Some(Outcome::Matched) => lines.push("Played again to the end, it matched the recording.".into()),
        Some(Outcome::Differs(frame)) => lines.push(format!(
            "Played again, it went another way from {} on, so nothing after that counts for minikits or True Jedi.",
            replays::duration(frame)
        )),
        None => {}
    }
    if shown.run.practice().is_none() {
        lines.push("Moderators still judge the video: a replay can't see codes from the diner, or glitches.".into());
    }
    lines
}

pub(super) enum SplitsAction {
    /// Watch from this frame on.
    Watch(u32),
    /// Open or close a chapter's rooms.
    Chapter(usize),
}

const TIME: f32 = 70.0;
const DIFFERENCE: f32 = 66.0;
const SPLIT: f32 = 78.0;
const WATCH: f32 = 56.0;
/// Between the times and the buttons.
const GAP: f32 = 10.0;

fn cell(ui: &mut egui::Ui, width: f32, text: &str, color: Color32) -> egui::Response {
    let size = Vec2::new(width, ui.spacing().interact_size.y);
    ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
        ui.set_min_width(width);
        ui.label(RichText::new(text).small().color(color))
    })
    .inner
}

/// One line: a name, then what's to the right of it, from the right.
fn line(ui: &mut egui::Ui, name: impl FnOnce(&mut egui::Ui), right: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            right(ui);
            ui.with_layout(Layout::left_to_right(Align::Center), name);
        });
    });
}

fn watch(ui: &mut egui::Ui, blocked: Option<&str>, hint: &str) -> bool {
    let button = egui::Button::new(RichText::new("Watch").small()).min_size(Vec2::new(WATCH, 20.0));
    ui.add_enabled(blocked.is_none(), button)
        .on_hover_text(hint)
        .on_disabled_hover_text(blocked.unwrap_or_default())
        .clicked()
}

/// The chapters with their times, and the rooms of the open one. `room_times`: how long each room took.
pub(super) fn table(
    ui: &mut egui::Ui,
    shown: Shown<'_>,
    rooms: &[RoomSplit],
    room_times: &[u32],
    open: Option<usize>,
    blocked: Option<&str>,
) -> Option<SplitsAction> {
    let clicked = std::cell::Cell::new(None);
    let segments = shown.run.segments();
    let compared = segments.iter().any(|s| shown.best.is_some_and(|b| b.of(s.chapter).is_some()));
    // In a narrow window the names need the room, and the loadless time is under the pointer.
    let loadless = segments.iter().any(|s| s.loadless.is_some()) && ui.available_width() > 540.0;
    ui.spacing_mut().item_spacing.y = 1.0;
    ui.spacing_mut().interact_size.y = 22.0;
    line(
        ui,
        |ui| {
            ui.label(RichText::new("Chapter").small().color(FAINT));
        },
        |ui| {
            ui.add_space(WATCH + GAP);
            if loadless {
                cell(ui, SPLIT, "Loadless", FAINT).on_hover_text(format!("The run's time without loads. {LOADLESS}"));
            }
            cell(ui, SPLIT, "Run", FAINT);
            cell(ui, DIFFERENCE, if compared { "Vs. best" } else { "" }, FAINT);
            cell(ui, TIME, "Time", FAINT);
        },
    );
    for segment in &segments {
        let ends = segment.end.map_or(u32::MAX, |end| end.frame);
        let inside: Vec<_> = rooms
            .iter()
            .zip(room_times)
            .filter(|(r, _)| r.is_room() && (segment.entered.frame..ends).contains(&r.start_frame))
            .filter(|(r, _)| crate::chapters::index(r.level) == Some(segment.chapter))
            .collect();
        let is_open = open == Some(segment.chapter);
        let best = shown.best.and_then(|b| b.of(segment.chapter));
        line(
            ui,
            |ui| {
                let color = if segment.end.is_some() { TEXT } else { WEAK };
                let text = RichText::new(segment.name()).color(color);
                if inside.len() < 2 {
                    ui.add(egui::Label::new(text).truncate());
                    return;
                }
                let button = ui.add(egui::Button::new(text).frame(false).truncate());
                let hint = if is_open { "Hide its rooms." } else { "Show its rooms." };
                if button.on_hover_text(hint).clicked() {
                    clicked.set(Some(SplitsAction::Chapter(segment.chapter)));
                }
            },
            |ui| {
                if watch(ui, blocked, "Watch from the start of this chapter.") {
                    clicked.set(Some(SplitsAction::Watch(segment.entered.frame)));
                }
                ui.add_space(GAP);
                if segment.end.is_none() {
                    cell(ui, SPLIT, "stopped here", WEAK);
                    return;
                }
                if loadless {
                    cell(ui, SPLIT, &segment.loadless.map(format_ms).unwrap_or_default(), SUBTEXT);
                }
                let split = cell(ui, SPLIT, &format_ms(segment.split), TEXT);
                if let Some(ms) = segment.loadless {
                    split.on_hover_text(format!("{} loadless", format_ms(ms)));
                }
                match best {
                    Some(best) if best == segment.ms => cell(ui, DIFFERENCE, "best", ACCENT),
                    Some(best) => cell(ui, DIFFERENCE, &difference(segment.ms, best), WEAK),
                    None => cell(ui, DIFFERENCE, "", WEAK),
                };
                cell(ui, TIME, &format_ms(segment.ms), if best == Some(segment.ms) { ACCENT } else { SUBTEXT });
            },
        );
        for (room, time) in inside.iter().filter(|_| is_open) {
            line(
                ui,
                |ui| {
                    ui.add_space(14.0);
                    // Its chapter is the line above.
                    let name = room.name.strip_prefix(segment.name()).unwrap_or(&room.name);
                    let name = name.trim_start_matches([' ', '·', ':', '-']);
                    let name = if name.is_empty() { &room.name } else { name };
                    ui.add(egui::Label::new(RichText::new(name).small().color(WEAK)).truncate());
                },
                |ui| {
                    if watch(ui, blocked, "Watch from the start of this room.") {
                        clicked.set(Some(SplitsAction::Watch(room.start_frame)));
                    }
                    ui.add_space(GAP + SPLIT + DIFFERENCE + 4.0 + if loadless { SPLIT + 2.0 } else { 0.0 });
                    cell(ui, TIME, &format_ms(**time), WEAK);
                },
            );
        }
    }
    // Only where it says more than the run's own time.
    let time = shown.run.time(Category::AnyPercent);
    if let Some(sum) = shown.best.and_then(Best::any_percent).filter(|sum| time.is_none_or(|t| *sum < t)) {
        ui.add_space(4.0);
        ui.label(
            RichText::new(format!("Your best chapters add up to an Any% of {}.", format_ms(sum)))
                .small()
                .color(ACCENT),
        );
    }
    clicked.into_inner()
}

/// The lines under the splits that say what the verdict rests on.
pub(super) fn evidence_lines(ui: &mut egui::Ui, shown: Shown<'_>) {
    for text in evidence(shown) {
        ui.add(egui::Label::new(RichText::new(text).small().color(WEAK)).wrap());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn differences_have_a_sign() {
        assert_eq!(difference(61_230, 60_000), "+1.23");
        assert_eq!(difference(60_000, 61_050), "-1.05");
        assert_eq!(difference(200_000, 60_000), "+2:20.00");
    }
}
