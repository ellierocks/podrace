// SPDX-License-Identifier: GPL-2.0-or-later
#include <windows.h>
#include <stdio.h>
#include "stock.h"

static BOOL trace;

#include "ahead.h"
#include "code.h"
#include "crash.h"
#include "link.h"
#include "snapshot.h"
#include "effects.h"
#include "movie.h"
#include "music.h"
#include "mods.h"
#include "pacing.h"
#include "present.h"
#include "repair.h"
#include "replay.h"
#include "replay-cache.h"
#include "replay-graphics.h"
#include "replayed.h"
#include "show-input.h"
#include "volume.h"
#include "smooth.h"
#include "stats.h"
#include "tour.h"
#include "video.h"
static BOOL linked;
#include "input.h"

// JP 1.0 samples QueryPerformanceCounter at these four simulation call sites.
// The first argument is the game's nominal step (1/60), the second a stall cap.
// Keep real time for presentation and the network. The call also set the last step's length, which
// only the fade of a looping sound still reads: left at 0, no loop ever ended.
static float fixed_step(float nominal, float cap) {
    (void)cap;
    *(float *)0x3017528 = nominal;
    return nominal;
}

// Playing alone and unrecorded, with the movies turned off. This is what the game does without the files.
static int skip_movie(const char *name) {
    (void)name;
    return 0;
}

// Then goes on as if there were no file.
static int step_movie(const char *name) {
    opening_movie(name, linked);
    pin_fpu();
    return 0;
}

// JP posts four kinds of asset load to one named BGWorkToDo event.
// Another copy can steal that wakeup, and the frame when a character
// appears changes both RNG streams. All four jobs ignore the job pointer
// and have no payload. Finish them and their callbacks on this frame.
static void skip_worker(void) {
}

// Match D3D9's default x87 precision. Restore round-to-nearest, masked exceptions
// and gradual underflow after device changes and before every simulation step.
void pin_fpu(void) {
    static BOOL reported;
    const WORD wanted = 0x007f;
    const DWORD wanted_sse = 0x1f80;
    WORD control;
    DWORD sse;
    __asm__ volatile("fnstcw %0" : "=m"(control));
    __asm__ volatile("stmxcsr %0" : "=m"(sse));
    if ((control & 0x0f3f) == (wanted & 0x0f3f) && (sse & 0xffc0) == wanted_sse)
        return;
    __asm__ volatile("fldcw %0" : : "m"(wanted));
    __asm__ volatile("ldmxcsr %0" : : "m"(wanted_sse));
    if (!reported) {
        reported = TRUE;
        fprintf(stderr, "Podrace PC: floating point state was %04x/%04lx, set to %04x/%04lx\n", control,
                sse, wanted, wanted_sse);
        fflush(stderr);
    }
}

// Keep immutable loose bytes, never the instances JP builds from them. Separate
// budgets so visiting rooms can't evict the character animations shared by them.
#include "asset-cache.h"
#include "cost.h"
enum {
    ANIM_CACHE_BYTES = 16 * 1024 * 1024,
    ANIM_CACHE_SLOTS = 2048,
    ANIM_PREREAD_BUDGET = 12 * 1024 * 1024,
    ROOM_CACHE_BYTES = 16 * 1024 * 1024,
    ROOM_CACHE_SLOTS = 2048,
};
static AssetCache animations = ASSET_CACHE_INIT(ANIM_CACHE_BYTES, ANIM_CACHE_SLOTS);
static AssetCache rooms = ASSET_CACHE_INIT(ROOM_CACHE_BYTES, ROOM_CACHE_SLOTS);
static int (*load_buffer)(const char *, void *, int);
static _Thread_local BOOL building_room;

// NuFileLoadBuffer reports the file size even after a short read. Only keep
// loose assets that NuFileRead actually filled in full.
static _Thread_local void *read_destination;
static _Thread_local int read_size;
static int read_buffer(int file, void *dst, int size) {
    int n = ((int (*)(int, void *, int))0x4c1820)(file, dst, size);
    read_destination = dst;
    read_size = n == size ? n : 0;
    return n;
}

static int cached_load(AssetCache *cache, const char *path, void *dst, int capacity) {
    if (*(DWORD *)0x2c1b560 || *(DWORD *)0x2c1b56c)
        return load_buffer(path, dst, capacity);

    int cached_size = 0;
    int hit = asset_cache_get(cache, path, dst, capacity, &cached_size);
    if (hit == ASSET_CACHE_HIT)
        return cached_size;
    if (hit == ASSET_CACHE_TOO_SMALL)
        return load_buffer(path, dst, capacity);

    read_destination = NULL;
    int size = load_buffer(path, dst, capacity);
    if (size <= 0 || size > capacity || read_destination != dst || read_size != size)
        return size;

    asset_cache_put(cache, path, dst, (uint32_t)size);
    return size;
}

// The game shows these in a box and waits, so without a line in the log it only looks frozen.
static int WINAPI error_box(HWND owner, const char *text, const char *title, UINT type) {
    fprintf(stderr, "Podrace PC: the game shows an error:");
    for (const char *c = text; *c; ++c)
        fputc(*c == '\n' || *c == '\r' ? ' ' : *c, stderr);
    fputc('\n', stderr);
    fflush(stderr);
    return MessageBoxA(owner, text, title, type);
}

static BOOL log_errors(void) {
    DWORD stock = (DWORD)MessageBoxA, ours = (DWORD)error_box;
    return patch(0x64627c, (const BYTE *)&stock, (const BYTE *)&ours, sizeof(ours)); // Its import.
}

// The game tells a debugger about every name that it can't find, hundreds in some rooms, and that takes as long
// when there is none. It made up half of some loads.
static void WINAPI no_debugger(const char *text) { (void)text; }
static BOOL skip_debug_text(void) {
    return replace_import("kernel32.dll", "OutputDebugStringA", (void *)no_debugger) != NULL;
}

static int load_animation(const char *path, void *dst, int capacity) {
    if (!asset_path_has_prefix(path, "chars\\"))
        return load_buffer(path, dst, capacity);
    if (!*(DWORD *)0x2c1b560 && !*(DWORD *)0x2c1b56c)
        asset_cache_start_preread(&animations, "lego_data\\chars", sizeof("lego_data\\") - 1,
                                 ".ani", ANIM_PREREAD_BUDGET);
    return cached_load(&animations, path, dst, capacity);
}

