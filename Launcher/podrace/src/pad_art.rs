// SPDX-License-Identifier: GPL-2.0-or-later
//! The controllers that the input window draws (input_window.rs).
//!
//! `Look::Podrace` is the Input display mod's: the same shapes, places and movement as in its pad.h
//! (Launcher/pc/mods/input-display), with a portrait's ring drawn here as that one is the game's.
//! The others are flat, to read well when small. `Look::GameCube` is M'Overlay's, which runners know.

use eframe::egui::{
    self, pos2, vec2, Align2, Color32, FontId, Painter, Pos2, Rect, Shape, Stroke, Vec2,
};

use std::f32::consts::TAU;

use crate::input_window::{Held, Look};

/// The buttons in the order of their bits, then the stick.
pub const PARTS: usize = 8;
const JUMP: usize = 0;
const ATTACK: usize = 1;
const SPECIAL: usize = 2;
const TAG: usize = 3;
const START: usize = 4;
const L: usize = 5;
const R: usize = 6;
pub const STICK: usize = 7;

/// How many steps of 1/60 s a part moves for after it changes.
pub const MOVES: f32 = 9.0;

/// Where to draw one player, and how.
pub struct View {
    /// The top left corner.
    pub at: Pos2,
    pub scale: f32,
    pub back: [u8; 3],
    pub shoulders: bool,
    /// What is written on the buttons.
    pub labels: bool,
    pub player: usize,
}

impl View {
    fn place(&self, x: f32, y: f32) -> Pos2 {
        self.at + vec2(x, y) * self.scale
    }
}

/// How much room one player takes.
pub fn space(look: Look, shoulders: bool) -> Vec2 {
    let (size, top) = match look {
        Look::Podrace => (vec2(162.0, 78.0), 8.0),
        Look::GameCube => (vec2(165.0, 75.0), 13.0),
        Look::Xbox | Look::PlayStation => (vec2(178.0, 74.0), 21.0),
        Look::Keyboard => (vec2(214.0, 62.0), 32.0),
    };
    size + vec2(0.0, if shoulders { top } else { 0.0 })
}

pub fn draw(ui: &egui::Ui, art: &Art, look: Look, view: &View, held: &Held, steps: &[f32; PARTS]) {
    match look {
        Look::Podrace => art.draw(ui.painter(), view, held, steps),
        Look::Keyboard => Flat::new(ui, view).keyboard(held),
        Look::GameCube => Flat::new(ui, view).gamecube(held),
        _ => Flat::new(ui, view).pad(look, held),
    }
}

// --- As in the game
// The same numbers and names as pad.h, which says what they are for.

const RING: f32 = 24.8;
const CAP: f32 = 14.0;
const HOLLOW: f32 = 8.6;
const TRAVEL: f32 = 13.0;
const LEAN: f32 = 2.2;
const A_AT: Vec2 = vec2(69.0, -1.6);
const B_AT: Vec2 = vec2(44.5, 16.4);
const START_AT: Vec2 = vec2(38.5, -10.0);
const L_AT: Vec2 = vec2(0.0, -37.0);
const R_AT: Vec2 = vec2(89.5, -37.0);
const A_SIZE: f32 = 16.8;
const B_SIZE: f32 = 8.6;
const START_SIZE: f32 = 6.8;
const BEND: f32 = 27.1;
const SLOPE: f32 = 0.27;
const THICK: f32 = 7.6;
const X_WAY: Vec2 = vec2(0.97, -0.243);
const Y_WAY: Vec2 = vec2(-0.292, -0.956);
const PILL: f32 = 6.5;
const THICKNESS: f32 = 6.2;
const RIM: f32 = 1.7;
const POP: [f32; 5] = [1.06, 1.12, 1.1, 1.08, 1.06];
const LAND: [f32; 9] = [1.0, 1.0, 1.0, 1.0, 1.01, 1.02, 1.03, 1.04, 1.05];

/// How bright a grey one gets.
const MOST: f32 = 1.27;
/// How bright what isn't held is.
const REST: f32 = 0.6;
/// This window's size of the mod's units, which makes it as large as the other looks.
const LARGER: f32 = 1.22;
/// A portrait's ring is the game's in the mods: a coloured tube with dark edges, and glass in it.
const TUBE: f32 = 1.5;
const RINGS: [Color32; 2] = [Color32::from_rgb(0x12, 0x4c, 0xff), Color32::from_rgb(0x18, 0xc8, 0x10)];
const GREEN: [f32; 3] = [0.0, 0.69, 0.48];
const RED: [f32; 3] = [1.0, 0.14, 0.03];

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// The round ones, each of its own size so that every outline is as thick.
    Round(f32),
    X,
    Y,
    Pill,
    Shine,
    Ring,
    /// By its button.
    Letter(usize),
}

