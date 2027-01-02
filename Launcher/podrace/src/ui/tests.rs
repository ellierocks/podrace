//! Layout tests and preview renders.

use super::*;

fn collect(shape: &egui::epaint::Shape, texts: &mut Vec<(String, Rect)>) {
    match shape {
        egui::epaint::Shape::Text(t) => texts.push((
            t.galley.text().to_string(),
            t.galley.rect.translate(t.pos.to_vec2()),
        )),
        egui::epaint::Shape::Vec(v) => {
            for s in v {
                collect(s, texts);
            }
        }
        _ => {}
    }
}

pub(super) fn rendered_text(
    width: f32,
    height: f32,
    mut draw: impl FnMut(&mut egui::Ui),
) -> Vec<(String, Rect)> {
    let ctx = egui::Context::default();
    style(&ctx);
    let raw = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(width, height))),
        ..Default::default()
    };
    let mut shapes = Vec::new();
    for _ in 0..3 {
        let mut out = ctx.run_ui(raw.clone(), |ui| {
            egui::CentralPanel::default().show(ui, |ui| page_body(ui, &mut draw));
        });
        out.textures_delta.clear();
        shapes = out.shapes;
    }
    shape_texts(&shapes)
}

pub(super) fn shape_texts(shapes: &[egui::epaint::ClippedShape]) -> Vec<(String, Rect)> {
    let mut texts = Vec::new();
    for clipped in shapes {
        collect(&clipped.shape, &mut texts);
    }
    texts
}

#[test]
fn resets_fold_between_runs() {
    use crate::attempts::Attempt;
    let replay = |partner: &str, chapters: &[usize]| replays::Replay {
        meta: replays::Meta { partner: partner.into(), ..Default::default() },
        frames: 600,
        attempts: chapters.iter().zip(1..).map(|(&chapters, number)| Attempt {
            number,
            end: 600,
            run: previews::run(100, 0..chapters, 1, None),
            ..Default::default()
        }).collect(),
        ..Default::default()
    };
    let list = [
        replay("Alex", &[0]),
        // Given up twice, then played for a chapter and given up twice more.
        replay("Alex", &[0, 0, 1, 0, 0]),
        replay("Sam", &[0]),
        replay("Sam", &[2]),
        replay("Sam", &[]),
        replay("Sam", &[0]),
    ];
    let cards: Vec<_> = list.iter().enumerate().flat_map(|(index, replay)| {
        replay.rows().into_iter().map(move |a| (Row::new(index, a), RunCard::gc(replay, a, None)))
    }).collect();
    let rows: Vec<Vec<_>> = replay_rows(&cards).iter().map(|row| row.all().iter().map(|r| (r.index, r.attempt)).collect()).collect();
    // The newest run is never folded away, and neither is one that is alone.
    let expected: [&[(usize, u32)]; 9] =
        [&[(0, 0)], &[(1, 5), (1, 4)], &[(1, 3)], &[(1, 2), (1, 1)], &[(2, 0)], &[(3, 0)], &[(4, 0)], &[(5, 0)], &[]];
    assert_eq!(rows, expected[..8]);
}

#[test]
fn practice_on_gamecube_folds_by_sitting() {
    use crate::{attempts::Attempt, runs::Run};
    // Ten minutes each, but the first was given up at once.
    let replay = |started: u64, practice: bool| replays::Replay {
        meta: replays::Meta { started, solo: true, practice, ..Default::default() },
        frames: 36_000,
        length: Some(600_000),
        attempts: previews::only(Run { marked: practice, ..previews::run(100, 0..1, 1, None) }, 36_000),
        ..Default::default()
    };
    let mut list = [
        replay(90_000, true),
        replay(89_000, true),
        replay(88_390, true),
        // 20 minutes and a second between them.
        replay(86_589, true),
        replay(85_000, false),
        replay(84_000, true),
        replay(83_000, false),
        replay(82_000, true),
    ];
    let reset = Attempt { end: 600, run: Run { marked: true, ..previews::run(100, [], 1, None) }, ..list[1].attempts[0].clone() };
    list[1].attempts = vec![reset];
    (list[6].attempts[0].run.ends, list[6].attempts[0].end) = (vec![], 600);
    let folded = |list: &[replays::Replay]| -> Vec<Vec<usize>> {
        let cards: Vec<_> = list.iter().enumerate().map(|(i, r)| (Row::new(i, None), RunCard::gc(r, None, None))).collect();
        replay_rows(&cards).iter().map(|row| row.all().iter().map(|r| r.index).collect()).collect()
    };
    // The one just played has a row of its own, and practice isn't a reset however short it was.
    assert_eq!(folded(&list), [vec![0], vec![1, 2], vec![3], vec![4], vec![5], vec![6], vec![7]]);

    let group: Vec<_> = list[1..3].iter().map(|r| RunCard::gc(r, None, None)).collect();
    let texts: Vec<_> = rendered_text(600.0, 200.0, |ui| _ = folded_card(ui, &group, false)).into_iter().map(|(t, _)| t).collect();
    assert!(texts.contains(&"2 replays".into()) && texts.iter().any(|t| t.starts_with("Practice")), "{texts:?}");
}

