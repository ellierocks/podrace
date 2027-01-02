// SPDX-License-Identifier: GPL-2.0-or-later
#include "soft-sound.h"
#include "code.h"

#include <dsound.h>
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

enum { MOVIE_SAMPLES = 1 << 20, WRITE_AHEAD_MS = 15 };

// Copies of a sound share these.
typedef struct {
    LONG refs;
    DWORD bytes;
    BYTE data[];
} Samples;

typedef struct Buffer {
    IDirectSoundBuffer8 com;
    LONG refs;
    struct Buffer *next;
    BOOL primary;
    WAVEFORMATEX format;
    DWORD caps, rate;
    Samples *samples;
    DWORD at, part; // The next of its samples, and how far it is past that in parts of SOFT_RATE. Whole numbers, so that
                    // it comes to the same however much is mixed at once.
    BOOL playing, looping;
    BOOL waiting; // To play once the load it began in has been heard.
    LONG volume, pan;
    float left, right;
} Buffer;

static CRITICAL_SECTION lock;
static Buffer *buffers;
static BOOL installed, created, loading, begun;
static uint64_t start, next_step; // Of the recording, and the step after this one.
static SoftClock until;
static struct {
    int16_t (*samples)[2];
    unsigned count, rate;
    double at;
} movie;

static Buffer *of(IDirectSoundBuffer8 *com) { return (Buffer *)com; }

static DWORD length(const Buffer *b) { return b->samples ? b->samples->bytes / b->format.nBlockAlign : 0; }

static void set_gain(Buffer *b) {
    float gain = b->volume <= DSBVOLUME_MIN ? 0.0f : powf(10.0f, b->volume / 2000.0f);
    b->left = b->pan > 0 ? gain * powf(10.0f, -b->pan / 2000.0f) : gain;
    b->right = b->pan < 0 ? gain * powf(10.0f, b->pan / 2000.0f) : gain;
}

static HRESULT WINAPI buffer_query(IDirectSoundBuffer8 *com, REFIID id, void **out) {
    static const GUID any = {0, 0, 0, {0xc0, 0, 0, 0, 0, 0, 0, 0x46}};
    static const GUID buffer = {0x279afa85, 0x4981, 0x11ce, {0xa5, 0x21, 0x00, 0x20, 0xaf, 0x0b, 0xe5, 0x60}};
    static const GUID buffer8 = {0x6825a449, 0x7524, 0x4d82, {0x92, 0x0f, 0x50, 0xe3, 0x6a, 0xb3, 0xab, 0x1e}};
    if (!memcmp(id, &any, 16) || !memcmp(id, &buffer, 16) || !memcmp(id, &buffer8, 16)) {
        InterlockedIncrement(&of(com)->refs);
        *out = com;
        return S_OK;
    }
    // The game asks for the listener but never moves it, or any sound.
    *out = NULL;
    return E_NOINTERFACE;
}

static ULONG WINAPI buffer_ref(IDirectSoundBuffer8 *com) { return (ULONG)InterlockedIncrement(&of(com)->refs); }

static ULONG WINAPI buffer_release(IDirectSoundBuffer8 *com) {
    Buffer *b = of(com);
    LONG left = InterlockedDecrement(&b->refs);
    if (left)
        return (ULONG)left;
    EnterCriticalSection(&lock);
    for (Buffer **at = &buffers; *at; at = &(*at)->next)
        if (*at == b) {
            *at = b->next;
            break;
        }
    LeaveCriticalSection(&lock);
    if (b->samples && !InterlockedDecrement(&b->samples->refs))
        free(b->samples);
    free(b);
    return 0;
}

static HRESULT WINAPI buffer_caps(IDirectSoundBuffer8 *com, DSBCAPS *caps) {
    caps->dwFlags = of(com)->caps | DSBCAPS_LOCSOFTWARE;
    caps->dwBufferBytes = of(com)->samples ? of(com)->samples->bytes : 0;
    caps->dwUnlockTransferRate = caps->dwPlayCpuOverhead = 0;
    return DS_OK;
}