const KINDS: [Kind; 16] = [
    Kind::Round(A_SIZE),
    Kind::Round(B_SIZE),
    Kind::Round(START_SIZE),
    Kind::Round(CAP),
    Kind::Round(HOLLOW),
    Kind::X,
    Kind::Y,
    Kind::Pill,
    Kind::Shine,
    Kind::Ring,
    Kind::Letter(JUMP),
    Kind::Letter(ATTACK),
    Kind::Letter(SPECIAL),
    Kind::Letter(TAG),
    Kind::Letter(L),
    Kind::Letter(R),
];

/// Pixels of a drawing for each of the mod's units.
const FINE: f32 = 8.0;

impl Kind {
    /// What it is a picture of, from the place that is 0, 0 in it.
    fn area(self) -> Rect {
        match self {
            Self::Round(radius) => Rect::from_center_size(Pos2::ZERO, Vec2::splat(2.0 * radius + 1.0)),
            Self::X => Rect::from_min_max(pos2(15.5, -21.5), pos2(35.5, 8.5)),
            Self::Y => Rect::from_min_max(pos2(-22.5, -35.5), pos2(7.5, -14.5)),
            Self::Pill => Rect::from_center_size(Pos2::ZERO, vec2(26.0, 13.0)),
            Self::Letter(_) => Rect::from_center_size(Pos2::ZERO, LETTER * 2.0 / 3.0),
            Self::Shine => Rect::from_center_size(Pos2::ZERO, Vec2::splat(2.0 * A_SIZE)),
            Self::Ring => Rect::from_center_size(Pos2::ZERO, Vec2::splat(2.0 * RING + 1.0)),
        }
    }

    fn radius(self) -> f32 {
        match self {
            Self::Round(radius) => radius,
            Self::X | Self::Y => THICK,
            Self::Pill => THICKNESS,
            Self::Shine => A_SIZE,
            Self::Ring => RING,
            Self::Letter(_) => INK,
        }
    }

    /// The way to a place from the nearest of the line that a drawing is around.
    fn way(self, p: Vec2) -> Vec2 {
        let to = match self {
            Self::Pill => return vec2(p.x - p.x.clamp(-PILL, PILL), p.y),
            Self::X => X_WAY,
            Self::Y => Y_WAY,
            _ => return p,
        };
        let across = vec2(-to.y, to.x);
        let (out, side) = (p.dot(to), p.dot(across));
        let near = if out <= 0.0 || side.abs() > out * SLOPE {
            (to + across * SLOPE.copysign(side)) * (BEND / (1.0 + SLOPE * SLOPE).sqrt())
        } else {
            p.normalized() * BEND
        };
        p - near
    }

    /// A pale crescent inside the outline at the upper left, where the light is from.
    fn crescent(self, p: Vec2) -> f32 {
        let inside = self.radius() - RIM;
        let here = self.way(p);
        let off = here.length();
        let lit = if off > 0.1 { here.dot(vec2(-0.6, -0.8)) / off } else { 0.0 };
        let edge = self.way(p - vec2(1.4, 1.8)).length() - inside;
        clamp(edge * FINE + 0.5) * clamp((inside - 0.4 - off) * FINE + 0.5) * clamp((lit - 0.5) * 4.0)
    }

    /// One place of a drawing: a shade of grey, and how solid it is.
    fn texel(self, p: Vec2) -> (f32, f32) {
        let off = self.way(p).length();
        let all = clamp((self.radius() - off) * FINE + 0.5);
        match self {
            Self::Shine => (1.0, self.crescent(p)),
            // A letter's texels are a third of a unit.
            Self::Letter(button) => letter_texel(button, p * 3.0),
            Self::Ring => {
                // The tube, between two dark lines.
                let across = off - (RING - TUBE - 0.9);
                let tube = clamp((TUBE - across.abs()) * FINE + 0.5);
                let glass = if across < 0.0 { 0.33 } else { 0.0 };
                let edge = clamp((TUBE + 0.9 - across.abs()) * FINE + 0.5);
                (0.05 + 0.95 * tube.max(1.0 - edge), all * edge.max(glass))
            }
            _ => {
                let face = clamp((self.radius() - RIM - off) * FINE + 0.5);
                let shade = if let Self::Round(_) = self { 1.0 } else { clamp((0.68 + 0.32 * self.crescent(p)) * MOST) };
                (0.067 + (shade - 0.067) * face, all)
            }
        }
    }
}