#[test]
fn replay_card_renders_full_run_metadata_without_overflow() {
    let replay = replays::Replay {
        path: std::path::PathBuf::from("/tmp/2026-12-07_012000.podrace"),
        meta: replays::Meta {
            version: "0.5.0".into(),
            link_compat: Some(35),
            started: 1_796_606_400,
            partner: "Alex".into(),
            room: "ROOM".into(),
            codes: true,
            dual_core: true,
            ..Default::default()
        },
        frames: 60 * (24 * 60 + 18),
        length: None,
        size: 214 * 1024,
        progress: Some(replays::Progress { new_game: true, furthest: 40 }),
        code_names: Vec::new(),
        attempts: Vec::new(),
        check: None,
        check_part: None,
        on_card: false,
        ..Default::default()
    };
    let texts = rendered_text(600.0, 480.0, |ui| {
        let mut open = crate::StartFrom {
            key: replay.path.clone().into(),
            chapter: None,
            rooms: Vec::new(),
            room_times: Vec::new(),
            time_text: String::new(),
        };
        replay_card(ui, &RunCard::gc(&replay, None, None), 0, None, true, None, Some(&mut open));
    });
    assert!(texts.iter().any(|(t, _)| t == "With Alex"));
    assert!(texts.iter().any(|(t, _)| t == "Watch"));
    for detail in ["24:18", "214 KB", "Dual core", "Gecko codes", "Room ROOM", "Retake Theed Palace"] {
        assert!(texts.iter().any(|(t, _)| t.contains(detail)), "missing {detail}");
    }
    for (_, rect) in &texts {
        assert!(
            rect.right() <= 600.0 - 40.0 - 20.0 + 1.0,
            "replay card text overflowed: {rect:?}"
        );
    }
}

pub(super) fn rasterize_egui(width: u32, height: u32, draw: impl FnMut(&mut egui::Ui)) -> image::RgbaImage {
    rasterize_pointed(width, height, &[], draw)
}

