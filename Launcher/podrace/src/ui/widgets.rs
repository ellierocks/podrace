//! Pieces the pages share.

use super::*;

/// Text in the game's menu font, `height` points tall.
pub(super) fn game_text(
    ui: &mut egui::Ui,
    text: &str,
    height: f32,
    spacing: f32,
    color: Color32,
) -> egui::Response {
    let galley = art::menu_layout(ui.painter(), text, height, spacing);
    let (rect, response) = ui.allocate_exact_size(galley.size(), Sense::hover());
    art::paint_menu(ui.painter(), rect.min, galley, color);
    response
}

/// The widest a page gets. More than that is sky, the same on both sides.
const PAGE_WIDTH: f32 = 1280.0;

/// A page's content column: margins, no wider than reads well, and in the middle of what is left.
pub(super) fn page_body(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .inner_margin(Margin {
            left: 40,
            right: 40,
            top: backdrop::PAGE_TOP as i8,
            bottom: PAGE_BOTTOM as i8,
        })
        .show(ui, |ui| {
            let mut column = ui.available_rect_before_wrap();
            let width = column.width().min(PAGE_WIDTH);
            column.min.x += ((column.width() - width) / 2.0).floor();
            column.set_width(width);
            ui.scope_builder(egui::UiBuilder::new().max_rect(column), |ui| {
                ui.spacing_mut().item_spacing.y = PANEL_GAP;
                add(ui);
                follow_focus(ui);
            });
        });
}

/// Scrolls to what Tab has just moved to, which egui leaves to the page.
fn follow_focus(ui: &egui::Ui) {
    let last = ui.scope_id().with("last focus");
    let focused = ui.memory(|m| m.focused());
    if ui.data(|d| d.get_temp::<Option<egui::Id>>(last)).flatten() == focused {
        return;
    }
    ui.data_mut(|d| d.insert_temp(last, focused));
    if let Some(response) = focused.and_then(|id| ui.ctx().read_response(id)) {
        if response.layer_id == ui.layer_id() && ui.min_rect().intersects(response.rect) {
            ui.scroll_to_rect(response.rect.expand(8.0), None);
        }
    }
}

/// Whether a page is wide enough for a column at its side.
pub(super) fn has_side(ui: &egui::Ui) -> bool {
    ui.available_width() >= 1000.0
}

/// A page's main column over two thirds of it, and one at its side over the rest.
pub(super) fn side_column(
    ui: &mut egui::Ui,
    app: &mut App,
    main: impl FnOnce(&mut App, &mut egui::Ui),
    side: impl FnOnce(&mut App, &mut egui::Ui),
) {
    let total = ui.available_width();
    let width = ((total - 2.0 * PANEL_GAP) / 3.0).floor();
    ui.horizontal_top(|ui| {
        let inside = std::mem::replace(&mut ui.spacing_mut().item_spacing.x, PANEL_GAP);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.x = inside;
            ui.set_width(total - width - PANEL_GAP);
            main(app, ui);
        });
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.x = inside;
            ui.set_width(width);
            side(app, ui);
        });
    });
}

/// Two panels side by side, as far apart as stacked ones.
pub(super) fn panel_columns(ui: &mut egui::Ui, add: impl FnOnce(&mut [egui::Ui])) {
    ui.scope(|ui| {
        let inside = ui.spacing().item_spacing.x;
        ui.spacing_mut().item_spacing.x = PANEL_GAP;
        ui.columns(2, |cols| {
            for col in cols.iter_mut() {
                col.spacing_mut().item_spacing.x = inside;
            }
            add(cols);
        });
    });
}

/// A page's title in the game's font, and what the page is for.
pub(super) fn page_header(ui: &mut egui::Ui, title: &str, subtitle: &str, players: [Face; 2]) {
    backdrop::faces_band(ui, title, subtitle, players);
}

pub(super) fn card<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::new()
        .fill(SURFACE)
        .corner_radius(ROUND_PANEL)
        .inner_margin(PANEL_PAD)
        // Left-aligned, not the justified layout of ui.columns, which spreads wrapped text out.
        .show(ui, |ui| {
            ui.with_layout(Layout::top_down(Align::Min), add).inner
        })
        .inner
}