fn clamp(value: f32) -> f32 {
    value.clamp(0.0, 1.0)
}

fn dim(colour: [f32; 3], by: f32) -> Color32 {
    let [r, g, b] = colour.map(|c| (clamp(c * by) * 255.0).round() as u8);
    Color32::from_rgb(r, g, b)
}

/// The grey ones go from dark to nearly white. A colour here can't make a picture brighter, as it can in the
/// games, so X, Y, L and R have `MOST` in theirs.
fn grey(bright: f32) -> f32 {
    bright * (0.3 + 0.7 * bright)
}

pub struct Art(Vec<egui::TextureHandle>);

impl Art {
    pub fn new(ctx: &egui::Context) -> Self {
        let paint = |kind: &Kind| {
            let area = kind.area();
            let size = [(area.width() * FINE) as usize, (area.height() * FINE) as usize];
            let pixel = |i: usize| {
                let (x, y) = (i % size[0], i / size[0]);
                let (shade, alpha) = kind.texel(area.min.to_vec2() + vec2(x as f32 + 0.5, y as f32 + 0.5) / FINE);
                let shade = (clamp(shade) * 255.0).round() as u8;
                Color32::from_rgba_unmultiplied(shade, shade, shade, (clamp(alpha) * 255.0).round() as u8)
            };
            let image = egui::ColorImage::new(size, (0..size[0] * size[1]).map(pixel).collect());
            let smooth = egui::TextureOptions { mipmap_mode: Some(egui::TextureFilter::Linear), ..egui::TextureOptions::LINEAR };
            ctx.load_texture("input window", image, smooth)
        };
        Self(KINDS.iter().map(paint).collect())
    }

    fn sprite(&self, painter: &Painter, kind: Kind, at: Pos2, size: f32, colour: Color32) {
        let texture = &self.0[KINDS.iter().position(|k| *k == kind).unwrap()];
        let area = kind.area();
        let rect = Rect::from_min_size(at + area.min.to_vec2() * size, area.size() * size);
        painter.image(texture.id(), rect, Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)), colour);
    }

    /// A round one, with its shine.
    fn round(&self, painter: &Painter, at: Pos2, radius: f32, size: f32, colour: Color32, bright: f32) {
        self.sprite(painter, Kind::Round(radius), at, size, colour);
        let shine = size * (radius - RIM) / (A_SIZE - RIM);
        self.sprite(painter, Kind::Shine, at, shine, dim([1.0; 3], bright));
    }

    fn draw(&self, painter: &Painter, view: &View, held: &Held, steps: &[f32; PARTS]) {
        let one = view.scale * LARGER;
        let ring = view.at + vec2(27.0, if view.shoulders { 44.0 } else { 37.5 }) * one;
        // How large and bright a button is.
        let look = |part: usize| {
            let step = steps[part];
            if held.has(part) {
                return (POP[(step as usize).min(POP.len() - 1)] * one, 1.0);
            }
            let left = (LAND.len() as f32 - 1.0 - step).max(0.0);
            (LAND[left as usize] * one, REST + (0.8 - REST) * left / 8.0)
        };
        // On a grey one that is held it is dark, as the button is nearly white.
        let letter = |at: Pos2, high: f32, bright: f32, part: usize| {
            if view.labels {
                let dark = bright >= 1.0 && part != JUMP && part != ATTACK;
                let bright = if dark { 0.1 } else { 0.3 + 0.7 * bright };
                self.sprite(painter, Kind::Letter(part), at, high * 3.0 / (2.0 * (9.8 + INK)), dim([1.0; 3], bright));
            }
        };

        self.sprite(painter, Kind::Ring, ring, one, RINGS[view.player]);
        // The game's directions reach the edges of a square. The ring is round.
        let tilt = held.tilt();
        let tilt = tilt / tilt.length().max(1.0);
        let bright = match (tilt == Vec2::ZERO, steps[STICK]) {
            (true, step) => REST + (0.8 - REST) * (8.0 - step).max(0.0) / 8.0,
            _ => 1.0,
        };
        let cap = ring + tilt * TRAVEL * one;
        self.round(painter, cap, CAP, one, dim([0.68 * MOST; 3], grey(bright)), bright);
        self.sprite(painter, Kind::Round(HOLLOW), cap + tilt * LEAN * one, one, dim([0.52 * MOST; 3], grey(bright)));

        let round = |part: usize, at: Vec2, radius: f32, colour: Option<[f32; 3]>| {
            let (size, bright) = look(part);
            let at = ring + at * one;
            let tint = colour.map_or_else(|| dim([0.68 * MOST; 3], grey(bright)), |c| dim(c, bright));
            self.round(painter, at, radius, size, tint, bright);
            if colour.is_some() {
                letter(at, radius * size * if radius > 11.0 { 0.82 } else { 0.98 }, bright, part);
            }
        };
        round(START, START_AT, START_SIZE, None);
        round(ATTACK, B_AT, B_SIZE, Some(RED));
        for (part, kind, way) in [(SPECIAL, Kind::X, X_WAY), (TAG, Kind::Y, Y_WAY)] {
            let (size, bright) = look(part);
            let a = ring + A_AT * one;
            self.sprite(painter, kind, a + way * BEND * (one - size), size, dim([1.0; 3], grey(bright)));
            letter(a + way * BEND * one, 8.0 * size, bright, part);
        }
        round(JUMP, A_AT, A_SIZE, Some(GREEN));
        if view.shoulders {
            for (part, at) in [(L, L_AT), (R, R_AT)] {
                let (size, bright) = look(part);
                let at = ring + at * one;
                self.sprite(painter, Kind::Pill, at, size, dim([1.0; 3], grey(bright)));
                letter(at, 6.6 * size, bright, part);
            }
        }
    }
}

