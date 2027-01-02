// SPDX-License-Identifier: GPL-2.0-or-later
#include <math.h>
#include "devices.h"
#include "pad-word.h"

enum { LEFT, RIGHT, UP, DOWN, JUMP, ATTACK, SPECIAL, TAG, START, SWITCH_LEFT, SWITCH_RIGHT, ACTIONS };
// Where an action is in the frame's word (pad-word.h).
static PadWord action_bit(int i) { return i < SWITCH_LEFT ? 1u << i : (PadWord)PAD_LEFT << (i - SWITCH_LEFT); }
typedef struct {
    BYTE device, code[ACTIONS];
} Bindings;
static Bindings players[2];

// The frame payload is just one word per port (pad-word.h). Never put device
// indices, key codes, or host timestamps in a replay or synchronized input.
static PadWord frame_input[2];
static BOOL sampled;

static BYTE decode_byte(const char *text) {
    char pair[] = {text[0], text[1], 0};
    return (BYTE)strtoul(pair, NULL, 16);
}

static BOOL parse_input(const char *text) {
    if (strlen(text) != 4 * (1 + ACTIONS) ||
        strspn(text, "0123456789abcdef") != 4 * (1 + ACTIONS))
        return FALSE;
    for (int p = 0; p < 2; ++p) {
        Bindings *b = &players[p];
        b->device = decode_byte(text);
        text += 2;
        if (b->device > DEV_LAST)
            return FALSE;
        for (int i = 0; i < ACTIONS; ++i, text += 2) {
            b->code[i] = decode_byte(text);
            if (b->device && b->code[i] >= PAD_CODES)
                return FALSE;
        }
    }
    return TRUE;
}

// Players who haven't chosen what they play on have the keyboard and the controller they press a button on.
static struct {
    BOOL on;
    Bindings pad[2]; // An Xbox or PlayStation controller's, then a GameCube one's.
    BYTE device;     // The controller they pressed a button on, or 0.
} automatic[2];

// For each player, both sets of button codes or "-", with a comma between the players.
static BOOL parse_automatic(const char *text) {
    memset(automatic, 0, sizeof(automatic));
    for (int p = 0; p < 2; ++p) {
        if (*text == '-') {
            ++text;
        } else {
            if (strspn(text, "0123456789abcdef") != 4 * ACTIONS)
                goto bad;
            for (int kind = 0; kind < 2; ++kind)
                for (int i = 0; i < ACTIONS; ++i, text += 2)
                    if ((automatic[p].pad[kind].code[i] = decode_byte(text)) >= PAD_CODES)
                        goto bad;
            automatic[p].on = TRUE;
        }
        if (*text++ != (p ? 0 : ','))
            goto bad;
    }
    return TRUE;
bad:
    memset(automatic, 0, sizeof(automatic));
    return FALSE;
}

static int device_family(BYTE device) {
    return (device - DEV_XINPUT) / (DEV_GAMECUBE - DEV_XINPUT);
}

// The controller an automatic player takes now, or 0. `other` is what the other player at this computer has.
// Player 2 waits until Player 1 has something, with `wait`, and then takes one of the same family: a tool that
// presents a PlayStation controller as an Xbox one would otherwise give both players the same controller.
static BYTE claim_pad(BYTE mine, BYTE other, BOOL wait, const BOOL here[DEV_LAST + 1], const Pad pads[DEV_LAST + 1],
                      BOOL second) {
    if (mine && here[mine] && mine != other)
        return mine;
    if (wait)
        return 0;
    for (BYTE device = DEV_XINPUT; device <= DEV_LAST; ++device)
        // Sticks and triggers can rest off centre.
        if (device != other && here[device] && (pads[device].buttons & 0xffff) &&
            (!second || !other || device_family(device) == device_family(other)))
            return device;
    return 0;
}