/// What a preview's pointer does with the first of these words on the screen.
#[derive(Clone, Copy)]
pub(super) enum Point {
    Click(&'static str),
    Rest(&'static str),
}

/// The picture once the pointer has done all that, each a few frames after the one before.
pub(super) fn rasterize_pointed(
    width: u32,
    height: u32,
    points: &[Point],
    mut draw: impl FnMut(&mut egui::Ui),
) -> image::RgbaImage {
    use std::collections::HashMap;
    use egui::epaint::{ImageData, Primitive, TextureId};

    let ctx = egui::Context::default();
    style(&ctx);
    let path = |name| std::env::var_os(name).map(std::path::PathBuf::from);
    crate::game_art::load_now(&ctx, (path("PODRACE_ART_PC"), path("PODRACE_ART_DISC")));
    let raw = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(
            Pos2::ZERO,
            Vec2::new(width as f32, height as f32),
        )),
        ..Default::default()
    };
    let mut textures: HashMap<TextureId, (usize, usize, Vec<Color32>)> = HashMap::new();
    let mut shapes = Vec::new();
    let mut events = Vec::new();
    for frame in 0..3 * (points.len() + 1) {
        if let Some(point) = (frame / 3).checked_sub(1).filter(|_| frame % 3 == 0).map(|i| points[i]) {
            let (Point::Click(words) | Point::Rest(words)) = point;
            let shown = shape_texts(&shapes).into_iter().find(|(text, _)| text == words);
            let pos = shown.unwrap_or_else(|| panic!("{words:?} isn't on the screen")).1.center();
            events.push(egui::Event::PointerMoved(pos));
            if matches!(point, Point::Click(_)) {
                let (button, modifiers) = (egui::PointerButton::Primary, Default::default());
                events.extend([true, false].map(|pressed| egui::Event::PointerButton { pos, button, pressed, modifiers }));
            }
        }
        // Long enough apart for hints.
        let raw = egui::RawInput { time: Some(frame as f64), events: std::mem::take(&mut events), ..raw.clone() };
        let mut out = ctx.run_ui(raw, |ui| {
            egui::CentralPanel::default()
                .frame(egui::Frame::new().fill(BG))
                .show(ui, |ui| draw(ui));
        });
        for (&id, deltas) in &out.textures_delta.set {
            for delta in deltas {
                let ImageData::Color(ref img) = delta.image;
                let [tw, th] = img.resolution();
                let src_pixels = img.pixels();
                if let Some([ox, oy]) = delta.pos {
                    if let Some((ew, _eh, pixels)) = textures.get_mut(&id) {
                        for y in 0..th {
                            let dst = (oy + y) * *ew + ox;
                            let src = y * tw;
                            pixels[dst..dst + tw].copy_from_slice(&src_pixels[src..src + tw]);
                        }
                    }
                } else {
                    textures.insert(id, (tw, th, src_pixels.to_vec()));
                }
            }
        }
        for id in &out.textures_delta.free {
            textures.remove(id);
        }
        out.textures_delta.clear();
        shapes = out.shapes;
    }
    let clipped = ctx.tessellate(shapes, 1.0);
    let mut fb = image::RgbaImage::from_pixel(
        width,
        height,
        image::Rgba([BG.r(), BG.g(), BG.b(), 255]),
    );
    let mul = |a: u8, b: u8| ((a as u32 * b as u32 + 127) / 255) as u8;
    // What round() and a clamp to a byte give, and floor() of what isn't negative, without a call for each pixel.
    let round = |x: f32| {
        let whole = x as i32;
        (whole + i32::from(x - whole as f32 >= 0.5)).clamp(0, 255) as u8
    };
    let sample = |tex: &(usize, usize, Vec<Color32>), u: f32, v: f32| -> Color32 {
        let (tw, th, ref px) = *tex;
        if tw == 0 || th == 0 {
            return Color32::WHITE;
        }
        let x = (u * tw as f32 - 0.5).clamp(0.0, (tw - 1) as f32);
        let y = (v * th as f32 - 0.5).clamp(0.0, (th - 1) as f32);
        let (x0, y0) = (x as usize, y as usize);
        let x1 = (x0 + 1).min(tw - 1);
        let y1 = (y0 + 1).min(th - 1);
        let fx = x - x0 as f32;
        let fy = y - y0 as f32;
        let corners = [px[y0 * tw + x0], px[y0 * tw + x1], px[y1 * tw + x0], px[y1 * tw + x1]].map(|c| c.to_array());
        // Most of the pixels around letters, and of pictures with one color.
        if corners == [corners[0]; 4] {
            return px[y0 * tw + x0];
        }
        let [a, b, c, d] = corners;
        let [r, g, b, a] = std::array::from_fn(|i| {
            let top = a[i] as f32 + (b[i] as f32 - a[i] as f32) * fx;
            let bot = c[i] as f32 + (d[i] as f32 - c[i] as f32) * fx;
            round(top + (bot - top) * fy)
        });
        Color32::from_rgba_premultiplied(r, g, b, a)
    };
    let mut inside = vec![false; width as usize];
    for prim in clipped {
        let Primitive::Mesh(mesh) = prim.primitive else {
            continue;
        };
        let tex = textures.get(&mesh.texture_id);
        let clip = prim.clip_rect;
        let min_cx = (clip.min.x.floor() as i32).clamp(0, width as i32);
        let min_cy = (clip.min.y.floor() as i32).clamp(0, height as i32);
        let max_cx = (clip.max.x.ceil() as i32).clamp(0, width as i32);
        let max_cy = (clip.max.y.ceil() as i32).clamp(0, height as i32);
        for tri in mesh.indices.chunks_exact(3) {
            let [v0, v1, v2] = [0, 1, 2].map(|i| mesh.vertices[tri[i] as usize]);
            let min_x = (v0.pos.x.min(v1.pos.x).min(v2.pos.x).floor() as i32).max(min_cx);
            let max_x = (v0.pos.x.max(v1.pos.x).max(v2.pos.x).ceil() as i32).min(max_cx - 1);
            let min_y = (v0.pos.y.min(v1.pos.y).min(v2.pos.y).floor() as i32).max(min_cy);
            let max_y = (v0.pos.y.max(v1.pos.y).max(v2.pos.y).ceil() as i32).min(max_cy - 1);
            if min_x > max_x || min_y > max_y {
                continue;
            }
            let area = (v1.pos.x - v0.pos.x) * (v2.pos.y - v0.pos.y)
                - (v2.pos.x - v0.pos.x) * (v1.pos.y - v0.pos.y);
            if area.abs() < 1e-6 {
                continue;
            }
            let inv_area = 1.0 / area;
            // Nearly every triangle has one color, or the texture's white corner all over, so neither is worked
            // out again for each pixel.
            let colors = [v0, v1, v2].map(|v| v.color.to_array());
            let one_color = (colors == [colors[0]; 3]).then_some(v0.color);
            let one_texel = match tex {
                None => Some(Color32::WHITE),
                Some(t) => [v0, v1, v2].iter().all(|v| v.uv == Pos2::ZERO).then(|| sample(t, 0.0, 0.0)),
            };
            let times = |vc: Color32, tc: Color32| {
                let (vc, tc) = (vc.to_array(), tc.to_array());
                std::array::from_fn::<u8, 4, _>(|i| mul(vc[i], tc[i]))
            };
            let one_source = one_color.zip(one_texel).map(|(vc, tc)| times(vc, tc));
            let solid = one_source.filter(|source| source[3] == 255);
            for y in min_y..=max_y {
                let py = y as f32 + 0.5;
                let (y0, y1, y2) = (v0.pos.y - py, v1.pos.y - py, v2.pos.y - py);
                let row = (y as usize * width as usize + min_x as usize) * 4;
                let row = &mut fb.as_flat_samples_mut().samples[row..row + (max_x - min_x + 1) as usize * 4];
                let weights = |x: i32| {
                    let px = x as f32 + 0.5;
                    let (x0, x1, x2) = (v0.pos.x - px, v1.pos.x - px, v2.pos.x - px);
                    let w0 = (x1 * y2 - x2 * y1) * inv_area;
                    let w1 = (x2 * y0 - x0 * y2) * inv_area;
                    (w0, w1, 1.0 - w0 - w1)
                };
                // By itself, so that the compiler does several pixels at once.
                let inside = &mut inside[..row.len() / 4];
                for (x, inside) in (min_x..).zip(inside.iter_mut()) {
                    let (w0, w1, w2) = weights(x);
                    *inside = (w0 >= -1e-4) & (w1 >= -1e-4) & (w2 >= -1e-4);
                }
                let mut next = 0;
                while next < inside.len() {
                    // Half of every rectangle is outside each of its triangles, so that is passed over quickly.
                    if inside[next..].starts_with(&[false; 16]) {
                        next += 16;
                        continue;
                    }
                    let i = next;
                    next += 1;
                    if !inside[i] {
                        continue;
                    }
                    let dst = &mut row[i * 4..i * 4 + 4];
                    if let Some(solid) = &solid {
                        dst.copy_from_slice(solid);
                        continue;
                    }
                    let (w0, w1, w2) = weights(min_x + i as i32);
                    let [sr, sg, sb, sa] = one_source.unwrap_or_else(|| {
                        let vc = one_color.unwrap_or_else(|| {
                            let [r, g, b, a] = std::array::from_fn(|i| {
                                round(w0 * colors[0][i] as f32 + w1 * colors[1][i] as f32 + w2 * colors[2][i] as f32)
                            });
                            Color32::from_rgba_premultiplied(r, g, b, a)
                        });
                        let tc = one_texel.unwrap_or_else(|| {
                            let u = w0 * v0.uv.x + w1 * v1.uv.x + w2 * v2.uv.x;
                            let v = w0 * v0.uv.y + w1 * v1.uv.y + w2 * v2.uv.y;
                            sample(tex.unwrap(), u, v)
                        });
                        times(vc, tc)
                    });
                    if sa == 0 {
                        continue;
                    }
                    let inv_a = 255 - sa;
                    dst[0] = sr.saturating_add(mul(dst[0], inv_a));
                    dst[1] = sg.saturating_add(mul(dst[1], inv_a));
                    dst[2] = sb.saturating_add(mul(dst[2], inv_a));
                    dst[3] = 255;
                }
            }
        }
    }
    fb
}