static HRESULT WINAPI buffer_position(IDirectSoundBuffer8 *com, DWORD *play, DWORD *write) {
    Buffer *b = of(com);
    DWORD all = length(b);
    EnterCriticalSection(&lock);
    DWORD at = all ? b->at : 0;
    if (play)
        *play = at * b->format.nBlockAlign;
    if (write)
        *write = all ? (at + (b->playing ? b->rate * WRITE_AHEAD_MS / 1000 : 0)) % all * b->format.nBlockAlign : 0;
    LeaveCriticalSection(&lock);
    return DS_OK;
}

static HRESULT WINAPI buffer_get_format(IDirectSoundBuffer8 *com, WAVEFORMATEX *format, DWORD size, DWORD *need) {
    if (need)
        *need = sizeof(*format);
    if (format)
        memcpy(format, &of(com)->format, min(size, sizeof(*format)));
    return DS_OK;
}

static HRESULT WINAPI buffer_get_volume(IDirectSoundBuffer8 *com, LONG *volume) {
    *volume = of(com)->volume;
    return DS_OK;
}

static HRESULT WINAPI buffer_get_pan(IDirectSoundBuffer8 *com, LONG *pan) {
    *pan = of(com)->pan;
    return DS_OK;
}

static HRESULT WINAPI buffer_get_rate(IDirectSoundBuffer8 *com, DWORD *rate) {
    *rate = of(com)->rate;
    return DS_OK;
}

static HRESULT WINAPI buffer_status(IDirectSoundBuffer8 *com, DWORD *status) {
    Buffer *b = of(com);
    EnterCriticalSection(&lock);
    *status = b->playing || b->waiting ? DSBSTATUS_PLAYING | (b->looping ? DSBSTATUS_LOOPING : 0) : 0;
    LeaveCriticalSection(&lock);
    return DS_OK;
}

static HRESULT WINAPI buffer_init(IDirectSoundBuffer8 *com, IDirectSound *sound, const DSBUFFERDESC *wanted) {
    (void)com, (void)sound, (void)wanted;
    return DSERR_ALREADYINITIALIZED;
}

static HRESULT WINAPI buffer_lock(IDirectSoundBuffer8 *com, DWORD at, DWORD bytes, void **one, DWORD *first,
                                  void **two, DWORD *second, DWORD flags) {
    Samples *s = of(com)->samples;
    if (!s)
        return DSERR_PRIOLEVELNEEDED;
    if (flags & DSBLOCK_FROMWRITECURSOR)
        buffer_position(com, NULL, &at);
    if (flags & DSBLOCK_ENTIREBUFFER)
        bytes = s->bytes;
    if (at >= s->bytes || bytes > s->bytes)
        return DSERR_INVALIDPARAM;
    DWORD whole = min(bytes, s->bytes - at);
    *one = s->data + at;
    *first = two ? whole : min(bytes, whole);
    if (two)
        *two = bytes > whole ? s->data : NULL;
    if (second)
        *second = bytes - whole;
    return DS_OK;
}

static HRESULT WINAPI buffer_unlock(IDirectSoundBuffer8 *com, void *one, DWORD first, void *two, DWORD second) {
    (void)com, (void)one, (void)first, (void)two, (void)second;
    return DS_OK;
}

static HRESULT WINAPI buffer_play(IDirectSoundBuffer8 *com, DWORD reserved, DWORD priority, DWORD flags) {
    (void)reserved, (void)priority;
    Buffer *b = of(com);
    EnterCriticalSection(&lock);
    b->playing = b->playing || !loading;
    b->waiting = !b->playing;
    b->looping = (flags & DSBPLAY_LOOPING) != 0;
    LeaveCriticalSection(&lock);
    return DS_OK;
}

static HRESULT WINAPI buffer_stop(IDirectSoundBuffer8 *com) {
    EnterCriticalSection(&lock);
    of(com)->playing = of(com)->waiting = FALSE;
    LeaveCriticalSection(&lock);
    return DS_OK;
}

static HRESULT WINAPI buffer_set_position(IDirectSoundBuffer8 *com, DWORD at) {
    Buffer *b = of(com);
    EnterCriticalSection(&lock);
    b->at = length(b) ? at / b->format.nBlockAlign % length(b) : 0;
    b->part = 0;
    LeaveCriticalSection(&lock);
    return DS_OK;
}

static HRESULT WINAPI buffer_set_format(IDirectSoundBuffer8 *com, const WAVEFORMATEX *format) {
    if (!of(com)->primary)
        return DSERR_INVALIDCALL;
    of(com)->format = *format;
    return DS_OK;
}