/// The letters, as lines in tenths of a texel from the middle, for the buttons in the order of their bits.
const LETTERS: [&[[f32; 4]]; 7] = [
    &[[-80.0, 98.0, 0.0, -98.0], [0.0, -98.0, 80.0, 98.0], [-52.0, 42.0, 52.0, 42.0]],
    &[
        [-62.0, -98.0, -62.0, 98.0],
        [-62.0, -98.0, 20.0, -98.0],
        [20.0, -98.0, 52.0, -74.0],
        [52.0, -74.0, 52.0, -32.0],
        [52.0, -32.0, 20.0, -6.0],
        [-62.0, -6.0, 26.0, -6.0],
        [26.0, -6.0, 64.0, 24.0],
        [64.0, 24.0, 64.0, 70.0],
        [64.0, 70.0, 26.0, 98.0],
        [26.0, 98.0, -62.0, 98.0],
    ],
    &[[-66.0, -98.0, 66.0, 98.0], [66.0, -98.0, -66.0, 98.0]],
    &[[-72.0, -98.0, 0.0, 6.0], [72.0, -98.0, 0.0, 6.0], [0.0, 6.0, 0.0, 98.0]],
    &[],
    &[[-44.0, -98.0, -44.0, 98.0], [-44.0, 98.0, 56.0, 98.0]],
    &[
        [-58.0, -98.0, -58.0, 98.0],
        [-58.0, -98.0, 20.0, -98.0],
        [20.0, -98.0, 56.0, -70.0],
        [56.0, -70.0, 56.0, -22.0],
        [56.0, -22.0, 20.0, 6.0],
        [20.0, 6.0, -58.0, 6.0],
        [8.0, 6.0, 66.0, 98.0],
    ],
];
const INK: f32 = 2.7;
/// Half of what a letter's picture covers, in those texels.
const LETTER: Vec2 = vec2(13.0, 14.0);

/// One place of a letter, in texels from its middle: white, with a thin dark edge.
fn letter_texel(button: usize, p: Vec2) -> (f32, f32) {
    let far = LETTERS[button].iter().map(|l| {
        let (a, to) = (vec2(l[0], l[1]) / 10.0, vec2(l[2] - l[0], l[3] - l[1]) / 10.0);
        (p - a - to * clamp((p - a).dot(to) / to.length_sq())).length()
    });
    let far = far.fold(99.0, f32::min);
    // The edge is as wide as in the games, and as sharp as this picture can be.
    let fine = FINE / 3.0;
    (0.067 + 0.933 * clamp((INK - far) * fine + 0.5), clamp((INK + 0.8 - far) * fine + 0.5))
}