#[test]
fn a_waiting_binding_takes_the_key_and_the_rest_of_the_window_does_not() {
    let ctx = egui::Context::default();
    let press = |key: egui::Key, modifiers: egui::Modifiers| {
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 200.0))),
            events: vec![egui::Event::Key {
                key,
                physical_key: Some(key),
                pressed: true,
                repeat: false,
                modifiers,
            }],
            ..Default::default()
        };
        let mut got = None;
        let mut left = true;
        ctx.run_ui(raw, |ui| {
            got = take_key_press(ui);
            left = ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Key { .. })));
        })
        .textures_delta
        .clear();
        assert!(!left);
        got
    };
    let none = egui::Modifiers::NONE;
    assert!(matches!(press(egui::Key::Enter, none), Some(KeyPress::Key(k)) if k == controls::key_name(egui::Key::Enter).unwrap()));
    assert!(matches!(press(egui::Key::Escape, none), Some(KeyPress::Cancel)));
    assert!(matches!(press(egui::Key::F20, none), Some(KeyPress::Unsupported)));
    // Shift alone has no key event; egui reports it as a modifier.
    let raw = egui::RawInput {
        events: vec![egui::Event::ModifiersChanged(egui::Modifiers::SHIFT)],
        ..Default::default()
    };
    let mut got = None;
    ctx.run_ui(raw, |ui| got = take_key_press(ui)).textures_delta.clear();
    assert!(matches!(got, Some(KeyPress::Key("Shift"))));
}

