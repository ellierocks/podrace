//! What's new: each release's changes, on a page opened from the version in the sidebar and in a box on Play.

use super::*;
use crate::news::{Block, Change, Kind, Notes, Release, Span};

/// The releases as last read from GitHub.
#[derive(Default)]
pub(crate) struct News {
    pub(crate) found: Option<Result<Vec<Release>, String>>,
    pub(crate) loading: bool,
    pub(crate) read_at: Option<std::time::Instant>,
    /// When they were last asked for, whatever came of it.
    pub(crate) tried_at: Option<std::time::Instant>,
    /// The version whose notes were already read when the page opened.
    pub(crate) since: String,
}

const RELEASES_URL: &str = "https://github.com/ellierocks/podrace/releases";
const STALE: std::time::Duration = std::time::Duration::from_secs(5 * 60);
/// The box on Play is always there, so it asks less often than the page.
const BOX_STALE: std::time::Duration = std::time::Duration::from_secs(60 * 60);
/// The least height worth having on Play for more than one line.
const NEWS_LEAST: f32 = 220.0;
/// With this much room a release's changes go between its version and its date, in columns this wide.
const BESIDE: f32 = 900.0;
const VERSION_WIDTH: f32 = 180.0;
const DATE_WIDTH: f32 = 170.0;
/// The widest that notes read well.
const NOTES_WIDTH: f32 = 800.0;

impl App {
    /// Whether this version's notes are still unread.
    pub(super) fn news_unread(&self) -> bool {
        self.settings.news_read != VERSION
    }

    pub(super) fn open_news(&mut self) {
        self.page = Page::News;
        self.news.since = std::mem::replace(&mut self.settings.news_read, VERSION.into());
        if self.news.read_at.is_none_or(|at| at.elapsed() > STALE) {
            self.load_news();
        }
    }

    /// Asks again once what the box on Play shows is old. `App::new` asks first, so tests never do.
    pub(super) fn refresh_news(&mut self) {
        let wait = if matches!(self.news.found, Some(Ok(_))) { BOX_STALE } else { STALE };
        let old = self.news.tried_at.is_some_and(|at| at.elapsed() > wait);
        if old && self.settings.check_updates && !self.busy() {
            self.load_news();
        }
    }

    /// The last few releases, newest first, from here on Play down to `bottom`, or where there's little room a
    /// line about the newest. Without a connection there's nothing.
    pub(super) fn news_card(&mut self, ui: &mut egui::Ui, bottom: f32) {
        const MOST: usize = 6;
        self.refresh_news();
        let releases = match &self.news.found {
            Some(Ok(releases)) if releases.is_empty() => return,
            Some(Ok(releases)) => Some(releases),
            _ if self.news.loading => None,
            _ => return,
        };
        let height = bottom - ui.cursor().top();
        let open = card(ui, |ui| {
            ui.set_width(ui.available_width());
            let top = ui.cursor().top();
            if height < NEWS_LEAST {
                let (title, text) = match releases.and_then(|releases| releases.first()) {
                    Some(newest) => (format!("What's new in {}", newest.version), in_a_line(&newest.notes)),
                    None => ("What's new".into(), "Loading…".into()),
                };
                return news_heading(ui, &title, &text, "Read more");
            }
            let open = news_heading(ui, "What's new", "", "All versions");
            let Some(releases) = releases else {
                loading(ui);
                return open;
            };
            let ready = self.ready_version();
            let left = height - PANEL_PAD.sum().y - (ui.cursor().top() - top);
            egui::ScrollArea::vertical().id_salt("news card").max_height(left).auto_shrink([false, true]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 10.0;
                for (i, release) in releases.iter().take(MOST).enumerate() {
                    if i > 0 {
                        ui.add(egui::Separator::default().spacing(8.0));
                    }
                    release_notes(ui, release, false, ready, &self.settings.news_read);
                }
            });
            open
        });
        if open {
            self.open_news();
        }
    }

    /// The version that installs when Podrace closes.
    fn ready_version(&self) -> Option<&str> {
        match &self.update {
            Some(update::Status::Ready(ready)) => Some(ready.version.as_str()),
            _ => None,
        }
    }

    pub(super) fn news_page(&mut self, ui: &mut egui::Ui) {
        let mut again = false;
        egui::ScrollArea::vertical().id_salt("news").auto_shrink([false, false]).show(ui, |ui| {
            page_body(ui, |ui| {
                page_header(ui, "What's new", "Changes in each version of Podrace.", [Face::ObiWan, Face::Anakin]);
                self.banners(ui);
                match &self.news.found {
                    Some(Ok(releases)) => {
                        let ready = self.ready_version();
                        panel(ui, |ui| {
                            for (i, release) in releases.iter().enumerate() {
                                section(ui, |ui| release_notes(ui, release, i == 0, ready, &self.news.since));
                            }
                        });
                        if ui.link("Older versions on GitHub").on_hover_text(RELEASES_URL).clicked() {
                            open_url(RELEASES_URL);
                        }
                    }
                    Some(Err(why)) if !self.news.loading => {
                        card(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label("Couldn't get the list from GitHub.").on_hover_text(why);
                            ui.horizontal(|ui| {
                                again = ui.button("Try again").clicked();
                                if ui.link("Open it on GitHub").on_hover_text(RELEASES_URL).clicked() {
                                    open_url(RELEASES_URL);
                                }
                            });
                        });
                    }
                    _ => loading(ui),
                }
            });
        });
        if again {
            self.load_news();
        }
    }
}

