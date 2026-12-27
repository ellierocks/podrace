// SPDX-License-Identifier: GPL-2.0-or-later
// Co-op level music and ambience as output only. The game's music state still runs and still sees
// empty stream slots, so rollback and repair stay the same. This file starts, loops, fades and
// stops the real tracks from the requests the game made, on confirmed frames.
#include "music.h"
#include "effects.h"
#include "link.h"
#include <dsound.h>
#include <math.h>
#include <stdio.h>
#include <string.h>

enum { VOICES = 2, CHUNK = 44100 * 4, PENDING = 48, HIST = 9 };

typedef struct {
    DWORD target; // 1 open, 2 close, 3 play, 4 stop, 5 volume, 6 close_all
    DWORD args[11];
} Op;

typedef struct {
    unsigned frame, count;
    Op ops[PENDING];
} FrameOps;

typedef struct {
    IDirectSoundBuffer *buffer;
    HANDLE file;
    DWORD data_off, data_size, played;
    DWORD volume;
    BOOL looping, playing;
} Voice;

static FrameOps history[HIST], *pending;
static Voice voices[VOICES];
static IDirectSound8 *dsound;
static BOOL ready, muted;
static float local_gain = 1.f;

static BOOL readable(const void *p, SIZE_T n) {
    MEMORY_BASIC_INFORMATION info;
    return p && VirtualQuery(p, &info, sizeof(info)) && info.State == MEM_COMMIT &&
           (uintptr_t)p + n >= (uintptr_t)p &&
           (uintptr_t)p + n <= (uintptr_t)info.BaseAddress + info.RegionSize;
}

static const char *track_name(DWORD track) {
    const DWORD *tracks = *(const DWORD **)0x2c13fec;
    const char *name;
    if (!readable(tracks, (track * 5 + 1) * sizeof(DWORD)))
        return NULL;
    name = (const char *)(uintptr_t)tracks[track * 5];
    return readable(name, 4) ? name : NULL;
}

static BOOL file_ok(const char *path) {
    DWORD attr = GetFileAttributesA(path);
    return attr != INVALID_FILE_ATTRIBUTES && !(attr & FILE_ATTRIBUTE_DIRECTORY);
}

static BOOL resolve_track(DWORD track, char *out, DWORD cap) {
    const char *name = track_name(track);
    char stem[MAX_PATH], *slash;
    size_t n;
    if (!name)
        return FALSE;
    snprintf(stem, sizeof(stem), "%s", name);
    n = strlen(stem);
    if (n >= 2 && stem[n - 2] == '_' && (stem[n - 1] == 'L' || stem[n - 1] == 'R' ||
                                         stem[n - 1] == 'l' || stem[n - 1] == 'r'))
        stem[n - 2] = 0;
    for (slash = stem; *slash; ++slash)
        if (*slash == '/')
            *slash = '\\';
    snprintf(out, cap, "lego_data\\%s.wgt", stem);
    if (file_ok(out))
        return TRUE;
    snprintf(out, cap, "%s.wgt", stem);
    if (file_ok(out))
        return TRUE;
    snprintf(out, cap, "lego_data\\%s.wav", stem);
    if (file_ok(out))
        return TRUE;
    snprintf(out, cap, "%s.wav", stem);
    return file_ok(out);
}

static LONG millibels(DWORD volume) {
    const float *table = (const float *)0x2c1c048;
    DWORD i = volume > 0x3fff ? 0x3fff : volume;
    if (!volume)
        return DSBVOLUME_MIN;
    if (readable(table, 0x4000 * sizeof(float)))
        return (LONG)table[i];
    if (i >= 0x3fff)
        return 0;
    return (LONG)(2000.0 * log10(i / 16383.0));
}

static void voice_stop(Voice *v) {
    if (v->buffer)
        IDirectSoundBuffer_Stop(v->buffer);
    v->playing = FALSE;
}

