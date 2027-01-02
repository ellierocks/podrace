// SPDX-License-Identifier: GPL-2.0-or-later
//! The PC game on Wine's own Wayland driver instead of through XWayland. Anyone on Wayland may choose it, and this
//! finds out what to tell them about it.
//!
//! On a scaled desktop some compositors tell X11 programs that the screen is smaller than it is, and stretch what
//! they draw. The game is sharp there only on Wayland. Elsewhere the two look and time the same
//! (docs/pc-measurements.md).
//!
//! Wine asks for fullscreen without saying on which screen, and has already picked the size by then. If the desktop
//! picks another screen, the picture is cut off or too small. That can happen only where screens differ in size.

/// What choosing Wayland does on this desktop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    /// XWayland's picture is stretched here, and this one isn't.
    Sharper,
    /// Fullscreen may get the size of another screen.
    SizeMayBeWrong,
    /// Nothing to see, or the desktop didn't say.
    Same,
}

fn set(var: &str) -> bool {
    std::env::var_os(var).is_some_and(|v| !v.is_empty())
}

/// A Wayland desktop that X11 programs can't use, so that Wine uses its Wayland driver whatever anybody chose.
pub fn alone() -> bool {
    cfg!(all(target_os = "linux", not(test))) && set("WAYLAND_DISPLAY") && !set("DISPLAY")
}

/// Whether there's a choice: a Wayland desktop that X11 programs can use too.
pub fn offered() -> bool {
    cfg!(target_os = "linux") && set("WAYLAND_DISPLAY") && set("DISPLAY")
}

/// None where it isn't `offered`.
pub fn effect() -> Option<Effect> {
    if !offered() {
        return None;
    }
    #[cfg(target_os = "linux")]
    return Some(desktop::screens().zip(desktop::x11_screens()).map_or(Effect::Same, |(screens, x11)| judge(&screens, &x11)));
    #[cfg(not(target_os = "linux"))]
    None
}

/// The desktop's screens as a Wine on X11 or Wayland finds them when it starts: their places, sizes, rates and which one
/// is the main one. Only to compare with another time. Takes about a millisecond.
#[cfg_attr(not(target_os = "linux"), allow(unused_variables))]
pub fn layout(on_wayland: bool) -> String {
    #[cfg(target_os = "linux")]
    return format!("{:?}", if on_wayland { desktop::wayland_layout() } else { desktop::x11_layout() });
    #[cfg(not(target_os = "linux"))]
    String::new()
}

/// `screens` are their real pixels, turned as the screens are. `x11` is how large X11 programs are told they are.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn judge(screens: &[(i32, i32)], x11: &[(i32, i32)]) -> Effect {
    let Some(&(width, height)) = screens.first() else { return Effect::Same };
    if screens.iter().any(|s| *s != (width, height)) {
        return Effect::SizeMayBeWrong;
    }
    // Sizes are rounded.
    let smaller = |&(w, h): &(i32, i32)| f64::from(w) * 1.01 < f64::from(width) && f64::from(h) * 1.01 < f64::from(height);
    if x11.iter().any(smaller) { Effect::Sharper } else { Effect::Same }
}