/// The heading of the news on Play, with as much of `text` as fits before a link to the page at the right;
/// true when that's clicked.
fn news_heading(ui: &mut egui::Ui, title: &str, text: &str, link: &str) -> bool {
    ui.horizontal(|ui| {
        heading(ui, title);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let clicked = ui.link(link).clicked();
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add(egui::Label::new(RichText::new(text).color(WEAK)).truncate());
            });
            clicked
        })
        .inner
    })
    .inner
}

/// What a release is about, without its line breaks and links.
fn in_a_line(notes: &Notes) -> String {
    match notes {
        Notes::Changes(changes) => changes.iter().map(change_text).collect::<Vec<_>>().join("  ·  "),
        Notes::Written(blocks) => {
            let text = blocks.iter().find_map(|b| if let Block::Text(text) = b { Some(text) } else { None });
            let spans = text.into_iter().flatten().map(|span| match span {
                Span::Plain(text) | Span::Strong(text) | Span::Link(text, _) => text.as_str(),
            });
            spans.collect()
        }
    }
}

fn loading(ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        ui.spinner();
        ui.label(RichText::new("Loading…").color(WEAK));
    });
}

/// `unfolded`: with all of what changed.
fn release_notes(ui: &mut egui::Ui, release: &Release, unfolded: bool, ready: Option<&str>, since: &str) {
    let version = update::parse_version(&release.version);
    let current = update::parse_version(VERSION);
    let state = if version == current {
        Some(("This version", GOOD))
    } else if version > current {
        let closing = ready == Some(release.version.as_str());
        Some((if closing { "Installs when you close Podrace" } else { "Not installed yet" }, WEAK))
    } else if version > update::parse_version(since) {
        Some(("New to you", ACCENT))
    } else {
        None
    };
    let kind = if release.beta { "Beta  ·  " } else { "" };
    let date = RichText::new(format!("{kind}{}", release.date)).small().color(WEAK);
    let older = version < current;
    if ui.available_width() < BESIDE {
        ui.horizontal(|ui| {
            heading(ui, &release.version);
            if let Some((text, color)) = state {
                status_text(ui, text, color);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.label(date));
        });
        changes_in(ui, release, unfolded, older);
        return;
    }
    ui.horizontal_top(|ui| {
        ui.vertical(|ui| {
            ui.set_width(VERSION_WIDTH);
            ui.spacing_mut().item_spacing.y = 4.0;
            heading(ui, &release.version);
            if let Some((text, color)) = state {
                ui.add(egui::Label::new(RichText::new(text).color(color)).wrap());
            }
        });
        ui.vertical(|ui| {
            ui.set_width((ui.available_width() - DATE_WIDTH).min(NOTES_WIDTH));
            changes_in(ui, release, unfolded, older);
        });
        ui.with_layout(Layout::right_to_left(Align::Min), |ui| ui.label(date));
    });
}