static void voice_close(Voice *v) {
    voice_stop(v);
    if (v->buffer) {
        IDirectSoundBuffer_Release(v->buffer);
        v->buffer = NULL;
    }
    if (v->file && v->file != INVALID_HANDLE_VALUE)
        CloseHandle(v->file);
    v->file = INVALID_HANDLE_VALUE;
    v->played = v->data_off = v->data_size = 0;
}

static BOOL parse_wav(HANDLE file, DWORD *off, DWORD *size) {
    BYTE hdr[12], chunk[8];
    DWORD n, at = 12, sz;
    if (!ReadFile(file, hdr, 12, &n, NULL) || n != 12 || memcmp(hdr, "RIFF", 4) ||
        memcmp(hdr + 8, "WAVE", 4))
        return FALSE;
    for (;;) {
        if (!ReadFile(file, chunk, 8, &n, NULL) || n != 8)
            return FALSE;
        sz = *(DWORD *)(chunk + 4);
        if (!memcmp(chunk, "data", 4)) {
            *off = at + 8;
            *size = sz;
            return sz > 0;
        }
        at += 8 + sz + (sz & 1);
        if (SetFilePointer(file, (LONG)at, NULL, FILE_BEGIN) == INVALID_SET_FILE_POINTER &&
            GetLastError() != NO_ERROR)
            return FALSE;
    }
}

static BOOL fill_voice(Voice *v, DWORD offset, DWORD bytes) {
    BYTE *one, *two;
    DWORD n1, n2, got = 0;
    if (!v->buffer || !v->file || !bytes)
        return FALSE;
    if (FAILED(IDirectSoundBuffer_Lock(v->buffer, offset, bytes, (void **)&one, &n1, (void **)&two,
                                       &n2, 0)))
        return FALSE;
    while (got < n1 + n2) {
        BYTE *dst = got < n1 ? one + got : two + (got - n1);
        DWORD room = got < n1 ? n1 - got : n2 - (got - n1);
        DWORD at = v->data_size ? (v->played + got) % v->data_size : 0;
        DWORD want = v->data_size - at;
        DWORD take = want < room ? want : room;
        DWORD n = 0;
        if (!v->looping && v->played + got >= v->data_size) {
            memset(dst, 0, room);
            got += room;
            continue;
        }
        SetFilePointer(v->file, (LONG)(v->data_off + at), NULL, FILE_BEGIN);
        if (!ReadFile(v->file, dst, take, &n, NULL) || n != take)
            break;
        got += take;
    }
    if (got < n1 + n2) {
        if (got < n1)
            memset(one + got, 0, n1 - got);
        if (two)
            memset(two, 0, n2);
    }
    IDirectSoundBuffer_Unlock(v->buffer, one, n1, two, n2);
    v->played += n1 + n2;
    return TRUE;
}

static HWND game_window(void) {
    HWND window = NULL;
    DWORD pid;
    while ((window = FindWindowExA(NULL, window, NULL, NULL))) {
        GetWindowThreadProcessId(window, &pid);
        if (pid == GetCurrentProcessId() && IsWindowVisible(window))
            return window;
    }
    return GetDesktopWindow();
}

static BOOL ensure_device(void) {
    if (dsound)
        return TRUE;
    if (FAILED(DirectSoundCreate8(NULL, &dsound, NULL)))
        return FALSE;
    if (FAILED(IDirectSound8_SetCooperativeLevel(dsound, game_window(), DSSCL_PRIORITY))) {
        IDirectSound8_Release(dsound);
        dsound = NULL;
        return FALSE;
    }
    return TRUE;
}

static void apply_gain(void) {
    DWORD volume;
    for (unsigned i = 0; i < VOICES; ++i)
        if (voices[i].buffer) {
            volume = (DWORD)(voices[i].volume * local_gain);
            IDirectSoundBuffer_SetVolume(voices[i].buffer, muted ? DSBVOLUME_MIN : millibels(volume));
        }
}