static void answer_while_loading(void);
static int load_asset(const char *path, void *dst, int capacity) {
    answer_while_loading();
    if (asset_path_has_prefix(path, "chars\\") &&
        (asset_path_has_suffix(path, ".ani") || asset_path_has_suffix(path, ".bsa")))
        return load_animation(path, dst, capacity);
    if (building_room &&
        (asset_path_has_prefix(path, "levels\\") || asset_path_has_prefix(path, "cut\\")))
        return cached_load(&rooms, path, dst, capacity);
    return load_buffer(path, dst, capacity);
}

static BOOL skip_file_exists_debug_write(void) {
    // JP 1.0 opens and closes poo.txt in write mode before checking each asset.
    // Jump over the whole debug write, leaving path construction and GetFileAttributesA intact.
    const BYTE debug_write[] = {0x68, 0xac, 0xb1, 0x77, 0x00, 0x68, 0xb0, 0xb1, 0x77, 0x00};
    const BYTE skip[] = {0xeb, 0x1f, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90};
    return patch(0x4fad24, debug_write, skip, sizeof(skip));
}

// A room's load searches its settings for a few hundred names, a third of its time.
#include "find-text.h"
static BOOL quick_search(void) {
    const BYTE entry[] = {0x8b, 0x44, 0x24, 0x04, 0x80, 0x38, 0x00};
    return jump(0x4cde30, entry, sizeof(entry), find_text);
}

static BOOL room_loads(void) {
    const BYTE entry[] = {0x55, 0x8b, 0xec, 0x83, 0xec, 0x08};
    load_buffer = wrap(0x4c1510, entry, sizeof(entry), load_asset);
    // JP clears the entire room buffer, even the unused tail. At this point
    // EDX is its byte count and EBP its start. The next instruction replaces
    // EDX and neither the flags nor EAX, ECX or EDI are live.
    const BYTE stock[] = {0xc1, 0xe9, 0x02, 0x8b, 0xfd, 0xf3, 0xab, 0x8b,
                          0xca, 0x83, 0xe1, 0x03, 0xf3, 0xaa};
    BYTE call[sizeof(stock)] = {0x52, 0x55, 0xe8}; // push edx; push ebp; call stdcall
    DWORD delta = (DWORD)snapshot_clear_room - 0x453dab;
    memcpy(call + 3, &delta, sizeof(delta));
    memset(call + 7, 0x90, sizeof(call) - 7);
    return load_buffer && patch(0x453da4, stock, call, sizeof(call));
}

typedef void (*Load)(void);
static void load_now(Load load, Load done, void *data, DWORD size) {
    (void)data;
    (void)size;
    if (linked && link_retry())
        return;
    unsigned frame = linked ? link_current() : replay_current();
    ahead_load_began();
    if (!linked)
        replay_leaving();
    replay_note(EVENT_LOAD, frame);
    crash_state(WATCH_LOAD, TRUE);
    if (video_on())
        video_loading();
    load();
    if (done)
        done();
    ahead_load_ended();
    crash_state(WATCH_LOAD, FALSE);
    if (video_on())
        video_loaded();
    replay_note(EVENT_LOADED, frame);
    pacing_mark_outlier();
    pin_fpu();
}

// The diner loads another visitor whenever 1 MiB of the characters' memory is left. These two need more, so
// their last animations didn't fit. The game showed errors for each, then used whatever was in memory as
// the animation, which can crash. Pass them over when they don't fit: the game picks again on the next step.
typedef void (*Request)(Load, Load, void *, DWORD);
static Request request_visitor;
static void load_visitor(Load load, Load done, void *data, DWORD size) {
    enum { QUI_GON = 3, OBI_WAN_MASTER = 5 };
    int *visitor = (int *)0x769704;
    DWORD left = *(DWORD *)0x7995d4 - *(DWORD *)0x7995d0;
    DWORD needed = *visitor == QUI_GON ? 1200 * 1024 : *visitor == OBI_WAN_MASTER ? 1056 * 1024 : 0;
    if (left < needed)
        *visitor = -1;
    else
        request_visitor(load, done, data, size);
}

// Shadows, glows and trails share 100 places a frame. In a big crowd the game showed an error for each one
// past that and wrote it over the memory before them. Leave those out of the picture instead.
static int (*draw_flat)(void *, void *, void *, int);
static int draw_flat_if_room(void *vertices, void *material, void *matrix, int count) {
    return *(int *)0x7795e4 > 0 ? draw_flat(vertices, material, matrix, count) : 0;
}

static BOOL full_memory(BOOL steady) {
    const BYTE entry[] = {0x83, 0xec, 0x08, 0x55, 0x8b, 0x6c, 0x24, 0x1c};
    draw_flat = wrap(0x4b5c90, entry, sizeof(entry), draw_flat_if_room);
    request_visitor = steady ? load_now : (Request)0x401010;
    return draw_flat && redirect((BYTE *)0x4188c5, 0x401010, load_visitor);
}

static void build_room(void *world) {
    BOOL reseeded = linked && link_room();
    replay_room_built(linked ? link_current() : replay_current(), reseeded);
    building_room = TRUE;
    ((void (*)(void *))0x453f00)(world);
    building_room = FALSE;
}

// ReadPads and the in-level drop-out loop both call ReadPad once per port.
static int linked_pad(int port) {
    if (!port && !sampled) {
        replay_text.on = FALSE; // A movie can come between a text and its room. No jump can start or end in that.
        sample_frame();
    }
    return ((int (*)(int))0x456590)(port);
}

