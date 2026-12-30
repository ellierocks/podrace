// SPDX-License-Identifier: GPL-2.0-or-later
//! The controllers that the input window draws (input_window.rs).
//!
//! `Look::Podrace` is the Input display mod's: the same shapes, places and movement as its
//! Launcher/pc/mods/input-display/mod.c, with a portrait's ring drawn here as that one is the game's.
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
        Look::Podrace => (vec2(172.0, 64.0), 17.0),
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

/// Pixels of a drawing for each of the mod's texels.
const FINE: usize = 6;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Disc,
    Shine,
    X,
    Y,
    Start,
    Cap,
    Shoulder,
    Ring,
    A,
    B,
    L,
    R,
}

const KINDS: [Kind; 12] = [
    Kind::Disc,
    Kind::Shine,
    Kind::X,
    Kind::Y,
    Kind::Start,
    Kind::Cap,
    Kind::Shoulder,
    Kind::Ring,
    Kind::A,
    Kind::B,
    Kind::L,
    Kind::R,
];

type Line = [f32; 4];
const LETTER_A: &[Line] = &[[-44.0, 57.0, 0.0, -57.0], [0.0, -57.0, 44.0, 57.0], [-29.0, 22.0, 29.0, 22.0]];
const LETTER_B: &[Line] = &[
    [-41.0, -56.0, -41.0, 56.0],
    [-41.0, -56.0, 15.0, -56.0],
    [15.0, -56.0, 34.0, -42.0],
    [34.0, -42.0, 34.0, -18.0],
    [34.0, -18.0, 15.0, -3.0],
    [-41.0, -3.0, 18.0, -3.0],
    [18.0, -3.0, 40.0, 13.0],
    [40.0, 13.0, 40.0, 40.0],
    [40.0, 40.0, 18.0, 56.0],
    [18.0, 56.0, -41.0, 56.0],
];
const LETTER_X: &[Line] = &[[-31.0, -49.0, 31.0, 49.0], [31.0, -49.0, -31.0, 49.0]];
const LETTER_Y: &[Line] = &[[-31.0, -49.0, 0.0, 2.0], [31.0, -49.0, 0.0, 2.0], [0.0, 2.0, 0.0, 49.0]];
const LETTER_L: &[Line] = &[[-24.0, -57.0, -24.0, 57.0], [-24.0, 57.0, 29.0, 57.0]];
const LETTER_R: &[Line] = &[
    [-33.0, -57.0, -33.0, 57.0],
    [-33.0, -57.0, 14.0, -57.0],
    [14.0, -57.0, 29.0, -43.0],
    [29.0, -43.0, 29.0, -19.0],
    [29.0, -19.0, 14.0, -5.0],
    [14.0, -5.0, -33.0, -5.0],
    [0.0, 0.0, 33.0, 57.0],
];

/// How a drawing is made: how far it goes from its middle, its outline's radius and thickness, the
/// line that the outline is around, and a letter with where that is.
struct Plan {
    half: Vec2,
    radius: f32,
    rim: f32,
    bend: [Vec2; 3],
    letter: &'static [Line],
    at: Vec2,
}