#[cfg(target_os = "linux")]
mod desktop {
    use wayland_client::globals::{registry_queue_init, GlobalListContents};
    use wayland_client::protocol::{wl_output, wl_registry};
    use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, WEnum};
    use x11rb::protocol::randr::ConnectionExt as _;

    #[derive(Clone, Copy, Default)]
    struct Screen {
        mode: (i32, i32),
        sideways: bool,
    }

    #[derive(Default)]
    struct Found(Vec<Screen>, String);

    pub fn x11_layout() -> Option<String> {
        std::env::var_os("DISPLAY").filter(|v| !v.is_empty())?;
        let (x11, screen) = x11rb::connect(None).ok()?;
        let root = x11rb::connection::Connection::setup(&x11).roots.get(screen)?.root;
        let monitors = x11.randr_get_monitors(root, true).ok()?.reply().ok()?.monitors;
        let has = x11.randr_get_screen_resources_current(root).ok()?.reply().ok()?;
        let asked: Vec<_> = has.crtcs.iter().filter_map(|&crtc| x11.randr_get_crtc_info(crtc, 0).ok()).collect();
        let parts: Vec<_> = asked.into_iter().filter_map(|answer| answer.reply().ok()).collect();
        let parts: Vec<_> = parts.iter().map(|p| (p.x, p.y, p.width, p.height, p.mode, p.rotation)).collect();
        let rates: Vec<_> = has.modes.iter().map(|m| (m.id, m.width, m.height, m.dot_clock, m.htotal, m.vtotal)).collect();
        let monitors: Vec<_> = monitors.iter().map(|m| (m.name, m.primary, m.x, m.y, m.width, m.height)).collect();
        Some(format!("{monitors:?} {parts:?} {rates:?}"))
    }

    pub fn wayland_layout() -> Option<String> {
        found().map(|(_, found)| found.1)
    }

    /// The root window isn't always as large as they are together, and Wine goes by these too.
    pub fn x11_screens() -> Option<Vec<(i32, i32)>> {
        std::env::var_os("DISPLAY").filter(|v| !v.is_empty())?;
        let (x11, screen) = x11rb::connect(None).ok()?;
        let root = x11rb::connection::Connection::setup(&x11).roots.get(screen)?.root;
        let answer = x11.randr_get_monitors(root, true).ok()?.reply().ok()?;
        Some(answer.monitors.iter().map(|m| (m.width.into(), m.height.into())).collect())
    }

    /// None without Wayland, or if it lacks what Wine needs to be sharp on a scaled desktop.
    pub fn screens() -> Option<Vec<(i32, i32)>> {
        let (listed, found) = found()?;
        for needed in ["wp_viewporter", "wp_fractional_scale_manager_v1"] {
            listed.iter().find(|interface| *interface == needed)?;
        }
        Some(found.0.iter().map(|s| if s.sideways { (s.mode.1, s.mode.0) } else { s.mode }).collect())
    }

    /// What the desktop can do, and its screens.
    fn found() -> Option<(Vec<String>, Found)> {
        std::env::var_os("WAYLAND_DISPLAY").filter(|v| !v.is_empty())?;
        let connection = Connection::connect_to_env().ok()?;
        let (globals, mut queue) = registry_queue_init::<Found>(&connection).ok()?;
        let listed = globals.contents().clone_list();
        let mut found = Found::default();
        for output in listed.iter().filter(|g| g.interface == wl_output::WlOutput::interface().name) {
            let version = output.version.min(2);
            let _: wl_output::WlOutput = globals.registry().bind(output.name, version, &queue.handle(), found.0.len());
            found.0.push(Screen::default());
        }
        queue.roundtrip(&mut found).ok()?;
        Some((listed.into_iter().map(|g| g.interface).collect(), found))
    }

    impl Dispatch<wl_output::WlOutput, usize> for Found {
        fn event(
            found: &mut Self, _: &wl_output::WlOutput, event: wl_output::Event, nth: &usize, _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            use wl_output::{Event, Mode, Transform};
            found.1 += &format!("{nth} {event:?} ");
            let screen = &mut found.0[*nth];
            match event {
                Event::Geometry { transform: WEnum::Value(turned), .. } => {
                    screen.sideways =
                        matches!(turned, Transform::_90 | Transform::_270 | Transform::Flipped90 | Transform::Flipped270);
                }
                Event::Mode { flags: WEnum::Value(flags), width, height, .. } if flags.contains(Mode::Current) => {
                    screen.mode = (width, height);
                }
                _ => {}
            }
        }
    }

    impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Found {
        fn event(
            _: &mut Self, _: &wl_registry::WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sharper_only_where_x11_programs_are_stretched() {
        // Hyprland at 160%, which tells them the scaled size, and KWin at 150%, which tells them the real one.
        assert_eq!(judge(&[(1280, 720)], &[(800, 450)]), Effect::Sharper);
        assert_eq!(judge(&[(3840, 2160)], &[(3840, 2160)]), Effect::Same);
        // Rounded, and a desktop that draws them at 200% on a screen with 150%.
        assert_eq!(judge(&[(2560, 1440)], &[(2559, 1440)]), Effect::Same);
        assert_eq!(judge(&[(3840, 2160)], &[(5120, 2880)]), Effect::Same);
        assert_eq!(judge(&[], &[]), Effect::Same);
        assert_eq!(judge(&[(0, 0)], &[(0, 0)]), Effect::Same);
    }

    #[test]
    fn screens_of_different_sizes_get_a_warning() {
        let scaled = (1920, 1080);
        assert_eq!(judge(&[(3840, 2160); 2], &[scaled, scaled]), Effect::Sharper);
        // The second one isn't scaled.
        assert_eq!(judge(&[(3840, 2160); 2], &[scaled, (3840, 2160)]), Effect::Sharper);
        assert_eq!(judge(&[(3840, 2160), (1920, 1080)], &[scaled, scaled]), Effect::SizeMayBeWrong);
        assert_eq!(judge(&[(3840, 2160), (2160, 3840)], &[scaled, (1080, 1920)]), Effect::SizeMayBeWrong);
    }

    /// Asks the desktop it runs on.
    #[test]
    #[ignore = "needs a Wayland desktop"]
    #[cfg(target_os = "linux")]
    fn what_this_desktop_says() {
        eprintln!("{:?} x11 {:?} effect {:?}", desktop::screens(), desktop::x11_screens(), effect());
        for on_wayland in [false, true] {
            let began = std::time::Instant::now();
            let layout = layout(on_wayland);
            eprintln!("{layout} in {:?}", began.elapsed());
            assert_eq!(layout, self::layout(on_wayland));
        }
    }
}
