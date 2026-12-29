// SPDX-License-Identifier: GPL-2.0-or-later
#include "movie.h"
#include "link.h"
#include "pacing.h"
#include "replay.h"
#include "soft-sound.h"
#include "video.h"

#include <math.h>
#include <stdio.h>
#include <string.h>

enum { MOVIE_STEPS = 300 }; // 5 seconds. The same without the file, so that two players' games stay together.

// The start of Bink's own structure, which it documents.
typedef struct {
    uint32_t width, height, frames, at, last, rate, rate_div;
} Bink;

// A sound track of it, to read and not to play.
typedef struct {
    uint32_t rate, bits, channels, most;
} Track;

static Bink *(WINAPI *bink_open)(const char *, uint32_t);
static void(WINAPI *bink_close)(Bink *);
static int(WINAPI *bink_do_frame)(Bink *);
static void(WINAPI *bink_next_frame)(Bink *);
static int(WINAPI *bink_wait)(Bink *);
static void(WINAPI *bink_goto)(Bink *, uint32_t, int);
static int(WINAPI *bink_pause)(Bink *, int);
static int(WINAPI *bink_sound)(Bink *, int);
static int(WINAPI *bink_copy)(Bink *, void *, int, uint32_t, uint32_t, uint32_t, uint32_t);
static void(WINAPI *bink_played)(uint32_t, uint32_t *);
static Track *(WINAPI *bink_open_track)(Bink *, uint32_t);
static uint32_t(WINAPI *bink_track_data)(Track *, void *);
static void(WINAPI *bink_close_track)(Track *);

static struct {
    Bink *bink;
    char path[MAX_PATH];
    BOOL on, failed;
    unsigned step;    // Of the game's own, from 0.
    uint32_t decoded; // The picture that `bits` has, from 1.
    BOOL heard;
    IDirect3DSurface9 *bits, *shown;
    uint32_t uploaded;
    Track *track; // For a video.
    int16_t *sound;
} movie;

static BOOL find_bink(void) {
    HMODULE dll = GetModuleHandleW(L"binkw32.dll");
#define FIND(to, name) (*(FARPROC *)&(to) = GetProcAddress(dll, name))
    return dll && FIND(bink_open, "_BinkOpen@8") && FIND(bink_close, "_BinkClose@4") &&
           FIND(bink_do_frame, "_BinkDoFrame@4") && FIND(bink_next_frame, "_BinkNextFrame@4") &&
           FIND(bink_wait, "_BinkWait@4") && FIND(bink_goto, "_BinkGoto@12") && FIND(bink_pause, "_BinkPause@8") &&
           FIND(bink_sound, "_BinkSetSoundOnOff@8") && FIND(bink_copy, "_BinkCopyToBuffer@28") &&
           FIND(bink_played, "_BinkSetSoundTrack@8") && FIND(bink_open_track, "_BinkOpenTrack@8") &&
           FIND(bink_track_data, "_BinkGetTrackData@8") && FIND(bink_close_track, "_BinkCloseTrack@4");
#undef FIND
}

static BOOL open_movie(void) {
    if (movie.bink || movie.failed || !movie.path[0])
        return movie.bink != NULL;
    enum { CHOSEN_TRACKS = 0x4000 };
    if (find_bink() && video_on()) {
        // It plays none of its sound itself: a video's is read with each picture.
        bink_played(0, NULL);
        movie.bink = bink_open(movie.path, CHOSEN_TRACKS);
    } else if (find_bink()) {
        movie.bink = bink_open(movie.path, 0);
    }
    if (movie.bink && (!movie.bink->width || !movie.bink->height || !movie.bink->rate || !movie.bink->rate_div)) {
        bink_close(movie.bink);
        movie.bink = NULL;
    }
    movie.failed = !movie.bink;
    if (movie.bink && video_on() && (movie.track = bink_open_track(movie.bink, 0))) {
        movie.sound = movie.track->bits == 16 && movie.track->channels ? malloc(movie.track->most) : NULL;
        soft_sound_movie(NULL, 0, 0, 0);
    }
    movie.decoded = movie.uploaded = 0;
    movie.heard = TRUE;
    if (movie.failed)
        fprintf(stderr, "Podrace PC: can't show the opening movie\n");
    return !movie.failed;
}

void movie_lost(void) {
    if (movie.bits)
        movie.bits->lpVtbl->Release(movie.bits);
    if (movie.shown)
        movie.shown->lpVtbl->Release(movie.shown);
    movie.bits = movie.shown = NULL;
    movie.decoded = movie.uploaded = 0;
}

void movie_close(void) {
    movie_lost();
    if (movie.track) {
        bink_close_track(movie.track);
        // Bink reads its sound ahead of its pictures. None of that is heard once the movie is closed.
        soft_sound_movie(NULL, 0, 0, 0);
    }
    free(movie.sound);
    movie.track = NULL;
    movie.sound = NULL;
    if (movie.bink)
        bink_close(movie.bink);
    movie.bink = NULL;
}

void movie_quiet(void) {
    if (movie.bink && movie.heard) {
        bink_sound(movie.bink, 0);
        bink_pause(movie.bink, 1);
        movie.heard = FALSE;
    }
}