impl Kind {
    fn plan(self) -> Plan {
        let round = |half: f32, radius, rim| Plan {
            half: Vec2::splat(half),
            radius,
            rim,
            bend: [Vec2::ZERO; 3],
            letter: &[],
            at: Vec2::ZERO,
        };
        let letter = |letter| Plan { half: vec2(10.0, 8.0), letter, ..round(0.0, 0.0, 0.0) };
        match self {
            Self::Disc => round(22.0, 20.5, 2.9),
            Self::Shine => Plan { half: vec2(14.0, 9.0), ..round(0.0, 20.5, 2.9) },
            Self::X => Plan {
                half: vec2(13.0, 18.0),
                bend: [vec2(-2.1, -7.0), vec2(1.1, 0.0), vec2(2.1, 7.0)],
                letter: LETTER_X,
                at: vec2(-0.4, 0.4),
                ..round(0.0, 9.1, 2.4)
            },
            Self::Y => Plan {
                half: vec2(18.5, 15.0),
                bend: [vec2(-8.2, 4.7), vec2(-0.6, -0.9), vec2(8.2, -4.7)],
                letter: LETTER_Y,
                at: vec2(-0.9, -0.2),
                ..round(0.0, 9.1, 2.4)
            },
            Self::Start => round(11.5, 10.0, 2.1),
            Self::Cap => round(12.5, 11.3, 1.7),
            Self::Shoulder => Plan {
                half: vec2(14.0, 8.0),
                bend: [vec2(-5.0, 0.0), Vec2::ZERO, vec2(5.0, 0.0)],
                ..round(0.0, 7.2, 1.6)
            },
            Self::Ring => round(26.0, RING, 0.0),
            Self::A => letter(LETTER_A),
            Self::B => letter(LETTER_B),
            Self::L => letter(LETTER_L),
            Self::R => letter(LETTER_R),
        }
    }
}

fn clamp(value: f32) -> f32 {
    value.clamp(0.0, 1.0)
}

/// The way to a place from the nearest of a line.
fn from(p: Vec2, a: Vec2, b: Vec2) -> Vec2 {
    let line = b - a;
    let long = line.length_sq();
    let along = if long > 0.0 { clamp((p - a).dot(line) / long) } else { 0.0 };
    p - a - line * along
}

fn middle(plan: &Plan, p: Vec2) -> Vec2 {
    let [a, b, c] = plan.bend;
    let (one, two) = (from(p, a, b), from(p, b, c));
    if one.length() < two.length() {
        one
    } else {
        two
    }
}

fn letter(plan: &Plan, p: Vec2) -> f32 {
    let far = |l: &Line| from(p - plan.at, vec2(l[0], l[1]) / 10.0, vec2(l[2], l[3]) / 10.0).length();
    plan.letter.iter().map(far).fold(99.0, f32::min)
}

/// A shade of grey, and how solid it is.
type Texel = (f32, f32);

fn over(below: Texel, shade: f32, alpha: f32) -> Texel {
    let left = below.1 * (1.0 - alpha);
    let all = alpha + left;
    (if all > 0.0 { (shade * alpha + below.0 * left) / all } else { shade }, all)
}

/// White, with a soft shade to the left as the light is from there.
fn write(below: Texel, plan: &Plan, ink: f32, p: Vec2) -> Texel {
    let below = over(below, 0.2, 0.6 * clamp(ink + 0.7 - letter(plan, p + vec2(0.6, 0.0))));
    over(below, 1.0, clamp((ink - letter(plan, p)) * 2.0 + 0.5))
}

/// One place of a drawing. The light is from the upper left.
fn texel(kind: Kind, mut p: Vec2) -> Texel {
    let plan = kind.plan();
    if matches!(kind, Kind::A | Kind::B | Kind::L | Kind::R) {
        return write((0.0, 0.0), &plan, 1.25, p);
    }
    if kind == Kind::Ring {
        return ring(p);
    }
    if kind == Kind::Shine {
        p = p / SHINE + SHINE_AT;
    }
    let way = middle(&plan, p);
    let off = way.length();
    let lit = if off > 0.1 { (way.x * -0.6 + way.y * -0.8) / off } else { 0.0 };
    // The face sits up and to the left, so the outline is thicker at the lower right.
    let inside = plan.radius - plan.rim;
    let face = inside - middle(&plan, p + vec2(0.22, 0.25) * plan.rim).length();
    // A pale crescent, brightest in the middle.
    let shine = middle(&plan, p - vec2(0.41, 0.53) * plan.rim).length() - inside;
    let shine = clamp(shine + 0.5) * clamp(face + 0.5);
    if kind == Kind::Shine {
        return (0.65 + 0.35 * clamp((lit - 0.6) * 4.0), shine * clamp((lit - 0.55) * 8.0));
    }
    let all = (0.07, clamp((plan.radius - off) * 1.5 + 0.5));
    if kind == Kind::Disc {
        return over(all, 1.0, clamp(face * 1.5 + 0.5)); // Its colour comes later.
    }
    let grey = 0.533 - 0.2 * clamp(1.6 - face) * clamp((0.1 - lit) * 4.0);
    let mut all = over(all, grey, clamp(face * 1.5 + 0.5));
    all = over(all, 0.7 + 0.3 * clamp((lit - 0.4) * 2.5), shine * clamp((lit - 0.1) * 3.0));
    if kind == Kind::Cap {
        // Its hollow is lit the other way around.
        let groove = clamp(1.05 - (off - 5.9).abs());
        all = over(all, if lit > 0.0 { 0.33 } else { 0.8 }, groove * clamp(lit.abs() * 2.0));
    }
    if plan.letter.is_empty() {
        all
    } else {
        write(all, &plan, 1.1, p)
    }
}