/// Renders headless PNG previews of key launcher views (Network settings, Room host, Room
/// guest) for quick local and agent visual checks via `Tools/podrace/preview-launcher-ui.sh`.
/// Every look of the input window, at rest and with things held.
#[test]
#[ignore]
fn render_input_window() {
    use crate::input_window::{Held, Moving, Options, Players, LOOKS};
    let dir = std::env::var("PODRACE_UI_SNAPSHOT_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir().join("podrace-ui-preview"));
    std::fs::create_dir_all(&dir).unwrap();
    let now = std::time::Instant::now();
    let later = now + std::time::Duration::from_secs(1);
    let held = [Held { buttons: 0x55, stick: [230, 60] }, Held { buttons: 0x2a, stick: [128, 255] }];
    for (name, held, back, labels) in [
        ("rest", Default::default(), [0; 3], true),
        ("held", held, [0; 3], true),
        ("light", held, [240; 3], true),
        ("plain", held, [0; 3], false),
    ] {
        let mut art = None;
        let img = rasterize_egui(960, 1220, |ui| {
            let art = art.get_or_insert_with(|| crate::pad_art::Art::new(ui.ctx()));
            let mut moving = Moving::default();
            moving.set(held, now);
            for (i, (look, _)) in LOOKS.into_iter().enumerate() {
                for (j, shoulders) in [false, true].into_iter().enumerate() {
                    let options = Options { look, players: Players::Both, shoulders, back, labels, ..Default::default() };
                    let at = Pos2::new(480.0 * j as f32, 244.0 * i as f32);
                    let rect = Rect::from_min_size(at, Vec2::new(476.0, 240.0));
                    let [r, g, b] = back;
                    ui.painter().rect_filled(rect, 0.0, Color32::from_rgb(r, g, b));
                    moving.draw(ui, rect, &options, art, later);
                }
            }
        });
        img.save(dir.join(format!("input_window_{name}.png"))).unwrap();
    }
}

#[test]
#[ignore]
fn render_ui_previews() {
    let dir = std::env::var("PODRACE_UI_SNAPSHOT_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir().join("podrace-ui-preview"));
    std::fs::create_dir_all(&dir).unwrap();

    let mut settings = settings::Settings::default();
    settings.dual_core = true;
    let img = rasterize_egui(900, 620, |ui| {
        page_body(ui, |ui| {
            network_settings(ui, &mut settings);
        });
    });
    img.save(dir.join("network_settings.png")).unwrap();

    let mut updates = settings::Settings {
        beta_updates: true,
        ..settings::Settings::default()
    };
    let img = rasterize_egui(900, 260, |ui| {
        page_body(ui, |ui| {
            let failed = update::Status::CheckFailed("http status: 504".into());
            updates_section(ui, &mut updates, &update::Install::Zip("/nowhere".into()), Some(&failed), true);
        });
    });
    img.save(dir.join("updates_settings.png")).unwrap();

    // The PC controls: a controller found, then also one gone and an action waiting.
    let mut players = std::array::from_fn(crate::pc_input::defaults);
    players[0].controller = Some(1);
    let mut seen = crate::pc_pads::Seen {
        ready: true,
        ..Default::default()
    };
    seen.pads[0] = Some(crate::pc_pads::Pad {
        vendor: 0x045e,
        held: 1 << 14,
        ..Default::default()
    });
    for (file, waiting) in [
        ("pc_controls.png", None),
        ("pc_controls_waiting.png", Some((0, 4))),
    ] {
        if waiting.is_some() {
            players[1].choose(Some(6));
            seen.pads[8] = Some(Default::default());
            seen.adapter = crate::pc_pads::Adapter::Busy;
            seen.others = vec!["USB Gamepad".into()];
        }
        let img = rasterize_egui(900, 640, |ui| {
            page_body(ui, |ui| {
                let view = PcControls {
                    port: 0,
                    players: &players,
                    seen: Some(&seen),
                    keys: Default::default(),
                    waiting,
                    linux_blocker: false,
                };
                pc_controls_card(ui, &view);
            });
        });
        img.save(dir.join(file)).unwrap();
    }

    // GameCube controllers through gc2sdl.
    seen = crate::pc_pads::Seen { ready: true, ..Default::default() };
    for pad in &mut seen.pads[..2] {
        *pad = Some(crate::pc_pads::Pad { vendor: 0x057e, product: 0x0337, gamecube: true, held: 1 << 13 });
    }
    players[0].found(&seen.pads);
    let img = rasterize_egui(900, 640, |ui| {
        page_body(ui, |ui| {
            let view = PcControls {
                port: 0,
                players: &players,
                seen: Some(&seen),
                keys: Default::default(),
                waiting: None,
                linux_blocker: false,
            };
            pc_controls_card(ui, &view);
        });
    });
    img.save(dir.join("pc_controls_gc2sdl.png")).unwrap();

    // A GameCube stick, halfway through its calibration and then with one.
    let mut rolling = crate::pc_stick::Rolling::new(5, true);
    let began = std::time::Instant::now();
    for ms in (0..700).step_by(16) {
        rolling.feed([900, -600], began + std::time::Duration::from_millis(ms));
    }
    for degrees in 0..380 {
        let (y, x) = (degrees as f32).to_radians().sin_cos();
        let off = (degrees as f32).rem_euclid(45.0) - 22.5;
        let far = 21_000.0 / off.to_radians().cos() * if degrees > 120 && degrees < 240 { 0.85 } else { 1.0 };
        rolling.feed([900 + (x * far) as i16, -600 + (y * far) as i16], began);
    }
    let shape = crate::pc_stick::Shape { rest: rolling.rest.unwrap(), ways: rolling.ways().map(Option::unwrap) };
    // The same after another turn, when it asks for the first notch.
    let mut notch = crate::pc_stick::Rolling::new(5, true);
    for ms in (0..700).step_by(16) {
        notch.feed([900, -600], began + std::time::Duration::from_millis(ms));
    }
    for degrees in 0..740 {
        let (y, x) = (degrees as f32).to_radians().sin_cos();
        let far = 21_000.0 / ((degrees as f32).rem_euclid(45.0) - 22.5).to_radians().cos();
        notch.feed([900 + (x * far) as i16, -600 + (y * far) as i16], began);
    }
    let img = rasterize_egui(900, 1560, |ui| {
        page_body(ui, |ui| {
            use super::stick_card::{stick_card, DeadView, StickView};
            let mut show = |saved, another, rolling, now, percent| {
                let dead = DeadView { percent, usual: 24, least: 5, full: 0.7, about: "How far you push the stick before it counts." };
                let keeps = "It stays with this controller's port.";
                ui.push_id(ui.next_auto_id(), |ui| {
                    stick_card(ui, &StickView { saved, another, rolling, now: Some(now), dead, keeps });
                });
            };
            show(None, false, None, [900, -600], 24);
            show(None, false, Some(&rolling), [21_000, 6_000], 24);
            show(None, false, Some(&notch), [900, 9_000], 24);
            show(Some(&shape), false, None, [900, -600], 38);
            show(Some(&shape), true, None, [900, -600], 24);
        });
    });
    img.save(dir.join("pc_stick.png")).unwrap();
    let img = rasterize_egui(900, 460, |ui| {
        page_body(ui, |ui| {
            section(ui, |ui| {
                super::pc_display::pc_display_options(ui, &mut settings::Settings::default(), "Game default", None, None);
                pc_volume(ui, &mut settings::Settings { pc_volume: Some(60), ..Default::default() });
            });
        });
    });
    img.save(dir.join("pc_volume.png")).unwrap();
    let img = rasterize_egui(900, 460, |ui| {
        page_body(ui, |ui| {
            section(ui, |ui| {
                let mut s = settings::Settings { pc_windowed: true, pc_window_place: Some(3), ..Default::default() };
                super::pc_display::pc_display_options(ui, &mut s, "Game default", None, None);
            });
        });
    });
    img.save(dir.join("pc_window.png")).unwrap();
    let img = rasterize_egui(900, 1000, |ui| {
        page_body(ui, |ui| {
            let wine = pc::own_wine::Status::Downloading("11.23".into());
            use pc::wayland::Effect;
            for (effect, pc_windowed, wine) in
                [(Effect::Sharper, false, None), (Effect::SizeMayBeWrong, false, Some(&wine)), (Effect::Same, true, Some(&wine))]
            {
                ui.push_id(pc_windowed as u8 + 2 * wine.is_some() as u8, |ui| section(ui, |ui| {
                    let mut s = settings::Settings { pc_wayland: wine.is_some(), pc_windowed, ..Default::default() };
                    super::pc_display::pc_display_options(ui, &mut s, "Game default", Some(effect), wine);
                }));
            }
        });
    });
    img.save(dir.join("pc_wayland.png")).unwrap();

    let user = std::env::temp_dir().join(format!("podrace-ui-keys-{}", std::process::id()));
    controls::reset_defaults(&user).unwrap();
    controls::set_key(&user, 1, "D-Pad/Up", None).unwrap();
    let bindings = controls::port_bindings(&user, 1);
    let img = rasterize_egui(900, 700, |ui| {
        page_body(ui, |ui| {
            controllers_card(
                ui,
                PortView {
                    port: 1,
                    bindings: &bindings,
                    other_gamepad: Some(1),
                    shared_keys: vec!["M".into(), "P".into()],
                    adapter: AdapterSeen::Missing,
                    waiting: Some("Buttons/Start"),
                },
            );
        });
    });
    img.save(dir.join("controls_keyboard.png")).unwrap();
    controls::set_gamepad(&user, 2, 0).unwrap();
    let bindings = controls::port_bindings(&user, 2);
    let img = rasterize_egui(900, 260, |ui| {
        page_body(ui, |ui| {
            controllers_card(
                ui,
                PortView {
                    port: 2,
                    bindings: &bindings,
                    other_gamepad: Some(0),
                    shared_keys: Vec::new(),
                    adapter: AdapterSeen::Found,
                    waiting: None,
                },
            );
        });
    });
    img.save(dir.join("controls_port2_adapter.png")).unwrap();
    let _ = std::fs::remove_dir_all(&user);

    // The Controls page's GameCube adapter card, in each state.
    let wa = |filtered: bool, interval: Option<u32>| adapter::WindowsAdapter {
        filtered,
        interval,
        driver: Some("WinUSB".into()),
        started: true,
    };
    let file = |version: &str, description: &str| adapter::DriverFile {
        version: version.into(),
        description: description.into(),
    };
    let cases: Vec<(&str, adapter::Status, Option<u32>, AdapterBusy)> = vec![
        (
            "adapter_win_fresh.png",
            adapter::Status::Windows(adapter::Windows {
                driver: None,
                service: adapter::Service::Missing,
                adapters: vec![adapter::WindowsAdapter {
                    driver: None,
                    started: false,
                    ..wa(false, None)
                }],
            }),
            None,
            AdapterBusy::default(),
        ),
        (
            "adapter_win_1000.png",
            adapter::Status::Windows(adapter::Windows {
                driver: Some(file(adapter::BUNDLED_VERSION, "Base Version")),
                service: adapter::Service::Running,
                adapters: vec![wa(true, Some(1))],
            }),
            None,
            AdapterBusy::default(),
        ),
        (
            "adapter_win_old.png",
            adapter::Status::Windows(adapter::Windows {
                driver: Some(file("1.2.0.0", "USB Mouse Rate Adjuster Lower Filter")),
                service: adapter::Service::Running,
                adapters: vec![wa(true, Some(2))],
            }),
            None,
            AdapterBusy {
                applying: false,
                game: true,
            },
        ),
        (
            "adapter_win_broken.png",
            adapter::Status::Windows(adapter::Windows {
                driver: None,
                service: adapter::Service::Missing,
                adapters: vec![adapter::WindowsAdapter {
                    started: false,
                    ..wa(true, Some(1))
                }],
            }),
            None,
            AdapterBusy::default(),
        ),
        (
            "adapter_win_unplugged.png",
            adapter::Status::Windows(adapter::Windows::default()),
            None,
            AdapterBusy::default(),
        ),
        (
            "adapter_linux.png",
            adapter::Status::Linux(adapter::Linux {
                adapters: vec![adapter::LinuxAdapter {
                    port: "3-2".into(),
                    hz: Some(1000),
                }],
                module: true,
                installed: adapter::Installed::Yes,
                module_interval: Some(1),
            }),
            None,
            AdapterBusy::default(),
        ),
        (
            "adapter_linux_stock.png",
            adapter::Status::Linux(adapter::Linux {
                adapters: vec![adapter::LinuxAdapter {
                    port: "1-4".into(),
                    hz: Some(125),
                }],
                module: false,
                installed: adapter::Installed::No,
                module_interval: None,
            }),
            None,
            AdapterBusy::default(),
        ),
        (
            "adapter_linux_restart.png",
            adapter::Status::Linux(adapter::Linux {
                adapters: vec![adapter::LinuxAdapter {
                    port: "3-2".into(),
                    hz: Some(125),
                }],
                module: false,
                installed: adapter::Installed::OtherKernel,
                module_interval: None,
            }),
            None,
            AdapterBusy::default(),
        ),
    ];
    for (name, status, choice, busy) in cases {
        let mut choice = choice;
        let img = rasterize_egui(900, 420, |ui| {
            page_body(ui, |ui| {
                adapter_card(ui, &status, &mut choice, busy);
            });
        });
        img.save(dir.join(name)).unwrap();
    }

    let sample_replays = vec![
        replays::Replay {
            path: std::path::PathBuf::from("/tmp/2026-12-07_012000.podrace"),
            meta: replays::Meta {
                version: VERSION.into(),
                link_compat: Some(podrace_proto::LINK_COMPAT),
                started: 1_796_606_400,
                partner: "Alex".into(),
                codes: true,
                dual_core: true,
                ..Default::default()
            },
            frames: 60 * (24 * 60 + 18),
            length: None,
            size: 214 * 1024,
            progress: Some(replays::Progress {
                new_game: true,
                furthest: 40,
            }),
            code_names: Vec::new(),
            attempts: Vec::new(),
            check: None,
            check_part: None,
            on_card: false,
            ..Default::default()
        },
        replays::Replay {
            path: std::path::PathBuf::from("/tmp/2026-12-07_011900.podrace"),
            meta: replays::Meta {
                version: VERSION.into(),
                link_compat: Some(podrace_proto::LINK_COMPAT),
                started: 1796606340,
                partner: "Alex".into(),
                dual_core: true,
                ..Default::default()
            },
            frames: 3120,
            length: None,
            size: 430080,
            progress: Some(replays::Progress {
                new_game: true,
                furthest: 2,
            }),
            code_names: Vec::new(),
            attempts: Vec::new(),
            check: None,
            check_part: None,
            on_card: false,
            ..Default::default()
        },
        replays::Replay {
            path: std::path::PathBuf::from("/tmp/2026-12-07_011730.podrace"),
            meta: replays::Meta {
                version: VERSION.into(),
                link_compat: Some(podrace_proto::LINK_COMPAT),
                started: 1796606250,
                partner: "Alex".into(),
                dual_core: true,
                ..Default::default()
            },
            frames: 4260,
            length: None,
            size: 446464,
            progress: Some(replays::Progress {
                new_game: true,
                furthest: 2,
            }),
            code_names: Vec::new(),
            attempts: Vec::new(),
            check: None,
            check_part: None,
            on_card: false,
            ..Default::default()
        },
        replays::Replay {
            path: std::path::PathBuf::from("/tmp/2026-12-07_004500.podrace"),
            meta: replays::Meta {
                version: VERSION.into(),
                link_compat: Some(podrace_proto::LINK_COMPAT),
                started: 1_796_604_300,
                solo: true,
                ..Default::default()
            },
            frames: 60 * (63 * 60 + 5),
            length: None,
            size: 482 * 1024,
            progress: None,
            code_names: Vec::new(),
            attempts: Vec::new(),
            check: None,
            check_part: None,
            on_card: false,
            ..Default::default()
        },
    ];
    let temp = tempfile::tempdir().unwrap();
    let mut app = previews::app(temp.path(), true);
    app.open_folds.insert(sample_replays[1].path.clone().into());
    app.replays = Some(sample_replays);
    let img = rasterize_egui(860, 1050, |ui| app.replays_page(ui));
    img.save(dir.join("replays.png")).unwrap();

    eprintln!("Wrote previews to {}", dir.display());
}

#[test]
fn pc_replay_card_shows_incompatible_warning_and_fits_width() {
    let incompatible = pc_replays::PcReplay {
        path: std::path::PathBuf::from("/tmp/2026-12-07_010203.podrace-pc"),
        meta: pc_replays::PcMeta {
            game: podrace_proto::PC_JP_1_0.into(),
            version: "0.7.10".into(),
            link_compat: Some(pc_replays::FIRST_PLAYABLE_COMPAT - 1),
            started: 1_796_606_400,
            room: "ABCD".into(),
            seat: 0,
            me: "Ellie".into(),
            partner: "A runner with an exceptionally long display name".into(),
            solo: false,
            all_effects: true,
            delay: 2,
            exe_sha256: pc::JP_SHA256.into(),
            commit: String::new(),
            session: 0,
            start: String::new(),
            practice: false,
        },
        mods: vec![crate::mods::Used { id: crate::mods::BABY_MENU.into(), name: "Baby menu".into(), version: "1.0".into(), changes_game: true, seats: vec![0, 1], ..Default::default() }],
        frames: 60 * 95,
        hashes: 190,
        size: 24_576,
        format_version: pc_replays::FORMAT_VERSION,
        truncated: true,
        desynced: true,
        repairs: 2,
        ..Default::default()
    };
    let texts = rendered_text(600.0, 480.0, |ui| {
        let mut open = crate::StartFrom {
            key: incompatible.path.clone().into(),
            chapter: None,
            rooms: Vec::new(),
            room_times: Vec::new(),
            time_text: String::new(),
        };
        replay_card(ui, &RunCard::pc(&incompatible, None, None), 0, None, true, None, Some(&mut open));
    });
    assert!(texts.iter().any(|(t, _)| t.contains("Incompatible version")));
    assert!(texts.iter().any(|(t, _)| t.contains("Incomplete")));
    assert!(texts.iter().any(|(t, _)| t.contains("Desynced, repaired 2 times")));
    assert!(texts.iter().any(|(t, _)| t == "Can't be played here" || t.starts_with("Older version")));
    assert!(texts.iter().any(|(t, _)| t.starts_with("Ellie with A runner")));
    assert!(texts.iter().any(|(t, _)| t.contains("Made by an older version")));
    // The release that made it is one click away.
    let offer = format!("Get Podrace {}", incompatible.meta.version);
    assert!(texts.iter().any(|(t, _)| *t == offer), "{texts:?}");
    for (text, rect) in &texts {
        assert!(
            rect.right() <= 600.0 - 40.0 - 20.0 + 1.0,
            "PC replay card text overflowed: {text:?} {rect:?}"
        );
    }
}

#[test]
fn linux_setup_banners_wrap_and_fit_width() {
    let ctx = egui::Context::default();
    style(&ctx);
    let report = pc_linux::SetupReport {
        wayland: None,
        ready: true,
        getting_wine: None,
        wine_version: Some("wine-9.0".into()),
        blocker: Some(
            "Wine isn't installed. Enable 32-bit packages and install wine and wine32.".into(),
        ),
        warnings: vec![
            "No 32-bit Vulkan graphics driver was found. DXVK won't run without it, so the \
             game will fall back to Wine's slower built-in Direct3D. Enable multilib and \
             install lib32-vulkan-icd-loader with lib32-vulkan-radeon (AMD), \
             lib32-vulkan-intel (Intel) or lib32-nvidia-utils (NVIDIA)."
                .into(),
        ],
        installs: Vec::new(),
    };
    let raw = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(760.0, 400.0))),
        ..Default::default()
    };
    let mut shapes = Vec::new();
    for _ in 0..2 {
        let mut out = ctx.run_ui(raw.clone(), |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                page_body(ui, |ui| {
                    let _ = linux_setup_banners(ui, &report);
                });
            });
        });
        out.textures_delta.clear();
        shapes = out.shapes;
    }
    let texts = shape_texts(&shapes);
    assert!(texts.iter().any(|(t, _)| t.contains("Wine isn't installed")));
    assert!(texts.iter().any(|(t, _)| t.contains("32-bit Vulkan graphics driver")));
    assert!(texts.iter().any(|(t, _)| t == "Check again"));
    for (text, rect) in &texts {
        assert!(
            rect.right() <= 760.0 - 40.0 + 1.0,
            "Linux setup banner text overflowed: {text:?} {rect:?}"
        );
    }
}