/// What changed in a release. `older`: than this version.
fn changes_in(ui: &mut egui::Ui, release: &Release, unfolded: bool, older: bool) {
    match &release.notes {
        Notes::Changes(changes) => {
            ui.spacing_mut().item_spacing.y = 6.0;
            changes.iter().for_each(|change| change_line(ui, change));
        }
        Notes::Written(blocks) => {
            // What it's about, then the rest.
            // A bold line of its own is a heading of the rest.
            let about = |(i, b): &(usize, &Block)| matches!(b, Block::Text(t) if *i == 0 || !matches!(t[..], [Span::Strong(_)]));
            let lead = blocks.iter().enumerate().take_while(about).count();
            let (mut lead, mut rest) = (blocks[..lead].to_vec(), blocks[lead..].to_vec());
            if let (true, [Block::Text(text), ..]) = (older, &mut lead[..]) {
                // After its first sentence it says what updating to it takes, which is no longer so.
                if let [Span::Strong(_), Span::Plain(after), ..] = &mut text[..] {
                    *after = after.trim_start().into();
                    let first = text.drain(..1).collect();
                    rest.splice(..0, std::mem::replace(&mut lead, vec![Block::Text(first)]));
                }
            }
            lead.iter().for_each(|b| block(ui, b));
            if !rest.is_empty() {
                egui::CollapsingHeader::new(format!("Everything in {}", release.version))
                    .default_open(unfolded)
                    .show_unindented(ui, |ui| rest.iter().for_each(|b| block(ui, b)));
            }
        }
    }
}

/// One of a beta's changes, after what kind it is.
fn change_line(ui: &mut egui::Ui, change: &Change) {
    let (what, color) = match change.kind {
        Kind::New => ("New", ACCENT),
        Kind::Fixed => ("Fixed", GOOD),
        Kind::Faster => ("Faster", MENU_HOVER),
    };
    ui.horizontal_top(|ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::new(52.0, 20.0), Sense::hover());
        ui.painter().text(rect.left_center(), Align2::LEFT_CENTER, what, FontId::proportional(14.0), color);
        ui.add(egui::Label::new(RichText::new(change_text(change)).color(SUBTEXT)).wrap());
    });
}

fn change_text(change: &Change) -> String {
    match change.part {
        Some(part) => format!("{part}: {}", change.text),
        None => change.text.clone(),
    }
}

fn block(ui: &mut egui::Ui, block: &Block) {
    match block {
        Block::Heading(text) => {
            ui.add_space(6.0);
            ui.label(RichText::new(text).font(display(17.0)).color(TEXT));
        }
        Block::Text(text) => spans(ui, text),
        Block::Bullet(text) => {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let (rect, _) = ui.allocate_exact_size(Vec2::new(8.0, 20.0), Sense::hover());
                ui.painter().circle_filled(rect.center(), 2.0, WEAK);
                spans(ui, text);
            });
        }
    }
}

