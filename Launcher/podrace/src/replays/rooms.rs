// SPDX-License-Identifier: GPL-2.0-or-later
//! A replay's markers and the rooms of its run.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum RoomKind {
    Split = 1,
    ChapterEnd = 2,
    NewGame = 3,
    RunEnd = 4,
    Continue = 5,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomSplit {
    pub start_frame: u32,
    pub end_frame: u32,
    pub level: i32,
    pub kind: RoomKind,
    pub flags: u8,
    pub name: String,
}

impl RoomSplit {
    pub fn duration_frames(&self) -> u32 {
        self.end_frame.saturating_sub(self.start_frame)
    }

    /// The same room in a run that has this much before it.
    pub fn later(self, frames: u32) -> Self {
        let end_frame = if self.end_frame == 0 { 0 } else { self.end_frame + frames };
        Self { start_frame: self.start_frame + frames, end_frame, ..self }
    }

    pub fn is_room(&self) -> bool {
        matches!(self.kind, RoomKind::Split | RoomKind::ChapterEnd)
    }
}

/// Decodes the shared binary ROOMS chunk layout used by both `.podrace` (`0x09`) and
/// `.podrace-pc` (`0x0b`).
pub fn decode_rooms(payload: &[u8]) -> Vec<RoomSplit> {
    let mut out = Vec::new();
    let mut off = 0;
    while off + 16 <= payload.len() {
        let start_frame = u32::from_le_bytes([
            payload[off],
            payload[off + 1],
            payload[off + 2],
            payload[off + 3],
        ]);
        let end_frame = u32::from_le_bytes([
            payload[off + 4],
            payload[off + 5],
            payload[off + 6],
            payload[off + 7],
        ]);
        let level = i32::from_le_bytes([
            payload[off + 8],
            payload[off + 9],
            payload[off + 10],
            payload[off + 11],
        ]);
        let kind = match payload[off + 12] {
            1 => RoomKind::Split,
            2 => RoomKind::ChapterEnd,
            3 => RoomKind::NewGame,
            4 => RoomKind::RunEnd,
            5 => RoomKind::Continue,
            _ => {
                let nlen = payload[off + 14] as usize;
                off = off.saturating_add(16 + nlen);
                continue;
            }
        };
        let flags = payload[off + 13];
        let nlen = payload[off + 14] as usize;
        off += 16;
        if off + nlen > payload.len() {
            break;
        }
        let name = String::from_utf8_lossy(&payload[off..off + nlen]).into_owned();
        off += nlen;
        out.push(RoomSplit {
            start_frame,
            end_frame,
            level,
            kind,
            flags,
            name,
        });
    }
    out
}

/// Fallback room spans derived from timeline `Level` markers for older replays that lack a ROOMS
/// chunk.
pub fn derive_rooms_from_markers(markers: &[Marker], total_frames: u32) -> Vec<RoomSplit> {
    let levels: Vec<&Marker> = markers
        .iter()
        .filter(|m| m.kind == MarkerKind::Level && m.level >= 0)
        .collect();
    let mut out = Vec::new();
    for (i, m) in levels.iter().enumerate() {
        let end = levels
            .get(i + 1)
            .map(|next| next.frame)
            .unwrap_or(total_frames)
            .max(m.frame);
        out.push(RoomSplit {
            start_frame: m.frame,
            end_frame: end,
            level: m.level,
            kind: RoomKind::Split,
            flags: 0,
            name: m.label.clone(),
        });
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum MarkerKind {
    Level,
    Load,
    Pause,
    Desync,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Marker {
    pub frame: u32,
    pub kind: MarkerKind,
    /// Level index for `Level` markers, or `-1` otherwise.
    pub level: i32,
    pub label: String,
}

pub fn format_level(level: i32) -> String {
    crate::chapters::level_label(level)
        .map(str::to_owned)
        .unwrap_or_else(|| format!("Level {level}"))
}

pub(super) fn parse_markers_chunk(body: &[u8], markers: &mut Vec<Marker>) {
    for rec in body.chunks_exact(12) {
        let frame = u32::from_le_bytes([rec[0], rec[1], rec[2], rec[3]]);
        let kind_byte = rec[4];
        let flags = rec[5];
        let value = i32::from_le_bytes([rec[8], rec[9], rec[10], rec[11]]);
        let marker = match kind_byte {
            1 => Marker {
                frame,
                kind: MarkerKind::Level,
                level: value,
                label: format_level(value),
            },
            2 if flags & 1 != 0 => Marker {
                frame,
                kind: MarkerKind::Load,
                level: -1,
                label: "Load".into(),
            },
            3 if flags & 1 != 0 => Marker {
                frame,
                kind: MarkerKind::Pause,
                level: -1,
                label: "Paused".into(),
            },
            4 => Marker {
                frame,
                kind: MarkerKind::Desync,
                level: -1,
                label: "Desync".into(),
            },
            _ => continue,
        };
        markers.push(marker);
    }
}