// --- The flat ones

/// Outlines that fill while held.
struct Flat<'a> {
    painter: &'a Painter,
    view: &'a View,
    line: Color32,
    /// What is written on something that is filled.
    ink: Color32,
}

const LINE: f32 = 2.5;

/// The middle of the outlines of M'Overlay's X and Y, in their pictures of 128 by 128.
#[rustfmt::skip]
const BEAN_X: [(f32, f32); 40] = [
    (79.2, 65.2), (79.6, 67.7), (79.9, 70.3), (80.0, 73.3), (79.9, 76.6), (79.5, 80.5), (78.3, 84.6), (76.3, 89.0),
    (73.0, 92.4), (68.8, 94.0), (64.2, 93.4), (60.1, 91.0), (57.2, 86.8), (55.7, 81.9), (55.1, 77.8), (54.9, 74.6),
    (54.8, 72.1), (54.5, 70.2), (54.2, 68.5), (53.9, 66.9), (53.3, 65.2), (52.5, 63.4), (51.5, 61.1), (49.9, 57.9),
    (48.4, 53.8), (47.3, 48.3), (48.4, 43.5), (51.3, 39.8), (55.4, 38.0), (59.9, 38.0), (64.2, 39.0), (68.0, 41.4),
    (71.0, 44.4), (73.2, 47.6), (74.8, 50.6), (76.0, 53.5), (77.0, 56.0), (77.7, 58.4), (78.3, 60.7), (78.9, 62.9),
];
#[rustfmt::skip]
const BEAN_Y: [(f32, f32); 40] = [
    (90.5, 64.8), (88.1, 68.9), (83.8, 71.8), (78.9, 73.3), (74.8, 73.9), (71.6, 74.1), (69.1, 74.2), (67.2, 74.5),
    (65.5, 74.8), (63.9, 75.1), (62.3, 75.7), (60.4, 76.5), (58.1, 77.5), (54.9, 79.1), (50.8, 80.6), (45.3, 81.7),
    (40.5, 80.6), (36.8, 77.7), (35.0, 73.6), (35.0, 69.1), (36.1, 64.8), (38.4, 61.0), (41.4, 58.0), (44.6, 55.8),
    (47.7, 54.2), (50.5, 53.0), (53.0, 52.0), (55.4, 51.3), (57.7, 50.7), (59.9, 50.1), (62.3, 49.8), (64.7, 49.4),
    (67.3, 49.1), (70.3, 49.0), (73.7, 49.1), (77.5, 49.5), (81.6, 50.7), (86.0, 52.7), (89.4, 56.0), (91.0, 60.2),
];

/// Where a place on M'Overlay's stick goes as it tilts: the side it is pushed to turns away.
fn lean(p: Vec2, tilt: Vec2) -> Vec2 {
    const SIZE: f32 = 128.0;
    let push = tilt.length();
    if push == 0.0 {
        return p;
    }
    // Along the push and across it. The far edge of its square gets narrower and comes closer.
    let away = tilt / push;
    let side = away.rot90();
    let (down, across) = (0.5 - p.dot(away) / SIZE, p.dot(side) / SIZE);
    let (narrow, near) = (1.0 - push * 24.0 / SIZE, push * 20.0 / SIZE);
    let depth = (1.0 - down) / narrow + down;
    let down = (near / narrow * (1.0 - down) + down) / depth;
    (away * (0.5 - down) + side * (across / depth)) * SIZE
}

#[derive(Clone, Copy)]
enum Mark {
    Letter(&'static str),
    Cross,
    Circle,
    Square,
    Triangle,
}

impl<'a> Flat<'a> {
    fn new(ui: &'a egui::Ui, view: &'a View) -> Self {
        let [r, g, b] = view.back.map(f32::from);
        let light = r * 0.3 + g * 0.59 + b * 0.11 > 150.0;
        let (line, ink) = if light {
            (Color32::from_gray(50), Color32::WHITE)
        } else {
            (Color32::from_gray(222), Color32::from_gray(16))
        };
        Self { painter: ui.painter(), view, line, ink }
    }

    fn stroke(&self, colour: Color32) -> Stroke {
        Stroke::new(LINE * self.view.scale, colour)
    }