/// Tab reaches everything on a page, and brings it into a window of the smallest size.
#[test]
fn every_page_follows_the_keyboard() {
    use crate::RoomMode;
    let dir = tempfile::tempdir().unwrap();
    let mut wrong = Vec::new();
    for pc in [false, true] {
        for page in [Page::Play, Page::Replays, Page::Mods, Page::Controls, Page::Settings] {
            for room in [false, true] {
                if room && page != Page::Play {
                    continue;
                }
                let mut app = previews::app(&dir.path().join(format!("{page:?}{pc}{room}")), true);
                app.settings.play_pc = pc;
                if room {
                    previews::enter_room(&mut app, if pc { RoomMode::Pc } else { RoomMode::GameCube }, 0, true);
                    app.room_options = true;
                } else {
                    app.page = page;
                }
                let ctx = egui::Context::default();
                style(&ctx);
                ctx.all_styles_mut(|s| s.scroll_animation = egui::style::ScrollAnimation::none());
                let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(820.0, 560.0));
                let mut frame = |events: Vec<egui::Event>| {
                    let raw = egui::RawInput { screen_rect: Some(screen), events, ..Default::default() };
                    let mut out = ctx.run_ui(raw, |ui| {
                        egui::CentralPanel::default().frame(egui::Frame::new()).show(ui, |ui| app.draw(ui));
                    });
                    out.textures_delta.clear();
                };
                for _ in 0..3 {
                    frame(vec![]);
                }
                let mut seen = Vec::new();
                for _ in 0..200 {
                    frame(vec![egui::Event::Key {
                        key: egui::Key::Tab,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: Default::default(),
                    }]);
                    for _ in 0..3 {
                        frame(vec![]);
                    }
                    let Some(id) = ctx.memory(|m| m.focused()) else { continue };
                    if seen.contains(&id) {
                        break;
                    }
                    seen.push(id);
                    let rect = ctx.read_response(id).unwrap().rect;
                    if rect.height() < 500.0 && !screen.expand(1.0).contains_rect(rect) {
                        wrong.push(format!("{page:?} pc={pc} room={room}: number {} at {rect:?}", seen.len()));
                    }
                }
                println!("{page:?} pc={pc} room={room}: {}", seen.len());
                assert!(seen.len() > 8, "{page:?} pc={pc} room={room}: only {}", seen.len());
            }
        }
    }
    assert!(wrong.is_empty(), "{} out of view:\n{}", wrong.len(), wrong.join("\n"));
}