/// One panel of `section`s, each ruled off from the one above.
pub(super) fn panel(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new().fill(SURFACE).corner_radius(ROUND_PANEL).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 0.0;
        add(ui);
    });
}

pub(super) fn section<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let first = ui.min_rect().height() < 1.0;
    let shown = egui::Frame::new().inner_margin(PANEL_PAD).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 12.0;
        ui.with_layout(Layout::top_down(Align::Min), add).inner
    });
    if !first {
        let rect = shown.response.rect;
        ui.painter().hline(rect.x_range(), rect.top(), Stroke::new(1.0, EDGE));
    }
    shown.inner
}

/// A card's heading.
pub(super) fn heading(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).font(display(21.0)).color(TEXT));
}

pub(super) fn row(ui: &mut egui::Ui, label: &str, add: impl FnOnce(&mut egui::Ui)) {
    ui.label(RichText::new(label).color(WEAK));
    ui.horizontal(add);
    ui.end_row();
}

/// A multi-line settings grid row: top-aligned so a wrapped note below a toggle stays inside its
/// row instead of shifting downward from egui::Grid's default vertical centering.
pub(super) fn row_top(ui: &mut egui::Ui, label: &str, add: impl FnOnce(&mut egui::Ui)) {
    ui.with_layout(Layout::top_down(Align::Min), |ui| {
        ui.add_space(2.0);
        ui.label(RichText::new(label).color(WEAK));
    });
    ui.with_layout(Layout::top_down(Align::Min), add);
    ui.end_row();
}

/// A row in a card's list: a hairline above, the label, then the value, wrapping if it must.
pub(super) fn list_row(ui: &mut egui::Ui, label: &str, add: impl FnOnce(&mut egui::Ui)) {
    ui.add(egui::Separator::default().spacing(10.0));
    ui.horizontal_top(|ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::new(130.0, 32.0), Sense::hover());
        ui.painter().text(
            rect.left_center() + Vec2::new(0.0, -1.0),
            Align2::LEFT_CENTER,
            label,
            FontId::proportional(15.0),
            WEAK,
        );
        ui.horizontal_wrapped(add);
    });
}

/// A drop-down list that looks like the menus.
pub(super) fn drop_down(id: impl egui::AsIdSalt) -> egui::ComboBox<'static> {
    egui::ComboBox::from_id_salt(id).popup_style(egui::style::StyleModifier::new(menu_style))
}

/// A button that opens a menu under it, level with its right edge. The menu stays for what is switched or
/// scrolled in it: `menu_item` closes it.
pub(super) fn menu_button<R>(
    ui: &mut egui::Ui,
    button: egui::Button<'_>,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> (egui::Response, Option<R>) {
    let button = ui.add(button);
    let menu = egui::Popup::menu(&button)
        .align(egui::RectAlign::BOTTOM_END)
        .gap(4.0)
        .style(menu_style)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
    let shown = menu.show(|ui| {
        ui.set_min_width(170.0);
        add(ui)
    });
    (button, shown.map(|shown| shown.inner))
}

/// One thing to do in a menu. True once it's picked, which closes the menu. `off`: why it can't be picked now,
/// said where the hint would be.
pub(super) fn menu_item(ui: &mut egui::Ui, text: impl Into<RichText>, hint: &str, off: Option<&str>) -> bool {
    let item = ui.add_enabled(off.is_none(), egui::Button::new(text.into()));
    menu_hint(&item, off.unwrap_or(hint));
    if item.clicked() {
        ui.close();
    }
    item.clicked()
}

/// Says more about a part of a menu, beside the menu so that it covers none of the rest.
fn menu_hint(part: &egui::Response, hint: &str) {
    if hint.is_empty() {
        return;
    }
    let mut tip = if part.enabled() { egui::Tooltip::for_enabled(part) } else { egui::Tooltip::for_disabled(part) };
    tip.popup = tip.popup.align(egui::RectAlign::RIGHT_START).align_alternatives(&[
        egui::RectAlign::LEFT_START,
        egui::RectAlign::RIGHT_END,
        egui::RectAlign::LEFT_END,
        egui::RectAlign::BOTTOM_START,
    ]);
    tip.gap(f32::from(MENU_PAD) + 6.0).width(300.0).show(|ui| ui.label(hint));
}

