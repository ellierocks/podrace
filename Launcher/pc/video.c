// SPDX-License-Identifier: GPL-2.0-or-later
#include <winsock2.h>
#include "video.h"
#include "movie.h"
#include "nv12.h"
#include "soft-sound.h"

#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

// Pictures are read from the GPU this many later, so that neither waits for the other.
enum { BEHIND = 3, PICTURE = 1, SOUND = 2, END = 3, NV12 = 2 };
#define STEP_NS (1000000000ull / 60)

typedef struct {
    IDirect3DSurface9 *copy;
    uint64_t ns;
} Taken;

static struct {
    BOOL on, begun, failed;
    BOOL seen; // The video has got to this game's part of the recording.
    unsigned port, width, height;
    SOCKET socket;
    uint64_t start, now, next; // In ns, on the recording's clock.
    uint64_t from;             // Where this game's part begins.
    uint64_t samples;          // Of the sound, sent so far.
    BOOL shown;                // The step has its picture.
    unsigned others;           // Pictures from a loading screen since the step began.
    IDirect3DSurface9 *small;
    Taken taken[BEHIND];
    unsigned first, count;
    uint8_t *nv12; // A picture as it is sent.
    CRITICAL_SECTION lock;
} video;

BOOL video_on(void) { return video.on; }
void video_from(uint32_t ms) { video.from = ms * 1000000ull; }

BOOL video_init(void) {
    char text[32];
    WSADATA data;
    DWORD length = GetEnvironmentVariableA("PODRACE_VIDEO", text, sizeof(text));
    if (!length)
        return TRUE;
    if (length >= sizeof(text) || sscanf(text, "%5u:%4ux%4u", &video.port, &video.width, &video.height) != 3 ||
        !video.port || video.port > 65535 || !video.width || !video.height || (video.width | video.height) & 1 ||
        WSAStartup(MAKEWORD(2, 2), &data) || !(video.nv12 = malloc(video.width * video.height * 3 / 2)))
        return FALSE;
    InitializeCriticalSection(&video.lock);
    video.socket = INVALID_SOCKET;
    video.on = soft_sound_install();
    return video.on;
}

// The launcher going away ends the video, and so the game.
static void put(const void *data, size_t size) {
    const char *at = data;
    while (size && !video.failed) {
        int sent = send(video.socket, at, (int)min(size, 1u << 20), 0);
        if (sent <= 0) {
            video.failed = TRUE;
            fprintf(stderr, "Podrace PC: video: the launcher stopped listening (%d)\n", WSAGetLastError());
            TerminateProcess(GetCurrentProcess(), 0);
        }
        at += sent;
        size -= (size_t)sent;
    }
}

static void put_head(uint8_t kind, uint8_t stream, uint32_t bytes, uint64_t ns) {
    uint8_t head[16] = {kind, stream};
    memcpy(head + 4, &bytes, 4);
    memcpy(head + 8, &ns, 8);
    put(head, sizeof(head));
}

static BOOL begin(uint64_t ns) {
    struct sockaddr_in to = {.sin_family = AF_INET, .sin_port = htons((u_short)video.port)};
    to.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    video.socket = socket(AF_INET, SOCK_STREAM, IPPROTO_TCP);
    int room = 1 << 22;
    setsockopt(video.socket, SOL_SOCKET, SO_SNDBUF, (char *)&room, sizeof(room));
    if (video.socket == INVALID_SOCKET || connect(video.socket, (struct sockaddr *)&to, sizeof(to))) {
        fprintf(stderr, "Podrace PC: video: no launcher at port %u (%d)\n", video.port, WSAGetLastError());
        TerminateProcess(GetCurrentProcess(), 1);
        return FALSE;
    }
    // The sound counts from the recording's start in every game that plays it, so that the parts meet.
    uint64_t first = max(ns, video.from);
    uint32_t hello[] = {3, 60, 1};
    put("PODV", 4);
    put(hello, sizeof(hello));
    put(&first, sizeof(first));
    video.start = video.now = ns;
    video.begun = TRUE;
    fprintf(stderr, "Podrace PC: video: %ux%u from %.3f s\n", video.width, video.height, first / 1e9);
    return TRUE;
}

// All sound until this time.
static void mix_until(uint64_t ns) {
    struct {
        uint32_t rate, divisor;
        int16_t samples[SOFT_BLOCK][2];
    } block = {.rate = SOFT_RATE, .divisor = 1};
    while (video.now < ns) {
        uint64_t due = (ns - video.start) * SOFT_RATE / 1000000000;
        unsigned count = due > video.samples ? (unsigned)min(due - video.samples, (uint64_t)SOFT_BLOCK) : 0;
        if (!count)
            break;
        soft_sound_mix(block.samples[0], count);
        if (video.seen) {
            put_head(SOUND, 0, 8 + count * 4, video.start + video.samples * 1000000000 / SOFT_RATE);
            put(&block, 8 + count * 4);
        }
        video.samples += count;
    }
    video.now = max(video.now, ns);
}

