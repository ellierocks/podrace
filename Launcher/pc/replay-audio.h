// SPDX-License-Identifier: GPL-2.0-or-later
#pragma once
#include <stdint.h>
#include <windows.h>

// The game's two streams, with the tagged arguments used to open each one.
// Never keep the file handle, thread or DirectSound buffers in an image.
typedef struct {
    DWORD args[11], volume;
    BOOL stopped, adjusted;
    uint32_t since, played; // The step it has played from, and for how many before it was last stopped.
} ReplayStream;
typedef struct {
    ReplayStream slots[2];
} ReplayAudio;

extern ReplayAudio replay_audio;
BOOL replay_audio_install(void);
void replay_audio_silence(void); // For a jump, which leaves all that is playing behind.
void replay_audio_pause(void);
void replay_audio_resume(void); // After either.

// Every sound that is playing and how far it is, where soft-sound.c plays them. The game that prepares keeps that with
// each moment, and one that makes a video goes on from there. What is kept lasts until the next call.
const void *replay_audio_keep(unsigned *size);
BOOL replay_audio_go_on(const void *kept, unsigned size);