static HRESULT WINAPI buffer_set_volume(IDirectSoundBuffer8 *com, LONG volume) {
    EnterCriticalSection(&lock);
    of(com)->volume = max(DSBVOLUME_MIN, min(volume, DSBVOLUME_MAX));
    set_gain(of(com));
    LeaveCriticalSection(&lock);
    return DS_OK;
}

static HRESULT WINAPI buffer_set_pan(IDirectSoundBuffer8 *com, LONG pan) {
    EnterCriticalSection(&lock);
    of(com)->pan = max(DSBPAN_LEFT, min(pan, DSBPAN_RIGHT));
    set_gain(of(com));
    LeaveCriticalSection(&lock);
    return DS_OK;
}

static HRESULT WINAPI buffer_set_rate(IDirectSoundBuffer8 *com, DWORD rate) {
    Buffer *b = of(com);
    EnterCriticalSection(&lock);
    b->rate = rate == DSBFREQUENCY_ORIGINAL ? b->format.nSamplesPerSec : rate;
    LeaveCriticalSection(&lock);
    return DS_OK;
}

static HRESULT WINAPI buffer_restore(IDirectSoundBuffer8 *com) {
    (void)com;
    return DS_OK;
}

static HRESULT WINAPI buffer_effects(IDirectSoundBuffer8 *com, DWORD count, DSEFFECTDESC *effects, DWORD *results) {
    (void)com, (void)count, (void)effects, (void)results;
    return DSERR_CONTROLUNAVAIL;
}

static HRESULT WINAPI buffer_acquire(IDirectSoundBuffer8 *com, DWORD flags, DWORD count, DWORD *results) {
    (void)com, (void)flags, (void)count, (void)results;
    return DS_OK;
}

static HRESULT WINAPI buffer_object(IDirectSoundBuffer8 *com, REFGUID object, DWORD index, REFGUID id, void **out) {
    (void)com, (void)object, (void)index, (void)id;
    *out = NULL;
    return DSERR_OBJECTNOTFOUND;
}

static IDirectSoundBuffer8Vtbl buffer_calls = {
    buffer_query, buffer_ref, buffer_release, buffer_caps, buffer_position, buffer_get_format, buffer_get_volume,
    buffer_get_pan, buffer_get_rate, buffer_status, buffer_init, buffer_lock, buffer_play, buffer_set_position,
    buffer_set_format, buffer_set_volume, buffer_set_pan, buffer_set_rate, buffer_stop, buffer_unlock,
    buffer_restore, buffer_effects, buffer_acquire, buffer_object,
};

static Buffer *add_buffer(const Buffer *like, Samples *samples) {
    Buffer *b = calloc(1, sizeof(*b));
    if (!b)
        return NULL;
    if (like)
        *b = *like;
    b->com.lpVtbl = &buffer_calls;
    b->refs = 1;
    b->samples = samples;
    b->playing = b->looping = b->waiting = FALSE;
    b->at = b->part = 0;
    set_gain(b);
    EnterCriticalSection(&lock);
    b->next = buffers;
    buffers = b;
    LeaveCriticalSection(&lock);
    return b;
}

static HRESULT WINAPI sound_query(IDirectSound8 *com, REFIID id, void **out) {
    (void)id;
    *out = com;
    return S_OK;
}

// The one device lasts as long as the game.
static ULONG WINAPI sound_ref(IDirectSound8 *com) {
    (void)com;
    return 1;
}

