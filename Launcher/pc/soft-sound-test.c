// SPDX-License-Identifier: GPL-2.0-or-later
#include <assert.h>
#include "soft-sound.c"

BOOL patch(DWORD address, const BYTE *stock, const BYTE *patched, size_t size) {
    (void)address, (void)stock, (void)patched, (void)size;
    return TRUE;
}
BOOL redirect(BYTE *site, DWORD target, void *hook) {
    (void)site, (void)target, (void)hook;
    return TRUE;
}

// A sound of `count` samples that rise from `first`, as the game makes one.
static IDirectSoundBuffer *make(unsigned channels, unsigned bits, unsigned rate, unsigned count, int first) {
    WAVEFORMATEX format = {WAVE_FORMAT_PCM, (WORD)channels, rate, rate * channels * bits / 8,
                           (WORD)(channels * bits / 8), (WORD)bits, 0};
    DSBUFFERDESC wanted = {sizeof(wanted), DSBCAPS_CTRLVOLUME | DSBCAPS_CTRLPAN | DSBCAPS_CTRLFREQUENCY,
                           count * format.nBlockAlign, 0, &format, {0}};
    IDirectSoundBuffer *b;
    void *one, *two;
    DWORD n1, n2;
    assert(sound.lpVtbl->CreateSoundBuffer(&sound, &wanted, &b, NULL) == DS_OK);
    assert(b->lpVtbl->Lock(b, 0, 0, &one, &n1, &two, &n2, DSBLOCK_ENTIREBUFFER) == DS_OK);
    assert(n1 == count * format.nBlockAlign && !two && !n2);
    for (unsigned i = 0; i < count * channels; ++i) {
        int value = first + (int)(i / channels) * 10 + (int)(i % channels);
        if (bits == 8)
            ((BYTE *)one)[i] = (BYTE)(value / 256 + 128);
        else
            ((int16_t *)one)[i] = (int16_t)value;
    }
    assert(b->lpVtbl->Unlock(b, one, n1, two, n2) == DS_OK);
    return b;
}

static DWORD status(IDirectSoundBuffer *b) {
    DWORD now;
    assert(b->lpVtbl->GetStatus(b, &now) == DS_OK);
    return now;
}

static uint64_t times[4];
static unsigned counts[4], blocks;
static void got(const int16_t *samples, unsigned count, uint64_t ns) {
    (void)samples;
    times[blocks] = ns;
    counts[blocks++] = count;
}

