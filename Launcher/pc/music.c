// SPDX-License-Identifier: GPL-2.0-or-later
// Co-op level music and ambience as output only. The game's music state still runs and still sees
// empty stream slots, so rollback and repair stay the same. Confirmed frames post play commands;
// a worker thread opens the files, talks to DirectSound and keeps the buffers filled.
#include "music.h"
#include "effects.h"
#include "link.h"
#include "window.h"
#include <dsound.h>
#include <math.h>
#include <stdio.h>
#include <string.h>

enum {
    VOICES = 2,
    PENDING = 48,
    HIST = WINDOW + 1, // ordinary rollback is at most WINDOW; repair skips already-heard commits
    QMAX = 128,
    SAMPLES = 256
};

typedef struct {
    DWORD target; // 1 open, 2 close, 3 play, 4 stop, 5 volume, 6 close_all, 7 repair
    DWORD args[11];
} Op;

typedef struct {
    unsigned frame, count;
    BOOL committed;
    Op ops[PENDING];
} FrameOps;

typedef struct {
    IDirectSoundBuffer *buffer;
    HANDLE file;
    DWORD data_off, data_size, played, chunk, track, volume;
    WAVEFORMATEX fmt;
    BOOL looping, playing;
} Voice;

typedef struct {
    short track, slot, mode;
    DWORD paused, volume;
} Repair;

static FrameOps history[HIST], *pending;
static Voice voices[VOICES];
static IDirectSound8 *dsound;
static CRITICAL_SECTION qlock;
static HANDLE qwake, worker;
static Op queue_ops[QMAX];
static unsigned qhead, qtail;
static BOOL ready, muted, stopping, trace;
static float local_gain = 1.f, last_fade = 1.f;
static DWORD opens, restarts, repairs, jumps, last_pos, last_gain_tick;
static double thread_samples[SAMPLES], thread_max;
static unsigned thread_count, thread_next;

static double now_us(void) {
    static LARGE_INTEGER freq;
    LARGE_INTEGER now;
    if (!freq.QuadPart)
        QueryPerformanceFrequency(&freq);
    QueryPerformanceCounter(&now);
    return now.QuadPart * 1e6 / freq.QuadPart;
}

static void note_time(double us) {
    thread_samples[thread_next] = us;
    thread_next = (thread_next + 1) % SAMPLES;
    if (thread_count < SAMPLES)
        ++thread_count;
    if (us > thread_max)
        thread_max = us;
}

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