/// One paragraph, laid out whole so its lines are evenly spaced. A click on it finds the link under it.
fn spans(ui: &mut egui::Ui, spans: &[Span]) {
    let font = egui::TextStyle::Body.resolve(ui.style());
    let mut job = egui::text::LayoutJob::default();
    let mut links = Vec::new();
    for span in spans {
        let (text, color) = match span {
            Span::Plain(text) => (text, WEAK),
            Span::Strong(text) => (text, TEXT),
            Span::Link(text, _) => (text, PINK),
        };
        // The font has no arrow.
        let text = text.replace('→', "›");
        let start = job.text.chars().count();
        job.append(&text, 0.0, egui::TextFormat::simple(font.clone(), color));
        if let Span::Link(_, url) = span {
            links.push((start..job.text.chars().count(), url));
        }
    }
    let label = egui::Label::new(job).wrap();
    if links.is_empty() {
        ui.add(label);
        return;
    }
    let (at, galley, response) = label.sense(Sense::click()).layout_in_ui(ui);
    ui.painter().galley(at, galley.clone(), WEAK);
    let Some(pointer) = response.hover_pos() else { return };
    let index = galley.cursor_from_pos(pointer - at).index;
    if let Some((_, url)) = links.iter().find(|(range, _)| range.contains(&index.into())) {
        let response = response.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(*url);
        if response.clicked() {
            open_url(url);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::tests::rendered_text;

    #[test]
    fn opening_the_notes_marks_this_version_read() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = previews::app(dir.path(), true);
        assert!(!app.news_unread(), "a new install has nothing to catch up on");
        app.settings.news_read = "0.0.1".into();
        assert!(app.news_unread());
        app.news.read_at = Some(std::time::Instant::now());
        app.open_news();
        assert!(!app.news_unread() && app.page == Page::News);
        assert_eq!(app.news.since, "0.0.1");
    }

    #[test]
    fn notes_that_cannot_load_offer_another_try() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = previews::app(dir.path(), true);
        app.news.found = Some(Err("offline".into()));
        let texts = rendered_text(680.0, 600.0, |ui| app.news_page(ui));
        for label in ["Try again", "Open it on GitHub"] {
            assert!(texts.iter().any(|(t, _)| t == label), "missing {label}");
        }
    }

    #[test]
    fn play_shows_the_news_at_every_width() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = previews::app(dir.path(), true);
        app.settings.emulator = std::env::current_exe().ok();
        let shown = |app: &mut App, width: f32| {
            let texts = rendered_text(width, 1200.0, |ui| app.play_page(ui));
            texts.iter().any(|(t, _)| t.starts_with("What's new"))
        };
        for width in [608.0, 1480.0] {
            app.news.found = Some(Err("offline".into()));
            assert!(!shown(&mut app, width), "nothing to say at {width}");
            app.news.found = Some(Ok(crate::news::releases(&crate::news::tests::sample(), VERSION, true)));
            assert!(shown(&mut app, width), "missing at {width}");
        }
        assert!(app.news.tried_at.is_none(), "drawing it asks GitHub for nothing");
    }

    /// Two columns filled by turns read as 1.1.11, 1.1.9, 1.1.7 from the top.
    #[test]
    fn the_box_on_play_reads_from_the_newest_version_down() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = previews::app(dir.path(), true);
        let sample = crate::news::tests::sample();
        app.news.found = Some(Ok(crate::news::releases(&sample, "0.9.10", true)));
        let texts = rendered_text(1480.0, 1200.0, |ui| app.news_card(ui, 1100.0));
        let at = |text: &str| texts.iter().find(|(t, _)| t == text).unwrap_or_else(|| panic!("missing {text}")).1;
        let places: Vec<Rect> = ["0.9.10", "0.9.9", "0.9.0", "0.8.1"].map(at).into();
        assert!(places.windows(2).all(|two| two[0].left() == two[1].left() && two[0].bottom() < two[1].top()));
        assert!(at("Retry update checks").left() > places[1].right(), "its changes are beside it");
    }

    #[test]
    fn an_older_release_folds_away_what_updating_to_it_took() {
        let release = |version: &str| Release {
            version: version.into(),
            beta: false,
            date: String::new(),
            page: String::new(),
            notes: Notes::Written(vec![
                Block::Text(vec![Span::Strong("It's faster.".into()), Span::Plain(" Both players need it.".into())]),
                Block::Bullet(vec![Span::Plain("Much faster.".into())]),
            ]),
        };
        let shown = |version: &str| -> Vec<String> {
            let release = release(version);
            rendered_text(1480.0, 600.0, |ui| release_notes(ui, &release, false, None, VERSION)).into_iter().map(|t| t.0).collect()
        };
        assert!(shown(VERSION).contains(&"It's faster. Both players need it.".to_owned()));
        let older = shown("0.0.1");
        assert!(older.contains(&"It's faster.".to_owned()) && !older.iter().any(|t| t.contains("Both players")));
        assert!(older.contains(&"Everything in 0.0.1".to_owned()));
    }
}
