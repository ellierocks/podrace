// Copyright 2008 Dolphin Emulator Project
// SPDX-License-Identifier: GPL-2.0-or-later

#pragma once

void BPInit();
void BPReload();

// Orca: while VideoCommon_IsSkippingRender(), BP and XF writes update the emulated registers and
// skip the host state worked out from them (shader constants, shader UIDs, pipeline state). That
// leaves the host state stale until VideoCommon_ResyncAfterSkipRender(). All of this is the video
// thread's.
//
// Call before a write on a skipped frame changes a register: draws what was buffered before the
// skip, while its registers and constants still match, and marks the host state stale.
void VideoCommon_BeginSkippedWrite();
// A loaded state may have been saved on a skipped frame, whose constants are stale.
void VideoCommon_MarkHostStateStale();
// Works the host state out again from the registers. Does nothing unless it is stale. The decoder
// calls it before the first BP write or primitive that isn't skipped, so nothing draws with stale
// state whichever way the skip ended.
void VideoCommon_ResyncAfterSkipRender();