// The step that pushes characters apart (0x4d2e10, or 0x4d38c0 in some levels) takes 64 flags for who
// stays put when shoved. Its caller at 0x432a80 never fills them in, here or on the GameCube, so the
// game uses whatever is left on the stack. The game's own leftovers are the same in every room: all set
// but the first and seventh, so Player 1 gives way and Player 2 doesn't. The fifth is whatever drawing
// left there, or our own calls: set in co-op, clear in a replay. Pass what co-op has always had.
static void push_apart(DWORD target, void *ai, int count, void **list, float dt) {
    DWORD fixed[64];
    for (int i = 0; i < 64; ++i)
        fixed[i] = i != 0 && i != 6;
    ((void (*)(void *, int, void **, DWORD *, float))target)(ai, count, list, fixed, dt);
}
static void push_apart_2d(void *ai, int count, void **list, DWORD *fixed, float dt) {
    (void)fixed;
    push_apart(0x4d2e10, ai, count, list, dt);
}
static void push_apart_other(void *ai, int count, void **list, DWORD *fixed, float dt) {
    (void)fixed;
    push_apart(0x4d38c0, ai, count, list, dt);
}

// Drawing a character works out a matrix for each joint in 0x416a40's 16 KB of stack, then keeps the
// places of its hands and other attachment points. Some models have points on joints that never get a
// matrix, so the character would keep whatever was on the stack: not the same after a replayed step,
// or on the other seat.
typedef struct { DWORD values[17]; } DrawArgs;
static int clear_joints(DrawArgs args) {
    memset((void *)args.values[14], 0, 0x4000);
    return ((int (*)(DrawArgs))0x4bc590)(args);
}

// Whose pads work the menus is settled in the main loop just before Update (4587c6), and kept where no saved step
// has it. A step that is run again, or that a replay jumps to, begins after that, so settle it once more. Left as
// some other step had it, a held direction would count as let go, and the menu's cursor go too far.
static void choose_menu_pads(void) {
    const BYTE *one = *(const BYTE **)0x78b294, *two = *(const BYTE **)0x78b298;
    int first = one != NULL, second = two != NULL;
    if (one && two) {
        first = *(const DWORD *)(one + 0x204) >> 7 & 1;
        second = *(const DWORD *)(two + 0x204) >> 7 & 1;
    }
    ((void (*)(int, int, int))0x4f92f0)(first, second, *(const int *)0x7732fc);
}

// A chapter's opening text has a loop of its own (453835), in a function that the main one (457f90) calls between two
// chapters. Everything is in the game's memory in both loops, but for what ReplayText has. So a jump can go from either
// into the other: it makes the stack as that loop has it, and goes on there. The main function keeps nothing else on
// its stack that it still needs, and has -1 and 0 in EBX and EDI.
static DWORD main_stack, main_frame;

__attribute__((noreturn)) static void go_to_room(void) {
    __asm__ volatile("mov %0, %%esp\n"
                     "mov %1, %%ebp\n"
                     "or $-1, %%ebx\n"
                     "xor %%edi, %%edi\n"
                     "jmp *%2"
                     : : "a"(main_stack), "c"(main_frame), "d"(0x458854)); // Where it calls Update.
    __builtin_unreachable();
}

// As if the text had been called from 4582d3, and had got to where it reads the pads.
__attribute__((noreturn)) static void go_to_text(void) {
    __asm__ volatile("mov %0, %%esp\n"
                     "mov %1, %%ebp\n"
                     "push $0x4582d8\n"
                     "push %%ebp\n"
                     "mov %%esp, %%ebp\n"
                     "and $-8, %%esp\n"
                     "sub $0x20, %%esp\n"
                     "push $-1\n" // EBX, EBP, ESI and EDI, which it puts back at its end.
                     "push %%ebp\n"
                     "push $0\n"
                     "push $0\n"
                     "xor %%ebp, %%ebp\n" // What it has in them.
                     "mov $1, %%esi\n"
                     "mov $0x3f800000, %%edi\n"
                     "jmp *%2"
                     : : "a"(main_stack), "c"(main_frame), "d"(0x45385a));
    __builtin_unreachable();
}

// Where the text reads the pads for a step. They are there already after go_to_text().
static void text_step(void) {
    DWORD *stack = (DWORD *)__builtin_frame_address(0) + 2; // Where the text has it.
    if (!sampled) {
        // The main loop recovers a lost device before each step, but the text never does.
        ((void (*)(void))0x521700)();
        replay_text = (ReplayText){TRUE, stack[4], stack[5], stack[9]};
        sample_frame();
        if (!replay_text.on)
            go_to_room();
    }
    stack[4] = replay_text.skipped;
    stack[5] = replay_text.prompt;
    stack[9] = replay_text.volume;
    // The text only gives the device its camera before the first step (4b2be0), and its letters go by the mipmaps that
    // the last step drawn left off (53d77d). After a jump or a reset both can be different.
    ((void (*)(DWORD, DWORD))0x527540)(D3DTS_VIEW, 0x7a0ac0);
    ((void (*)(DWORD, DWORD))0x527540)(D3DTS_PROJECTION, 0x7a0b00);
    for (DWORD i = 0; i < 8; ++i)
        ((void (*)(DWORD, DWORD, DWORD))0x5273a0)(i, D3DSAMP_MIPFILTER, D3DTEXF_NONE);
    ((void (*)(void))0x456830)();
}

static void update_step(int *flag) {
    if (!linked) {
        replay_step(flag);
        if (!sampled)
            sample_frame();
        if (replay_text.on)
            go_to_text();
        choose_menu_pads();
        mods_step(replay_current(), frame_input);
        pin_fpu();
        ((void (*)(int *))0x457220)(flag);
        tour_door(replay_current(), 0);
        replay_step(NULL);
        return;
    }
    if (link_finish_pre_correction()) {
        // Fallback if a hidden pre-correction draw skipped present(): clear the
        // sampled latch and finish the interrupted wait before sampling live+1.
        sampled = FALSE;
        pacing_resume_wait(NULL, NULL);
    }
    link_step(flag);
    if (!sampled)
        sample_frame();
    do {
        choose_menu_pads();
        mods_step(link_current(), frame_input);
        pin_fpu();
        ((void (*)(int *))0x457220)(flag);
    } while (link_settle(frame_input));
    link_step(NULL);
}

static void update(int *flag) {
    main_stack = (DWORD)flag - 0x10;
    main_frame = *(DWORD *)__builtin_frame_address(0);
    replay_text.on = FALSE;
    link_draw(FALSE); // The last step may have left its room without a swap.
    update_step(flag);
    link_draw(TRUE);
}