/// A switch in a menu. All of its row flips it.
pub(super) fn menu_switch(ui: &mut egui::Ui, text: &str, on: &mut bool, hint: &str) -> egui::Response {
    let was = *on;
    let check = egui::Atom::paint(Vec2::splat(ui.spacing().icon_width), move |ui, at| {
        let (fill, edge) = if was { (BOOTH, BOOTH) } else { (WELL, EDGE_CTRL) };
        let p = ui.painter();
        p.rect(at.rect, ROUND_CHECK, fill, Stroke::new(1.0, edge), egui::StrokeKind::Inside);
        if was {
            let mark = at.rect.shrink(4.0);
            let points = vec![mark.left_center(), mark.center_bottom(), mark.right_top()];
            p.add(egui::Shape::line(points, Stroke::new(2.2, INK)));
        }
    });
    let mut row = ui.add(egui::Button::new((check, text)));
    if row.clicked() {
        *on = !was;
        row.mark_changed();
    }
    row.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, ui.is_enabled(), *on, text));
    menu_hint(&row, hint);
    row
}

pub(super) fn combo<T: PartialEq + Clone>(
    ui: &mut egui::Ui,
    id: &str,
    value: &mut T,
    options: Vec<(T, String)>,
) -> egui::Response {
    let shown = options
        .iter()
        .find(|(v, _)| v == value)
        .map(|(_, name)| name.clone())
        .unwrap_or_else(|| "Custom".into());
    drop_down(id)
        .selected_text(shown)
        .width(240.0)
        .show_ui(ui, |ui| {
            for (v, name) in options {
                ui.selectable_value(value, v, name);
            }
        })
        .response
}

pub(super) fn field(ui: &mut egui::Ui, text: &str) {
    ui.add_space(2.0);
    ui.label(RichText::new(text).small().color(WEAK));
    ui.add_space(-6.0);
}

pub(super) fn big_button(text: &str, primary: bool) -> egui::Button<'static> {
    let button = egui::Button::new(RichText::new(text).font(display(20.0)).color(if primary {
        INK
    } else {
        TEXT
    }))
    .min_size(Vec2::new(0.0, 42.0));
    if primary {
        button.fill(BOOTH).stroke(Stroke::NONE)
    } else {
        button
    }
}

/// A big button as wide as what it's in. True when clicked.
pub(super) fn wide_button(ui: &mut egui::Ui, text: &str, primary: bool, enabled: bool) -> bool {
    let size = [ui.available_width(), 46.0];
    ui.add_enabled_ui(enabled, |ui| ui.add_sized(size, big_button(text, primary && enabled))).inner.clicked()
}

/// A field for a code with the button that uses it. True when it's used, with the button or Enter.
pub(super) fn code_row(ui: &mut egui::Ui, code: &mut String, hint: &str, button: &str, enabled: bool) -> bool {
    const BUTTON: Vec2 = Vec2::new(80.0, 44.0);
    let row = Vec2::new(ui.available_width(), BUTTON.y);
    ui.allocate_ui_with_layout(row, Layout::left_to_right(Align::Center), |ui| {
        let edit = ui.add(
            egui::TextEdit::singleline(code)
                .hint_text(hint)
                .char_limit(9)
                .font(display(22.0))
                .align(Align2::CENTER_CENTER)
                // As tall as the button.
                .margin(Margin::symmetric(8, 11))
                .desired_width(row.x - BUTTON.x - ui.spacing().item_spacing.x),
        );
        if edit.changed() {
            code.make_ascii_uppercase();
        }
        let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        let clicked = ui.add_enabled(enabled, big_button(button, false).min_size(BUTTON)).clicked();
        enabled && (clicked || enter)
    })
    .inner
}

/// A line or two of fine print.
pub(super) fn small(ui: &mut egui::Ui, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).small().color(WEAK)).wrap());
}

