// SPDX-License-Identifier: GPL-2.0-or-later
//! File dialogs that leave the window answering.
//!
//! On Linux a dialog that the window waits for stops it answering the desktop, which after a few seconds
//! offers to end Podrace. So there the dialog is opened beside the window, which greys out until the player
//! has picked. Windows and macOS keep their own dialogs' way: those keep the window alive, and macOS only
//! opens one from the window's own thread.

use std::sync::mpsc::{self, TryRecvError};

use crate::App;

/// A dialog that's open: looks for its answer and acts on it. True once there's nothing more to wait for.
pub struct Asked(Box<dyn FnMut(&mut App) -> bool>);

impl App {
    /// Opens the file dialog that `pick` shows and hands what the player picked to `then`. Nothing happens
    /// if they close it, or if one is open already.
    pub(crate) fn ask<T: Send + 'static>(
        &mut self,
        pick: impl FnOnce() -> Option<T> + Send + 'static,
        then: impl FnOnce(&mut App, T) + 'static,
    ) {
        if self.asked.is_some() {
            return;
        }
        if !cfg!(target_os = "linux") {
            if let Some(picked) = pick() {
                then(self, picked);
            }
            return;
        }
        let (answer, picked) = mpsc::channel();
        let wake = self.wake.clone();
        std::thread::spawn(move || {
            let _ = answer.send(pick());
            wake();
        });
        let mut then = Some(then);
        self.asked = Some(Asked(Box::new(move |app| match picked.try_recv() {
            Ok(picked) => {
                if let (Some(picked), Some(then)) = (picked, then.take()) {
                    then(app, picked);
                }
                true
            }
            Err(TryRecvError::Empty) => false,
            Err(TryRecvError::Disconnected) => true,
        })));
    }

    /// Acts on the open dialog's answer once it has one.
    pub(super) fn follow_dialog(&mut self) {
        if let Some(mut asked) = self.asked.take() {
            if !(asked.0)(self) && self.asked.is_none() {
                self.asked = Some(asked);
            }
        }
    }
}