// Outside co-op and replays, only for the mods.
static void update_mods(int *flag) {
    static unsigned frame;
    if (!sampled)
        sample_frame();
    mods_step(++frame, frame_input);
    pin_fpu();
    ((void (*)(int *))0x457220)(flag);
}

// Measure pad sampling to Present even when PODRACE_PC_INPUT is unset.
static int trace_pad(BYTE *pad) {
    present_note_sample();
    return ((int (*)(BYTE *))0x4faaa0)(pad);
}

// Present the completed frame first, then pace the start of the next frame.
// Waiting after Present instead of before it lets the next frame's PeekMessage
// and ReadPads sample input right before simulation and rendering, shortening
// press-to-present latency by nearly a full refresh without changing simulation.
// Ctrl+Shift+R in the game's window closes it for a fast restart: linked, both launchers start
// the run again; solo, exit code 4 asks the launcher to start the game again. The combo has to
// be let go once first, so one still held from the last reset doesn't end the next game.
static void reset_hotkey(void) {
    BOOL down = (GetAsyncKeyState(VK_CONTROL) & 0x8000) && (GetAsyncKeyState(VK_SHIFT) & 0x8000) &&
                (GetAsyncKeyState('R') & 0x8000);
    DWORD pid = 0;
    GetWindowThreadProcessId(GetForegroundWindow(), &pid);
    if (!take_reset(down, pid == GetCurrentProcessId()))
        return;
    replay_close();
    if (linked)
        link_reset();
    stats_finish("reset");
    TerminateProcess(GetCurrentProcess(), 4);
}

// JP 1.0's movie pump can consume WM_QUIT and carry on drawing to the
// destroyed window. Let the normal quit path run first. If the game comes
// back for more messages, finish just as we do on a linked Stop. Never
// infer closure from focus, visibility or a graphics error.
static void finish_closed_game(const char *reason) {
    replay_close();
    stats_finish(reason);
    replay_ended();
    TerminateProcess(GetCurrentProcess(), 0);
}

static BOOL WINAPI wine_peek(MSG *msg, HWND window, UINT first, UINT last, UINT remove) {
    static HWND closing;
    HWND game = *(HWND *)0x3014d4c;
    if (closing) {
        if (game == closing && !IsWindow(closing))
            finish_closed_game("window closed");
        closing = NULL;
    }
    BOOL got = PeekMessageA(msg, window, first, last, remove);
    present_pumped();
    if (got && msg->message == WM_QUIT && (remove & PM_REMOVE))
        closing = game;
    return got;
}

// For playback sessions, other than live ones, the pipe only carries Stop. EOF means Podrace
// itself went away. Solo games play on without it. Linked games have their own
// command thread in link.c which already finishes on either event.
static DWORD WINAPI local_commands(void *input) {
    char command;
    DWORD size;
    ReadFile(input, &command, 1, &size, NULL);
    HWND game = *(HWND *)0x3014d4c;
    if (game && PostMessageW(game, WM_CLOSE, 0, 0))
        Sleep(2500); // Give the game's usual save and exit path first chance.
    finish_closed_game("stop");
    return 0;
}

static BOOL take_message(HWND window, UINT message, MSG *msg) {
    if (!PeekMessageW(msg, window, message, message, PM_REMOVE))
        return FALSE;
    if (msg->message != WM_QUIT)
        return TRUE;
    PostQuitMessage((int)msg->wParam);
    return FALSE;
}

// The game's own pump doesn't run during a wait, so its X and Alt+F4 would do nothing. Look at every
// queued message: Alt's own comes before F4's. Other system keys and clicks on the frame are dropped,
// as handling one here would drag the window from inside the wait. The rest, such as a minimise,
// go back for the game's pump.
static BOOL asked_to_close(HWND game) {
    MSG msg, later[8];
    int count = 0;
    BOOL close = FALSE;
    if (PeekMessageW(&msg, game, WM_CLOSE, WM_CLOSE, PM_NOREMOVE) && msg.message == WM_CLOSE)
        return TRUE;
    while (!close && take_message(game, WM_SYSKEYDOWN, &msg))
        close = msg.wParam == VK_F4 && msg.lParam >> 29 & 1;
    while (!close && take_message(game, WM_NCLBUTTONDOWN, &msg))
        close = msg.wParam == HTCLOSE;
    while (!close && count < (int)ARRAYSIZE(later) && take_message(game, WM_SYSCOMMAND, &msg)) {
        close = (msg.wParam & 0xfff0) == SC_CLOSE;
        later[count++] = msg;
    }
    for (int i = 0; !close && i < count; ++i)
        PostMessageW(game, later[i].message, later[i].wParam, later[i].lParam);
    return close;
}

// The game looks at its messages only between the steps of its main loop. A load, a movie, the opening text
// and its Start prompt each have a loop of their own that doesn't.
static double answered;

void window_answered(void) {
    static unsigned told;
    double now = pacing_now_ms();
    if (answered && now - answered >= 1000 && told < 20) {
        ++told;
        fprintf(stderr, "Podrace PC: the window didn't answer for %.0f ms\n", now - answered);
        fflush(stderr);
    }
    answered = now;
}

static int pump(void) {
    int result = ((int (*)(void))0x528870)();
    window_answered();
    return result;
}

static BOOL answer_due(void) {
    enum { ANSWER_MS = 100 };
    static DWORD thread;
    HWND game = *(HWND *)0x3014d4c;
    if (!game || pacing_now_ms() - answered < ANSWER_MS)
        return FALSE;
    if (!thread)
        thread = GetWindowThreadProcessId(game, NULL);
    return GetCurrentThreadId() == thread;
}

static void answer_while_loading(void) {
    if (!answer_due())
        return;
    answer_windows();
    pin_fpu();
    window_answered();
}

// After a step's picture, when no load is underway, so closing the window can end the game here too.
static void answer_after_step(void) {
    if (!answered)
        answered = pacing_now_ms();
    if (!answer_due())
        return;
    if (!on_wine() && asked_to_close(*(HWND *)0x3014d4c))
        finish_closed_game("window closed");
    answer_windows();
    window_answered();
}