/// A short status in its own colour.
pub(super) fn status_text(ui: &mut egui::Ui, text: &str, color: Color32) {
    ui.add(
        egui::Label::new(RichText::new(text).color(color))
            .wrap_mode(egui::TextWrapMode::Extend),
    );
}

/// A message across the page; true when dismissed.
pub(super) fn banner(ui: &mut egui::Ui, text: &str, color: Color32) -> bool {
    let mut closed = false;
    banner_frame(color).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                closed = ui
                    .add(egui::Button::new(RichText::new("×").size(20.0).color(color)).frame(false))
                    .clicked();
                ui.with_layout(
                    Layout::left_to_right(Align::Min).with_main_wrap(true),
                    |ui| {
                        ui.label(RichText::new(text).color(TEXT));
                    },
                );
            });
        });
    });
    closed
}

pub(super) fn banner_fixed(ui: &mut egui::Ui, text: &str, color: Color32) {
    banner_frame(color).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(text).color(if color == WEAK { SUBTEXT } else { TEXT }));
    });
}

/// Blocker and non-blocking warning banners for Linux PC setup checks. Returns true if the player
/// clicked "Check again".
pub(super) fn linux_setup_banners(ui: &mut egui::Ui, report: &pc_linux::SetupReport) -> bool {
    let mut recheck = false;
    if let Some(doing) = &report.getting_wine {
        banner_frame(ACCENT).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spinner();
                ui.add(egui::Label::new(RichText::new(doing).color(TEXT)).wrap());
            });
        });
        return false;
    }
    if let Some(blocker) = &report.blocker {
        banner_frame(BAD).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(egui::Label::new(RichText::new(blocker).color(TEXT)).wrap());
            ui.add_space(4.0);
            if ui.button("Check again").clicked() {
                recheck = true;
            }
        });
    }
    if !report.warnings.is_empty() {
        banner_frame(ACCENT).show(ui, |ui| {
            ui.set_width(ui.available_width());
            for (i, warning) in report.warnings.iter().enumerate() {
                if i > 0 {
                    ui.add_space(4.0);
                }
                ui.add(egui::Label::new(RichText::new(warning).color(TEXT)).wrap());
            }
            ui.add_space(4.0);
            if ui.button("Check again").clicked() {
                recheck = true;
            }
        });
    }
    recheck
}

/// A panel's fill when it's about something `color` stands for: only a hint of it, and `tint_edge` says
/// the rest.
pub(super) fn tint(color: Color32) -> Color32 {
    if color == WEAK || color == TEXT { SURFACE } else { SURFACE.lerp_to_gamma(color, 0.07) }
}

pub(super) fn tint_edge(color: Color32) -> Stroke {
    if color == WEAK || color == TEXT {
        Stroke::NONE
    } else {
        Stroke::new(1.5, SURFACE.lerp_to_gamma(color, 0.6))
    }
}

/// A banner: a panel tinted with `color`.
pub(super) fn banner_frame(color: Color32) -> egui::Frame {
    egui::Frame::new()
        .fill(tint(color))
        .stroke(tint_edge(color))
        .corner_radius(ROUND)
        .inner_margin(Margin::symmetric(14, 10))
}

/// Draws a crisp pink focus ring around custom interactive widgets when keyboard-focused.
pub(super) fn paint_focus_ring(ui: &egui::Ui, rect: Rect, radius: impl Into<CornerRadius>) {
    ui.painter().rect_stroke(
        rect.expand(1.0),
        radius,
        Stroke::new(2.0, PINK),
        egui::StrokeKind::Outside,
    );
}