static BOOL copy_picture(void) {
    D3DLOCKED_RECT to;
    if (FAILED(movie.bits->lpVtbl->LockRect(movie.bits, &to, NULL, 0)))
        return FALSE;
    enum { SURFACE_32 = 3 };
    bink_copy(movie.bink, to.pBits, to.Pitch, movie.bink->height, 0, 0, SURFACE_32);
    movie.bits->lpVtbl->UnlockRect(movie.bits);
    return TRUE;
}

BOOL movie_picture(IDirect3DDevice9 *device, IDirect3DSurface9 *to, const RECT *at, double ms, BOOL sound) {
    if (!open_movie())
        return FALSE;
    Bink *bink = movie.bink;
    if (!movie.bits &&
        FAILED(device->lpVtbl->CreateOffscreenPlainSurface(device, bink->width, bink->height, D3DFMT_X8R8G8B8,
                                                           D3DPOOL_SYSTEMMEM, &movie.bits, NULL)))
        return FALSE;
    if (!movie.shown &&
        FAILED(device->lpVtbl->CreateOffscreenPlainSurface(device, bink->width, bink->height, D3DFMT_X8R8G8B8,
                                                           D3DPOOL_DEFAULT, &movie.shown, NULL)))
        return FALSE;
    uint32_t want = 1 + (uint32_t)fmin(fmax(ms, 0.0) * bink->rate / bink->rate_div / 1000.0, bink->frames - 1.0);
    uint32_t have = movie.decoded;
    if (video_on()) {
        // Every picture in turn, each with its sound.
        for (uint32_t at = have; at < want; ++at) {
            if (at)
                bink_next_frame(bink);
            bink_do_frame(bink);
            if (movie.sound)
                soft_sound_movie(movie.sound, bink_track_data(movie.track, movie.sound) / (2 * movie.track->channels),
                                 movie.track->channels, movie.track->rate);
        }
    } else if (sound && have && want + 6 >= have && want <= have + 6) {
        // Bink keeps the picture and the sound together.
        if (!movie.heard) {
            bink_pause(bink, 0);
            bink_sound(bink, 1);
            movie.heard = TRUE;
        }
        for (int i = 0; i < 8 && bink->at < bink->frames && !bink_wait(bink); ++i) {
            bink_next_frame(bink);
            bink_do_frame(bink);
        }
    } else if (want != have) {
        if (!sound)
            movie_quiet();
        if (want != 1 || have)
            bink_goto(bink, want, 0);
        bink_do_frame(bink);
    }
    if (bink->at != have) {
        if (!copy_picture())
            return FALSE;
        movie.decoded = bink->at;
    }
    if (movie.uploaded != movie.decoded) {
        if (FAILED(device->lpVtbl->UpdateSurface(device, movie.bits, NULL, movie.shown, NULL)))
            return FALSE;
        movie.uploaded = movie.decoded;
    }
    return SUCCEEDED(device->lpVtbl->StretchRect(device, movie.shown, NULL, to, at, D3DTEXF_LINEAR));
}

BOOL movie_on(void) { return movie.on; }

void movie_draw(IDirect3DDevice9 *device, IDirect3DSurface9 *to, const RECT *at) {
    movie_picture(device, to, at, movie.step * 1000.0 / 60, !replay_playing() || replay_at_normal_speed());
}

static BOOL ends_with_nvidia(const char *path) {
    const char *name = strrchr(path, '\\');
    return !_stricmp(name ? name + 1 : path, "nvidia.bik");
}

void opening_movie(const char *path, BOOL linked) {
    // The title screen's own only plays for someone who leaves it alone.
    if (!ends_with_nvidia(path))
        return;
    // A scripted game's inputs count from a start without it.
    if (GetEnvironmentVariableA("PODRACE_PC_SCRIPT", NULL, 0) > 1 &&
        !GetEnvironmentVariableA("PODRACE_PC_TEST_MOVIE", NULL, 0))
        return;
    snprintf(movie.path, sizeof(movie.path), "%s", path);
    if (replay_playing() ? !replay_has_movie(replay_current())
                         : !linked && GetFileAttributesA(path) == INVALID_FILE_ATTRIBUTES)
        return;
    replay_note(EVENT_MOVIE, linked ? link_current() : replay_current());
    // The game lets go of it after 0.2 seconds of a clock that ran far faster than its steps.
    for (int i = 0; i < 12; ++i)
        ((void (*)(void *))0x424f60)((void *)0x329c340);
    movie.on = TRUE;
    for (movie.step = 0; movie.step < MOVIE_STEPS; ++movie.step) {
        // Reads the pads, and whether someone skips it.
        if (((int (*)(void))0x41e7b0)() == 1)
            break;
        if (((int (*)(int))0x4b5420)(1)) {
            ((void (*)(int, int, float))0x4b54e0)(0xb, 0, 1.0f);
            ((void (*)(void))0x4b7ea0)();
            ((void (*)(int))0x4b55a0)(1);
        }
    }
    movie.on = FALSE;
    movie_close();
    replay_note(EVENT_MOVIE_ENDED, linked ? link_current() : replay_current());
}