static DWORD track_level(DWORD track) {
    const DWORD *tracks = *(const DWORD **)0x2c13fec;
    if (!readable(tracks, (track * 5 + 4) * sizeof(DWORD)))
        return 0x3fff;
    return tracks[track * 5 + 3];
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

static float clamp_gain(float gain) {
    if (gain < 0.f)
        return 0.f;
    if (gain > 1.f)
        return 1.f;
    return gain;
}

static float options_gain(float music, float master) {
    float gain;
    if (music <= 0.f)
        return 0.f;
    gain = music / 10.f;
    if (master > 0.f)
        gain *= master / 10.f;
    return clamp_gain(gain);
}

// Stream requests already include the master volume of the options both games loaded (the host's
// in co-op). JP 1.0 never reads the Music slider for streams, so each PC applies its own Music
// and undoes the host master before putting its own master back.
static DWORD local_volume(DWORD requested, DWORD track) {
    float host_master = 10.f, level = 1.f, fade, want;
    if (readable((void *)0x7a10c0, sizeof(float)))
        host_master = *(float *)0x7a10c0;
    if (readable((void *)0x329c127, 1))
        level = *(BYTE *)0x329c127 / 10.f;
    if (host_master > 0.05f) {
        if (readable((void *)0x77961c, sizeof(float)))
            last_fade = *(float *)0x77961c / (host_master / 10.f);
        want = requested * (local_gain / (host_master / 10.f));
    } else {
        fade = last_fade > 0.f ? last_fade : 1.f;
        want = track_level(track) * level * fade * local_gain;
    }
    if (want < 0.f)
        want = 0.f;
    if (want > 0x3fff)
        want = 0x3fff;
    return (DWORD)want;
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
    v->played = v->data_off = v->data_size = v->chunk = v->track = 0;
}

static BOOL parse_wav(HANDLE file, WAVEFORMATEX *fmt, DWORD *off, DWORD *size) {
    BYTE hdr[12], chunk[8], body[16];
    DWORD n, at = 12, sz;
    BOOL got_fmt = FALSE;
    memset(fmt, 0, sizeof(*fmt));
    if (!ReadFile(file, hdr, 12, &n, NULL) || n != 12 || memcmp(hdr, "RIFF", 4) ||
        memcmp(hdr + 8, "WAVE", 4))
        return FALSE;
    for (;;) {
        if (!ReadFile(file, chunk, 8, &n, NULL) || n != 8)
            return FALSE;
        sz = *(DWORD *)(chunk + 4);
        if (!memcmp(chunk, "fmt ", 4)) {
            DWORD take = sz < sizeof(body) ? sz : sizeof(body);
            if (!ReadFile(file, body, take, &n, NULL) || n != take || take < 16)
                return FALSE;
            fmt->wFormatTag = *(WORD *)body;
            fmt->nChannels = *(WORD *)(body + 2);
            fmt->nSamplesPerSec = *(DWORD *)(body + 4);
            fmt->nAvgBytesPerSec = *(DWORD *)(body + 8);
            fmt->nBlockAlign = *(WORD *)(body + 12);
            fmt->wBitsPerSample = *(WORD *)(body + 14);
            got_fmt = fmt->wFormatTag == WAVE_FORMAT_PCM && fmt->nChannels && fmt->nSamplesPerSec &&
                      fmt->nBlockAlign && fmt->wBitsPerSample;
            if (sz > take) {
                at += 8 + sz + (sz & 1);
                if (SetFilePointer(file, (LONG)at, NULL, FILE_BEGIN) == INVALID_SET_FILE_POINTER &&
                    GetLastError() != NO_ERROR)
                    return FALSE;
                continue;
            }
        } else if (!memcmp(chunk, "data", 4)) {
            *off = at + 8;
            *size = sz;
            return got_fmt && sz > 0;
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
    DWORD volume, i;
    for (i = 0; i < VOICES; ++i)
        if (voices[i].buffer) {
            volume = local_volume(voices[i].volume, voices[i].track);
            IDirectSoundBuffer_SetVolume(voices[i].buffer, muted ? DSBVOLUME_MIN : millibels(volume));
        }
}

static BOOL voice_open(Voice *v, DWORD track, BOOL looping, DWORD volume) {
    DSBUFFERDESC desc;
    char path[MAX_PATH];
    BOOL again = v->buffer && v->playing && v->track == track;
    voice_close(v);
    if (!resolve_track(track, path, sizeof(path)) || !ensure_device())
        return FALSE;
    v->file = CreateFileA(path, GENERIC_READ, FILE_SHARE_READ, NULL, OPEN_EXISTING,
                          FILE_ATTRIBUTE_NORMAL, NULL);
    if (v->file == INVALID_HANDLE_VALUE)
        return FALSE;
    if (!parse_wav(v->file, &v->fmt, &v->data_off, &v->data_size)) {
        voice_close(v);
        return FALSE;
    }
    v->chunk = v->fmt.nAvgBytesPerSec ? v->fmt.nAvgBytesPerSec : v->fmt.nSamplesPerSec * v->fmt.nBlockAlign;
    memset(&desc, 0, sizeof(desc));
    desc.dwSize = sizeof(desc);
    desc.dwFlags = DSBCAPS_CTRLVOLUME | DSBCAPS_GLOBALFOCUS | DSBCAPS_GETCURRENTPOSITION2;
    desc.dwBufferBytes = v->chunk;
    desc.lpwfxFormat = &v->fmt;
    if (FAILED(IDirectSound8_CreateSoundBuffer(dsound, &desc, &v->buffer, NULL))) {
        voice_close(v);
        return FALSE;
    }
    v->looping = looping;
    v->volume = volume;
    v->track = track;
    v->played = 0;
    fill_voice(v, 0, v->chunk);
    apply_gain();
    // The stock stream thread starts the buffer itself once it has primed (4e686d, looping).
    if (SUCCEEDED(IDirectSoundBuffer_Play(v->buffer, 0, 0, DSBPLAY_LOOPING)))
        v->playing = TRUE;
    last_pos = 0;
    ++opens;
    if (again)
        ++restarts;
    if (trace)
        fprintf(stderr, "PC music open track=%u volume=%u opens=%u restarts=%u\n", (unsigned)track,
                (unsigned)volume, (unsigned)opens, (unsigned)restarts);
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
    float music = 10.f, master = 10.f;
    muted = FALSE;
    local_gain = 1.f;
    if (GetEnvironmentVariableA("PODRACE_PC_MUSIC", env, sizeof(env)) && env[0] == '0')
        muted = TRUE;
    if (GetEnvironmentVariableA("PODRACE_PC_OPTIONS", path, sizeof(path)) && read_options(path, opts)) {
        music = *(float *)(opts + 0x1bc);
        master = *(float *)(opts + 0x1c0);
    } else if (read_options("SWLEGO.BIN", opts)) {
        music = *(float *)(opts + 0x1bc);
        master = *(float *)(opts + 0x1c0);
    }
    local_gain = options_gain(music, master);
    if (music <= 0.f)
        muted = TRUE;
    last_gain_tick = GetTickCount();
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

static DWORD state_volume(DWORD track) {
    float scale = 1.f, level;
    DWORD volume;
    if (readable((void *)0x77961c, sizeof(float)))
        scale = *(float *)0x77961c;
    level = track_level(track) * scale;
    volume = (DWORD)level;
    return volume > 0x3fff ? 0x3fff : volume;
}

static void apply_repair(const Repair *want) {
    Voice *v;
    BOOL paused = want->paused != 0;
    ++repairs;
    if (want->track < 0 || want->slot < 0 || want->slot >= VOICES || want->mode == 0) {
        for (unsigned i = 0; i < VOICES; ++i)
            voice_close(&voices[i]);
        return;
    }
    v = &voices[want->slot];
    if (v->buffer && v->track == (DWORD)want->track && (v->playing != FALSE) == !paused) {
        if (trace)
            fprintf(stderr, "PC music repair kept track=%d slot=%d paused=%d pos=%u\n", want->track,
                    want->slot, paused, (unsigned)last_pos);
        return;
    }
    if (trace)
        fprintf(stderr, "PC music repair change track=%d slot=%d paused=%d playing=%d have=%u\n",
                want->track, want->slot, paused, v->playing, (unsigned)v->track);
    for (unsigned i = 0; i < VOICES; ++i)
        if (i != (unsigned)want->slot)
            voice_close(&voices[i]);
    if (!v->buffer || v->track != (DWORD)want->track) {
        if (!voice_open(v, (DWORD)want->track, TRUE, want->volume))
            return;
    }
    if (paused)
        voice_stop(v);
    else if (v->buffer && !v->playing) {
        IDirectSoundBuffer_Play(v->buffer, 0, 0, DSBPLAY_LOOPING);
        v->playing = TRUE;
    }
}

static void apply(const Op *op) {
    DWORD id, track, volume;
    BOOL looping;
    Voice *v;
    Repair want;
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
            IDirectSoundBuffer_Play(v->buffer, 0, 0, DSBPLAY_LOOPING);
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
    case 7:
        memcpy(&want, op->args, sizeof(want));
        apply_repair(&want);
        break;
    }
}

static void post(Op op) {
    unsigned next;
    EnterCriticalSection(&qlock);
    next = (qtail + 1) % QMAX;
    if (next != qhead) {
        queue_ops[qtail] = op;
        qtail = next;
    }
    LeaveCriticalSection(&qlock);
    SetEvent(qwake);
}

static BOOL take(Op *op) {
    BOOL got = FALSE;
    EnterCriticalSection(&qlock);
    if (qhead != qtail) {
        *op = queue_ops[qhead];
        qhead = (qhead + 1) % QMAX;
        got = TRUE;
    }
    LeaveCriticalSection(&qlock);
    return got;
}

static void refill(Voice *v) {
    DWORD play = 0, write = 0, cursor, behind;
    if (!v->playing || !v->buffer || !v->chunk)
        return;
    if (FAILED(IDirectSoundBuffer_GetCurrentPosition(v->buffer, &play, &write)))
        return;
    cursor = v->played % v->chunk;
    behind = (play + v->chunk - cursor) % v->chunk;
    if (behind > v->chunk / 4)
        fill_voice(v, cursor, behind);
    if (!v->looping && v->played >= v->data_size)
        voice_stop(v);
}

static void note_position(void) {
    DWORD play = 0, write = 0;
    Voice *v = &voices[0];
    if (!v->playing || !v->buffer)
        v = &voices[1];
    if (!v->playing || !v->buffer || !v->chunk)
        return;
    if (FAILED(IDirectSoundBuffer_GetCurrentPosition(v->buffer, &play, &write)))
        return;
    // A wrap of the looping buffer is expected. A jump back from the middle is a restart.
    if (last_pos && play + v->chunk / 8 < last_pos && last_pos + v->chunk / 8 < v->chunk)
        ++jumps;
    last_pos = play;
}

static DWORD WINAPI music_worker(LPVOID unused) {
    (void)unused;
    while (!stopping) {
        Op op;
        WaitForSingleObject(qwake, 20);
        while (take(&op))
            apply(&op);
        if (GetTickCount() - last_gain_tick >= 1000) {
            read_local_gain();
            apply_gain();
        }
        for (unsigned i = 0; i < VOICES; ++i)
            refill(&voices[i]);
        note_position();
    }
    return 0;
}

static void queue(Op op) {
    if (!ready)
        return;
    if (!pending) {
        post(op);
        return;
    }
    if (pending->count < PENDING)
        pending->ops[pending->count++] = op;
}

void music_begin(unsigned frame, BOOL defer) {
    double start;
    if (!ready)
        return;
    start = now_us();
    pending = &history[frame % HIST];
    pending->frame = frame;
    pending->count = 0;
    pending->committed = FALSE;
    if (!defer)
        pending = NULL;
    note_time(now_us() - start);
}

void music_commit(unsigned frame) {
    FrameOps *f;
    double start;
    if (!ready)
        return;
    start = now_us();
    f = &history[frame % HIST];
    if (f->frame == frame && !f->committed) {
        for (unsigned i = 0; i < f->count; ++i)
            post(f->ops[i]);
        f->count = 0;
        f->committed = TRUE;
    }
    note_time(now_us() - start);
}

void music_open(const DWORD *args) {
    Op op = {.target = 1};
    double start = now_us();
    memcpy(op.args, args, sizeof(op.args));
    queue(op);
    note_time(now_us() - start);
}

void music_close(DWORD id) {
    double start = now_us();
    queue((Op){.target = 2, .args = {id}});
    note_time(now_us() - start);
}
void music_play(DWORD id) {
    double start = now_us();
    queue((Op){.target = 3, .args = {id}});
    note_time(now_us() - start);
}
void music_stop(DWORD id) {
    double start = now_us();
    queue((Op){.target = 4, .args = {id}});
    note_time(now_us() - start);
}
void music_volume(DWORD id, DWORD volume) {
    double start = now_us();
    queue((Op){.target = 5, .args = {id, volume}});
    note_time(now_us() - start);
}
void music_close_all(void) {
    double start = now_us();
    queue((Op){.target = 6});
    note_time(now_us() - start);
}

static double percentile99(void) {
    double sorted[SAMPLES];
    unsigned n = thread_count, i, j;
    if (!n)
        return 0;
    memcpy(sorted, thread_samples, n * sizeof(sorted[0]));
    for (i = 1; i < n; ++i) {
        double value = sorted[i];
        j = i;
        while (j && sorted[j - 1] > value) {
            sorted[j] = sorted[j - 1];
            --j;
        }
        sorted[j] = value;
    }
    return sorted[(n * 99) / 100];
}

void music_shown(void) {
    static unsigned shown;
    double start;
    if (!ready || link_replaying())
        return;
    start = now_us();
    if (trace && !(++shown % 60))
        fprintf(stderr,
                "PC music opens=%u restarts=%u repairs=%u jumps=%u pos=%u thread_max_us=%.0f "
                "thread_p99_us=%.0f\n",
                (unsigned)opens, (unsigned)restarts, (unsigned)repairs, (unsigned)jumps,
                (unsigned)last_pos, thread_max, percentile99());
    note_time(now_us() - start);
}

void music_repair(void) {
    Repair want = {0};
    Op op = {.target = 7};
    double start;
    if (!ready)
        return;
    start = now_us();
    want.mode = *(short *)0x77964c;
    want.slot = *(short *)0x779650;
    want.track = *(short *)0x779652;
    want.paused = *(DWORD *)0x78b348;
    if (*(DWORD *)0x2c13ff8 || *(DWORD *)0x2c13ffc)
        want.mode = 0;
    if (want.track >= 0)
        want.volume = state_volume((DWORD)want.track);
    memcpy(op.args, &want, sizeof(want));
    post(op);
    pending = NULL;
    note_time(now_us() - start);
}

void music_install(void) {
    for (unsigned i = 0; i < VOICES; ++i)
        voices[i].file = INVALID_HANDLE_VALUE;
    trace = GetEnvironmentVariableA("PODRACE_PC_TRACE", NULL, 0) != 0;
    InitializeCriticalSection(&qlock);
    qwake = CreateEventA(NULL, FALSE, FALSE, NULL);
    read_local_gain();
    worker = CreateThread(NULL, 0, music_worker, NULL, 0, NULL);
    ready = worker != NULL;
}