/// A sidebar entry, as in the game's pause menu: centred blue lettering, and cyan for the open page.
/// Picking one flashes it as the game does, but only for a moment. `badge` goes under it.
pub(super) fn nav_item(
    ui: &mut egui::Ui,
    label: &str,
    selected: bool,
    badge: Option<&str>,
) -> egui::Response {
    const ROW: f32 = 36.0;
    const BADGE: f32 = 15.0;
    let height = ROW + if badge.is_some() { BADGE } else { 0.0 };
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Button, true, selected, label)
    });
    let now = ui.input(|i| i.time);
    if response.clicked() {
        ui.data_mut(|d| d.insert_temp(response.id, now));
    }
    let color = if selected {
        let picked = ui.data(|d| d.get_temp::<f64>(response.id));
        let (color, again) = menu_flash(picked.map_or(f64::MAX, |at| now - at));
        if let Some(wait) = again {
            ui.ctx().request_repaint_after(wait);
        }
        color
    } else if response.hovered() {
        MENU_HOVER
    } else {
        MENU_ITEM
    };
    let p = ui.painter();
    let galley = art::menu_layout(p, label, 30.0, 0.0);
    let center = Pos2::new(rect.center().x, rect.top() + ROW / 2.0);
    art::paint_menu(p, center - galley.size() / 2.0, galley, color);
    if let Some(badge) = badge {
        p.text(
            Pos2::new(rect.center().x, rect.top() + ROW + BADGE / 2.0 - 3.0),
            Align2::CENTER_CENTER,
            badge,
            FontId::proportional(13.0),
            ACCENT,
        );
    }
    if response.has_focus() {
        paint_focus_ring(ui, rect, ROUND);
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// The open page's colour `since` seconds after it was picked, and how long until the next one. The
/// game swaps the two every 6 frames for as long as its menu is up; a launcher stops after 3 flashes.
fn menu_flash(since: f64) -> (Color32, Option<std::time::Duration>) {
    const SWAP: f64 = 0.1;
    const SWAPS: f64 = 6.0;
    let step = (since / SWAP).max(0.0);
    if step >= SWAPS {
        return (MENU_CHOSEN, None);
    }
    let color = if step as u32 % 2 == 0 { MENU_FLASH } else { MENU_CHOSEN };
    let left = (step.floor() + 1.0 - step) * SWAP;
    (color, Some(std::time::Duration::from_secs_f64(left)))
}

/// A sidebar link to a page on the web.
pub(super) fn sidebar_link(ui: &mut egui::Ui, label: &str) -> egui::Response {
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 26.0), Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Link, true, label));
    let color = if response.hovered() { TEXT } else { SUBTEXT };
    let p = ui.painter();
    let text = p.text(
        rect.center() - Vec2::new(7.0, 0.0),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(14.0),
        color,
    );
    paint_external_arrow(p, Pos2::new(text.right() + 10.0, rect.center().y), color);
    if response.has_focus() {
        paint_focus_ring(ui, rect, ROUND);
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn paint_external_arrow(p: &egui::Painter, center: Pos2, color: Color32) {
    let s = Stroke::new(1.3, color);
    let tr = Pos2::new(center.x + 3.0, center.y - 3.0);
    let bl = Pos2::new(center.x - 3.0, center.y + 3.0);
    p.line_segment([bl, tr], s);
    p.line_segment([Pos2::new(tr.x - 4.5, tr.y), tr], s);
    p.line_segment([Pos2::new(tr.x, tr.y + 4.5), tr], s);
}

/// How the chosen part of any segmented control looks.
pub(super) fn segment_fill(enabled: bool) -> Color32 {
    if enabled { HOVER } else { SURFACE }
}

/// A segmented two-way switch for the sidebar (GameCube / PC). Returns true when switched.
pub(super) fn segmented_switch(
    ui: &mut egui::Ui,
    id_salt: &str,
    right_selected: &mut bool,
    left_label: &str,
    right_label: &str,
    enabled: bool,
    disabled_hover: &str,
) -> bool {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 34.0), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, ROUND, SURFACE);

    let pad = 3.0;
    let gap = 2.0;
    let seg_w = ((rect.width() - pad * 2.0 - gap) * 0.5).max(32.0);
    let seg_h = rect.height() - pad * 2.0;
    let mut changed = false;

    for (idx, (is_right, label)) in [(false, left_label), (true, right_label)]
        .into_iter()
        .enumerate()
    {
        let x = rect.left() + pad + (idx as f32) * (seg_w + gap);
        let seg_rect = Rect::from_min_size(Pos2::new(x, rect.top() + pad), Vec2::new(seg_w, seg_h));
        let sense = if enabled { Sense::click() } else { Sense::hover() };
        let resp = ui.interact(seg_rect, ui.scope_id().with((id_salt, idx)), sense);
        let selected = *right_selected == is_right;
        let hovered = enabled && resp.hovered();

        if selected {
            p.rect_filled(seg_rect, ROUND_SEGMENT, segment_fill(enabled));
        } else if hovered {
            p.rect_filled(seg_rect, ROUND_SEGMENT, RAISED);
        }

        let label_color = if selected {
            if enabled { TEXT } else { WEAK }
        } else if enabled {
            if hovered { TEXT } else { WEAK }
        } else {
            FAINT
        };
        p.text(
            seg_rect.center(),
            Align2::CENTER_CENTER,
            label,
            FontId::proportional(14.0),
            label_color,
        );
        if enabled && resp.has_focus() {
            paint_focus_ring(ui, seg_rect, ROUND_SEGMENT);
        }
        let resp = if enabled {
            resp.on_hover_cursor(egui::CursorIcon::PointingHand)
        } else {
            resp.on_hover_text(disabled_hover)
        };
        if enabled && resp.clicked() && !selected {
            *right_selected = is_right;
            changed = true;
        }
    }
    changed
}