// PeekMessage also tells Windows the window still responds.
void link_waiting(void) {
    MSG msg;
    HWND game = *(HWND *)0x3014d4c;
    if (on_wine()) {
        // Initial connection waits precede stats_wait_begin. The next frame
        // clears this hint. A close must work even with no partner to wake us.
        crash_state(WATCH_PARTNER, TRUE);
        if (game && PeekMessageW(&msg, game, WM_CLOSE, WM_CLOSE, PM_REMOVE)) {
            if (msg.message == WM_QUIT)
                PostQuitMessage((int)msg.wParam);
            else
                DispatchMessageW(&msg);
        }
        if (game && !IsWindow(game))
            finish_closed_game("window closed");
    } else if (game && asked_to_close(game)) {
        finish_closed_game("window closed");
    }
    // Let the same WH_GETMESSAGE hook see taps between 100 ms network polls.
    answer_windows();
    window_answered();
    reset_hotkey();
    stats_maybe_report(pacing_now_ms());
}

// A minimized game can run a frame without calling Direct3D Present.
static int stock_frame(int a, int b) {
    int result = ((int (*)(int, int))0x51f160)(a, b);
    present_clear_sample();
    return result;
}

static int present(int a, int b) {
    BOOL live_step = !linked || !link_replaying();
    if (live_step)
        answer_after_step();
    if (live_step && !replay_playing()) {
        reset_hotkey();
        pacing_test_hitch();
    }
    if (live_step) {
        stats_step_begin();
        present_begin_render();
    }
    int result = ((int (*)(int, int))0x51f160)(a, b);
    link_draw(FALSE);
    sampled = FALSE;
    if (live_step) {
        show_input(frame_input);
        present_end_render();
        stats_step_end(pacing_now_ms());
    } else {
        present_clear_sample();
    }
    // A repair is sent at a real rate, and its frame would soon be too old for an unpaced game.
    if (live_step && (!present_fast_pair() || repair_active()) && !replay_fast()) {
        if (ahead_crossing() && !linked)
            pacing_begin_early();
        else // In co-op the partner's pads can want the time for a correction.
            ahead_idle(pacing_left(), linked ? 1.0 : 3.0);
        pacing_wait_linked(linked ? link_wake_event() : NULL, linked ? link_arm_pre_correction : NULL);
    } else if (linked && !live_step && link_finish_pre_correction()) {
        pacing_resume_wait(link_wake_event(), link_arm_pre_correction);
    }
    if (replay_playing())
        replay_pause_loop();
    if (linked && live_step)
        music_shown();
    pin_fpu();
    return result;
}

// The game resets a lost device here, such as after leaving fullscreen and coming back.
static int __attribute__((fastcall)) reset_device(void *device) {
    BOOL was_replaying = linked && link_replaying();
    cost_stop();
    replay_flush_states();
    present_recovering(TRUE);
    snapshot_device_reset(FALSE);
    replay_cache_device_reset(FALSE);
    replay_graphics_reset(FALSE);
    // One material's buffer is made in video memory as it's first drawn (51e4d6), and the game never lets go of it. A
    // reset fails for as long as anything is left there.
    ((void (*)(void *))0x527a30)((void *)0x2fcdd8c);
    crash_state(WATCH_RESET, TRUE);
    int result = ((int(__attribute__((fastcall)) *)(void *))0x53a210)(device);
    crash_state(WATCH_RESET, FALSE);
    replay_graphics_reset(TRUE);
    replay_cache_device_reset(TRUE);
    snapshot_device_reset(TRUE);
    present_recovering(FALSE);
    pacing_reanchor();
    pin_fpu();
    if (trace) {
        fprintf(stderr, "Podrace PC: device reset complete (replaying=%d result=%d)\n",
                was_replaying ? 1 : 0, result);
        fflush(stderr);
    }
    return result;
}

// WM_ACTIVATE normally suppresses drawing and the swap in the background.
// Drawing also consumes game RNG, and the swap clears the input latch.
// Keep the active flag set. Local keyboard focus is still checked by sample().
static BOOL keep_active(void) {
    return patch(0x5283a5, (const BYTE[]){0x0f, 0x95, 0xc0, 0xa3, 0xa0, 0x5a, 0x77, 0x00},
                 (const BYTE[]){0xb0, 0x01, 0x90, 0xa3, 0xa0, 0x5a, 0x77, 0x00}, 8); // setnz al -> mov al, 1
}

// The opening text waits a little in each step, on top of the pacing. Seeking and unpaced playback don't.
static void WINAPI text_sleep(DWORD ms) {
    if (!replay_fast() && !present_fast_pair())
        Sleep(ms);
}

static BOOL text_waits(void) {
    static void(WINAPI *const wait)(DWORD) = text_sleep;
    const void *to = &wait;
    BYTE stock[] = {0xff, 0x15, 0x90, 0x60, 0x64, 0x00}, call[sizeof(stock)] = {0xff, 0x15};
    memcpy(call + 2, &to, sizeof(to));
    return patch(0x453bca, stock, call, sizeof(call));
}

// Stands in for the panel's sprintf of "fps: %d" (0x480acd, format 0x650818), whose text goes at the bottom
// right. The game's own readout stays as it is, except that a room's games coming apart or being repaired
// shows there instead, on or off: playing on after a desync would waste the run.
static int __cdecl readout_text(char *out, const char *format, int fps) {
    const char *notice = link_desynced() ? "DESYNC" : repair_notice();
    if (notice)
        return snprintf(out, 16, "%s", notice);
    if (*(const int *)0x79961c) // FPSDISPLAY
        return snprintf(out, 16, format, fps);
    out[0] = '\0';
    return 0;
}

// The jump past the readout becomes two NOPs. The text draw touches no game RNG or simulated state, so
// seats may differ.
static BOOL show_notices(void) {
    return redirect((BYTE *)0x480acd, 0x632291, readout_text) &&
           patch(0x480aaf, (const BYTE[]){0x74, 0x5d}, (const BYTE[]){0x90, 0x90}, 2);
}