/// The outside of a portrait's ring, which is a coloured tube with dark edges.
const RING: f32 = 24.8;
const TUBE: f32 = 2.0;

fn ring(p: Vec2) -> Texel {
    let off = p.length();
    let lit = if off > 0.1 { (p.x * -0.6 + p.y * -0.8) / off } else { 0.0 };
    let across = off - (RING - TUBE - 0.9);
    let edge = (0.05, clamp((TUBE + 0.9 - across.abs()) * 1.5 + 0.5));
    let round = 1.0 - (across / TUBE).powi(2) * 0.35;
    let bright = 0.62 + 0.38 * clamp(lit * across / TUBE + 0.45);
    over(edge, round * bright, clamp((TUBE - across.abs()) * 1.5 + 0.5))
}

/// The shine is the disc's, but smaller, and this far from its middle.
const SHINE: f32 = 0.9;
const SHINE_AT: Vec2 = vec2(-5.2, -9.4);
/// Round shapes are a little taller than they are wide, as the game's letters are.
const TALL: f32 = 1.09;
/// A button's size on the steps after it is pressed, which ends at the last, and as it fades.
const POP: [f32; 5] = [1.2, 1.3, 1.28, 1.24, 1.2];
const LAND: [f32; 9] = [1.0, 1.0, 1.0, 1.01, 1.02, 1.04, 1.06, 1.09, 1.12];
/// How bright what isn't held is.
const REST: f32 = 0.6;
const RINGS: [Color32; 2] = [Color32::from_rgb(0x2e, 0x86, 0xff), Color32::from_rgb(0x4c, 0xd0, 0x3c)];
const GREEN: Color32 = Color32::from_rgb(0, 170, 119);
const RED: Color32 = Color32::from_rgb(255, 35, 0);

pub struct Art(Vec<egui::TextureHandle>);

impl Art {
    pub fn new(ctx: &egui::Context) -> Self {
        let paint = |kind: &Kind| {
            let half = kind.plan().half;
            let size = [(half.x * 2.0) as usize * FINE, (half.y * 2.0) as usize * FINE];
            let pixel = |i: usize| {
                let (x, y) = (i % size[0], i / size[0]);
                let p = vec2(x as f32 + 0.5, y as f32 + 0.5) / FINE as f32 - half;
                let (shade, alpha) = texel(*kind, p);
                let shade = (clamp(shade) * 255.0).round() as u8;
                Color32::from_rgba_unmultiplied(shade, shade, shade, (clamp(alpha) * 255.0).round() as u8)
            };
            let image = egui::ColorImage::new(size, (0..size[0] * size[1]).map(pixel).collect());
            let smooth = egui::TextureOptions { mipmap_mode: Some(egui::TextureFilter::Linear), ..egui::TextureOptions::LINEAR };
            ctx.load_texture("input window", image, smooth)
        };
        Self(KINDS.iter().map(paint).collect())
    }