pub(super) fn dot(ui: &mut egui::Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(12.0), Sense::hover());
    ui.painter().circle_filled(rect.center(), 4.0, color);
}

/// A checkbox that fills with red when it's on.
pub(super) fn checkbox(ui: &mut egui::Ui, on: &mut bool, text: &str) -> egui::Response {
    ui.scope(|ui| {
        let w = &mut ui.visuals_mut().widgets;
        for state in [&mut w.noninteractive, &mut w.inactive, &mut w.hovered, &mut w.active] {
            state.corner_radius = CornerRadius::same(ROUND_CHECK);
            if *on {
                state.bg_fill = BOOTH;
                state.fg_stroke = Stroke::new(2.2, INK);
            }
        }
        if text.is_empty() {
            ui.add(egui::Checkbox::without_text(on))
        } else {
            ui.checkbox(on, RichText::new(text).color(TEXT))
        }
    })
    .inner
}

/// This version at the bottom of the sidebar, which opens its notes. `unread`: after an update.
pub(super) fn version_line(ui: &mut egui::Ui, unread: bool, open: bool) -> egui::Response {
    let version = format!("Podrace {VERSION}");
    let (rect, response) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 20.0), Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{version}, what's new")));
    let color = if open || response.hovered() { TEXT } else { WEAK };
    let p = ui.painter();
    let small = egui::TextStyle::Small.resolve(ui.style());
    let left = p.layout_no_wrap(version, small.clone(), color);
    let right = p.layout_no_wrap("What's new".into(), small, if unread { ACCENT } else { color });
    let gap = 12.0;
    let start = rect.center().x - (left.size().x + gap + right.size().x) / 2.0;
    let y = rect.center().y - left.size().y / 2.0;
    let next = start + left.size().x + gap;
    p.circle_filled(Pos2::new(next - gap / 2.0, rect.center().y), 1.3, color);
    p.galley(Pos2::new(start, y), left, color);
    p.galley(Pos2::new(next, y), right, color);
    if response.has_focus() {
        paint_focus_ring(ui, rect, ROUND);
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// The top supporters by rank, in the sidebar, the first three with the studs that the leaderboards give those
/// places. In one line if there's no room for a list, or not at all. The studs turn while `turning`.
pub(super) fn supporters(ui: &mut egui::Ui, names: &[&str], turning: bool) {
    const TITLE: &str = "Top supporters";
    const HEAD: f32 = 26.0;
    const ROW: f32 = 22.0;
    const LINE: f32 = 18.0;
    const STUD: f32 = 20.0;
    const GAP: f32 = 8.0;
    // Keeps clear of the links above.
    const ABOVE: f32 = 6.0;
    let room = ui.available_height() - ABOVE;
    let width = ui.available_width();
    let height = HEAD + ROW * names.len() as f32;
    if room < height {
        if room >= LINE {
            // Shorter than the title, so that three names fit.
            sidebar_line(ui, None, &format!("Thanks to {}", names.join(", ")), ACCENT);
        }
        return;
    }
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let spoken = format!("{TITLE}: {}", names.join(", "));
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &spoken));
    let p = ui.painter();
    p.text(Pos2::new(rect.center().x, rect.top() + HEAD / 2.0), Align2::CENTER_CENTER, TITLE, display(16.0), ACCENT);
    let font = FontId::proportional(16.0);
    let rows: Vec<_> = names
        .iter()
        .map(|name| {
            let mut job = egui::text::LayoutJob::simple_singleline(name.to_string(), font.clone(), TEXT);
            job.wrap = egui::text::TextWrapping::truncate_at_width(width - STUD - GAP);
            p.layout_job(job)
        })
        .collect();
    // The list as a whole is centred.
    let widest = rows.iter().map(|name| name.size().x).fold(0.0, f32::max);
    let left = (rect.center().x - (STUD + GAP + widest) / 2.0).floor();
    let game = crate::game_art::get(ui.ctx());
    let turned = if game.is_some() { stud_turned(ui, turning) } else { 0 };
    for (place, name) in rows.into_iter().enumerate() {
        let y = rect.top() + HEAD + ROW * (place as f32 + 0.5);
        let at = Rect::from_center_size(Pos2::new(left + STUD / 2.0, y), Vec2::splat(STUD));
        if let Some(stud) = game.as_ref().and_then(|game| game.stud(place, turned)) {
            p.image(stud, at, FULL_UV, Color32::WHITE);
        } else {
            // Where a stud would be, so that nothing moves when the art loads.
            p.text(at.center(), Align2::CENTER_CENTER, place + 1, font.clone(), ACCENT);
        }
        p.galley(Pos2::new(at.right() + GAP, y - name.size().y / 2.0), name, TEXT);
    }
}