    fn disc(&self, at: Vec2, radius: f32, colour: Color32, held: bool) {
        let (at, radius) = (self.view.place(at.x, at.y), radius * self.view.scale);
        if held {
            // In one, as a seam would show between the inside and the outline.
            self.painter.circle_filled(at, radius + LINE / 2.0 * self.view.scale, colour);
        } else {
            self.painter.circle_stroke(at, radius, self.stroke(colour));
        }
    }

    fn pill(&self, middle: Vec2, size: Vec2, round: f32, colour: Color32, held: bool, text: &str) {
        let scale = self.view.scale;
        let at = self.view.place(middle.x, middle.y);
        let rect = Rect::from_center_size(at, size * scale);
        let fill = if held { colour } else { Color32::TRANSPARENT };
        self.painter.rect(rect, round * scale, fill, self.stroke(colour), egui::StrokeKind::Middle);
        self.text(at, 10.5, if held { self.ink } else { colour }, text);
    }

    fn text(&self, at: Pos2, size: f32, colour: Color32, text: &str) {
        self.painter.text(at, Align2::CENTER_CENTER, text, FontId::proportional(size * self.view.scale), colour);
    }

    fn mark(&self, at: Vec2, colour: Color32, mark: Mark) {
        let place = |x: f32, y: f32| self.view.place(at.x + x, at.y + y);
        let stroke = Stroke::new(2.2 * self.view.scale, colour);
        let closed = |points: Vec<Pos2>| self.painter.add(Shape::closed_line(points, stroke));
        let r = 4.6;
        match mark {
            Mark::Letter(text) => self.text(place(0.0, 0.0), 15.0, colour, text),
            Mark::Cross => {
                self.painter.line_segment([place(-r, -r), place(r, r)], stroke);
                self.painter.line_segment([place(-r, r), place(r, -r)], stroke);
            }
            Mark::Circle => {
                self.painter.circle_stroke(place(0.0, 0.0), 5.4 * self.view.scale, stroke);
            }
            Mark::Square => {
                closed(vec![place(-r, -r), place(r, -r), place(r, r), place(-r, r)]);
            }
            Mark::Triangle => {
                closed(vec![place(0.0, -6.0), place(5.8, 4.0), place(-5.8, 4.0)]);
            }
        }
    }

    fn face(&self, at: Vec2, radius: f32, colour: Color32, held: bool, mark: Mark) {
        self.disc(at, radius, colour, held);
        if self.view.labels {
            self.mark(at, if held { self.ink } else { colour }, mark);
        }
    }

    fn stick(&self, at: Vec2, radius: f32, held: &Held) {
        self.disc(at, radius, self.line, false);
        let tilt = held.tilt();
        let far = tilt.length().max(1.0);
        self.disc(at + tilt / far * (radius * 0.45), radius * 0.5, self.line, tilt != Vec2::ZERO);
    }