// Looking for controllers makes Windows list its devices, on another thread. So look often at first and after
// one is lost, and only now and then for the rest of a run on the keyboard.
static BOOL search_now(BOOL lost) {
    static DWORD began, last;
    static BOOL started;
    DWORD now = GetTickCount();
    if (!started || lost) {
        started = TRUE;
        began = now;
    } else if (now - last < (now - began < 60000 ? 2000u : 30000u)) {
        return FALSE;
    }
    last = now;
    return TRUE;
}

static PadWord actions(const Bindings *b, DWORD bits, const BYTE keys[256]) {
    PadWord mask = 0;
    for (int i = 0; i < ACTIONS; ++i) {
        BYTE code = b->code[i];
        if (b->device ? (bits & (1u << code)) : (keys[code] & 0x80))
            mask |= action_bit(i);
    }
    if ((mask & 3) == 3)
        mask &= ~3;
    if ((mask & 12) == 12)
        mask &= ~12;
    return mask;
}

// The game takes a stick's larger axis for how far it's pushed, and only runs from 80% up. A round
// gate stops at 71% of both axes on a diagonal, so full tilt there walks. Stretch the circle to the
// square it expects, keeping the angle, so the same tilt gives the same speed in every direction.
// Full speed also starts a little inside the rim, for a worn stick that no longer reaches it.
// The result is how far each axis is pushed, up to STICK_FULL: the game reads a byte for each, so that
// is as fine as it can take.
// The game has a dead zone of its own, up to about 30% of the tilt. With one below Podrace's usual, the
// slowest walk starts where that ends, or the setting would do nothing.
static void shape_stick(const SHORT *axis, SHORT dead, float steps[2]) {
    enum { USUAL = XINPUT_GAMEPAD_LEFT_THUMB_DEADZONE };
    static const float slowest = 0.35f;
    float x = axis[0], y = axis[1], tilt = sqrtf(x * x + y * y);
    float larger = fabsf(x) > fabsf(y) ? fabsf(x) : fabsf(y);
    steps[0] = steps[1] = 0;
    if (tilt <= dead)
        return;
    tilt /= 0.9f * 32767;
    if (dead < USUAL && tilt < slowest)
        tilt = slowest;
    float scale = (tilt < 1 ? tilt : 1) * STICK_FULL / larger;
    steps[0] = x * scale;
    steps[1] = y * scale;
}

// How far a direction is pushed, up to STICK_FULL: a stick's by its tilt, a button's all the way.
static float push(BYTE code, DWORD bits, const float stick[4]) {
    int from = code >= CODE_RIGHT_STICK ? CODE_RIGHT_STICK : CODE_LEFT_STICK;
    if (code < CODE_LEFT_STICK || code == CODE_LEFT_TRIGGER || code == CODE_RIGHT_TRIGGER)
        return bits & (1u << code) ? STICK_FULL : 0;
    const float *axis = stick + (from == CODE_RIGHT_STICK ? 2 : 0);
    static const float sign[4] = {-1, 1, 1, -1}; // Left, right, up, down.
    float value = axis[(code - from) / 2] * sign[code - from];
    return value > 0 ? value : 0;
}

// Keeps a position until the stick has clearly left it. A held stick's noise would otherwise change
// the input on every frame, and each change is a correction for the partner. The limit is a little
// over 1.5% of the stick's travel: under a degree of heading at full tilt.
static int settle(float value, int before) {
    if (value == 0)
        return 0;
    if (value > STICK_FULL)
        value = STICK_FULL;
    if (value < -STICK_FULL)
        value = -STICK_FULL;
    return fabsf(value - before) < 2 ? before : (int)lroundf(value);
}

static PadWord stick_direction(const Bindings *b, const Pad *pad, DWORD bits, int before[2]) {
    float stick[4];
    shape_stick(pad->axis, pad_dead_zone(pad), stick);
    shape_stick(pad->axis + 2, XINPUT_GAMEPAD_LEFT_THUMB_DEADZONE, stick + 2);
    before[0] = settle(push(b->code[RIGHT], bits, stick) - push(b->code[LEFT], bits, stick), before[0]);
    before[1] = settle(push(b->code[DOWN], bits, stick) - push(b->code[UP], bits, stick), before[1]);
    return pad_fine(before[0], before[1]);
}