/// Pictures a second of a stud's turn. The game keeps each up for two of its sixty ticks (lego_data/Ats/coin.ats).
const STUD_RATE: f64 = 30.0;

/// How many pictures the studs have turned from facing the front. Has the next one drawn when it's due.
fn stud_turned(ui: &egui::Ui, turning: bool) -> usize {
    let id = egui::Id::unique("studs turning");
    let now = ui.input(|i| i.time);
    let since = stud_turn(ui.data(|d| d.get_temp::<Option<f64>>(id)).flatten(), now, turning);
    ui.data_mut(|d| d.insert_temp(id, since));
    let Some(since) = since else { return 0 };
    let turned = (now - since) * STUD_RATE;
    let next = (turned.floor() + 1.0 - turned) / STUD_RATE;
    ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(next));
    turned as usize
}

/// When the turn that the studs are in began, from when the last one did. None at rest. They set off facing
/// the front, and finish their turn before they rest, as their edge alone would look odd.
fn stud_turn(since: Option<f64>, now: f64, turning: bool) -> Option<f64> {
    const TURN: f64 = crate::game_art::STUD_TURN as f64 / STUD_RATE;
    let Some(since) = since else { return turning.then_some(now) };
    let turns = ((now - since) / TURN).floor();
    (turning || turns < 1.0).then_some(since + turns * TURN)
}

/// Whether something is ready, at the bottom of the sidebar.
pub(super) fn status_line(ui: &mut egui::Ui, ok: bool, text: &str) -> egui::Response {
    sidebar_line(ui, Some(if ok { GOOD } else { ACCENT }), text, SUBTEXT)
}

