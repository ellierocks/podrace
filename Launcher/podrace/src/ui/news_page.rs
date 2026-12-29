//! What's new: each release's changes, opened from the version in the sidebar.

use super::*;
use crate::news::{Block, Kind, Notes, Release, Span};

/// The releases as last read from GitHub.
#[derive(Default)]
pub(crate) struct News {
    pub(crate) found: Option<Result<Vec<Release>, String>>,
    pub(crate) loading: bool,
    pub(crate) read_at: Option<std::time::Instant>,
    /// The version whose notes were already read when the page opened.
    pub(crate) since: String,
}

const RELEASES_URL: &str = "https://github.com/ellierocks/podrace/releases";
const STALE: std::time::Duration = std::time::Duration::from_secs(5 * 60);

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

    pub(super) fn news_page(&mut self, ui: &mut egui::Ui) {
        let mut again = false;
        egui::ScrollArea::vertical().id_salt("news").auto_shrink([false, false]).show(ui, |ui| {
            page_body(ui, |ui| {
                page_header(ui, "What's new", "Changes in each version of Podrace.", [Face::ObiWan, Face::Anakin]);
                self.banners(ui);
                match &self.news.found {
                    Some(Ok(releases)) => {
                        let ready = match &self.update {
                            Some(update::Status::Ready(ready)) => Some(ready.version.as_str()),
                            _ => None,
                        };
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
                    _ => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(RichText::new("Loading…").color(WEAK));
                        });
                    }
                }
            });
        });
        if again {
            self.load_news();
        }
    }
}

fn release_notes(ui: &mut egui::Ui, release: &Release, newest: bool, ready: Option<&str>, since: &str) {
    let version = update::parse_version(&release.version);
    let current = update::parse_version(VERSION);
    ui.horizontal(|ui| {
        heading(ui, &release.version);
        if version == current {
            status_text(ui, "This version", GOOD);
        } else if version > current {
            let text = if ready == Some(release.version.as_str()) { "Installs when you close Podrace" } else { "Not installed yet" };
            status_text(ui, text, WEAK);
        } else if version > update::parse_version(since) {
            status_text(ui, "New to you", ACCENT);
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let kind = if release.beta { "Beta  ·  " } else { "" };
            ui.label(RichText::new(format!("{kind}{}", release.date)).small().color(WEAK));
        });
    });
    match &release.notes {
        Notes::Changes(changes) => {
            ui.spacing_mut().item_spacing.y = 6.0;
            for change in changes {
                let (what, color) = match change.kind {
                    Kind::New => ("New", ACCENT),
                    Kind::Fixed => ("Fixed", GOOD),
                    Kind::Faster => ("Faster", MENU_HOVER),
                };
                ui.horizontal_top(|ui| {
                    let (rect, _) = ui.allocate_exact_size(Vec2::new(52.0, 20.0), Sense::hover());
                    ui.painter().text(
                        rect.left_center(), Align2::LEFT_CENTER, what, FontId::proportional(14.0), color,
                    );
                    let text = match change.part {
                        Some(part) => format!("{part}: {}", change.text),
                        None => change.text.clone(),
                    };
                    ui.add(egui::Label::new(RichText::new(text).color(SUBTEXT)).wrap());
                });
            }
        }
        Notes::Written(blocks) => {
            // What it's about, then the rest folded away unless it's the latest.
            let lead = blocks.iter().take_while(|b| matches!(b, Block::Text(_))).count();
            blocks[..lead].iter().for_each(|b| block(ui, b));
            if lead < blocks.len() {
                egui::CollapsingHeader::new(format!("Everything in {}", release.version))
                    .default_open(newest)
                    .show_unindented(ui, |ui| blocks[lead..].iter().for_each(|b| block(ui, b)));
            }
        }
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
}