static void send_picture(void) {
    Taken *t = &video.taken[video.first];
    D3DLOCKED_RECT bits;
    video.first = (video.first + 1) % BEHIND;
    --video.count;
    if (FAILED(t->copy->lpVtbl->LockRect(t->copy, &bits, NULL, D3DLOCK_READONLY))) {
        fprintf(stderr, "Podrace PC: video: a picture was lost at %.3f s\n", t->ns / 1e9);
        return;
    }
    // What an encoder takes as it is, and three eighths of the bytes.
    uint32_t size[2] = {video.width, video.height}, bytes = video.width * video.height * 3 / 2;
    nv12_from(bits.pBits, bits.Pitch, (int)video.width, (int)video.height, 2, 0, TRUE, video.nv12);
    t->copy->lpVtbl->UnlockRect(t->copy);
    put_head(PICTURE, NV12, sizeof(size) + bytes, t->ns);
    put(size, sizeof(size));
    put(video.nv12, bytes);
}

static void drop(IDirect3DSurface9 **surface) {
    if (*surface)
        (*surface)->lpVtbl->Release(*surface);
    *surface = NULL;
}

static BOOL surfaces(IDirect3DDevice9 *device) {
    if (!video.small && FAILED(device->lpVtbl->CreateRenderTarget(device, video.width, video.height, D3DFMT_X8R8G8B8,
                                                                  D3DMULTISAMPLE_NONE, 0, FALSE, &video.small, NULL)))
        return FALSE;
    for (unsigned i = 0; i < BEHIND; ++i)
        if (!video.taken[i].copy &&
            FAILED(device->lpVtbl->CreateOffscreenPlainSurface(device, video.width, video.height, D3DFMT_X8R8G8B8,
                                                               D3DPOOL_SYSTEMMEM, &video.taken[i].copy, NULL)))
            return FALSE;
    return TRUE;
}

void video_step(uint32_t ms, uint32_t next) {
    EnterCriticalSection(&video.lock);
    uint64_t ns = ms * 1000000ull;
    if (video.begun || begin(ns)) {
        mix_until(ns);
        // The sound until here is in the part before this one.
        video.seen = ns >= video.from;
        video.next = max(ns, next * 1000000ull);
        video.shown = FALSE;
        video.others = 0;
    }
    LeaveCriticalSection(&video.lock);
}

void video_loading(void) { soft_sound_loading(TRUE); }

void video_loaded(void) {
    EnterCriticalSection(&video.lock);
    if (video.begun && video.next > video.now + STEP_NS)
        mix_until(video.next - STEP_NS);
    soft_sound_loading(FALSE);
    LeaveCriticalSection(&video.lock);
}

void video_picture(IDirect3DDevice9 *device, IDirect3DSurface9 *from, BOOL main) {
    EnterCriticalSection(&video.lock);
    uint64_t ns = video.now;
    BOOL wanted = video.seen && !(main && video.shown);
    // A movie is read a picture at a time, each with its sound, so it is read before the part as well.
    if (video.begun && !video.seen && main && movie_on() && surfaces(device))
        movie_draw(device, video.small, &(RECT){0, 0, (LONG)video.width, (LONG)video.height});
    if (!main) {
        // A loading screen, at the 60 it goes at. It stays when it has more than the load took.
        ns += ++video.others * STEP_NS;
        wanted = wanted && ns + STEP_NS <= video.next;
    }
    if (wanted && surfaces(device)) {
        video.shown = video.shown || main;
        Taken *t = &video.taken[(video.first + video.count) % BEHIND];
        HRESULT result = device->lpVtbl->StretchRect(device, from, NULL, video.small, NULL, D3DTEXF_LINEAR);
        if (SUCCEEDED(result) && main && movie_on())
            movie_draw(device, video.small, &(RECT){0, 0, (LONG)video.width, (LONG)video.height});
        if (SUCCEEDED(result))
            result = device->lpVtbl->GetRenderTargetData(device, video.small, t->copy);
        if (SUCCEEDED(result)) {
            t->ns = ns;
            if (++video.count == BEHIND)
                send_picture();
        } else {
            fprintf(stderr, "Podrace PC: video: no picture at %.3f s (%#lx)\n", ns / 1e9, (unsigned long)result);
        }
    }
    LeaveCriticalSection(&video.lock);
}

void video_lost(void) {
    if (!video.on)
        return;
    EnterCriticalSection(&video.lock);
    while (video.count)
        send_picture();
    drop(&video.small);
    for (unsigned i = 0; i < BEHIND; ++i)
        drop(&video.taken[i].copy);
    LeaveCriticalSection(&video.lock);
}

void video_finish(uint32_t ms, BOOL whole) {
    if (!video.on || !video.begun)
        return;
    EnterCriticalSection(&video.lock);
    while (video.count)
        send_picture();
    mix_until(ms * 1000000ull);
    put_head(END, whole ? 0 : 1, 0, video.now);
    shutdown(video.socket, SD_SEND);
    // Until the launcher has it all.
    char rest;
    while (recv(video.socket, &rest, 1, 0) > 0)
        ;
    LeaveCriticalSection(&video.lock);
}