// A complete reset chord can be queued while the game is loading. Consume it
// on the game thread at the same safe point as a held chord, never during a save.
static BOOL reset_queued, reset_armed;
static BOOL take_reset(BOOL down, BOOL focused) {
    BOOL fire = reset_armed && focused && (down || reset_queued);
    reset_queued = FALSE;
    if (!down)
        reset_armed = TRUE;
    return fire;
}

// A press and release can both arrive between two 30 Hz menu frames.
static BYTE pressed[256];
// Keys down at the last sample, and the time of the one that first saw them down. 0 is never.
static BYTE held[256];
static DWORD reported[256];

// A sample can see a press long before its message is taken, and that isn't another press.
static BOOL already_reported(BYTE key, DWORD message_time) {
    enum { CLOCKS_APART_MS = 20 }; // Both count in ticks of up to 16 ms.
    return reported[key] && (LONG)(message_time - reported[key]) <= CLOCKS_APART_MS;
}
static LRESULT CALLBACK key_event(int code, WPARAM removed, LPARAM data) {
    if (code == HC_ACTION && removed == PM_REMOVE) {
        const MSG *msg = (const MSG *)data;
        if ((msg->message == WM_KEYDOWN || msg->message == WM_SYSKEYDOWN) && msg->wParam < 256 &&
            !(msg->lParam & (1 << 30))) {
            // GetKeyState follows the message queue, even if the keys are up by now.
            if (msg->message == WM_KEYDOWN && msg->wParam == 'R' && (GetKeyState(VK_CONTROL) & 0x8000) &&
                (GetKeyState(VK_SHIFT) & 0x8000))
                reset_queued = TRUE;
            if (!already_reported((BYTE)msg->wParam, msg->time))
                pressed[msg->wParam] = 0x80;
        }
    }
    return CallNextHookEx(NULL, code, removed, data);
}

// Windows takes a window for hung when its thread hasn't looked at its messages for 5 seconds. It then puts
// a frozen copy in front, which also takes the focus and with it the controls. Only a look at every
// message counts, not one for keys alone. And where nothing new has come since the last look at anything,
// newer versions of Windows 11 don't count this one either, so one look comes before the keys too. Taking
// the keys lets key_event see a tap. The rest stays for the game's own pump, and so do a replay's keys,
// which its controls take there.
static void answer_windows(void) {
    MSG msg;
    PeekMessageW(&msg, NULL, 0, 0, PM_NOREMOVE);
    while (!replay_playing() && PeekMessageW(&msg, NULL, WM_KEYDOWN, WM_KEYUP, PM_REMOVE)) {
        if (msg.message == WM_QUIT) {
            PostQuitMessage((int)msg.wParam);
            break;
        }
    }
    PeekMessageW(&msg, NULL, 0, 0, PM_NOREMOVE);
}

// What an automatic player does with their controller.
static PadWord sample_automatic(int p, BOOL focused, int stick[2]) {
    static BOOL lost;
    static const BYTE none[256];
    BOOL here[DEV_LAST + 1] = {0};
    Pad pads[DEV_LAST + 1];
    BYTE mine = automatic[p].device;
    if (!focused) {
        for (BYTE device = DEV_XINPUT; device <= DEV_LAST; ++device)
            device_clear_latch(device);
        return 0;
    }
    BYTE other = linked ? 0 : automatic[1 - p].on ? automatic[1 - p].device : players[1 - p].device;
    if (mine) {
        here[mine] = device_peek(mine, &pads[mine], FALSE);
    }
    if (!mine || !here[mine]) {
        BOOL search = search_now(lost);
        lost = FALSE;
        for (BYTE device = DEV_XINPUT; device <= DEV_LAST; ++device)
            if (device != other)
                here[device] = device_peek(device, &pads[device], search);
    }
    BYTE now = claim_pad(mine, other, p && !linked && automatic[0].on && !automatic[0].device, here, pads, p && !linked);
    if (now != mine) {
        lost = mine != 0;
        automatic[p].device = now;
        if (now)
            fprintf(stderr, "Podrace PC: P%d plays on controller %d\n", p + 1, now);
        else
            fprintf(stderr, "Podrace PC: P%d's controller %d is gone\n", p + 1, mine);
        fflush(stderr);
    }
    if (!now)
        return 0;
    const Bindings *b = &automatic[p].pad[(now >= DEV_GAMECUBE && now < DEV_PLAYSTATION) || device_is_gc2sdl(now)];
    DWORD bits = pad_bits(&pads[now]);
    Bindings bound = *b;
    bound.device = now;
    return (actions(&bound, bits, none) & PAD_BUTTONS) | stick_direction(&bound, &pads[now], bits, stick);
}