static HRESULT WINAPI sound_create(IDirectSound8 *com, const DSBUFFERDESC *wanted, IDirectSoundBuffer **out,
                                   IUnknown *outer) {
    (void)com, (void)outer;
    *out = NULL;
    Buffer like = {.caps = wanted->dwFlags};
    Samples *samples = NULL;
    if (wanted->dwFlags & DSBCAPS_PRIMARYBUFFER) {
        like.primary = TRUE;
        like.format = (WAVEFORMATEX){WAVE_FORMAT_PCM, 2, SOFT_RATE, SOFT_RATE * 4, 4, 16, 0};
    } else {
        const WAVEFORMATEX *f = wanted->lpwfxFormat;
        if (!f || f->wFormatTag != WAVE_FORMAT_PCM || !f->nChannels ||
            f->nChannels > 2 || (f->wBitsPerSample != 8 && f->wBitsPerSample != 16) ||
            f->nBlockAlign != f->nChannels * f->wBitsPerSample / 8 || wanted->dwBufferBytes < f->nBlockAlign) {
            fprintf(stderr, "Podrace PC: video: a sound of format %#x isn't in it\n", f ? f->wFormatTag : 0);
            return DSERR_BADFORMAT;
        }
        like.format = *f;
        like.format.cbSize = 0;
        samples = malloc(sizeof(*samples) + wanted->dwBufferBytes);
        if (!samples)
            return DSERR_OUTOFMEMORY;
        samples->refs = 1;
        samples->bytes = wanted->dwBufferBytes;
        memset(samples->data, f->wBitsPerSample == 8 ? 0x80 : 0, samples->bytes);
    }
    like.rate = like.format.nSamplesPerSec;
    Buffer *b = add_buffer(&like, samples);
    if (!b) {
        free(samples);
        return DSERR_OUTOFMEMORY;
    }
    *out = (IDirectSoundBuffer *)&b->com;
    return DS_OK;
}

static HRESULT WINAPI sound_caps(IDirectSound8 *com, DSCAPS *caps) {
    (void)com;
    DWORD size = caps->dwSize;
    memset(caps, 0, size);
    caps->dwSize = size;
    caps->dwFlags = DSCAPS_PRIMARYSTEREO | DSCAPS_PRIMARY16BIT | DSCAPS_SECONDARYMONO | DSCAPS_SECONDARYSTEREO |
                    DSCAPS_SECONDARY8BIT | DSCAPS_SECONDARY16BIT | DSCAPS_CONTINUOUSRATE;
    caps->dwMinSecondarySampleRate = DSBFREQUENCY_MIN;
    caps->dwMaxSecondarySampleRate = DSBFREQUENCY_MAX;
    caps->dwPrimaryBuffers = 1;
    return DS_OK;
}

static HRESULT WINAPI sound_duplicate(IDirectSound8 *com, IDirectSoundBuffer *from, IDirectSoundBuffer **out) {
    (void)com;
    Buffer *b = (Buffer *)from;
    *out = NULL;
    if (b->primary)
        return DSERR_INVALIDCALL;
    InterlockedIncrement(&b->samples->refs);
    Buffer *copy = add_buffer(b, b->samples);
    if (!copy) {
        InterlockedDecrement(&b->samples->refs);
        return DSERR_OUTOFMEMORY;
    }
    *out = (IDirectSoundBuffer *)&copy->com;
    return DS_OK;
}

static HRESULT WINAPI sound_level(IDirectSound8 *com, HWND window, DWORD level) {
    (void)com, (void)window, (void)level;
    return DS_OK;
}

static HRESULT WINAPI sound_compact(IDirectSound8 *com) {
    (void)com;
    return DS_OK;
}

static HRESULT WINAPI sound_speakers(IDirectSound8 *com, DWORD *speakers) {
    (void)com;
    *speakers = DSSPEAKER_STEREO;
    return DS_OK;
}

static HRESULT WINAPI sound_set_speakers(IDirectSound8 *com, DWORD speakers) {
    (void)com, (void)speakers;
    return DS_OK;
}

static HRESULT WINAPI sound_init(IDirectSound8 *com, const GUID *device) {
    (void)com, (void)device;
    return DS_OK;
}

static HRESULT WINAPI sound_certified(IDirectSound8 *com, DWORD *certified) {
    (void)com;
    *certified = DS_CERTIFIED;
    return DS_OK;
}

static IDirectSound8Vtbl sound_calls = {
    sound_query, sound_ref, sound_ref, sound_create, sound_caps, sound_duplicate, sound_level, sound_compact,
    sound_speakers, sound_set_speakers, sound_init, sound_certified,
};
static IDirectSound8 sound = {&sound_calls};

static HRESULT WINAPI create_sound(const GUID *device, IDirectSound8 **out, IUnknown *outer) {
    (void)device, (void)outer;
    created = TRUE;
    *out = &sound;
    return DS_OK;
}