    /// M'Overlay's default skin (https://github.com/bkacjios/m-overlay, MIT), in its own pixels. Its C-stick,
    /// D-pad and Z are left out, as the game doesn't say what they do, and the rest is closer together.
    fn gamecube(&self, held: &Held) {
        const HALF: f32 = 0.5;
        const WIDE: f32 = 6.0;
        /// How far A and what is around it moved into the C-stick's place.
        const CLOSER: f32 = 128.0;
        let corner = vec2(22.0, if self.view.shoulders { 4.0 } else { 30.0 });
        let place = |p: Vec2| {
            let p = (p - corner) * HALF;
            self.view.place(p.x, p.y)
        };
        let line = if self.ink == Color32::WHITE { self.line } else { Color32::WHITE };
        let scale = HALF * self.view.scale;
        let stroke = |wide: f32, colour: Color32| Stroke::new(wide * scale, colour);

        let gate = vec2(86.0, 116.0);
        let corners = (0..8).map(|i| place(gate + Vec2::angled(i as f32 / 8.0 * TAU) * 58.9)).collect();
        self.painter.add(Shape::closed_line(corners, stroke(WIDE, line)));
        // The cap hides the gate behind it.
        let [r, g, b] = self.view.back;
        let tilt = held.tilt();
        let tilt = tilt / tilt.length().max(1.0);
        let cap = (0..64).map(|i| place(gate + tilt * 44.0 + lean(Vec2::angled(i as f32 / 64.0 * TAU) * 39.0, tilt)));
        self.painter.add(Shape::convex_polygon(cap.collect(), Color32::from_rgb(r, g, b), stroke(WIDE, line)));

        let (green, red) = (Color32::from_rgb(0, 225, 150), Color32::from_rgb(230, 0, 0));
        for (part, x, y, radius, colour) in
            [(START, 320.0, 91.0, 13.0, line), (JUMP, 396.0, 112.0, 39.0, green), (ATTACK, 336.0, 157.0, 18.0, red)]
        {
            let at = place(vec2(x - CLOSER, y));
            if held.has(part) {
                self.painter.circle_filled(at, (radius + WIDE / 2.0) * scale, colour);
            } else {
                self.painter.circle_stroke(at, radius * scale, stroke(WIDE, colour));
            }
        }
        for (part, at, middle, bean) in
            [(SPECIAL, vec2(394.0, 32.0), vec2(64.2, 65.3), &BEAN_X), (TAG, vec2(316.0, -16.0), vec2(62.3, 64.8), &BEAN_Y)]
        {
            let put = |p: Vec2| place(at + p - vec2(CLOSER, 0.0));
            let points: Vec<Pos2> = bean.iter().map(|&(x, y)| put(vec2(x, y))).collect();
            if held.has(part) {
                // It isn't convex, but its middle sees all of its edge.
                let mut mesh = egui::Mesh::default();
                mesh.colored_vertex(put(middle), line);
                let count = points.len() as u32;
                for (i, &point) in (0..count).zip(&points) {
                    mesh.colored_vertex(point, line);
                    mesh.add_triangle(0, i + 1, (i + 1) % count + 1);
                }
                self.painter.add(mesh);
            }
            self.painter.add(Shape::closed_line(points, stroke(WIDE, line)));
        }
        if self.view.shoulders {
            // The short end is the click at the bottom of a trigger.
            for (part, x, click) in [(L, 88.0, 38.0), (R, 396.0 - CLOSER, -38.0)] {
                let at = vec2(x, 12.0);
                let rect = Rect::from_center_size(place(at), vec2(100.0, 12.0) * scale);
                let fill = if held.has(part) { line } else { Color32::TRANSPARENT };
                self.painter.rect(rect, 6.0 * scale, fill, stroke(4.0, line), egui::StrokeKind::Middle);
                let ends = [-6.0, 6.0].map(|y| place(at + vec2(click, y)));
                self.painter.line_segment(ends, stroke(4.0, line));
            }
        }
    }

    fn pad(&self, look: Look, held: &Held) {
        let down = if self.view.shoulders { 21.0 } else { 0.0 };
        let y = 37.0 + down;
        let colour = Color32::from_rgb;
        self.stick(vec2(37.0, y), 32.0, held);
        let (blue, red, green) = (colour(0x4a, 0x96, 0xff), colour(0xf4, 0x4a, 0x50), colour(0x3c, 0xc8, 0x56));
        self.pill(vec2(88.0, y), vec2(18.0, 9.0), 4.5, self.line, held.has(START), "");
        let marks = if look == Look::Xbox {
            let letter = Mark::Letter;
            [(green, letter("A")), (blue, letter("X")), (red, letter("B")), (colour(0xff, 0xc8, 0x28), letter("Y"))]
        } else {
            let pink = colour(0xf0, 0x80, 0xc8);
            [(blue, Mark::Cross), (pink, Mark::Square), (red, Mark::Circle), (green, Mark::Triangle)]
        };
        let places = [vec2(0.0, 23.0), vec2(-23.0, 0.0), vec2(23.0, 0.0), vec2(0.0, -23.0)];
        for (part, ((colour, mark), place)) in marks.into_iter().zip(places).enumerate() {
            self.face(vec2(140.0, y) + place, 12.0, colour, held.has(part), mark);
        }
        let names = if look == Look::Xbox { ["LB", "RB"] } else { ["L1", "R1"] };
        if self.view.shoulders {
            let names = if self.view.labels { names } else { [""; 2] };
            for (part, x, name) in [(L, 37.0, names[0]), (R, 140.0, names[1])] {
                self.pill(vec2(x, 8.5), vec2(50.0, 14.0), 7.0, self.line, held.has(part), name);
            }
        }
    }