#[test]
fn a_gamepads_stick_is_kept_until_another_one_is_set_up() {
    use super::gc_stick::set_gamepad_stick;
    let user = tempfile::tempdir().unwrap();
    let user = user.path();
    controls::reset_defaults(user).unwrap();
    let mut settings = settings::Settings::default();
    let shape = |rest| crate::pc_stick::Shape {
        rest,
        ways: [[9, 0], [9, 9], [0, 9], [-9, 9], [-9, 0], [-9, -9], [0, -9], [9, -9]].map(|way| way.map(|v: i16| v * 3000)),
    };
    // From a Dolphin, before Podrace knew which gamepad it was for.
    controls::set_stick(user, 1, Some(&shape([900, 0]))).unwrap();
    let imported = controls::port_lines(user, 1);
    set_gamepad_stick(&mut settings, user, 1, "A", None, Some(30)).unwrap();
    let kept = &settings.gc_gamepad_sticks[&1];
    assert_eq!((kept.gamepad.as_str(), kept.shape), ("A", None));
    assert_eq!(controls::stick(user, 1), controls::Stick { calibrated: true, dead: 30 });
    set_gamepad_stick(&mut settings, user, 1, "A", None, Some(15)).unwrap();
    assert_eq!(controls::port_lines(user, 1), imported);
    // Another one's dead zone doesn't come with the first one's calibration.
    set_gamepad_stick(&mut settings, user, 1, "B", None, Some(20)).unwrap();
    assert_eq!(settings.gc_gamepad_sticks[&1].gamepad, "B");
    assert_eq!(controls::stick(user, 1), controls::Stick { calibrated: false, dead: 20 });
    set_gamepad_stick(&mut settings, user, 1, "B", Some(Some(shape([0, 0]))), None).unwrap();
    assert_eq!(controls::stick(user, 1), controls::Stick { calibrated: true, dead: 20 });
    assert_eq!(settings.gc_gamepad_sticks[&1].shape, Some(shape([0, 0])));
    set_gamepad_stick(&mut settings, user, 1, "B", Some(None), Some(15)).unwrap();
    assert!(settings.gc_gamepad_sticks.is_empty());
}