// The thread that feeds the music. soft_sound_mix does its work instead.
static HANDLE WINAPI no_thread(SECURITY_ATTRIBUTES *security, SIZE_T stack, LPTHREAD_START_ROUTINE start, void *data,
                               DWORD flags, DWORD *id) {
    (void)security, (void)stack, (void)start, (void)data, (void)flags;
    *id = 0;
    return NULL;
}

BOOL soft_sound_install(void) {
    static HANDLE(WINAPI *const thread)(SECURITY_ATTRIBUTES *, SIZE_T, LPTHREAD_START_ROUTINE, void *, DWORD,
                                        DWORD *) = no_thread;
    const void *to = &thread;
    const BYTE stock[] = {0xff, 0x15, 0x84, 0x60, 0x64, 0x00};
    BYTE call[sizeof(stock)] = {0xff, 0x15};
    memcpy(call + 2, &to, sizeof(to));
    InitializeCriticalSection(&lock);
    installed = redirect((BYTE *)0x4e6930, 0x630700, create_sound) && patch(0x4e69d7, stock, call, sizeof(call));
    return installed;
}

BOOL soft_sound_on(void) { return installed; }

static float sample(const Buffer *b, DWORD at, unsigned channel) {
    const BYTE *data = b->samples->data + at * b->format.nBlockAlign;
    if (b->format.wBitsPerSample == 8)
        return (data[channel] - 128) * 256.0f;
    return ((const int16_t *)data)[channel];
}

// Through the four samples around it.
static float between(const float s[4], float t) {
    float a = 0.5f * (3.0f * (s[1] - s[2]) + s[3] - s[0]), b = s[0] - 2.5f * s[1] + 2.0f * s[2] - 0.5f * s[3];
    return ((a * t + b) * t + 0.5f * (s[2] - s[0])) * t + s[1];
}

// Parts of a sample that are summed, so that the sum is the same in any order. 200 sounds at once fit.
enum { LOUD = 256 };
typedef int32_t Sum[2];

static void add_playing(Buffer *b, Sum *sum, unsigned count) {
    DWORD all = length(b), step = b->rate / SOFT_RATE, step_part = b->rate % SOFT_RATE;
    BOOL stereo = b->format.nChannels == 2;
    for (unsigned i = 0; i < count; ++i) {
        float t = b->part * (1.0f / SOFT_RATE), near_by[2][4];
        for (int n = 0; n < 4; ++n) {
            int64_t from = (int64_t)b->at + n - 1;
            BOOL there = b->looping || (from >= 0 && from < all);
            DWORD place = (DWORD)((from + all) % all);
            near_by[0][n] = there ? sample(b, place, 0) : 0.0f;
            near_by[1][n] = there && stereo ? sample(b, place, 1) : near_by[0][n];
        }
        sum[i][0] += lrintf(between(near_by[0], t) * b->left * LOUD);
        sum[i][1] += lrintf(between(near_by[1], t) * b->right * LOUD);
        b->at += step;
        if ((b->part += step_part) >= SOFT_RATE) {
            b->part -= SOFT_RATE;
            ++b->at;
        }
        if (b->at < all)
            continue;
        if (!b->looping) {
            b->at = b->part = 0;
            b->playing = FALSE;
            return;
        }
        b->at %= all;
    }
}

// The same without its sound.
static void pass(Buffer *b, unsigned count) {
    uint64_t at = (uint64_t)b->at * SOFT_RATE + b->part + (uint64_t)b->rate * count;
    uint64_t all = (uint64_t)length(b) * SOFT_RATE;
    b->playing = b->looping || at < all;
    at = b->playing ? at % all : 0;
    b->at = (DWORD)(at / SOFT_RATE);
    b->part = (DWORD)(at % SOFT_RATE);
}

static void add_movie(Sum *sum, unsigned count) {
    for (unsigned i = 0; i < count && movie.at + 1 < movie.count; ++i) {
        unsigned at = (unsigned)movie.at;
        float t = (float)(movie.at - at);
        for (int c = 0; c < 2; ++c)
            sum[i][c] += lrintf((movie.samples[at][c] * (1.0f - t) + movie.samples[at + 1][c] * t) * LOUD);
        movie.at += (double)movie.rate / SOFT_RATE;
    }
}