    fn keyboard(&self, held: &Held) {
        let down = if self.view.shoulders { 32.0 } else { 0.0 };
        let (tall, low, high) = (27.0, 47.0 + down, 15.0 + down);
        let tilt = held.tilt();
        // A diagonal holds two of them, and a stick that is mostly up isn't also right.
        let push = 0.38;
        let arrows = [
            (18.0, low, tilt.x < -push, vec2(-1.0, 0.0)),
            (50.0, low, tilt.y > push, vec2(0.0, 1.0)),
            (82.0, low, tilt.x > push, vec2(1.0, 0.0)),
            (50.0, high, tilt.y < -push, vec2(0.0, -1.0)),
        ];
        for (x, y, on, way) in arrows {
            self.pill(vec2(x, y), vec2(28.0, tall), 5.0, self.line, on, "");
            let side = way.rot90() * 5.5;
            let points = [way * 5.0, side - way * 4.0, -side - way * 4.0];
            let points = points.iter().map(|p| self.view.place(x + p.x, y + p.y)).collect();
            let colour = if on { self.ink } else { self.line };
            self.painter.add(Shape::convex_polygon(points, colour, Stroke::NONE));
        }
        let mut keys = vec![
            (JUMP, 134.0, low, "Jump"),
            (ATTACK, 186.0, low, "Attack"),
            (SPECIAL, 134.0, high, "Force"),
            (TAG, 186.0, high, "Tag"),
        ];
        if self.view.shoulders {
            keys.extend([(L, 134.0, high - 32.0, "Prev"), (R, 186.0, high - 32.0, "Next")]);
        }
        for (part, x, y, name) in keys {
            self.pill(vec2(x, y), vec2(48.0, tall), 5.0, self.line, held.has(part), name);
        }
        // Start is out of the way of the rest, as Esc is.
        self.pill(vec2(18.0, high), vec2(28.0, tall), 5.0, self.line, held.has(START), "Esc");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The window looks like the mods only as long as the numbers match.
    #[test]
    fn the_numbers_are_the_mods() {
        let header = include_str!("../../pc/mods/input-display/pad.h");
        let numbers = |name: &str| -> Vec<f32> {
            let after = header.split(&format!("{name} = ")).nth(1).unwrap_or_else(|| panic!("no {name}"));
            let end = if after.starts_with('{') { '}' } else { [',', ';'].into_iter().min_by_key(|c| after.find(*c)).unwrap() };
            let text = after.split(end).next().unwrap();
            text.trim_start_matches('{').split(',').map(|n| n.trim().trim_end_matches('f').parse().unwrap()).collect()
        };
        let at = |v: Vec2| vec![v.x, v.y];
        for (name, value) in [
            ("RING", vec![RING]),
            ("CAP", vec![CAP]),
            ("HOLLOW", vec![HOLLOW]),
            ("TRAVEL", vec![TRAVEL]),
            ("LEAN", vec![LEAN]),
            ("A_AT", at(A_AT)),
            ("B_AT", at(B_AT)),
            ("START_AT", at(START_AT)),
            ("L_AT", at(L_AT)),
            ("R_AT", at(R_AT)),
            ("A_SIZE", vec![A_SIZE]),
            ("B_SIZE", vec![B_SIZE]),
            ("START_SIZE", vec![START_SIZE]),
            ("BEND", vec![BEND]),
            ("SLOPE", vec![SLOPE]),
            ("THICK", vec![THICK]),
            ("X_WAY", at(X_WAY)),
            ("Y_WAY", at(Y_WAY)),
            ("PILL", vec![PILL]),
            ("THICKNESS", vec![THICKNESS]),
            ("RIM", vec![RIM]),
            ("INK", vec![INK]),
            ("GREEN", GREEN.to_vec()),
            ("RED", RED.to_vec()),
            ("POP[]", POP.to_vec()),
            ("LAND[FADE + 1]", LAND.to_vec()),
        ] {
            assert_eq!(numbers(name), value, "{name}");
        }
        for (button, name) in [(JUMP, "A"), (ATTACK, "B"), (SPECIAL, "X"), (TAG, "Y"), (L, "L"), (R, "R")] {
            let text = header.split(&format!("static const Line {name}[] = {{")).nth(1).unwrap().split("{0}").next().unwrap();
            let theirs: Vec<f32> = text.split([',', '{', '}']).filter_map(|n| n.trim().parse().ok()).collect();
            assert_eq!(LETTERS[button].concat(), theirs, "{name}");
        }
    }
}