int main(void) {
    InitializeCriticalSection(&lock);
    int16_t out[SOFT_BLOCK][2];

    // At the video's own rate, a mono sound comes out as it is on both sides, and then it's over.
    IDirectSoundBuffer *plain = make(1, 16, SOFT_RATE, 100, 1000);
    mix(out, 10);
    assert(!out[0][0] && !out[9][1] && !status(plain));
    assert(plain->lpVtbl->Play(plain, 0, 0, 0) == DS_OK && status(plain) == DSBSTATUS_PLAYING);
    mix(out, 60);
    for (int i = 0; i < 60; ++i)
        assert(out[i][0] == 1000 + i * 10 && out[i][1] == out[i][0]);
    DWORD at;
    assert(plain->lpVtbl->GetCurrentPosition(plain, &at, NULL) == DS_OK && at == 120);
    mix(out, 60);
    assert(out[39][0] == 1990 && !out[41][0] && !out[59][0] && !status(plain));

    // A copy has the same samples and its own place in them. Quieter by 20 dB is a tenth.
    IDirectSoundBuffer *copy;
    assert(sound.lpVtbl->DuplicateSoundBuffer(&sound, plain, &copy) == DS_OK);
    assert(copy->lpVtbl->SetVolume(copy, -2000) == DS_OK && copy->lpVtbl->Play(copy, 0, 0, 0) == DS_OK);
    mix(out, 10);
    assert(out[0][0] == 100 && out[5][1] == 105 && !status(plain));
    assert(copy->lpVtbl->Stop(copy) == DS_OK && !status(copy));
    assert(!copy->lpVtbl->Release(copy));

    // Stereo keeps its sides, and all the way to one side leaves the other silent.
    IDirectSoundBuffer *wide = make(2, 16, SOFT_RATE, 50, 2000);
    assert(wide->lpVtbl->Play(wide, 0, 0, DSBPLAY_LOOPING) == DS_OK);
    assert(status(wide) == (DSBSTATUS_PLAYING | DSBSTATUS_LOOPING));
    mix(out, 60);
    assert(out[3][0] == 2030 && out[3][1] == 2031);
    // It goes round. Where the end meets the start, the curve between them only passes through each.
    assert(out[49][0] == 2490 && out[50][0] == 2000 && out[59][1] == 2091);
    assert(wide->lpVtbl->SetPan(wide, DSBPAN_RIGHT) == DS_OK);
    mix(out, 4);
    assert(!out[1][0] && out[1][1] == 2111);
    assert(!wide->lpVtbl->Release(wide));

    // At half the rate each sample lasts for two, with a point between them.
    IDirectSoundBuffer *slow = make(1, 16, SOFT_RATE / 2, 40, 0);
    assert(slow->lpVtbl->Play(slow, 0, 0, 0) == DS_OK);
    mix(out, 40);
    assert(out[10][0] == 50 && out[11][0] == 55 && out[12][0] == 60);
    // The game also changes a sound's rate while it plays.
    assert(slow->lpVtbl->SetFrequency(slow, SOFT_RATE) == DS_OK);
    mix(out, 4);
    assert(out[0][0] == 200 && out[1][0] == 210);
    assert(!slow->lpVtbl->Release(slow));

    // Passed over without being heard, a sound gets to the same place, however much of it at once. And it goes on from
    // there in another game.
    IDirectSoundBuffer *heard = make(1, 16, 22050, 700, 0), *passed, *later;
    assert(sound.lpVtbl->DuplicateSoundBuffer(&sound, heard, &passed) == DS_OK);
    assert(sound.lpVtbl->DuplicateSoundBuffer(&sound, heard, &later) == DS_OK);
    for (int round = 0; round < 2; ++round) {
        DWORD loops = round ? DSBPLAY_LOOPING : 0;
        assert(heard->lpVtbl->Play(heard, 0, 0, loops) == DS_OK && passed->lpVtbl->Play(passed, 0, 0, loops) == DS_OK);
        for (unsigned i = 0, count; i < 40; ++i) {
            EnterCriticalSection(&lock);
            BOOL playing = of((void *)passed)->playing;
            of((void *)passed)->playing = FALSE;
            LeaveCriticalSection(&lock);
            mix(out, count = 1 + i * 37 % SOFT_BLOCK);
            if (playing) {
                of((void *)passed)->playing = TRUE;
                pass(of((void *)passed), count);
            }
            SoftPlaying a = soft_sound_playing(heard), b = soft_sound_playing(passed);
            assert(a.at == b.at && a.part == b.part && a.playing == b.playing && a.playing == (round || i < 9));
        }
        assert(passed->lpVtbl->Stop(passed) == DS_OK);
    }
    assert(heard->lpVtbl->SetVolume(heard, -600) == DS_OK);
    soft_sound_play_on(later, soft_sound_playing(heard));
    mix(out, 1);
    SoftPlaying first = soft_sound_playing(heard), second = soft_sound_playing(later);
    assert(!memcmp(&first, &second, sizeof(first)) && of((void *)heard)->left == of((void *)later)->left);
    assert(!heard->lpVtbl->Release(heard) && !passed->lpVtbl->Release(passed) && !later->lpVtbl->Release(later));

    // Eight bits are unsigned.
    IDirectSoundBuffer *coarse = make(1, 8, SOFT_RATE, 8, -32768);
    assert(coarse->lpVtbl->Play(coarse, 0, 0, 0) == DS_OK);
    mix(out, 2);
    assert(out[0][0] == -32768);
    assert(!coarse->lpVtbl->Release(coarse));

    // What starts during a load counts as playing, and is heard from its start once the load is over.
    soft_sound_loading(TRUE, NULL);
    assert(plain->lpVtbl->Play(plain, 0, 0, 0) == DS_OK && status(plain) == DSBSTATUS_PLAYING);
    mix(out, 20);
    assert(!out[0][0] && !out[19][0]);
    soft_sound_loading(FALSE, NULL);
    mix(out, 20);
    assert(out[0][0] == 1000 && out[19][1] == 1190);
    assert(!plain->lpVtbl->Release(plain));

    // A movie's sound comes a picture at a time, at its own rate.
    int16_t film[20][2];
    for (int i = 0; i < 20; ++i)
        film[i][0] = (int16_t)(i * 100), film[i][1] = (int16_t)(-i * 100);
    soft_sound_movie(NULL, 0, 0, 0);
    soft_sound_movie(film[0], 10, 2, SOFT_RATE / 2);
    soft_sound_movie(film[10], 10, 2, SOFT_RATE / 2);
    mix(out, 30);
    assert(out[0][0] == 0 && out[1][0] == 50 && out[2][1] == -100 && out[29][0] == 1450);
    // Closing the movie ends its sound at once, whatever was read ahead.
    soft_sound_movie(NULL, 0, 0, 0);
    mix(out, 4);
    assert(!out[0][0] && !out[3][1]);
    // A movie may be as long as it likes: what was heard makes room for more.
    for (int n = 1; n <= 12000; ++n) {
        for (int i = 0; i < 20; ++i)
            film[i][0] = film[i][1] = (int16_t)n;
        for (int i = 0; i < 5; ++i)
            soft_sound_movie(film[0], 20, 2, SOFT_RATE);
        mix(out, 100);
        // The last sample waits for the one after it.
        assert(out[0][0] == (n > 1 ? n - 1 : 1) && out[1][0] == n && (n == 1 || out[99][1] == n));
    }
    soft_sound_movie(NULL, 0, 0, 0);

    // The clock hands out what was mixed in blocks, each with its time.
    soft_sound_until(5000000000, NULL);
    assert(soft_sound_now() == 5000000000 && !soft_sound_clock().samples);
    soft_sound_until(5016000000, got);
    assert(soft_sound_clock().samples == 768 && times[0] == 5000000000 && times[1] == 5010000000 && counts[0] == 480 && counts[1] == 288);
    soft_sound_set_clock((SoftClock){1000000000, 48000}); // A second after the recording's start.
    soft_sound_until(6001000000, got);
    assert(soft_sound_clock().samples == 48048 && times[2] == 6000000000 && counts[2] == 48);
    // A load took all the time until the next step but for a sixtieth of a second, and is silent.
    soft_sound_step(6001000000, 7001000000, got);
    soft_sound_loading(TRUE, NULL);
    soft_sound_loading(FALSE, NULL);
    assert(blocks == 3 && soft_sound_now() == 7001000000 - SOFT_STEP && soft_sound_next() == 7001000000);
    return 0;
}