// Every graphics effect for every GPU. At boot JP 1.0 asks DxDiag for the
// display adapter (DXDiagNVUtil, 0x53d010), which enumerates the whole machine
// and is slow, then opens effects only for NVIDIA cards in its table
// (0x77ef08): other GPUs get none, and the menu hides them. The function
// becomes: mark the query done and answer the table's "NVIDIA NEW" entry
// (0x77ffc8, all six effect bits). Shader tier and render target checks from
// the Direct3D caps still apply. COM init and release were balanced inside it.
static BOOL all_effects(void) {
    return patch(0x53d010,
                 (const BYTE[]){0x51, 0xa1, 0xa0, 0x9d, 0x78, 0x00, 0x56, 0x57, 0xb9, 0xc8, 0x58, 0x28,
                                0x03, 0x89, 0x44, 0x24, 0x08, 0x33, 0xff, 0xc7, 0x05, 0xc0, 0x58},
                 (const BYTE[]){0xc7, 0x05, 0xc0, 0x58, 0x28, 0x03, 0x01, 0x00, 0x00, 0x00, // done = 1
                                0xc7, 0x05, 0xc4, 0x58, 0x28, 0x03, 0xc8, 0xff, 0x77, 0x00, // card = NVIDIA NEW
                                0x33, 0xc0, 0xc3},                                          // return 0
                 23);
}

// JP builds its gameplay sine table with FSIN (4a5e28). Keep its rounded
// float angle, including the small nonzero sine at index 16384. Evaluate
// on [-pi/2, pi/2] in SSE2 doubles without x87 transcendentals or host libm.
static const double pi = 0x1.921fb54442d18p+1;

static double sine(double x) {
    double term = x, sum = x;
    for (int n = 2; n <= 18; n += 2) {
        term *= -x * x / (n * (n + 1));
        sum += term;
    }
    return sum;
}

static void fill_table(float *table) {
    for (int i = 0; i < 32768; ++i) {
        float angle = i * 0x1.921fb6p-13f; // 0x653bb4
        int half_turns = (i + 8192) / 16384;
        double value = sine(angle - half_turns * pi);
        table[i] = (float)(half_turns == 1 ? -value : value);
    }
}

static void trig_table(void) {
    pin_fpu();
    fill_table((float *)0x338fc20);
}

// NuCameraTransformClip feeds character updates (430f71, 43140f). The
// sole caller of 4b2950 always passes the projection matrix in ESI = 7a0b00.
// The same half-angle also sets the frustum slopes used by 4b1e70.
static double half_tangent;
static double perspective(float *matrix, float fov, float aspect, float front, float back) {
    double half = fov * 0.5;
    double s = sine(half), c = sine(pi * 0.5 - half);
    memset(matrix, 0, 16 * sizeof(float));
    matrix[5] = (float)(c / s);
    matrix[0] = aspect * matrix[5];
    matrix[10] = back / (back - front);
    matrix[11] = 1;
    matrix[14] = -front * matrix[10];
    return s / c;
}

static void projection(float fov, float aspect, float front, float back) {
    half_tangent = perspective((float *)0x7a0b00, fov, aspect, front, back);
}

static BOOL camera_math(void) {
    // Load the computed tangent instead of half the FOV. Replace FPTAN
    // with FLD1 to leave the original two results on the x87 stack.
    BYTE load[] = {0xdd, 0x05, 0, 0, 0, 0, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90};
    double *value = &half_tangent;
    memcpy(load + 2, &value, sizeof(value));
    return redirect((BYTE *)0x4b2d0d, 0x4b2950, projection) &&
           patch(0x4b2d93, (const BYTE[]){0xd9, 0x05, 0x20, 0xf8, 0x38, 0x03,
                                         0xd8, 0x0d, 0xb4, 0x63, 0x64, 0x00}, load, sizeof(load)) &&
           patch(0x4b2dae, (const BYTE[]){0xd9, 0xf2}, (const BYTE[]){0xd9, 0xe8}, 2);
}

// Only the save and video confirmation menus need a common millisecond
// clock. The rollback cursor rewinds along with their saved start times.
static DWORD menu_ticks(void) {
    unsigned frame = linked ? link_current() : replay_current();
    return (DWORD)((uint64_t)frame * 1000 / 60);
}

static DWORD menu_elapsed(DWORD start) { return menu_ticks() - start; }

static BOOL menu_clocks(void) {
    // The save code calls GetTickCount directly through the import table.
    static DWORD (*const ticks)(void) = menu_ticks;
    const void *slot = &ticks;
    BYTE call[] = {0xff, 0x15, 0, 0, 0, 0};
    memcpy(call + 2, &slot, sizeof(slot));
    const BYTE stock[] = {0xff, 0x15, 0xb8, 0x60, 0x64, 0x00};
    return patch(0x4fe81c, stock, call, sizeof(call)) &&
           patch(0x4fe859, stock, call, sizeof(call)) &&
           patch(0x4fe8f0, stock, call, sizeof(call)) &&
           redirect((BYTE *)0x45e0bf, 0x529080, menu_ticks) &&
           redirect((BYTE *)0x45e5b0, 0x529080, menu_ticks) &&
           redirect((BYTE *)0x45e1a5, 0x5290a0, menu_elapsed) &&
           redirect((BYTE *)0x45e226, 0x5290a0, menu_elapsed);
}

// Space skips a cutscene and Escape opens a menu outside the pad reader.
// Keep the synchronized pad checks and skip the physical rebinding dialog.
static const BYTE *no_keys(void) {
    static const BYTE empty[256];
    return empty;
}

static BOOL synced_controls(void) {
    return redirect((BYTE *)0x41e7b2, 0x4f9a70, no_keys) &&
           redirect((BYTE *)0x45dbc0, 0x4f9a70, no_keys) &&
           patch(0x4b475a, (const BYTE[]){0x74, 0x17}, (const BYTE[]){0xeb, 0x17}, 2);
}

// All seven callers test only for 2 (stream still priming). The sound
// thread clears that flag at 4e688f after reading the DirectSound cursor.
// Let the cutscene and music state machines proceed on the requesting
// frame. The worker still fills and plays the buffers on its own clock.
static BOOL stream_ready(void) {
    return patch(0x4e63e0, (const BYTE[]){0x8b, 0x44, 0x24, 0x04, 0x8a, 0x88},
                 (const BYTE[]){0xb8, 1, 0, 0, 0, 0xc3}, 6);
}