// The controller's direction, or the keys' while its stick is let go.
static PadWord both(PadWord keys, PadWord pad) {
    PadWord direction = pad & ~PAD_BUTTONS ? pad : keys;
    return ((keys | pad) & PAD_BUTTONS) | (direction & ~PAD_BUTTONS);
}

// The game shows F2 for the second player to join with, as in the original. A guest plays with their own Player 1's
// keys, where F2 is nothing, so it's Start for them too. 0 if they have it on something, or no keyboard.
static BYTE join_key(const Bindings *b, BOOL guest) {
    return guest && !b->device && !memchr(b->code, VK_F2, ACTIONS) ? VK_F2 : 0;
}

static void sample(void) {
    present_note_sample();
    static HHOOK events;
    if (!events) {
        events = SetWindowsHookExW(WH_GETMESSAGE, key_event, NULL, GetCurrentThreadId());
        if (trace)
            fprintf(stderr, "Podrace PC: sampling pads, keyboard events %d\n", events != NULL);
    }
    DWORD pid = 0;
    GetWindowThreadProcessId(GetForegroundWindow(), &pid);
    BOOL focused = pid == GetCurrentProcessId();
    if (!focused) {
        memset(held, 0, sizeof(held));
        memset(reported, 0, sizeof(reported));
    }
    BYTE sampled_device = 0;
    BOOL sampled_ready = FALSE;
    Pad sampled_pad = {0};
    for (int p = 0; p < 2; ++p) {
        // The partner's machine reads the other seat.
        if (linked && p != link_seat()) {
            frame_input[p] = 0;
            continue;
        }
        const Bindings *b = &players[p];
        BYTE keys[256] = {0};
        DWORD bits = 0;
        Pad pad = {0};
        static BOOL connected[2];
        static int stick[2][2];
        // GetKeyboardState only knows the messages pumped so far. Ask for the
        // keys as they are now; the hook still catches taps between frames.
        const BYTE join = join_key(b, linked && p);
        if (focused && !b->device)
            for (int i = 0; i < ACTIONS + (join != 0); ++i) {
                BYTE key = i < ACTIONS ? b->code[i] : join, down = GetAsyncKeyState(key) & 0x8000 ? 0x80 : 0;
                keys[key] = down | pressed[key];
                if (down && !held[key])
                    reported[key] = GetTickCount() | 1;
                held[key] = down;
            }
        if (b->device) {
            if (!focused) {
                device_clear_latch(b->device);
            } else {
                BOOL ready;
                if (sampled_device == b->device) {
                    ready = sampled_ready;
                    pad = sampled_pad;
                } else {
                    ready = device_read(b->device, &pad);
                    sampled_device = b->device;
                    sampled_ready = ready;
                    sampled_pad = pad;
                }
                if (trace && ready != connected[p])
                    fprintf(stderr, "Podrace PC: P%d controller %d %s\n", p + 1, b->device,
                            ready ? "connected" : "disconnected");
                connected[p] = ready;
                bits = pad_bits(&pad);
            }
        }
        PadWord mask = actions(b, bits, keys);
        if (join && (keys[join] & 0x80))
            mask |= action_bit(START);
        if (b->device)
            mask = (mask & PAD_BUTTONS) | stick_direction(b, &pad, bits, stick[p]);
        if (automatic[p].on)
            mask = both(mask, sample_automatic(p, focused, stick[p]));
        if (trace && mask != frame_input[p])
            fprintf(stderr, "Podrace PC: P%d actions %08x\n", p + 1, mask);
        frame_input[p] = mask;
    }
    memset(pressed, 0, sizeof(pressed));
}