// The next `count` pairs of samples, into `out` if there is one.
static void mix(int16_t (*out)[2], unsigned count) {
    Sum sum[SOFT_BLOCK] = {{0}};
    // Half of its music's buffer is refilled as soon as it has played.
    if (created)
        ((void(__attribute__((fastcall)) *)(void *))0x4e66f0)((void *)0x2ee0e9c);
    EnterCriticalSection(&lock);
    for (Buffer *b = buffers; b; b = b->next)
        if (b->playing && b->samples && out)
            add_playing(b, sum, count);
        else if (b->playing && b->samples)
            pass(b, count);
    add_movie(sum, count);
    LeaveCriticalSection(&lock);
    for (unsigned i = 0; out && i < count; ++i)
        for (int c = 0; c < 2; ++c)
            out[i][c] = (int16_t)max(-32768, min((sum[i][c] + LOUD / 2) >> 8, 32767));
}

void soft_sound_until(uint64_t ns, SoftSound to) {
    int16_t samples[SOFT_BLOCK][2];
    if (!begun) {
        begun = TRUE;
        start = until.now = ns;
    }
    while (until.now < ns) {
        uint64_t due = (ns - start) * SOFT_RATE / 1000000000;
        unsigned count = due > until.samples ? (unsigned)min(due - until.samples, (uint64_t)SOFT_BLOCK) : 0;
        if (!count)
            break;
        mix(to ? samples : NULL, count);
        if (to)
            to(samples[0], count, start + until.samples * 1000000000 / SOFT_RATE);
        until.samples += count;
    }
    until.now = max(until.now, ns);
}

void soft_sound_step(uint64_t ns, uint64_t next, SoftSound to) {
    soft_sound_until(ns, to);
    next_step = max(ns, next);
}

uint64_t soft_sound_now(void) { return until.now; }
uint64_t soft_sound_next(void) { return next_step; }
// From the recording's start, which in a run of several is at another time.
SoftClock soft_sound_clock(void) { return (SoftClock){until.now - start, until.samples}; }
void soft_sound_set_clock(SoftClock clock) { until = (SoftClock){start + clock.now, clock.samples}; }

SoftPlaying soft_sound_playing(IDirectSoundBuffer *buffer) {
    const Buffer *b = (const Buffer *)buffer;
    return (SoftPlaying){b->at, b->part, b->rate, b->volume, b->pan, b->playing, b->looping, b->waiting};
}

void soft_sound_play_on(IDirectSoundBuffer *buffer, SoftPlaying from) {
    Buffer *b = (Buffer *)buffer;
    EnterCriticalSection(&lock);
    b->at = from.at < length(b) ? from.at : 0;
    b->part = from.part % SOFT_RATE;
    b->rate = from.rate;
    b->volume = from.volume;
    b->pan = from.pan;
    b->playing = from.playing;
    b->looping = from.looping;
    b->waiting = from.waiting;
    set_gain(b);
    LeaveCriticalSection(&lock);
}

void soft_sound_loading(BOOL now, SoftSound to) {
    if (!now && next_step > until.now + SOFT_STEP)
        soft_sound_until(next_step - SOFT_STEP, to);
    EnterCriticalSection(&lock);
    loading = now;
    for (Buffer *b = buffers; b && !now; b = b->next) {
        b->playing = b->playing || b->waiting;
        b->waiting = FALSE;
    }
    LeaveCriticalSection(&lock);
}

void soft_sound_movie(const int16_t *samples, unsigned count, unsigned channels, unsigned rate) {
    EnterCriticalSection(&lock);
    if (!samples) {
        movie.count = 0;
        movie.at = 0;
    } else if (movie.samples || (movie.samples = malloc(MOVIE_SAMPLES * sizeof(*movie.samples)))) {
        movie.rate = rate;
        // What has been heard makes room, so a movie of any length fits.
        unsigned heard = min((unsigned)movie.at, movie.count);
        memmove(movie.samples, movie.samples + heard, (movie.count - heard) * sizeof(*movie.samples));
        movie.count -= heard;
        movie.at -= heard;
        for (unsigned i = 0; i < count && movie.count < MOVIE_SAMPLES; ++i, ++movie.count)
            for (unsigned c = 0; c < 2; ++c)
                movie.samples[movie.count][c] = samples[i * channels + (channels > 1 ? c : 0)];
    }
    LeaveCriticalSection(&lock);
}