static BOOL voice_open(Voice *v, DWORD track, BOOL looping, DWORD volume) {
    WAVEFORMATEX fmt = {WAVE_FORMAT_PCM, 2, 44100, 176400, 4, 16, 0};
    DSBUFFERDESC desc = {sizeof(desc),
                         DSBCAPS_CTRLVOLUME | DSBCAPS_GLOBALFOCUS | DSBCAPS_GETCURRENTPOSITION2, CHUNK,
                         0, &fmt, {0}};
    char path[MAX_PATH];
    voice_close(v);
    if (!resolve_track(track, path, sizeof(path)) || !ensure_device())
        return FALSE;
    v->file = CreateFileA(path, GENERIC_READ, FILE_SHARE_READ, NULL, OPEN_EXISTING,
                          FILE_ATTRIBUTE_NORMAL, NULL);
    if (v->file == INVALID_HANDLE_VALUE)
        return FALSE;
    if (!parse_wav(v->file, &v->data_off, &v->data_size) ||
        FAILED(IDirectSound8_CreateSoundBuffer(dsound, &desc, &v->buffer, NULL))) {
        voice_close(v);
        return FALSE;
    }
    v->looping = looping;
    v->volume = volume;
    v->played = 0;
    fill_voice(v, 0, CHUNK);
    apply_gain();
    return TRUE;
}

static BOOL read_options(const char *path, BYTE *opts) {
    HANDLE file;
    DWORD n = 0;
    if (!path || !path[0])
        return FALSE;
    file = CreateFileA(path, GENERIC_READ, FILE_SHARE_READ, NULL, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL,
                       NULL);
    if (file == INVALID_HANDLE_VALUE)
        return FALSE;
    BOOL ok = ReadFile(file, opts, 512, &n, NULL) && n == 512;
    CloseHandle(file);
    return ok;
}

static void read_local_gain(void) {
    BYTE opts[512];
    char path[MAX_PATH], env[8];
    float music, master;
    local_gain = 1.f;
    muted = FALSE;
    if (GetEnvironmentVariableA("PODRACE_PC_MUSIC", env, sizeof(env)) && env[0] == '0')
        muted = TRUE;
    if (!GetEnvironmentVariableA("PODRACE_PC_OPTIONS", path, sizeof(path)))
        return;
    if (!read_options(path, opts))
        return;
    music = *(float *)(opts + 0x1bc);
    master = *(float *)(opts + 0x1c0);
    if (music <= 0.f)
        muted = TRUE;
    else {
        local_gain = music / 10.f;
        if (master > 0.f)
            local_gain *= master / 10.f;
        if (local_gain < 0.f)
            local_gain = 0.f;
        if (local_gain > 1.f)
            local_gain = 1.f;
    }
}

static void parse_open(const DWORD *a, DWORD *id, DWORD *track, DWORD *volume, BOOL *looping) {
    *id = 0;
    *track = 0;
    *volume = 0x3fff;
    *looping = FALSE;
    for (unsigned i = 0; i < 11 && a[i] != 1;) {
        DWORD tag = a[i++];
        if (tag == 10) {
            double value;
            if (i + 1 >= 11)
                break;
            memcpy(&value, a + i, sizeof(value));
            *volume = (DWORD)value;
            i += 2;
        } else if (tag == 2 && i < 11)
            *id = a[i++];
        else if (tag == 3 && i < 11)
            *track = a[i++];
        else if (tag == 6 && i < 11)
            *volume = a[i++];
        else if (tag == 12)
            *looping = TRUE;
        else if (tag == 4 && i < 11)
            ++i;
    }
}