/// A centred line of small print in the sidebar, after a dot if it has one.
pub(super) fn sidebar_line(
    ui: &mut egui::Ui,
    dot: Option<Color32>,
    text: &str,
    color: Color32,
) -> egui::Response {
    const DOT: f32 = 14.0;
    let before = if dot.is_some() { DOT } else { 0.0 };
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 18.0), Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, text));
    let font = egui::TextStyle::Small.resolve(ui.style());
    let mut job = egui::text::LayoutJob::simple_singleline(text.into(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width - before);
    let p = ui.painter();
    let galley = p.layout_job(job);
    let left = rect.center().x - (galley.size().x + before) / 2.0;
    if let Some(dot) = dot {
        p.circle_filled(Pos2::new(left + 4.0, rect.center().y), 4.0, dot);
    }
    let at = Pos2::new(left + before, rect.center().y - galley.size().y / 2.0);
    p.galley(at, galley, color);
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picked_page_flashes_three_times_and_rests() {
        assert_eq!(menu_flash(0.0).0, MENU_FLASH);
        assert_eq!(menu_flash(0.15).0, MENU_CHOSEN);
        assert_eq!(menu_flash(0.45).0, MENU_FLASH);
        assert!(menu_flash(0.55).1.is_some());
        // Nothing keeps drawing once it's done.
        assert_eq!(menu_flash(0.61), (MENU_CHOSEN, None));
        assert_eq!(menu_flash(f64::MAX), (MENU_CHOSEN, None));
    }

    #[test]
    fn the_studs_finish_their_turn_before_they_rest() {
        assert_eq!(stud_turn(None, 5.0, false), None);
        assert_eq!(stud_turn(None, 5.0, true), Some(5.0));
        // A turn is 64 of the game's sixty ticks a second.
        let turn = 64.0 / 60.0;
        assert_eq!(stud_turn(Some(5.0), 6.0, true), Some(5.0));
        assert!((stud_turn(Some(5.0), 5.0 + 2.5 * turn, true).unwrap() - (5.0 + 2.0 * turn)).abs() < 1e-9);
        assert_eq!(stud_turn(Some(5.0), 6.0, false), Some(5.0));
        assert_eq!(stud_turn(Some(5.0), 5.0 + 1.01 * turn, false), None);
        // However long the window went without drawing.
        assert_eq!(stud_turn(Some(5.0), 9000.0, false), None);
    }

    #[test]
    fn the_first_three_supporters_have_studs_drawn_once_a_picture() {
        let ctx = egui::Context::default();
        style(&ctx);
        // What is in front of each name, and how long until the next time this draws.
        let draw = |now: f64, turning: bool| {
            let raw = egui::RawInput {
                time: Some(now),
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(200.0, 300.0))),
                ..Default::default()
            };
            let mut out = ctx.run_ui(raw, |ui| supporters(ui, &["A", "B", "C", "D"], turning));
            out.textures_delta.clear();
            let game = crate::game_art::get(&ctx);
            let stud = |id| {
                let shows = |place| game.as_ref().is_some_and(|g| (0..32).any(|i| g.stud(place, i) == Some(id)));
                (0..3).find(|&place| shows(place))
            };
            let ranks: Vec<String> = out
                .shapes
                .iter()
                .filter_map(|clipped| match &clipped.shape {
                    egui::Shape::Mesh(mesh) => stud(mesh.texture_id).map(|place| format!("stud {place}")),
                    egui::Shape::Text(text) => Some(text.galley.text().to_string()).filter(|t| t.parse::<u8>().is_ok()),
                    _ => None,
                })
                .collect();
            (ranks, out.viewport_output[&egui::ViewportId::ROOT].repaint_delay.as_secs_f64())
        };
        // A new window draws a few times to settle.
        (0..5).for_each(|i| _ = draw(0.01 * i as f64, true));
        let (ranks, wait) = draw(0.1, true);
        assert_eq!(ranks, ["1", "2", "3", "4"]);
        assert!(wait > 1000.0, "without the art nothing turns: {wait}");

        crate::game_art::load_blank(&ctx);
        (0..5).for_each(|i| _ = draw(1.0 + 0.01 * i as f64, true));
        assert_eq!(draw(1.1, true).0, ["stud 0", "stud 1", "stud 2", "4"]);
        let mut now = 2.0;
        let mut times = 0;
        while now < 4.0 {
            now += draw(now, true).1 + 0.0005;
            times += 1;
        }
        assert!((58..=62).contains(&times), "{times} times in 2 seconds");
        // They finish their turn, and then nothing draws.
        let mut wait = 0.0;
        while wait < 1000.0 {
            now += wait + 0.0005;
            assert!(now < 5.2, "they still turn");
            wait = draw(now, false).1;
        }
    }
}
