// SPDX-License-Identifier: GPL-2.0-or-later

#include <gtest/gtest.h>

#include "VideoCommon/FrameDumpFFMpeg.h"

// Podrace is released without FFmpeg. A replay's video still takes its pictures from the frame
// dumper, and the launcher places each by its time.
#if !defined(HAVE_FFMPEG)
TEST(FrameDump, KeepsAPicturesTimeWithoutFFmpeg)
{
  const FrameState state = FFMpegFrameDump().FetchState(49552074, 7);
  EXPECT_EQ(state.ticks, 49552074u);
  EXPECT_EQ(state.frame_number, 7);
}
#endif