// Test the renderer's D3DX dispatch separately. JP uses its own matrices
// for simulation. --unlike makes one seat use the scalar D3DX routines.
static BOOL plain_d3dx(void) {
    return patch(0x54a59d, (const BYTE[]){0x0f, 0x84}, (const BYTE[]){0x90, 0xe9}, 2);
}

// JP strips the file name and changes directory at 5287d6/5287e1. Keep the launcher's
// working directory for data, options and saves, including an install with a non-ANSI path.
// Leave the C runtime's other GetModuleFileNameA calls alone.
static DWORD WINAPI game_path(HMODULE module, char *path, DWORD size) {
    static const char name[] = ".\\LegoStarwars.exe";
    if (path != (char *)0x3014d88 || size < sizeof(name))
        return GetModuleFileNameA(module, path, size);
    memcpy(path, name, sizeof(name));
    return sizeof(name) - 1;
}

static BOOL large_address_aware(void) {
    IMAGE_DOS_HEADER *base = (void *)GetModuleHandleW(NULL);
    IMAGE_NT_HEADERS *pe = (void *)((BYTE *)base + base->e_lfanew);
    return (pe->FileHeader.Characteristics & IMAGE_FILE_LARGE_ADDRESS_AWARE) != 0;
}

// Test from inside the game. On Wine a remote allocation by an LAA runner can be
// above the game's own limit, and Proton can raise that limit even for the original.
static void report_image(void) {
    char note[128];
    DWORD n = GetEnvironmentVariableA("PODRACE_PC_IMAGE_NOTE", note, sizeof(note));
    volatile DWORD *page = VirtualAlloc(NULL, 4096, MEM_RESERVE | MEM_COMMIT | MEM_TOP_DOWN, PAGE_READWRITE);
    DWORD error = page ? 0 : GetLastError();
    if (page) {
        *page = 1;
        VirtualFree((void *)page, 0, MEM_RELEASE);
    }
    fprintf(stderr, "Podrace PC: large addresses %s (PE LAA %s, probe 0x%08lx, error %lu, %s)\n",
            (DWORD)page >= 0x80000000u ? "on" : page ? "off" : "unknown", large_address_aware() ? "on" : "off",
            (DWORD)page, error, n && n < sizeof(note) ? note : "cached JP");
    fflush(stderr);
}

