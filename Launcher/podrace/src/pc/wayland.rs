// SPDX-License-Identifier: GPL-2.0-or-later
//! Whether the PC game would look better on Wine's own Wayland driver than through XWayland.
//!
//! On a scaled desktop some compositors tell X11 programs that the screen is smaller than it is, and stretch what
//! they draw. The game is sharp there only on Wayland. Elsewhere the two look and time the same
//! (docs/pc-measurements.md), so Podrace doesn't offer it.
//!
//! Wine asks for fullscreen without saying on which screen, and has already picked the size by then. If the desktop
//! picks another screen, the picture is cut off or too small. So it's offered only where all screens have one size.

/// A Wayland desktop that X11 programs can't use, so that Wine uses its Wayland driver whatever anybody chose.
pub fn alone() -> bool {
    let set = |var| std::env::var_os(var).is_some_and(|v| !v.is_empty());
    cfg!(all(target_os = "linux", not(test))) && set("WAYLAND_DISPLAY") && !set("DISPLAY")
}

/// Whether to offer Wayland for fullscreen: it's sharper than XWayland here, and gets the right size.
pub fn sharper() -> bool {
    #[cfg(target_os = "linux")]
    return desktop::screens().zip(desktop::x11_screens()).is_some_and(|(screens, x11)| improves(&screens, &x11));
    #[cfg(not(target_os = "linux"))]
    false
}

/// `screens` are their real pixels, turned as the screens are. `x11` is how large X11 programs are told they are.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn improves(screens: &[(i32, i32)], x11: &[(i32, i32)]) -> bool {
    let Some(&(width, height)) = screens.first() else { return false };
    // Sizes are rounded.
    let smaller = |&(w, h): &(i32, i32)| f64::from(w) * 1.01 < f64::from(width) && f64::from(h) * 1.01 < f64::from(height);
    width > 0 && screens.iter().all(|s| *s == (width, height)) && x11.iter().any(smaller)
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
    struct Found(Vec<Screen>);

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
        std::env::var_os("WAYLAND_DISPLAY").filter(|v| !v.is_empty())?;
        let connection = Connection::connect_to_env().ok()?;
        let (globals, mut queue) = registry_queue_init::<Found>(&connection).ok()?;
        let listed = globals.contents().clone_list();
        for needed in ["wp_viewporter", "wp_fractional_scale_manager_v1"] {
            listed.iter().find(|g| g.interface == needed)?;
        }
        let mut found = Found::default();
        for output in listed.iter().filter(|g| g.interface == wl_output::WlOutput::interface().name) {
            let version = output.version.min(2);
            let _: wl_output::WlOutput = globals.registry().bind(output.name, version, &queue.handle(), found.0.len());
            found.0.push(Screen::default());
        }
        queue.roundtrip(&mut found).ok()?;
        Some(found.0.iter().map(|s| if s.sideways { (s.mode.1, s.mode.0) } else { s.mode }).collect())
    }

    impl Dispatch<wl_output::WlOutput, usize> for Found {
        fn event(
            found: &mut Self, _: &wl_output::WlOutput, event: wl_output::Event, nth: &usize, _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            use wl_output::{Event, Mode, Transform};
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
    fn offered_only_where_x11_programs_are_stretched() {
        // Hyprland at 160%, which tells them the scaled size, and KWin at 150%, which tells them the real one.
        assert!(improves(&[(1280, 720)], &[(800, 450)]));
        assert!(!improves(&[(3840, 2160)], &[(3840, 2160)]));
        // Rounded, and a desktop that draws them at 200% on a screen with 150%.
        assert!(!improves(&[(2560, 1440)], &[(2559, 1440)]));
        assert!(!improves(&[(3840, 2160)], &[(5120, 2880)]));
        assert!(!improves(&[], &[]) && !improves(&[(0, 0)], &[(0, 0)]));
    }

    #[test]
    fn not_offered_with_screens_of_different_sizes() {
        let scaled = (1920, 1080);
        assert!(improves(&[(3840, 2160); 2], &[scaled, scaled]));
        // The second one isn't scaled.
        assert!(improves(&[(3840, 2160); 2], &[scaled, (3840, 2160)]));
        assert!(!improves(&[(3840, 2160), (1920, 1080)], &[scaled, scaled]));
        assert!(!improves(&[(3840, 2160), (2160, 3840)], &[scaled, (1080, 1920)]));
    }

    /// Asks the desktop it runs on.
    #[test]
    #[ignore = "needs a Wayland desktop"]
    #[cfg(target_os = "linux")]
    fn what_this_desktop_says() {
        eprintln!("{:?} x11 {:?} sharper {}", desktop::screens(), desktop::x11_screens(), sharper());
    }
}
