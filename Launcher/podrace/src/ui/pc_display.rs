//! Local PC display settings.

use super::settings_page::choice;
use super::*;

/// How this player's PC game is shown. `saved` names the size from the game's own options. `wayland` is what
/// that does here, if it can be chosen, and `wine` how far the Wine for it is.
pub(super) fn pc_display_options(
    ui: &mut egui::Ui,
    s: &mut settings::Settings,
    saved: &str,
    wayland: Option<pc::wayland::Effect>,
    wine: Option<&pc::own_wine::Status>,
) {
    let rates = !pc::WINE && !s.pc_windowed && !s.pc_borderless;
    ui.columns(2, |cols| {
        let mut modes = vec![(None, saved.to_owned())];
        modes.extend(
            pc::RESOLUTIONS
                .iter()
                .map(|&(w, h)| (Some((w, h)), format!("{w} × {h}"))),
        );
        choice(
            &mut cols[0],
            "Resolution",
            &mut s.pc_resolution,
            modes,
            "How sharply the game draws. 640 × 480 is softer, like GameCube, and can look smoother \
             in motion. The picture is always 4:3, with black bars on a wider screen instead of \
             stretching.",
        );
        if rates {
            let mut rates = vec![(None, "Automatic (best)".to_owned())];
            rates.extend([60, 120, 144, 165, 240].map(|hz| {
                // 60 fps can't be even on the others without variable refresh.
                let note = if hz % 60 == 0 { "" } else { " (G-Sync/FreeSync only)" };
                (Some(hz), format!("{hz} Hz{note}"))
            }));
            choice(
                &mut cols[1],
                "Refresh rate",
                &mut s.pc_refresh,
                rates,
                "The game runs at 60 fps. Automatic uses G-Sync or FreeSync when it's on, and may \
                 keep your highest rate when it can't tell. If motion stutters, pick 60 Hz, or 120 \
                 or 240 if your monitor has it.",
            );
        }
    });
    ui.columns(2, |cols| {
        let mut shown = (s.pc_windowed, s.pc_borderless && !pc::WINE && !s.pc_windowed);
        let modes = [((false, false), "Fullscreen"), ((false, true), "Borderless window"), ((true, false), "Window")];
        let modes = modes.into_iter().filter(|((_, borderless), _)| !(pc::WINE && *borderless));
        choice(
            &mut cols[0],
            "Display mode",
            &mut shown,
            modes.map(|(mode, name)| (mode, name.to_owned())),
            if pc::WINE {
                "Fill the screen, or play in a window."
            } else {
                "Fullscreen responds the fastest and can match your monitor's rate to the game. A borderless window \
                 fills the screen too, switches to other programs at once and keeps the desktop's rate."
            },
        );
        (s.pc_windowed, s.pc_borderless) = shown;
        if !s.pc_windowed {
            cols[1].add_space(CHOICE_LABEL);
            setting_switch(
                &mut cols[1],
                "VSync",
                &mut s.pc_vsync,
                "Never tears. Off, it can feel a little quicker but may tear.",
            );
        } else if wayland.is_none() || !s.pc_wayland {
            // On Wayland programs can't say where their windows go.
            let places = [
                "Top left", "Top", "Top right", "Left", "Middle", "Right", "Bottom left", "Bottom", "Bottom right",
            ];
            let mut options = vec![(None, "Automatic".to_owned())];
            options.extend((1u8..).zip(places).map(|(place, name)| (Some(place), name.to_owned())));
            choice(
                &mut cols[1],
                "Window position",
                &mut s.pc_window_place,
                options,
                if pc::WINE {
                    "Where the window opens, beside the taskbar. A tiling desktop may place it itself."
                } else {
                    "Where the window opens, beside the taskbar."
                },
            );
        }
    });
    if let Some(effect) = wayland {
        use pc::wayland::Effect;
        setting_switch(
            ui,
            "Native Wayland",
            &mut s.pc_wayland,
            &wayland_description(effect),
        );
        if effect == Effect::SizeMayBeWrong && !s.pc_windowed {
            let warning = "Your screens have different sizes, so in fullscreen the picture may be too small or cut off. \
                           If it is, turn this off.";
            ui.label(RichText::new(warning).small().color(WEAK));
        }
        let note = match wine.filter(|_| s.pc_wayland) {
            Some(pc::own_wine::Status::Failed(why)) => {
                Some(format!("The game doesn't use Wayland yet: {why}. Turn this off and on to try again."))
            }
            Some(status) => status.doing(),
            None => None,
        };
        if let Some(note) = note {
            ui.label(RichText::new(note).small().color(WEAK));
        }
    }
    // Only the Wine that Podrace keeps can stay up.
    if pc::WINE && pc::own_wine::kept() {
        setting_switch(
            ui,
            "Faster resets",
            &mut s.pc_hold_wine,
            "The game is back in about 1 second instead of 2.3 after a reset (Ctrl+Shift+R), and starts as fast. Wine keeps \
             running while you use Podrace, which takes about 110 MB of memory and may use more battery.",
        );
    }
    if s.pc_windowed {
        ui.columns(2, |cols| {
            choice(
                &mut cols[0],
                "Window size",
                &mut s.pc_window_fill,
                [(false, "Same as the resolution".to_owned()), (true, "As big as fits".to_owned())],
                "As big as fits makes the window as tall as your screen allows. It's 4:3 like the picture, so it has no \
                 black bars.",
            );
            cols[1].add_space(CHOICE_LABEL);
            setting_switch(
                &mut cols[1],
                "Title bar",
                &mut s.pc_window_title_bar,
                "Off, the window is only the picture, without a title bar or border. You can't drag it then, so pick \
                 its position here.",
            );
        });
    }
}

fn wayland_description(effect: pc::wayland::Effect) -> String {
    let about = match effect {
        pc::wayland::Effect::Sharper => {
            "Your desktop stretches X11 games, so they look blocky. With this on, the game draws at your screen's \
             full resolution."
        }
        _ => "Runs the game without XWayland. On this desktop it should look and feel the same.",
    };
    format!("{about} It needs another Wine, about 75 MB to download and 700 MB on your disk.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wayland_option_says_both_download_and_disk_size() {
        for effect in [pc::wayland::Effect::Sharper, pc::wayland::Effect::Same, pc::wayland::Effect::SizeMayBeWrong] {
            let text = wayland_description(effect);
            assert!(text.contains("75 MB") && text.contains("700 MB"), "{text}");
        }
    }
}