static BOOL install(void) {
    if ((uintptr_t)GetModuleHandleW(NULL) != 0x400000)
        return FALSE;
    // JP 1.0 calls the renderer here after preparing the frame. Refuse any
    // build where the call no longer targets 0x51f160.
    BYTE *site = (BYTE *)0x4b55bc;
    const BYTE expected[] = {0xe8, 0x9f, 0x9b, 0x06, 0x00};
    if (memcmp(site, expected, sizeof(expected)))
        return FALSE;
    if (large_address_aware() &&
        !replace_import("kernel32.dll", "GetModuleFileNameA", (void *)game_path))
        return FALSE;
    if (on_wine() && !replace_import("user32.dll", "PeekMessageA", (void *)wine_peek))
        return FALSE;
    if (stock_timing()) {
        stats_init(FALSE, FALSE);
        stats_hook_exit();
        return present_hook_stock() &&
               redirect(site, 0x51f160, stock_frame) &&
               redirect((BYTE *)0x45665a, 0x4faaa0, trace_pad) &&
               redirect((BYTE *)0x4b48f3, 0x4faaa0, trace_pad) && mods_install();
    }
    if (!replace_import("user32.dll", "CreateWindowExA", (void *)present_create_window) ||
        !replace_import("user32.dll", "ShowWindow", (void *)present_show_window))
        return FALSE;
    BOOL use_window = GetEnvironmentVariableW(L"PODRACE_WINDOWED", NULL, 0) != 0 ||
                      GetEnvironmentVariableW(L"PODRACE_PC_REPLAY", NULL, 0) != 0;
    UINT width = 0, height = 0;
    char size[16];
    DWORD length = GetEnvironmentVariableA("PODRACE_PC_RESOLUTION", size, sizeof(size));
    if (length && (length >= sizeof(size) || sscanf(size, "%4ux%4u", &width, &height) != 2 ||
                   width < 640 || width > 3840 || height < 480 || height > 2160))
        return FALSE;
    trace = GetEnvironmentVariableW(L"PODRACE_PC_TRACE", NULL, 0) != 0;
    pacing_init(trace);
    if (!present_hook_display(use_window, width, height, trace))
        return FALSE;
    char input[4 * (1 + ACTIONS) + 1];
    DWORD n = GetEnvironmentVariableA("PODRACE_PC_INPUT", input, sizeof(input));
    static char sticks[2048];
    DWORD given = GetEnvironmentVariableA("PODRACE_PC_STICKS", sticks, sizeof(sticks));
    if (given && (given >= sizeof(sticks) || !device_sticks(sticks))) {
        fprintf(stderr, "PC stick calibration can't be read, so it's left out\n");
        fflush(stderr);
    }
    char dead[128];
    given = GetEnvironmentVariableA("PODRACE_PC_DEAD_ZONES", dead, sizeof(dead));
    if (given && (given >= sizeof(dead) || !device_dead_zones(dead))) {
        fprintf(stderr, "PC dead zones can't be read, so they're left out\n");
        fflush(stderr);
    }
    if (n && (n >= sizeof(input) || !parse_input(input)))
        return FALSE;
    char pads[2 * 4 * ACTIONS + 2];
    DWORD both_pads = GetEnvironmentVariableA("PODRACE_PC_PADS", pads, sizeof(pads));
    if (n && both_pads && (both_pads >= sizeof(pads) || !parse_automatic(pads)))
        return FALSE;
    // Fixed 1/60 s simulation step solo and linked: a slow frame never moves
    // things further in one step; hitch catch-up makes up the missed steps instead.
    if (!redirect((BYTE *)0x453be6, 0x51f430, fixed_step) ||
        !redirect((BYTE *)0x454f8b, 0x51f430, fixed_step) ||
        !redirect((BYTE *)0x4587ff, 0x51f430, fixed_step) ||
        !redirect((BYTE *)0x48ebd1, 0x51f430, fixed_step))
        return FALSE;
    // Optional: an exe patched here already still runs, with its own check.
    if (!all_effects() && trace) {
        fprintf(stderr, "PC effects unlock unavailable\n");
        fflush(stderr);
    }
    if (GetEnvironmentVariableW(L"PODRACE_PC_TEST_PLAIN_D3DX", NULL, 0) && !plain_d3dx())
        return FALSE;
    if (!skip_file_exists_debug_write() || !skip_debug_text() || !quick_search() || !log_errors() ||
        !effects_fix_sounds(redirect))
        return FALSE;
    char mode[2];
    linked = GetEnvironmentVariableA("PODRACE_PC_LINK", mode, sizeof(mode)) == 1 && mode[0] == '1';
    if (!replay_init(linked))
        return FALSE;
    stats_init(linked, replay_playing());
    show_input_init();
    volume_init();
    stats_hook_exit();
    // What makes a run the same every time it's played.
    BOOL steady = linked || replay_playing() || replay_recording();
    if (((linked || replay_recording()) && !n) ||
        (linked && (!effects_install(redirect) || !smooth_install(redirect))) ||
        !(linked || replay_playing() ? replayed_install(redirect) : redirect((BYTE *)0x458767, 0x528870, pump)) ||
        ((replay_playing() || present_fast_pair()) && !text_waits()) ||
        (replay_playing() && !redirect((BYTE *)0x45385a, 0x456830, text_step)) ||
        (steady && !redirect((BYTE *)0x480c20, 0x528920, snapshot_arena)))
        return FALSE;
    // Solo too: Alt+Tab out of fullscreen can lose the device again while the game recovers.
    if (!redirect((BYTE *)0x51eab8, 0x53a210, reset_device) ||
        !redirect((BYTE *)0x51eb42, 0x53a210, reset_device) ||
        !redirect((BYTE *)0x51eb6e, 0x53a210, reset_device) ||
        !redirect((BYTE *)0x52175f, 0x53a210, reset_device) ||
        !redirect((BYTE *)0x53a34e, 0x539f30, present_find_mode))
        return FALSE;
    // A run is timed with them, so what's recorded has them too.
    BOOL skip = GetEnvironmentVariableA("PODRACE_PC_SKIP_INTRO", mode, sizeof(mode)) == 1 && mode[0] == '1';
    if ((steady || skip) && !redirect((BYTE *)0x53cee1, 0x53e4d0, steady ? step_movie : skip_movie))
        return FALSE;
    if (steady &&
        (!keep_active() || !synced_controls() || !stream_ready() || !menu_clocks() ||
         !room_loads() ||
         !redirect((BYTE *)0x528f58, 0x4a5e10, trig_table) || !camera_math() ||
         !redirect((BYTE *)0x433959, 0x4d38c0, push_apart_other) ||
         !redirect((BYTE *)0x433982, 0x4d2e10, push_apart_2d) ||
         !redirect((BYTE *)0x416b0c, 0x4bc590, clear_joints) ||
         !redirect((BYTE *)0x458859, 0x457220, update) ||
         !redirect((BYTE *)0x456834, 0x456590, linked_pad) ||
         !redirect((BYTE *)0x456b27, 0x456590, linked_pad) ||
         !redirect((BYTE *)0x457fb2, 0x401190, skip_worker) ||
         !redirect((BYTE *)0x480e65, 0x453f00, build_room) ||
         !redirect((BYTE *)0x4f5480, 0x4c1510, load_animation) ||
         !redirect((BYTE *)0x4c15ca, 0x4c1820, read_buffer) ||
         !redirect((BYTE *)0x41df4a, 0x401010, load_now) ||
         !redirect((BYTE *)0x451c63, 0x401010, load_now) ||
         !redirect((BYTE *)0x45382d, 0x401010, load_now)))
        return FALSE;
    if (!full_memory(steady))
        return FALSE;
    if (steady && !ahead_install()) {
        fprintf(stderr, "Podrace PC: the next rooms can't be made ready, so each takes longer to load\n");
        fflush(stderr);
    }
    // Only a readout: an unexpected exe still runs, without it.
    if (linked && !show_notices() && trace) {
        fprintf(stderr, "PC co-op notices unavailable\n");
        fflush(stderr);
    }
    if ((n || replay_playing()) && (!redirect((BYTE *)0x45665a, 0x4faaa0, read_pad) ||
                                    !redirect((BYTE *)0x4b48f3, 0x4faaa0, read_pad)))
        return FALSE;
    if (!n && !replay_playing() &&
        (!redirect((BYTE *)0x45665a, 0x4faaa0, trace_pad) ||
         !redirect((BYTE *)0x4b48f3, 0x4faaa0, trace_pad)))
        return FALSE;
    // The mods go in after everything of Podrace's own, so that one that touches the same place is refused.
    return redirect(site, 0x51f160, present) && mods_install() &&
           (steady || !mods_step_wanted() || redirect((BYTE *)0x458859, 0x457220, update_mods)) &&
           (!linked || link_start());
}

BOOL WINAPI DllMain(HINSTANCE dll, DWORD event, LPVOID reserved) {
    (void)reserved;
    if (event == DLL_PROCESS_DETACH) {
        asset_cache_stop_preread(&animations);
        stats_finish("exit");
        return TRUE;
    }
    if (event != DLL_PROCESS_ATTACH)
        return TRUE;
    DisableThreadLibraryCalls(dll);
    HANDLE input = NULL;
    if (on_wine() && GetEnvironmentVariableW(L"PODRACE_PC_LOCAL_PIPE", NULL, 0)) {
        input = GetStdHandle(STD_INPUT_HANDLE);
        // Only one reader. Otherwise replay.c also waits for a Stop command. Don't ask what kind of handle it
        // is: Proton's Wine calls a pipe a character device.
        if (!input || input == INVALID_HANDLE_VALUE || !SetStdHandle(STD_INPUT_HANDLE, NULL)) {
            fprintf(stderr, "Podrace PC: can't hear the launcher\n");
            fflush(stderr);
            return FALSE;
        }
    }
    if (!install())
        return FALSE;
    if (input) {
        HANDLE thread = CreateThread(NULL, 0, local_commands, input, 0, NULL);
        if (!thread)
            return FALSE;
        CloseHandle(thread);
    }
    // Last, because Windows unloads this DLL again if anything above fails.
    report_image();
    crash_install();
    return TRUE;
}