    fn sprite(&self, painter: &Painter, kind: Kind, at: Pos2, size: Vec2, colour: Color32) {
        let texture = &self.0[KINDS.iter().position(|k| *k == kind).unwrap()];
        let rect = Rect::from_center_size(at, kind.plan().half * 2.0 * size);
        let all = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
        painter.image(texture.id(), rect, all, colour);
    }

    fn draw(&self, painter: &Painter, view: &View, held: &Held, steps: &[f32; PARTS]) {
        // From the mod's screen of 640 by 480: the ring's middle is at 72, 419 there.
        let down = if view.shoulders { 17.0 } else { 0.0 };
        let place = |x: f32, y: f32| view.place(x - 72.0 + 26.0, y - 419.0 + 33.0 + down);
        // How large and bright a button is.
        let look = |part: usize| {
            let step = steps[part];
            let rest = REST * if part == ATTACK { 0.75 } else { 1.0 };
            if held.has(part) {
                return (POP[(step as usize).min(POP.len() - 1)] * view.scale, 1.0);
            }
            let left = (LAND.len() as f32 - 1.0 - step).max(0.0);
            (LAND[left as usize] * view.scale, rest + (0.8 - rest) * left / 8.0)
        };
        let grey = |bright: f32| Color32::WHITE.lerp_to_gamma(Color32::BLACK, 1.0 - bright);
        let tint = |colour: Color32, bright: f32| Color32::BLACK.lerp_to_gamma(colour, bright);
        let tall = |size: f32| vec2(size, size * TALL);

        self.sprite(painter, Kind::Ring, place(72.0, 419.0), Vec2::splat(view.scale), RINGS[view.player]);
        // The game's directions reach the edges of a square. The ring is round.
        let tilt = held.tilt();
        let most = tilt.x.abs().max(tilt.y.abs());
        let cap = if most > 0.0 { tilt.normalized() * most * 13.0 } else { Vec2::ZERO };
        let bright = match (tilt == Vec2::ZERO, steps[STICK]) {
            (true, step) => REST + (0.8 - REST) * (8.0 - step).max(0.0) / 8.0,
            _ => 1.0,
        };
        self.sprite(painter, Kind::Cap, place(72.0 + cap.x, 419.0 + cap.y), vec2(1.0, 1.03) * view.scale, grey(bright));

        let plain = |part: usize, kind: Kind, x: f32, y: f32, size: f32| {
            let (large, bright) = look(part);
            self.sprite(painter, kind, place(x, y), tall(size * large), grey(bright));
        };
        let coloured = |part: usize, kind: Kind, x: f32, y: f32, size: f32, colour: Color32| {
            let (large, bright) = look(part);
            let (size, at) = (size * large, place(x, y));
            self.sprite(painter, Kind::Disc, at, tall(size), tint(colour, bright));
            let shine = at + vec2(SHINE_AT.x, SHINE_AT.y * TALL) * size;
            self.sprite(painter, Kind::Shine, shine, tall(size / SHINE), grey(bright));
            self.sprite(painter, kind, at, tall(size * 1.17), grey(bright));
        };
        let (a, y) = (175.25, 424.5);
        plain(START, Kind::Start, 114.75, 419.0, 0.96);
        coloured(JUMP, Kind::A, a, y, 0.725, GREEN);
        coloured(ATTACK, Kind::B, a - 31.5, y + 13.0, 0.5, RED);
        plain(SPECIAL, Kind::X, a + 29.5, y - 8.0, 0.79);
        plain(TAG, Kind::Y, a - 15.25, y - 27.0, 0.75);
        if view.shoulders {
            for (part, kind, x) in [(L, Kind::L, 72.0), (R, Kind::R, a + 13.75)] {
                plain(part, Kind::Shoulder, x, 378.25, 1.06);
                plain(part, kind, x, 378.25, 0.56);
            }
        }
    }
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
        self.mark(at, if held { self.ink } else { colour }, mark);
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
