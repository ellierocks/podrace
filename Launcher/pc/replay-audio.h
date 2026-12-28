// SPDX-License-Identifier: GPL-2.0-or-later
#pragma once
#include <windows.h>

// The game's two streams, with the tagged arguments used to open each one.
// Never keep the file handle, thread or DirectSound buffers in an image.
typedef struct {
    DWORD args[11], volume;
    BOOL stopped, adjusted;
} ReplayStream;
typedef struct {
    ReplayStream slots[2];
} ReplayAudio;

extern ReplayAudio replay_audio;
BOOL replay_audio_install(void);
void replay_audio_never(void); // Before the game starts.
void replay_audio_silence(void);
void replay_audio_resume(void);
