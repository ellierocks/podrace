// SPDX-License-Identifier: GPL-2.0-or-later
#include <winsock2.h>
#include "video.h"
#include "movie.h"
#include "nv12.h"
#include "nv12-card.h"
#include "soft-sound.h"

#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

// Pictures are read from the GPU this many later, so that neither waits for the other. Then another thread
// makes each into what is sent, while the game goes on: there is one more copy than pictures being read, and
// that thread has until its turn comes round again.
enum { BEHIND = 3, COPIES = BEHIND + 1, PICTURE = 1, SOUND = 2, END = 3, NV12 = 2, IN_RING = 3, VERSION = 4 };

typedef struct {
    IDirect3DSurface9 *copy;
    uint64_t ns;
    // While the other thread reads it: where its pixels are. The game's thread unlocks it afterwards.
    const uint8_t *bits;
    int pitch;
    volatile LONG sending;
} Taken;

static struct {
    BOOL on, begun, failed;
    BOOL seen; // The video has got to this game's part of the recording.
    unsigned port, width, height;
    SOCKET socket;
    uint64_t from;             // Where this game's part begins, in ns on the recording's clock.
    BOOL shown;                // The step has its picture.
    unsigned others;           // Pictures from a loading screen since the step began.
    // The step's picture at the video's size. The card makes it NV12 before it is read back, if it can.
    IDirect3DSurface9 *small;
    Nv12Card card;
    BOOL by_processor;
    Taken taken[COPIES];
    unsigned first, count;
    uint8_t *nv12; // A picture as it is sent through the socket.
    CRITICAL_SECTION lock;
    // The thread that sends pictures: which of `taken` it is to send, in order, and when it has sent one.
    HANDLE sender, due, sent_one;
    Taken *queue[COPIES];
    unsigned queue_first, queue_count;
    CRITICAL_SECTION queue_lock, send_lock; // A record goes through the socket whole.
    // Memory shared with the launcher, which pictures are left in instead (PODRACE_VIDEO_RING): `slots` of
    // them. The launcher sends a byte for each one that may be written again.
    char ring_path[MAX_PATH];
    uint8_t *ring;
    unsigned slots;
    uint64_t pictures, given_back;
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
    InitializeCriticalSection(&video.queue_lock);
    InitializeCriticalSection(&video.send_lock);
    video.socket = INVALID_SOCKET;
    DWORD named = GetEnvironmentVariableA("PODRACE_VIDEO_RING", video.ring_path, sizeof(video.ring_path));
    if (!named || named >= sizeof(video.ring_path))
        video.ring_path[0] = 0;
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

// A whole record: sounds come from the game's thread and pictures from another.
static void put_record(uint8_t kind, uint8_t stream, uint64_t ns, const void *first, uint32_t first_size,
                       const void *rest, uint32_t rest_size) {
    uint8_t head[16] = {kind, stream};
    uint32_t bytes = first_size + rest_size;
    memcpy(head + 4, &bytes, 4);
    memcpy(head + 8, &ns, 8);
    EnterCriticalSection(&video.send_lock);
    // What is small goes in one piece: each piece is a packet of its own.
    static uint8_t whole[sizeof(head) + 4096];
    if (first_size <= sizeof(whole) - sizeof(head)) {
        memcpy(whole, head, sizeof(head));
        if (first_size)
            memcpy(whole + sizeof(head), first, first_size);
        put(whole, sizeof(head) + first_size);
    } else {
        put(head, sizeof(head));
        put(first, first_size);
    }
    put(rest, rest_size);
    LeaveCriticalSection(&video.send_lock);
}

// The launcher's memory for pictures, if it made some and it is of pictures this size.
static void open_ring(void) {
    if (!video.ring_path[0])
        return;
    HANDLE file = CreateFileA(video.ring_path, GENERIC_READ | GENERIC_WRITE,
                              FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, NULL, OPEN_EXISTING, 0, NULL);
    if (file == INVALID_HANDLE_VALUE)
        return;
    DWORD size = GetFileSize(file, NULL), bytes = video.width * video.height * 3 / 2;
    HANDLE mapping = size != INVALID_FILE_SIZE && size >= 3 * bytes && size % bytes == 0
                         ? CreateFileMappingA(file, NULL, PAGE_READWRITE, 0, 0, NULL)
                         : NULL;
    if (mapping)
        video.ring = MapViewOfFile(mapping, FILE_MAP_WRITE, 0, 0, 0);
    if (video.ring)
        video.slots = size / bytes;
    // The view keeps both.
    if (mapping)
        CloseHandle(mapping);
    CloseHandle(file);
}

static DWORD WINAPI send_pictures(void *unused);

static BOOL begin(uint64_t ns) {
    struct sockaddr_in to = {.sin_family = AF_INET, .sin_port = htons((u_short)video.port)};
    to.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    video.socket = socket(AF_INET, SOCK_STREAM, IPPROTO_TCP);
    int room = 1 << 22;
    setsockopt(video.socket, SOL_SOCKET, SO_SNDBUF, (char *)&room, sizeof(room));
    // A record that says which slot a picture is in is a few bytes. Kept back to go with more, as small writes
    // are unless this says otherwise, it reached the launcher after the game had run out of slots to write in.
    setsockopt(video.socket, IPPROTO_TCP, TCP_NODELAY, (char *)&(BOOL){TRUE}, sizeof(BOOL));
    if (video.socket == INVALID_SOCKET || connect(video.socket, (struct sockaddr *)&to, sizeof(to))) {
        fprintf(stderr, "Podrace PC: video: no launcher at port %u (%d)\n", video.port, WSAGetLastError());
        TerminateProcess(GetCurrentProcess(), 1);
        return FALSE;
    }
    uint64_t first = max(ns, video.from);
    uint32_t hello[] = {VERSION, 60, 1};
    put("PODV", 4);
    put(hello, sizeof(hello));
    put(&first, sizeof(first));
    open_ring();
    video.due = CreateSemaphoreA(NULL, 0, COPIES, NULL);
    video.sent_one = CreateEventA(NULL, FALSE, FALSE, NULL);
    video.sender = video.due && video.sent_one ? CreateThread(NULL, 0, send_pictures, NULL, 0, NULL) : NULL;
    video.begun = TRUE;
    fprintf(stderr, "Podrace PC: video: %ux%u from %.3f s%s\n", video.width, video.height, first / 1e9,
            video.ring ? ", through shared memory" : "");
    return TRUE;
}

static void put_sound(const int16_t *samples, unsigned count, uint64_t ns) {
    struct {
        uint32_t rate, divisor;
        int16_t samples[SOFT_BLOCK][2];
    } block = {.rate = SOFT_RATE, .divisor = 1};
    memcpy(block.samples, samples, count * sizeof(block.samples[0]));
    put_record(SOUND, 0, ns, &block, 8 + count * 4, NULL, 0);
}

// Who gets the sound from here on. It counts from the recording's start in every game, so that the parts meet.
static SoftSound listener(void) { return video.seen ? put_sound : NULL; }

// A slot of the shared memory that the launcher has given back. It waits for one if the game is that far ahead.
static uint8_t *free_slot(uint32_t *slot) {
    for (;;) {
        u_long waiting = 0;
        ioctlsocket(video.socket, FIONREAD, &waiting);
        char back[64];
        if (!waiting && video.pictures - video.given_back < video.slots)
            break;
        // With nothing waiting this stays until the launcher gives one back.
        int got = recv(video.socket, back, (int)min(max(waiting, 1ul), sizeof(back)), 0);
        if (got <= 0) {
            fprintf(stderr, "Podrace PC: video: the launcher stopped listening (%d)\n", WSAGetLastError());
            TerminateProcess(GetCurrentProcess(), 0);
        }
        video.given_back += (unsigned)got;
    }
    *slot = (uint32_t)(video.pictures % video.slots);
    return video.ring + (size_t)*slot * (video.width * video.height * 3 / 2);
}

// Writes one picture as an encoder takes it, NV12, which is three eighths of the bytes.
static void write_picture(const Taken *t, uint8_t *to) {
    if (video.by_processor)
        nv12_from(t->bits, t->pitch, (int)video.width, (int)video.height, 2, 0, TRUE, to);
    else
        nv12_card_copy(t->bits, t->pitch, (int)video.width, (int)video.height, to);
}

// Sends one picture, or says which slot of the shared memory it is in.
static void send_picture(const Taken *t) {
    uint32_t size[3] = {video.width, video.height}, bytes = video.width * video.height * 3 / 2;
    if (video.ring) {
        write_picture(t, free_slot(&size[2]));
        put_record(PICTURE, IN_RING, t->ns, size, sizeof(size), NULL, 0);
    } else {
        write_picture(t, video.nv12);
        put_record(PICTURE, NV12, t->ns, size, 2 * sizeof(size[0]), video.nv12, bytes);
    }
    ++video.pictures;
}

static DWORD WINAPI send_pictures(void *unused) {
    (void)unused;
    for (;;) {
        WaitForSingleObject(video.due, INFINITE);
        EnterCriticalSection(&video.queue_lock);
        Taken *t = video.queue[video.queue_first];
        video.queue_first = (video.queue_first + 1) % COPIES;
        --video.queue_count;
        LeaveCriticalSection(&video.queue_lock);
        send_picture(t);
        InterlockedExchange(&t->sending, 0);
        SetEvent(video.sent_one);
    }
    return 0;
}

// Waits until the other thread has sent this picture, and lets go of its pixels.
static void sent(Taken *t) {
    if (!t->bits)
        return;
    while (InterlockedCompareExchange(&t->sending, 0, 0))
        WaitForSingleObject(video.sent_one, 50);
    t->copy->lpVtbl->UnlockRect(t->copy);
    t->bits = NULL;
}

// Hands the oldest picture that was read from the GPU to the thread that sends them.
static void send_oldest(void) {
    Taken *t = &video.taken[video.first];
    D3DLOCKED_RECT bits;
    video.first = (video.first + 1) % COPIES;
    --video.count;
    if (FAILED(t->copy->lpVtbl->LockRect(t->copy, &bits, NULL, D3DLOCK_READONLY))) {
        fprintf(stderr, "Podrace PC: video: a picture was lost at %.3f s\n", t->ns / 1e9);
        return;
    }
    t->bits = bits.pBits;
    t->pitch = bits.Pitch;
    if (!video.sender) {
        send_picture(t);
        sent(t);
        return;
    }
    InterlockedExchange(&t->sending, 1);
    EnterCriticalSection(&video.queue_lock);
    video.queue[(video.queue_first + video.queue_count++) % COPIES] = t;
    LeaveCriticalSection(&video.queue_lock);
    ReleaseSemaphore(video.due, 1, NULL);
}

// Every picture that was taken is sent, and none is still being read.
static void send_all(void) {
    while (video.count)
        send_oldest();
    for (unsigned i = 0; i < COPIES; ++i)
        sent(&video.taken[i]);
}

static void drop(IDirect3DSurface9 **surface) {
    if (*surface)
        (*surface)->lpVtbl->Release(*surface);
    *surface = NULL;
}

static BOOL surfaces(IDirect3DDevice9 *device, const IDirect3DDevice9Vtbl *own) {
    if (!video.small && !video.by_processor) {
        video.by_processor = !nv12_card_open(&video.card, device, own, video.width, video.height) ||
                             FAILED(video.card.picture->lpVtbl->GetSurfaceLevel(video.card.picture, 0, &video.small));
        fprintf(stderr, "Podrace PC: video: the %s makes its colours\n", video.by_processor ? "processor" : "graphics card");
    }
    if (!video.small && FAILED(device->lpVtbl->CreateRenderTarget(device, video.width, video.height, D3DFMT_X8R8G8B8,
                                                                  D3DMULTISAMPLE_NONE, 0, FALSE, &video.small, NULL)))
        return FALSE;
    // What is read back is the card's NV12, four bytes of it to a pixel, or the picture itself.
    UINT width = video.by_processor ? video.width : (video.width + 3) / 4;
    UINT height = video.by_processor ? video.height : video.height * 3 / 2;
    for (unsigned i = 0; i < COPIES; ++i)
        if (!video.taken[i].copy &&
            FAILED(device->lpVtbl->CreateOffscreenPlainSurface(
                device, width, height, video.by_processor ? D3DFMT_X8R8G8B8 : D3DFMT_A8R8G8B8, D3DPOOL_SYSTEMMEM,
                &video.taken[i].copy, NULL)))
            return FALSE;
    return TRUE;
}

void video_step(uint32_t ms, uint32_t next) {
    uint64_t ns = ms * 1000000ull;
    if (!video.on) {
        soft_sound_step(ns, next * 1000000ull, NULL);
        return;
    }
    EnterCriticalSection(&video.lock);
    if (video.begun || begin(ns)) {
        soft_sound_step(ns, next * 1000000ull, listener());
        // The sound until here is in the part before this one.
        video.seen = ns >= video.from;
        video.shown = FALSE;
        video.others = 0;
    }
    LeaveCriticalSection(&video.lock);
}

void video_loading(BOOL now) {
    if (video.on)
        EnterCriticalSection(&video.lock);
    if (soft_sound_on())
        soft_sound_loading(now, listener());
    if (video.on)
        LeaveCriticalSection(&video.lock);
}

void video_picture(IDirect3DDevice9 *device, const IDirect3DDevice9Vtbl *own, IDirect3DSurface9 *from, BOOL main) {
    EnterCriticalSection(&video.lock);
    uint64_t ns = soft_sound_now();
    BOOL wanted = video.seen && !(main && video.shown);
    // A movie is read a picture at a time, each with its sound, so it is read before the part as well.
    if (video.begun && !video.seen && main && movie_on() && surfaces(device, own))
        movie_draw(device, video.small, &(RECT){0, 0, (LONG)video.width, (LONG)video.height});
    if (!main) {
        // A loading screen, at the 60 it goes at. It stays when it has more than the load took.
        ns += ++video.others * SOFT_STEP;
        wanted = wanted && ns + SOFT_STEP <= soft_sound_next();
    }
    if (wanted && surfaces(device, own)) {
        video.shown = video.shown || main;
        Taken *t = &video.taken[(video.first + video.count) % COPIES];
        // Its last picture has been sent by now, or nearly.
        sent(t);
        HRESULT result = device->lpVtbl->StretchRect(device, from, NULL, video.small, NULL, D3DTEXF_LINEAR);
        if (SUCCEEDED(result) && main && movie_on())
            movie_draw(device, video.small, &(RECT){0, 0, (LONG)video.width, (LONG)video.height});
        if (SUCCEEDED(result) && !video.by_processor)
            result = nv12_card_draw(&video.card, device, own, video.width, video.height);
        if (SUCCEEDED(result))
            result = device->lpVtbl->GetRenderTargetData(device, video.by_processor ? video.small : video.card.target, t->copy);
        if (SUCCEEDED(result)) {
            t->ns = ns;
            if (++video.count == BEHIND)
                send_oldest();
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
    send_all();
    drop(&video.small);
    nv12_card_close(&video.card);
    for (unsigned i = 0; i < COPIES; ++i)
        drop(&video.taken[i].copy);
    LeaveCriticalSection(&video.lock);
}

void video_finish(uint32_t ms, BOOL whole) {
    if (!video.on || !video.begun)
        return;
    EnterCriticalSection(&video.lock);
    send_all();
    soft_sound_until(ms * 1000000ull, listener());
    put_record(END, whole ? 0 : 1, soft_sound_now(), NULL, 0, NULL, 0);
    shutdown(video.socket, SD_SEND);
    // Until the launcher has it all.
    char rest;
    while (recv(video.socket, &rest, 1, 0) > 0)
        ;
    LeaveCriticalSection(&video.lock);
}
