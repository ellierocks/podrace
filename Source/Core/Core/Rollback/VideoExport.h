// SPDX-License-Identifier: GPL-2.0-or-later

#pragma once

#include <cstddef>

#include "Common/CommonTypes.h"

// Saving a replay as a video. The launcher sets PODRACE_VIDEO=<port>:<width>x<height> beside
// ORCA_LINK_REPLAY and listens there on this computer. The replay then plays unpaced, and every
// picture and sound goes to the launcher with the time it has in the game. The launcher does the
// rest (Launcher/podrace/src/video.rs), the same for the PC game.
//
// What is sent, little endian: "PODV", u32 version (4), the pictures' rate as u32 dividend and u32
// divisor, and u64 the time it begins at in ns. Then records of
//   u8 kind, u8 stream, u16 0, u32 payload bytes, u64 time in ns, payload
//   kind 1, picture: u32 width, u32 height, both even, then the picture as NV12 for BT.709 video in
//                    video's range (Nv12.h): three eighths of the bytes that RGBA has, and what an
//                    encoder takes as it is. Its stream is 2. With stream 3 the picture itself is
//                    in the shared memory, and u32 the slot it is in comes after the size.
//   kind 2, sound:   u32 rate dividend, u32 rate divisor, then 16-bit stereo. Stream 0 is what the
//                    game mixes and stream 1 is what plays from the disc. Both play at once.
//   kind 3, the end: nothing. Its time is when the video ends. Its stream is 0 if the replay played
//                    to its end as it was recorded, and 1 if it stopped before that.
// The shared memory is the file PODRACE_VIDEO_RING, if the launcher sets that: room for a few
// pictures, one after another. Each goes into the slot after the last one's, and after the last
// slot comes the first. The launcher sends one byte back on the socket for each slot that may be
// written again, in the same order. If the file can't be used, pictures go through the socket.
// Times count from the start of the run, so that two processes playing neighbouring parts of it
// send neighbouring times, and the launcher can join them without a frame or a sample missing. A
// part's sound starts a little before its first picture and goes on a little after its end, as the
// launcher needs both sides of a sample to bring it to another rate.
namespace Rollback::VideoExport
{
// A video was asked for, whether or not it has begun.
bool Wanted();
// Between Begin and End, which run on the CPU thread.
bool Active();
void Begin(u64 ticks);
// The video ends here. The game may play on a little for the sound: its pictures from here on are
// left out, and End says this time.
void Quiet(u64 ticks);
// `whole`: the replay played to its end, and matched the recording all the way.
void End(u64 ticks, bool whole);

struct Size
{
  int width = 0;
  int height = 0;
};
Size PictureSize();

// On the frame dumper's thread. Waits for the launcher, so no picture is ever dropped.
void Picture(const u8* data, int width, int height, int stride, bool nv12, u64 ticks);
// On the CPU thread: big-endian samples, right before left, as the mixer gets them. Also before
// Begin, as the launcher needs a moment of what played before the video's first sample.
void Sound(int stream, const s16* samples, std::size_t count, u32 rate_divisor, int left_volume,
           int right_volume);
}  // namespace Rollback::VideoExport