// The menus' own direction keys for a stick's bytes, from where the game's menus count a stick as
// pushed (0x456590: more than 85 from 127.5). That is from 15 of the old grid's 22 steps, as before.
static PadWord menu_keys(unsigned x, unsigned y) {
    return pad_keys((x > 212) - (x < 43), (y > 212) - (y < 43));
}

// Feed JP 1.0's own pad mapper virtual scan codes. It handles menu changes,
// pressure, stick conversion and button edges from the game's previous pad.
// Temporarily hide physical DirectInput devices and the user's in-game map.
static void apply_actions(BYTE *pad, DWORD port, PadWord mask) {
    DWORD *map = (DWORD *)0x77ad40 + port * 24;
    DWORD saved[24];
    DWORD *count = (DWORD *)0x3016dfc, *latch = (DWORD *)0x2f52484;
    BYTE **keyboard = (BYTE **)0x2f52490, **active = (BYTE **)0x2f52238;
    DWORD old_count = *count, old_latch = *latch;
    BYTE *old_keyboard = *keyboard, *old_active = *active;
    BYTE keys[256] = {0};
    // Movement, cross, square, circle, triangle, start, L1 and R1.
    static const BYTE slots[ACTIONS] = {0, 1, 2, 3, 10, 11, 9, 8, 20, 16, 18};
    static const BYTE menu[] = {0xcb, 0xcd, 0xc8, 0xd0, 0x1c};
    unsigned stick[2];
    BOOL analog = pad_stick_bytes(mask, &stick[0], &stick[1]);
    // The stick itself goes in below.
    if (analog)
        mask = (mask & PAD_BUTTONS) | menu_keys(stick[0], stick[1]);
    memcpy(saved, map, sizeof(saved));
    memset(map, 0xff, sizeof(saved));
    for (int i = 0; i < ACTIONS; ++i) {
        if (!analog || i >= JUMP)
            map[slots[i]] = 0x60 + i;
        if (mask & action_bit(i)) {
            keys[0x60 + i] = 0x80;
            if (i <= JUMP)
                keys[menu[i]] = 0x80;
        }
    }
    *count = 0;
    *latch = 1;
    *keyboard = keys;
    pad[0x96] = 0;
    ((void (*)(BYTE *, DWORD))0x4f9ee0)(pad, port);
    *active = old_active;
    *keyboard = old_keyboard;
    *latch = old_latch;
    *count = old_count;
    memcpy(map, saved, sizeof(saved));
    // The left stick's bytes, 0 to 255, and the same around 0.
    for (int i = 0; analog && i < 2; ++i) {
        pad[0x7e + i] = (BYTE)stick[i];
        ((int *)(pad + 0x10))[i] = (int)stick[i] - 128;
    }
}

static void sample_frame(void) {
    if (replay_playing()) {
        replay_play_frame(frame_input);
        sampled = TRUE;
        return;
    }
    if (!linked || !link_replaying())
        sample();
    if (linked)
        link_frame(frame_input);
    else if (replay_recording_alone())
        replay_record_step(frame_input);
    pin_fpu();
    sampled = TRUE;
}

static int read_pad(BYTE *pad) {
    DWORD port = ((DWORD *)pad)[1];
    if (port > 1)
        return 1;
    if (!sampled)
        sample_frame();
    apply_actions(pad, port, frame_input[port]);
    return 1;
}