static void apply(const Op *op) {
    DWORD id, track, volume;
    BOOL looping;
    Voice *v;
    switch (op->target) {
    case 1:
        parse_open(op->args, &id, &track, &volume, &looping);
        if (id < VOICES)
            voice_open(&voices[id], track, looping, volume);
        break;
    case 2:
        if (op->args[0] < VOICES)
            voice_close(&voices[op->args[0]]);
        break;
    case 3:
        if (op->args[0] < VOICES && voices[op->args[0]].buffer) {
            v = &voices[op->args[0]];
            IDirectSoundBuffer_Play(v->buffer, 0, 0, v->looping ? DSBPLAY_LOOPING : 0);
            v->playing = TRUE;
        }
        break;
    case 4:
        if (op->args[0] < VOICES)
            voice_stop(&voices[op->args[0]]);
        break;
    case 5:
        if (op->args[0] < VOICES) {
            voices[op->args[0]].volume = op->args[1];
            apply_gain();
        }
        break;
    case 6:
        for (unsigned i = 0; i < VOICES; ++i)
            voice_close(&voices[i]);
        break;
    }
    pin_fpu();
}

static void queue(Op op) {
    if (!ready)
        return;
    if (!pending) {
        apply(&op);
        return;
    }
    if (pending->count < PENDING)
        pending->ops[pending->count++] = op;
}

void music_begin(unsigned frame, BOOL defer) {
    if (!ready)
        return;
    pending = &history[frame % HIST];
    pending->frame = frame;
    pending->count = 0;
    if (!defer)
        pending = NULL;
}

void music_commit(unsigned frame) {
    FrameOps *f;
    if (!ready)
        return;
    f = &history[frame % HIST];
    if (f->frame != frame)
        return;
    for (unsigned i = 0; i < f->count; ++i)
        apply(&f->ops[i]);
    f->count = 0;
}

void music_open(const DWORD *args) {
    Op op = {.target = 1};
    memcpy(op.args, args, sizeof(op.args));
    queue(op);
}

void music_close(DWORD id) { queue((Op){.target = 2, .args = {id}}); }
void music_play(DWORD id) { queue((Op){.target = 3, .args = {id}}); }
void music_stop(DWORD id) { queue((Op){.target = 4, .args = {id}}); }
void music_volume(DWORD id, DWORD volume) { queue((Op){.target = 5, .args = {id, volume}}); }
void music_close_all(void) { queue((Op){.target = 6}); }

static void refill(Voice *v) {
    DWORD play = 0, write = 0, cursor, behind;
    if (!v->playing || !v->buffer)
        return;
    if (FAILED(IDirectSoundBuffer_GetCurrentPosition(v->buffer, &play, &write)))
        return;
    cursor = v->played % CHUNK;
    behind = (play + CHUNK - cursor) % CHUNK;
    if (behind > CHUNK / 4)
        fill_voice(v, cursor, behind);
    if (!v->looping && v->played >= v->data_size)
        voice_stop(v);
}

void music_shown(void) {
    if (!ready || link_replaying())
        return;
    read_local_gain();
    apply_gain();
    for (unsigned i = 0; i < VOICES; ++i)
        refill(&voices[i]);
}

void music_resync(void) {
    short mode, track, slot;
    if (!ready)
        return;
    for (unsigned i = 0; i < VOICES; ++i)
        voice_close(&voices[i]);
    pending = NULL;
    mode = *(short *)0x77964c;
    track = *(short *)0x779652;
    slot = *(short *)0x779650;
    if (track < 0 || slot < 0 || slot >= VOICES || mode == 0)
        return;
    if (*(DWORD *)0x2c13ff8 || *(DWORD *)0x2c13ffc)
        return;
    if (!voice_open(&voices[slot], (DWORD)track, TRUE, 0x2aaa))
        return;
    if (!*(DWORD *)0x78b348) {
        IDirectSoundBuffer_Play(voices[slot].buffer, 0, 0, DSBPLAY_LOOPING);
        voices[slot].playing = TRUE;
    }
}

void music_install(void) {
    for (unsigned i = 0; i < VOICES; ++i)
        voices[i].file = INVALID_HANDLE_VALUE;
    read_local_gain();
    ready = TRUE;
}
