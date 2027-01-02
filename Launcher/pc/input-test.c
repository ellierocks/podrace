// SPDX-License-Identifier: GPL-2.0-or-later
#include <assert.h>
#include <winsock2.h>
#include "hooks.c"
#include "priority.h"

static void test_math(void) {
    WORD control = 0x0b7f;
    DWORD sse = 0xdfc0;
    __asm__ volatile("fldcw %0" : : "m"(control));
    __asm__ volatile("ldmxcsr %0" : : "m"(sse));
    pin_fpu();
    __asm__ volatile("fnstcw %0" : "=m"(control));
    __asm__ volatile("stmxcsr %0" : "=m"(sse));
    assert((control & 0x0f3f) == 0x003f && (sse & 0xffc0) == 0x1f80);

    static float table[32768];
    fill_table(table);
    // FNV over the words of sin(double(float(i * float(pi / 16384)))),
    // rounded to float. Includes the sign and low bits at every quadrant.
    uint32_t hash = 2166136261u;
    for (unsigned i = 0; i < ARRAYSIZE(table); ++i) {
        uint32_t bits;
        memcpy(&bits, table + i, sizeof(bits));
        hash = (hash ^ bits) * 16777619u;
    }
    assert(hash == 0xa75b310b);
    float matrix[16];
    double tangent = perspective(matrix, 1.0f, 0.75f, 1, 2);
    assert(tangent > 0.54630248984 && tangent < 0.54630248985);
    assert(matrix[5] == 1.8304877f && matrix[0] == 0.75f * matrix[5]);
    assert(matrix[10] == 2 && matrix[11] == 1 && matrix[14] == -2 && matrix[15] == 0);
}

static void test_stock_timing(void) {
    SetEnvironmentVariableW(L"PODRACE_PC_LINK", NULL);
    SetEnvironmentVariableW(L"PODRACE_PC_REPLAY", NULL);
    SetEnvironmentVariableW(L"PODRACE_PC_STOCK", L"0");
    assert(!stock_timing());
    SetEnvironmentVariableW(L"PODRACE_PC_STOCK", L"1");
    assert(stock_timing());
    SetEnvironmentVariableW(L"PODRACE_PC_LINK", L"1");
    assert(!stock_timing());
    SetEnvironmentVariableW(L"PODRACE_PC_LINK", L"0");
    assert(stock_timing());
    SetEnvironmentVariableW(L"PODRACE_PC_REPLAY", L"run.podrace-pc");
    assert(!stock_timing());
    SetEnvironmentVariableW(L"PODRACE_PC_REPLAY", NULL);
    SetEnvironmentVariableW(L"PODRACE_PC_LINK", NULL);
    SetEnvironmentVariableW(L"PODRACE_PC_STOCK", NULL);
}

static void test_words(void) {
    for (int x = -STICK_STEPS; x <= STICK_STEPS; ++x)
        for (int y = -STICK_STEPS; y <= STICK_STEPS; ++y) {
            PadWord word = pad_direction(x, y) | PAD_BUTTONS;
            int back[2] = {99, 99};
            assert(pad_valid(word));
            if (x % STICK_STEPS || y % STICK_STEPS)
                assert(pad_stick(word, &back[0], &back[1]) && back[0] == x && back[1] == y);
            else
                assert(!pad_stick(word, &back[0], &back[1]) && (word & 0xffff) < 512);
        }
    assert(pad_direction(STICK_STEPS, -STICK_STEPS) == (1 << RIGHT | 1 << UP));
    assert(!pad_valid(0xfe0f));
    assert(!pad_valid(1u << 18));

    // A stick's two bytes go through whole, beside the buttons and the switches.
    for (int x = -STICK_FULL; x <= STICK_FULL; ++x)
        for (int y = -STICK_FULL; y <= STICK_FULL; ++y) {
            PadWord word = pad_fine(x, y) | PAD_BUTTONS;
            unsigned bx = 999, by = 999;
            int steps[2];
            assert(pad_valid(word) && (word & PAD_BUTTONS) == PAD_BUTTONS);
            if (x % STICK_FULL || y % STICK_FULL) {
                assert(pad_stick_bytes(word, &bx, &by) && bx == pad_byte(x) && by == pad_byte(y));
                assert(bx == (unsigned)(x < 0 ? 128 + x * 128 / 127 : 128 + x));
                assert(pad_stick(word, &steps[0], &steps[1]) && abs(steps[0]) <= STICK_STEPS &&
                       abs(steps[0] * 127 - x * STICK_STEPS) <= 127 && abs(steps[1] * 127 - y * STICK_STEPS) <= 127);
                // What a replay's FRAMES chunk keeps of it is a word of the old kind.
                assert(pad_coarse(word) < 0x10000 && pad_valid(pad_coarse(word)) &&
                       (pad_coarse(word) & 0x1f0) == 0x1f0);
            } else {
                // All the way along an axis or a diagonal is what keys give, as it always was.
                assert(!pad_stick_bytes(word, &bx, &by) && (word & 0xffff) < 512);
                assert((word & 15) == pad_direction(x / STICK_FULL * STICK_STEPS, y / STICK_FULL * STICK_STEPS));
            }
        }
    assert(pad_byte(-STICK_FULL) == 0 && pad_byte(0) == 128 && pad_byte(STICK_FULL) == 255);
    // A cell of the old grid still gives the game the bytes it gave then.
    for (int x = -STICK_STEPS; x <= STICK_STEPS; ++x)
        for (int y = -STICK_STEPS; y <= STICK_STEPS; ++y) {
            unsigned bx, by;
            if (pad_stick_bytes(pad_direction(x, y), &bx, &by))
                assert(bx == (unsigned)(128 + x * (x < 0 ? 128 : 127) / STICK_STEPS) &&
                       by == (unsigned)(128 + y * (y < 0 ? 128 : 127) / STICK_STEPS));
        }
    // So a recording from before plays as it did: the same bytes, and the same menu keys from 15 steps.
    for (int x = -STICK_STEPS; x <= STICK_STEPS; ++x)
        for (int y = -STICK_STEPS; y <= STICK_STEPS; ++y) {
            unsigned bx, by;
            const int edge = STICK_STEPS * 2 / 3 + 1;
            if (pad_stick_bytes(pad_direction(x, y), &bx, &by))
                assert(menu_keys(bx, by) == pad_direction(x / edge * STICK_STEPS, y / edge * STICK_STEPS));
        }
    // Keys' bytes with the stick's bit, and stray bits, aren't a pad.
    assert(!pad_valid(pad_bytes(255, 0)) && !pad_valid(pad_bytes(128, 128)) && pad_valid(pad_bytes(255, 1)));
    assert(!pad_valid(pad_bytes(200, 90) | 1) && !pad_valid(pad_bytes(200, 90) | 1u << 20));
}

enum { USUAL_DEAD = XINPUT_GAMEPAD_LEFT_THUMB_DEADZONE };

static void test_sticks(void) {
    // Every angle runs at full tilt, on a new stick and on a worn one, and keeps its heading.
    for (int degrees = 0; degrees < 360; ++degrees)
        for (int reach = 92; reach <= 100; reach += 8) {
            double angle = degrees * 3.14159265358979 / 180, size = 32767 * reach / 100.0;
            SHORT axis[2] = {(SHORT)(cos(angle) * size), (SHORT)(sin(angle) * size)};
            float steps[2];
            shape_stick(axis, USUAL_DEAD, steps);
            float larger = fmaxf(fabsf(steps[0]), fabsf(steps[1]));
            assert(fabsf(larger - STICK_FULL) < 0.05f);
            assert(cos(atan2(steps[1], steps[0]) - angle) > 0.9999);
        }
    float steps[2];
    shape_stick((SHORT[2]){5000, -5000}, USUAL_DEAD, steps);
    assert(!steps[0] && !steps[1]);

    // Half tilt stays a walk at every angle: below the game's 80%, above its dead zone.
    shape_stick((SHORT[2]){11585, 11585}, USUAL_DEAD, steps);
    assert(steps[0] > 0.5f * STICK_FULL && steps[0] < 0.6f * STICK_FULL);

    const Bindings stick = {5, {16, 17, 18, 19}}, dpad = {5, {2, 3, 0, 1}}, flipped = {5, {23, 22, 25, 24}};
    int before[2] = {0};
    unsigned x, y;
    Pad pad = {.axis = {23170, 23170}};
    assert(stick_direction(&stick, &pad, pad_bits(&pad), before) == (1 << RIGHT | 1 << UP));
    pad = (Pad){.axis = {32767, 9000}};
    PadWord word = stick_direction(&stick, &pad, pad_bits(&pad), before);
    assert(pad_stick_bytes(word, &x, &y) && x == 255 && y == 128 - 35);
    // Noise doesn't change it, letting go does.
    pad.axis[1] += 500;
    assert(stick_direction(&stick, &pad, pad_bits(&pad), before) == word);
    // A small turn does: half a degree was lost in the old grid's 22 steps.
    pad.axis[1] += 300;
    PadWord turned = stick_direction(&stick, &pad, pad_bits(&pad), before);
    assert(turned != word && pad_stick_bytes(turned, &x, &y) && x == 255 && y == 128 - 38);
    pad = (Pad){0};
    assert(!stick_direction(&stick, &pad, 0, before));
    pad = (Pad){.buttons = XINPUT_GAMEPAD_DPAD_LEFT | XINPUT_GAMEPAD_DPAD_DOWN};
    assert(stick_direction(&dpad, &pad, pad_bits(&pad), before) == (1 << LEFT | 1 << DOWN));
    pad = (Pad){.axis = {0, 0, 32767, 0}};
    assert(stick_direction(&flipped, &pad, pad_bits(&pad), before) == 1 << LEFT);
}

// The game's walk or run choice at 0x414bd6 and 0x414d10, from the stick's bytes.
static int game_speed(int x, int y) {
    double ax = fabs(x - 127.5), ay = fabs(y - 127.5);
    if (ax * ax + ay * ay < 1806.25)
        return 0;
    double larger = (ax > ay ? ax : ay) / 127.5;
    return larger < 0.2 ? 0 : larger < 0.5 ? 1 : larger < 0.8 ? 2 : 3;
}

static void test_game_bytes(void) {
    int walked = 0;
    for (int degrees = 0; degrees < 360; ++degrees) {
        double angle = degrees * 3.14159265358979 / 180;
        // What the game does with a round stick, and with this one's shape.
        walked += game_speed(128 + (int)(127 * cos(angle)), 128 + (int)(127 * sin(angle))) != 3;
        for (int tilt = 40; tilt <= 100; tilt += 10) {
            SHORT axis[2] = {(SHORT)(327.67 * tilt * cos(angle)), (SHORT)(327.67 * tilt * sin(angle))};
            float steps[2];
            shape_stick(axis, USUAL_DEAD, steps);
            // Through the word the game gets it from, so the corner fix can't be lost on the way.
            unsigned x = 128, y = 128;
            int was[2] = {0};
            PadWord word = pad_fine(settle(steps[0], was[0]), settle(steps[1], was[1]));
            if (!pad_stick_bytes(word, &x, &y)) {
                x = word & 1 ? 0 : word & 2 ? 255 : 128;
                y = word & 4 ? 0 : word & 8 ? 255 : 128;
            }
            int speed = game_speed((int)x, (int)y);
            assert(speed == (tilt <= 40 ? 1 : tilt <= 70 ? 2 : 3));
        }
    }
    assert(walked > 40 && walked < 100);
}

static void test_dead_zones(void) {
    for (int percent = 10; percent <= 60; percent += 5) {
        Pad pad = {.dead = (SHORT)(percent * 32767 / 100)};
        for (int degrees = 0; degrees < 360; degrees += 3)
            for (int tilt = 1; tilt <= 100; ++tilt) {
                double angle = degrees * 3.14159265358979 / 180;
                SHORT axis[2] = {(SHORT)(327.67 * tilt * cos(angle)), (SHORT)(327.67 * tilt * sin(angle))};
                float steps[2], usual[2];
                shape_stick(axis, pad_dead_zone(&pad), steps);
                shape_stick(axis, USUAL_DEAD, usual);
                int speed = game_speed(128 + (int)lroundf(steps[0] * 127 / STICK_FULL),
                                       128 + (int)lroundf(steps[1] * 127 / STICK_FULL));
                // Nothing in it. Out of it, a walk at least, below the usual one too.
                if (tilt < percent)
                    assert(!speed);
                if (tilt > percent && (percent < 24 || percent >= 35))
                    assert(speed);
                // Further out, it's the same as with any other.
                if (tilt > percent && tilt >= 35)
                    assert(steps[0] == usual[0] && steps[1] == usual[1]);
            }
    }
    // A direction that is a button only counts past it too.
    Pad pad = {.axis = {9000, 0}};
    assert(pad_bits(&pad) == 1u << (CODE_LEFT_STICK + 1));
    pad.dead = 10000;
    assert(!pad_bits(&pad));
    assert(device_dead_zones("1:12,5:30") && device_dead_zones("12:60") && device_dead_zones(""));
    assert(!device_dead_zones("1") && !device_dead_zones("13:20") && !device_dead_zones("1:0") &&
           !device_dead_zones("1:20;2:20") && !device_dead_zones("1:20,") && !device_dead_zones("1:99"));
}

static void test_switches(void) {
    const PadWord some[] = {0, PAD_LEFT, PAD_RIGHT, PAD_SWITCHES};
    // Sticks whose y is even and odd, and none.
    const PadWord sticks[] = {0, pad_bytes(255, 118), pad_bytes(123, 163)};
    for (int i = 0; i < 4 * 4 * 3 * 3; ++i) {
        PadWord one = some[i & 3] | sticks[i / 16 % 3], two = some[i >> 2 & 3] | sticks[i / 48];
        unsigned held = pad_switches(one, two);
        assert(held < 16 && (held & 3) << 16 == (one & PAD_SWITCHES) && held >> 2 << 16 == (two & PAD_SWITCHES));
        if (!held)
            continue;
        // As 1.1.0 wrote it, while Player 2 holds the same as before.
        BYTE spilt = (BYTE)(one >> 16 | two >> 16 << 2);
        assert(spilt < 64);
        PadWord read = (two & ~(PadWord)PAD_SWITCHES) | (PadWord)(spilt >> 2 & 3) << 16;
        assert(pad_unspilled(one, read, two) == two);
    }
    // Player 2's first press, while Player 1's stick is tilted.
    assert(pad_unspilled(sticks[1], PAD_LEFT, 0) == PAD_LEFT);
    assert(pad_unspilled(sticks[1], PAD_SWITCHES, 0) == PAD_RIGHT);
}

static void test_adapter(void) {
    BYTE report[ADAPTER_REPORT] = {0x21};
    Pad pad;
    assert(!decode_adapter(report, sizeof(report), 0, &pad));
    BYTE port[9] = {0x14, 0x01 | 0x80, 0x03, 128 + 89, 128 - 89, 128, 128, 30, 200};
    memcpy(report + 1 + 9, port, sizeof(port));
    assert(!decode_adapter(report, sizeof(report), 0, &pad));
    assert(decode_adapter(report, sizeof(report), 1, &pad));
    assert(pad.buttons == (XINPUT_GAMEPAD_A | XINPUT_GAMEPAD_DPAD_UP | XINPUT_GAMEPAD_START |
                           XINPUT_GAMEPAD_RIGHT_SHOULDER | 1u << CODE_RIGHT_TRIGGER));
    assert(pad.axis[0] == 32767 && pad.axis[1] == -32767 && !pad.axis[2] && !pad.axis[3]);
    assert(!decode_adapter(report, sizeof(report) - 1, 1, &pad));
    report[0] = 0;
    assert(!decode_adapter(report, sizeof(report), 1, &pad));

    // Off-center resting GameCube stick (e.g. 138, 118) calibrates to neutral and reaches
    // symmetric full range in every direction without skewing cardinal headings.
    AdapterOrigin origin = {0};
    BYTE skewed[ADAPTER_REPORT] = {0x21};
    BYTE rest[9] = {0x14, 0, 0, 138, 118, 134, 122, 20, 20};
    memcpy(skewed + 1, rest, sizeof(rest));
    assert(decode_adapter_origin(skewed, sizeof(skewed), 0, &origin, &pad));
    assert(origin.ready && !pad.axis[0] && !pad.axis[1] && !pad.axis[2] && !pad.axis[3]);

    // Full left (-85 from resting 138) and full diagonal (-62, -62) reach full STICK_FULL.
    float steps[2];
    skewed[1 + 3] = 138 - 85;
    assert(decode_adapter_origin(skewed, sizeof(skewed), 0, &origin, &pad));
    assert(pad.axis[1] == 0);
    shape_stick(pad.axis, USUAL_DEAD, steps);
    assert(lroundf(steps[0]) == -STICK_FULL && lroundf(steps[1]) == 0);

    skewed[1 + 3] = 138 - 62;
    skewed[1 + 4] = 118 - 62;
    assert(decode_adapter_origin(skewed, sizeof(skewed), 0, &origin, &pad));
    shape_stick(pad.axis, USUAL_DEAD, steps);
    assert(lroundf(steps[0]) == -STICK_FULL && lroundf(steps[1]) == -STICK_FULL);

    // Disconnect resets origin, and a stick held far off-center on connect falls back to 128.
    skewed[1] = 0;
    assert(!decode_adapter_origin(skewed, sizeof(skewed), 0, &origin, &pad));
    assert(!origin.ready);
    BYTE held_boot[9] = {0x14, 0, 0, 215, 128, 128, 128, 0, 0};
    memcpy(skewed + 1, held_boot, sizeof(held_boot));
    assert(decode_adapter_origin(skewed, sizeof(skewed), 0, &origin, &pad));
    assert(origin.ready && origin.center[0] == 128 && pad.axis[0] > 30000);

    // Triggers that rest far from 0 aren't held until they click. One held on connect counts once it was let go.
    const DWORD left = 1u << CODE_LEFT_TRIGGER, right = 1u << CODE_RIGHT_TRIGGER;
    const struct { BYTE click, l, r; DWORD held; } pulls[] = {
        {0, 204, 230, 0}, {0, 255, 20, 0}, {8, 255, 20, left}, {0, 204, 141, right}, {0, 204, 140, 0}};
    origin.ready = FALSE;
    for (unsigned i = 0; i < ARRAYSIZE(pulls); ++i) {
        skewed[1 + 2] = pulls[i].click;
        skewed[1 + 7] = pulls[i].l;
        skewed[1 + 8] = pulls[i].r;
        assert(decode_adapter_origin(skewed, sizeof(skewed), 0, &origin, &pad));
        assert((pad.buttons & (left | right)) == pulls[i].held);
    }
}

static void test_calibration(void) {
    // A GameCube stick that rests off the middle, turned a little, and worn to the left.
    StickShape shape = {.rest = {1000, -700}};
    for (int i = 0; i < 8; ++i) {
        double angle = (i * 45 + 4) * 3.14159265358979 / 180, reach = 22800 - (i > 2 && i < 6 ? 4000 : 0);
        shape.way[i][0] = (SHORT)(1000 + cos(angle) * reach);
        shape.way[i][1] = (SHORT)(-700 + sin(angle) * reach);
    }
    assert(stick_shape_valid(&shape));
    SHORT axis[2];
    stick_calibrate(&shape, shape.rest, axis);
    assert(!axis[0] && !axis[1]);
    for (int i = 0; i < 8; ++i) {
        double angle = i * 45 * 3.14159265358979 / 180;
        // Each notch is all the way, exactly that way, and half way there is half of it.
        for (int part = 1; part <= 2; ++part) {
            SHORT raw[2] = {(SHORT)(1000 + (shape.way[i][0] - 1000) / part), (SHORT)(-700 + (shape.way[i][1] + 700) / part)};
            stick_calibrate(&shape, raw, axis);
            assert(fabs(axis[0] - cos(angle) * 32767 / part) < 8 && fabs(axis[1] - sin(angle) * 32767 / part) < 8);
        }
    }
    // Nothing goes further than a good stick, and there is no jump from one way to the next.
    SHORT before[2] = {32767, 0};
    for (int tenth = 0; tenth <= 3600; ++tenth) {
        double angle = (tenth / 10.0 + 4) * 3.14159265358979 / 180;
        SHORT raw[2] = {(SHORT)(1000 + cos(angle) * 30000), (SHORT)(-700 + sin(angle) * 30000)};
        stick_calibrate(&shape, raw, axis);
        assert(hypot(axis[0], axis[1]) < 32770 && hypot(axis[0], axis[1]) > 32760);
        assert(hypot(axis[0] - before[0], axis[1] - before[1]) < 120);
        memcpy(before, axis, sizeof(before));
    }

    // Calibrated where corners were 100% of both axes, as the launcher gives it (Shape::encode in pc_stick.rs), and
    // played where they're 71%, as with gc2sdl's --stick-range 64 and then SDL. Every corner still runs.
    const StickShape square = {{-512, -512}, {{32255, -512}, {22658, 22658}, {-512, 32255}, {-23317, 23017},
                                              {-32767, -512}, {-23682, -23682}, {-512, -32767}, {23017, -23317}}};
    assert(stick_shape_valid(&square));
    for (int degrees = 0; degrees < 360; ++degrees) {
        double angle = degrees * 3.14159265358979 / 180;
        SHORT raw[2] = {(SHORT)(cos(angle) * 32767), (SHORT)(sin(angle) * 32767)};
        float steps[2];
        stick_calibrate(&square, raw, axis);
        shape_stick(axis, USUAL_DEAD, steps);
        assert(fmaxf(fabsf(steps[0]), fabsf(steps[1])) > 0.99f * STICK_FULL);
    }

    char text[512];
    int n = sprintf(text, "5:%d,%d", shape.rest[0], shape.rest[1]);
    for (int i = 0; i < 8; ++i)
        n += sprintf(text + n, ",%d,%d", shape.way[i][0], shape.way[i][1]);
    assert(device_sticks(text));
    text[0] = '6';
    strcpy(text + n, ";");
    assert(device_sticks(text));
    strcpy(text + n, ",1");
    assert(!device_sticks(text));
    assert(!device_sticks("5:1,2") && !device_sticks("13:0") && !device_sticks("x") && device_sticks(""));
    // Flat, or the wrong way around.
    SHORT kept[2] = {shape.way[0][0], shape.way[0][1]};
    memcpy(shape.way[0], shape.rest, sizeof(kept));
    assert(!stick_shape_valid(&shape));
    memcpy(shape.way[0], shape.way[1], sizeof(kept));
    memcpy(shape.way[1], kept, sizeof(kept));
    assert(!stick_shape_valid(&shape));
}

static void test_automatic(void) {
#define XBOX "101112130c0e0d0f040809"
#define GAMECUBE "101112130c0d0e0f041415"
    assert(parse_automatic(XBOX GAMECUBE ",-") && automatic[0].on && !automatic[1].on);
    assert(automatic[0].pad[0].code[ATTACK] == 14 && automatic[0].pad[1].code[ATTACK] == 13);
    assert(parse_automatic("-," XBOX GAMECUBE) && !automatic[0].on && automatic[1].on);
    assert(!parse_automatic(XBOX GAMECUBE) && !parse_automatic(XBOX ",-") && !parse_automatic("-,-,") && !automatic[1].on);
    assert(parse_automatic("-,-"));

    BOOL here[DEV_LAST + 1] = {0};
    Pad pads[DEV_LAST + 1] = {0};
    here[2] = here[5] = here[6] = here[7] = TRUE;
    // Neither a stick nor a trigger off its rest takes a controller.
    pads[2].axis[0] = 32767;
    pads[2].buttons = 1u << CODE_LEFT_TRIGGER;
    assert(!claim_pad(0, 0, FALSE, here, pads, FALSE));
    pads[6].buttons = XINPUT_GAMEPAD_A;
    assert(claim_pad(0, 0, FALSE, here, pads, FALSE) == 6);
    // It stays theirs, whatever others press, until it's gone.
    pads[2].buttons = pads[7].buttons = XINPUT_GAMEPAD_A;
    assert(claim_pad(6, 0, FALSE, here, pads, FALSE) == 6);
    // Player 2 waits for Player 1, then takes another one of its kind.
    assert(!claim_pad(0, 0, TRUE, here, pads, TRUE));
    assert(claim_pad(0, 6, FALSE, here, pads, TRUE) == 7);
    here[7] = FALSE;
    assert(!claim_pad(7, 6, FALSE, here, pads, TRUE));
    here[6] = FALSE;
    assert(claim_pad(6, 0, FALSE, here, pads, FALSE) == 2);

    PadWord right = pad_direction(STICK_STEPS, 0), up = pad_direction(0, -STICK_STEPS), some = pad_fine(40, 50);
    assert(both(right | 1 << JUMP, up | 1 << TAG) == (up | 1 << JUMP | 1 << TAG));
    assert(both(right, 1 << TAG) == (right | 1 << TAG) && both(right, some) == some && !both(0, 0));
}

static void test_gc2sdl(void) {
#define PAD_360(name) "I: Bus=0003 Vendor=045e Product=028e Version=0114\nN: Name=\"" name "\"\nP: Phys=\n\n"
#define MOUSE "I: Bus=0003 Vendor=1532 Product=0098 Version=0111\nN: Name=\"Razer\"\n\n"
    assert(all_gc2sdl(MOUSE PAD_360("gc2sdl GameCube Port 1") PAD_360("gc2sdl GameCube Port 2") MOUSE));
    // With a real one too, there's no telling which is in which slot.
    assert(!all_gc2sdl(PAD_360("gc2sdl GameCube Port 1") PAD_360("Microsoft X-Box 360 pad")));
    assert(!all_gc2sdl(MOUSE) && !all_gc2sdl("") && !all_gc2sdl("Vendor=045e Product=028e"));

    const DWORD left = 1u << CODE_LEFT_TRIGGER, right = 1u << CODE_RIGHT_TRIGGER;
    // Triggers that rest far from 0 aren't held.
    assert(gc2sdl_buttons(XINPUT_GAMEPAD_B | left | right, 199) == XINPUT_GAMEPAD_B);
    assert(gc2sdl_buttons(XINPUT_GAMEPAD_LEFT_SHOULDER | left, 0) == (XINPUT_GAMEPAD_LEFT_SHOULDER | left));
    assert(gc2sdl_buttons(right, 255) == right);
    assert(!device_is_gc2sdl(0) && !device_is_gc2sdl(DEV_GAMECUBE));
}

static void test_playstation(void) {
    const DWORD expected = XINPUT_GAMEPAD_A | XINPUT_GAMEPAD_DPAD_RIGHT | XINPUT_GAMEPAD_START |
                           XINPUT_GAMEPAD_LEFT_SHOULDER | 1u << CODE_LEFT_TRIGGER;
    Pad pad;
    // DualSense over USB: sticks, triggers, a counter, then buttons.
    BYTE usb[64] = {0x01, 255, 0, 128, 128, 200, 0, 7, 0x22, 0x21};
    assert(decode_playstation(0x0ce6, 64, usb, sizeof(usb), &pad));
    assert(pad.buttons == expected && pad.axis[0] == 32767 && pad.axis[1] == 32767 && !pad.axis[2]);
    // The same over Bluetooth, short and full.
    BYTE simple[78] = {0x01, 255, 0, 128, 128, 0x22, 0x21, 0, 200, 0};
    assert(decode_playstation(0x0ce6, 78, simple, sizeof(simple), &pad) && pad.buttons == expected);
    BYTE full[78] = {0x31, 0x10, 255, 0, 128, 128, 200, 0, 7, 0x22, 0x21};
    assert(decode_playstation(0x0df2, 78, full, sizeof(full), &pad) && pad.buttons == expected);
    // DualShock 4, whose USB reports are the short kind.
    assert(decode_playstation(0x09cc, 64, simple, 64, &pad) && pad.buttons == expected);
    BYTE wireless[78] = {0x11, 0xc0, 0, 255, 0, 128, 128, 0x22, 0x21, 0, 200, 0};
    assert(decode_playstation(0x05c4, 547, wireless, sizeof(wireless), &pad) && pad.buttons == expected);
    simple[5] = 0x08; // No D-pad direction.
    simple[6] = simple[8] = 0;
    assert(decode_playstation(0x09cc, 64, simple, 64, &pad) && !pad.buttons);
    assert(!decode_playstation(0x0ce6, 78, simple, 6, &pad));
    simple[0] = 0x05;
    assert(!decode_playstation(0x0ce6, 78, simple, sizeof(simple), &pad));
    // Synthetic non-raw HID report lengths (e.g. Wine evdev fallback) must be rejected.
    BYTE synth[20] = {0x01, 255, 0, 128, 128, 0x22, 0x21, 0, 200, 0};
    assert(!is_playstation_report_length(sizeof(synth)));
    assert(is_playstation_report_length(64));
    assert(is_playstation_report_length(547));
    assert(!decode_playstation(0x0ce6, sizeof(synth), synth, sizeof(synth), &pad));
    assert(!decode_playstation(0x09cc, sizeof(synth), synth, sizeof(synth), &pad));
}

static void test_latch(void) {
    PadLatch slot = {0};
    Pad out = {0}, neutral = {0};
    const Pad a = {.buttons = XINPUT_GAMEPAD_A};
    const Pad ab = {.buttons = XINPUT_GAMEPAD_A | XINPUT_GAMEPAD_B};
    const Pad trig = {.buttons = 1u << CODE_RIGHT_TRIGGER};

    // Disconnected slot yields FALSE.
    assert(!pad_latch_consume(&slot, &out));

    // Short tap that begins and ends between two samples is caught on the next sample,
    // and is NOT stretched into a second sample.
    pad_latch_update(&slot, TRUE, &neutral);
    assert(pad_latch_consume(&slot, &out) && out.buttons == 0);
    pad_latch_update(&slot, TRUE, &a);
    pad_latch_update(&slot, TRUE, &neutral);
    assert(pad_latch_consume(&slot, &out) && out.buttons == XINPUT_GAMEPAD_A);
    assert(pad_latch_consume(&slot, &out) && out.buttons == 0);

    // Trigger tap between two samples is also caught without stretching.
    pad_latch_update(&slot, TRUE, &trig);
    pad_latch_update(&slot, TRUE, &neutral);
    assert(pad_latch_consume(&slot, &out) && out.buttons == (1u << CODE_RIGHT_TRIGGER));
    assert(pad_latch_consume(&slot, &out) && out.buttons == 0);

    // A press started before sample N, held at sample N, and released before sample N+1
    // must NOT stretch into sample N+1.
    pad_latch_update(&slot, TRUE, &a);
    assert(pad_latch_consume(&slot, &out) && out.buttons == XINPUT_GAMEPAD_A);
    pad_latch_update(&slot, TRUE, &a);       // still held briefly after sample N
    pad_latch_update(&slot, TRUE, &neutral); // released before sample N+1
    assert(pad_latch_consume(&slot, &out) && out.buttons == 0);

    // Held input stays uninterrupted while another button is tapped and released between frames.
    pad_latch_update(&slot, TRUE, &a);
    assert(pad_latch_consume(&slot, &out) && out.buttons == XINPUT_GAMEPAD_A);
    pad_latch_update(&slot, TRUE, &ab);
    pad_latch_update(&slot, TRUE, &a);
    assert(pad_latch_consume(&slot, &out) && out.buttons == (XINPUT_GAMEPAD_A | XINPUT_GAMEPAD_B));
    assert(pad_latch_consume(&slot, &out) && out.buttons == XINPUT_GAMEPAD_A);
    pad_latch_update(&slot, TRUE, &neutral);
    assert(pad_latch_consume(&slot, &out) && out.buttons == 0);

    // Release + re-tap + release all between two samples catches the re-tap and doesn't stretch.
    pad_latch_update(&slot, TRUE, &a);
    assert(pad_latch_consume(&slot, &out) && out.buttons == XINPUT_GAMEPAD_A);
    pad_latch_update(&slot, TRUE, &neutral);
    pad_latch_update(&slot, TRUE, &a);
    pad_latch_update(&slot, TRUE, &neutral);
    assert(pad_latch_consume(&slot, &out) && out.buttons == XINPUT_GAMEPAD_A);
    assert(pad_latch_consume(&slot, &out) && out.buttons == 0);

    // Focus loss clears latched taps so unfocused presses never fire on refocus.
    pad_latch_update(&slot, TRUE, &a);
    pad_latch_update(&slot, TRUE, &neutral);
    pad_latch_clear(&slot);
    assert(pad_latch_consume(&slot, &out) && out.buttons == 0);

    // Disconnect clears latched taps and state so nothing leaks across unplug/replug.
    pad_latch_update(&slot, TRUE, &a);
    pad_latch_update(&slot, TRUE, &neutral);
    pad_latch_update(&slot, FALSE, NULL);
    assert(!pad_latch_consume(&slot, &out));
    pad_latch_update(&slot, TRUE, &neutral);
    assert(pad_latch_consume(&slot, &out) && out.buttons == 0);

    // Stale reports & stick snapback: when a burst of reports arrives between two samples,
    // stick axes reflect only the newest report (never a transient snapback or stale position),
    // while button taps in the burst are still latched.
    const Pad stale_push = {.buttons = XINPUT_GAMEPAD_X, .axis = {-32767, 15000, 0, 0}};
    const Pad snapback = {.buttons = 0, .axis = {18000, -12000, 0, 0}};
    const Pad settled = {.buttons = 0, .axis = {200, -100, 0, 0}};
    pad_latch_update(&slot, TRUE, &stale_push);
    pad_latch_update(&slot, TRUE, &snapback);
    pad_latch_update(&slot, TRUE, &settled);
    assert(pad_latch_consume(&slot, &out));
    assert(out.buttons == XINPUT_GAMEPAD_X);
    assert(out.axis[0] == 200 && out.axis[1] == -100);
    assert(pad_latch_consume(&slot, &out) && out.buttons == 0);
}

static void test_key_event(void) {
    MSG msg;
    PeekMessageW(&msg, NULL, 0, 0, PM_NOREMOVE);
    HHOOK hook = SetWindowsHookExW(WH_GETMESSAGE, key_event, NULL, GetCurrentThreadId());
    assert(hook);

    // WM_SYSKEYDOWN (e.g. F10) is caught by the hook without auto-repeat stretching.
    memset(pressed, 0, sizeof(pressed));
    memset(reported, 0, sizeof(reported));
    assert(PostThreadMessageW(GetCurrentThreadId(), WM_SYSKEYDOWN, VK_F10, 1));
    assert(PeekMessageW(&msg, NULL, WM_SYSKEYDOWN, WM_SYSKEYUP, PM_REMOVE));
    assert(pressed[VK_F10] == 0x80);

    // Auto-repeat (bit 30 set) must not latch.
    pressed[VK_F10] = 0;
    assert(PostThreadMessageW(GetCurrentThreadId(), WM_SYSKEYDOWN, VK_F10, 1 | (1 << 30)));
    assert(PeekMessageW(&msg, NULL, WM_SYSKEYDOWN, WM_SYSKEYUP, PM_REMOVE));
    assert(pressed[VK_F10] == 0);

    // A sample saw this press, and more samples and its release came before its message was taken.
    assert(PostThreadMessageW(GetCurrentThreadId(), WM_KEYDOWN, 'J', 1));
    reported['J'] = GetTickCount() | 1;
    Sleep(100);
    answer_windows();
    assert(pressed['J'] == 0);

    // The next press is one of its own.
    assert(PostThreadMessageW(GetCurrentThreadId(), WM_KEYDOWN, 'J', 1));
    answer_windows();
    assert(pressed['J'] == 0x80);

    memset(pressed, 0, sizeof(pressed));
    assert(UnhookWindowsHookEx(hook));
}

// Closing the window while the game waits for its partner.
static void test_join_key(void) {
    // A guest who changed nothing has Player 1's keys. The game tells them to press F2.
    Bindings b = {0, {'A', 'D', 'W', 'S', 'K', 'J', 'L', 'I', VK_ESCAPE, 'Q', 'E'}};
    assert(join_key(&b, TRUE) == VK_F2);
    assert(!join_key(&b, FALSE));
    // Player 2's own keys have it, and so may anyone's for something else.
    b.code[START] = VK_F2;
    assert(!join_key(&b, TRUE));
    b.code[START] = VK_ESCAPE;
    b.code[TAG] = VK_F2;
    assert(!join_key(&b, TRUE));
    b.code[TAG] = 'I';
    b.device = DEV_XINPUT;
    assert(!join_key(&b, TRUE));
}

static void test_asked_to_close(void) {
    const LPARAM alt = 1 | 1 << 29;
    HWND window = CreateWindowExW(0, L"STATIC", L"wait", 0, 0, 0, 0, 0, HWND_MESSAGE, NULL, NULL, NULL);
    MSG msg;
    assert(window);
    while (PeekMessageW(&msg, window, 0, 0, PM_REMOVE)) {
    }
    assert(!asked_to_close(window));

    // Alt on its own, then Alt+F4 the way Windows queues it: Alt first.
    PostMessageW(window, WM_SYSKEYDOWN, VK_MENU, alt);
    assert(!asked_to_close(window));
    PostMessageW(window, WM_SYSKEYDOWN, VK_MENU, alt);
    PostMessageW(window, WM_SYSKEYDOWN, VK_F4, alt);
    assert(asked_to_close(window));

    // The X, after a click on the title bar.
    PostMessageW(window, WM_NCLBUTTONDOWN, HTCAPTION, 0);
    PostMessageW(window, WM_NCLBUTTONDOWN, HTCLOSE, 0);
    assert(asked_to_close(window));

    // A minimise waits for the game's own pump; a close from the taskbar behind it counts.
    PostMessageW(window, WM_SYSCOMMAND, SC_MINIMIZE, 0);
    assert(!asked_to_close(window) && !asked_to_close(window));
    assert(PeekMessageW(&msg, window, WM_SYSCOMMAND, WM_SYSCOMMAND, PM_NOREMOVE) && msg.wParam == SC_MINIMIZE);
    PostMessageW(window, WM_SYSCOMMAND, SC_CLOSE, 0);
    assert(asked_to_close(window));

    PostMessageW(window, WM_CLOSE, 0, 0);
    assert(asked_to_close(window));
    DestroyWindow(window);
}

static void write_test_file(const char *path, const BYTE *data, DWORD size) {
    HANDLE hf = CreateFileA(path, GENERIC_WRITE, 0, NULL, CREATE_ALWAYS, FILE_ATTRIBUTE_NORMAL, NULL);
    assert(hf != INVALID_HANDLE_VALUE);
    if (size > 0) {
        DWORD written = 0;
        assert(WriteFile(hf, data, size, &written, NULL) && written == size);
    }
    CloseHandle(hf);
}

static void test_asset_cache(void) {
    assert(asset_path_has_prefix("chars\\quigon\\idle.an3", "chars\\"));
    assert(asset_path_has_prefix("CHARS/QuiGon/Idle.AN3", "chars\\"));
    assert(!asset_path_has_prefix("chars", "chars\\"));
    assert(!asset_path_has_prefix(NULL, "chars\\"));

    // Lazy allocation, normalization, duplicate put no-op, capacity fallback.
    AssetCache c = ASSET_CACHE_INIT(100, 8);
    BYTE out[128];
    int sz = 0;
    assert(c.data == NULL);
    assert(asset_cache_get(&c, "chars\\QuiGon\\Idle.AN3", out, sizeof(out), &sz) == ASSET_CACHE_MISS);
    assert(c.data == NULL);

    BYTE a[40], b[40], cc[30], d[30], e[40], f[50];
    for (unsigned i = 0; i < sizeof(a); ++i) a[i] = (BYTE)(0x10 + i);
    for (unsigned i = 0; i < sizeof(b); ++i) b[i] = (BYTE)(0x40 + i);
    for (unsigned i = 0; i < sizeof(cc); ++i) cc[i] = (BYTE)(0x70 + i);
    for (unsigned i = 0; i < sizeof(d); ++i) d[i] = (BYTE)(0x90 + i);
    for (unsigned i = 0; i < sizeof(e); ++i) e[i] = (BYTE)(0xb0 + i);
    for (unsigned i = 0; i < sizeof(f); ++i) f[i] = (BYTE)(0xd0 + i);

    assert(asset_cache_put(&c, "chars\\QuiGon\\Idle.AN3", a, sizeof(a)));
    assert(c.data != NULL);
    assert(!asset_cache_put(&c, "CHARS/quigon/idle.an3", b, sizeof(b))); // duplicate no-op

    memset(out, 0xaa, sizeof(out));
    assert(asset_cache_get(&c, "CHARS/quigon/idle.an3", out, (int)sizeof(a) - 1, &sz) ==
           ASSET_CACHE_TOO_SMALL);
    assert(out[0] == 0xaa);
    assert(asset_cache_get(&c, "CHARS/quigon/idle.an3", NULL, sizeof(out), &sz) ==
           ASSET_CACHE_TOO_SMALL);
    assert(asset_cache_get(&c, "CHARS/quigon/idle.an3", out, sizeof(out), &sz) == ASSET_CACHE_HIT);
    assert(sz == (int)sizeof(a) && memcmp(out, a, sizeof(a)) == 0);

    // Non-cliff byte-ring eviction: oldest evicted while recent stay warm.
    assert(asset_cache_put(&c, "chars\\b", b, sizeof(b)));
    assert(asset_cache_put(&c, "chars\\c", cc, sizeof(cc))); // wraps to [0, 30), evicts a, keeps b!
    assert(asset_cache_get(&c, "chars\\quigon\\idle.an3", out, sizeof(out), &sz) == ASSET_CACHE_MISS);
    assert(asset_cache_get(&c, "chars\\b", out, sizeof(out), &sz) == ASSET_CACHE_HIT &&
           sz == (int)sizeof(b) && memcmp(out, b, sizeof(b)) == 0);
    assert(asset_cache_get(&c, "chars\\c", out, sizeof(out), &sz) == ASSET_CACHE_HIT &&
           sz == (int)sizeof(cc) && memcmp(out, cc, sizeof(cc)) == 0);

    assert(asset_cache_put(&c, "chars\\d", d, sizeof(d))); // [30, 60), evicts b, keeps c!
    assert(asset_cache_get(&c, "chars\\b", out, sizeof(out), &sz) == ASSET_CACHE_MISS);
    assert(asset_cache_get(&c, "chars\\c", out, sizeof(out), &sz) == ASSET_CACHE_HIT &&
           memcmp(out, cc, sizeof(cc)) == 0);
    assert(asset_cache_get(&c, "chars\\d", out, sizeof(out), &sz) == ASSET_CACHE_HIT &&
           memcmp(out, d, sizeof(d)) == 0);

    assert(asset_cache_put(&c, "chars\\e", e, sizeof(e))); // [60, 100), keeps c, d, e!
    assert(asset_cache_get(&c, "chars\\c", out, sizeof(out), &sz) == ASSET_CACHE_HIT);
    assert(asset_cache_get(&c, "chars\\d", out, sizeof(out), &sz) == ASSET_CACHE_HIT);
    assert(asset_cache_get(&c, "chars\\e", out, sizeof(out), &sz) == ASSET_CACHE_HIT &&
           memcmp(out, e, sizeof(e)) == 0);

    assert(asset_cache_put(&c, "chars\\f", f, sizeof(f))); // wraps [0, 50), evicts c & d, keeps e!
    assert(asset_cache_get(&c, "chars\\c", out, sizeof(out), &sz) == ASSET_CACHE_MISS);
    assert(asset_cache_get(&c, "chars\\d", out, sizeof(out), &sz) == ASSET_CACHE_MISS);
    assert(asset_cache_get(&c, "chars\\e", out, sizeof(out), &sz) == ASSET_CACHE_HIT &&
           memcmp(out, e, sizeof(e)) == 0);
    assert(asset_cache_get(&c, "chars\\f", out, sizeof(out), &sz) == ASSET_CACHE_HIT &&
           memcmp(out, f, sizeof(f)) == 0);

    // Oversized item rejected without evicting existing entries.
    BYTE big[101] = {1};
    assert(!asset_cache_put(&c, "chars\\big", big, sizeof(big)));
    assert(asset_cache_get(&c, "chars\\e", out, sizeof(out), &sz) == ASSET_CACHE_HIT);
    assert(asset_cache_get(&c, "chars\\f", out, sizeof(out), &sz) == ASSET_CACHE_HIT);
    asset_cache_destroy(&c);

    // Slot-cap eviction & backward-shift hash-table correctness across 200 inserts.
    AssetCache slots = ASSET_CACHE_INIT(8192, 8);
    for (unsigned i = 0; i < 200; ++i) {
        char key[64];
        snprintf(key, sizeof(key), "chars\\anim_%03u.an3", i);
        BYTE payload[40];
        uint32_t plen = 13 + (i % 25);
        for (uint32_t j = 0; j < plen; ++j)
            payload[j] = (BYTE)((i * 31 + j * 7) & 0xff);
        assert(asset_cache_put(&slots, key, payload, plen));
        if (i >= 8) {
            assert(slots.count == 8);
            snprintf(key, sizeof(key), "chars\\anim_%03u.an3", i - 8);
            assert(asset_cache_get(&slots, key, out, sizeof(out), &sz) == ASSET_CACHE_MISS);
        }
        unsigned first = i >= 8 ? i - 7 : 0;
        for (unsigned k = first; k <= i; ++k) {
            snprintf(key, sizeof(key), "CHARS/ANIM_%03u.AN3", k);
            uint32_t klen = 13 + (k % 25);
            assert(asset_cache_get(&slots, key, out, sizeof(out), &sz) == ASSET_CACHE_HIT);
            assert((uint32_t)sz == klen);
            for (uint32_t j = 0; j < klen; ++j)
                assert(out[j] == (BYTE)((k * 31 + j * 7) & 0xff));
        }
    }
    asset_cache_destroy(&slots);

    // Combined tight byte-ring + slot-cap stress over 300 variable-size inserts.
    AssetCache tight = ASSET_CACHE_INIT(256, 16);
    for (unsigned i = 0; i < 300; ++i) {
        char key[64];
        snprintf(key, sizeof(key), "levels\\room_%03u.gsc", i);
        BYTE payload[80];
        uint32_t plen = 17 + (i * 19) % 57;
        for (uint32_t j = 0; j < plen; ++j)
            payload[j] = (BYTE)((i * 17 + j * 13) & 0xff);
        assert(asset_cache_put(&tight, key, payload, plen));
        // The just-inserted entry and every entry still reported present must match byte-for-byte.
        assert(asset_cache_get(&tight, key, out, sizeof(out), &sz) == ASSET_CACHE_HIT &&
               (uint32_t)sz == plen && memcmp(out, payload, plen) == 0);
        unsigned start = i >= 16 ? i - 15 : 0;
        for (unsigned k = start; k <= i; ++k) {
            snprintf(key, sizeof(key), "levels\\room_%03u.gsc", k);
            if (asset_cache_get(&tight, key, out, sizeof(out), &sz) == ASSET_CACHE_HIT) {
                uint32_t klen = 17 + (k * 19) % 57;
                assert((uint32_t)sz == klen);
                for (uint32_t j = 0; j < klen; ++j)
                    assert(out[j] == (BYTE)((k * 17 + j * 13) & 0xff));
            }
        }
    }
    asset_cache_destroy(&tight);

    // Background pre-read from a real temp directory: byte parity, empty-file skip,
    // budget enforcement, and clean stop.
    char tmp[MAX_PATH], root[MAX_PATH], sub[MAX_PATH], deep[MAX_PATH];
    char f1[MAX_PATH], f2[MAX_PATH], f3[MAX_PATH], fempty[MAX_PATH];
    DWORD tn = GetTempPathA(sizeof(tmp), tmp);
    assert(tn > 0 && tn < sizeof(tmp) - 64);
    snprintf(root, sizeof(root), "%spodrace_ac_%lu_%lu", tmp,
             (unsigned long)GetCurrentProcessId(), (unsigned long)GetTickCount());
    snprintf(sub, sizeof(sub), "%s\\sub", root);
    snprintf(deep, sizeof(deep), "%s\\deep", sub);
    assert(CreateDirectoryA(root, NULL));
    assert(CreateDirectoryA(sub, NULL));
    assert(CreateDirectoryA(deep, NULL));

    snprintf(f1, sizeof(f1), "%s\\one.ani", root);
    snprintf(f2, sizeof(f2), "%s\\two.ANI", sub);
    snprintf(f3, sizeof(f3), "%s\\three.hgp", deep);
    snprintf(fempty, sizeof(fempty), "%s\\empty.ani", root);

    BYTE p1[37], p2[64], p3[19];
    for (unsigned i = 0; i < sizeof(p1); ++i) p1[i] = (BYTE)(i ^ 0x5a);
    for (unsigned i = 0; i < sizeof(p2); ++i) p2[i] = (BYTE)(i * 3 + 11);
    for (unsigned i = 0; i < sizeof(p3); ++i) p3[i] = (BYTE)(0xf0 - i);
    write_test_file(f1, p1, sizeof(p1));
    write_test_file(f2, p2, sizeof(p2));
    write_test_file(f3, p3, sizeof(p3));
    write_test_file(fempty, NULL, 0);

    // The game can open a file, its way, while the pre-read has it open, and the other way around.
    HANDLE reading = asset_open_shared(f1);
    FILE *game = fopen(f1, "rb+");
    assert(reading != INVALID_HANDLE_VALUE && game);
    CloseHandle(reading);
    reading = asset_open_shared(f1);
    assert(reading != INVALID_HANDLE_VALUE);
    CloseHandle(reading);
    fclose(game);

    // Extension filter (".ani"): caches .ani/.ANI case-insensitively and skips .hgp models.
    AssetCache filtered = ASSET_CACHE_INIT(64 * 1024, 64);
    assert(asset_cache_start_preread(&filtered, root, tn, ".ani", 64 * 1024));
    assert(asset_cache_wait_preread(&filtered, 5000));
    asset_cache_join_preread(&filtered);
    assert(filtered.preread_done == 1 && filtered.preread_files == 2);
    assert(filtered.preread_bytes == sizeof(p1) + sizeof(p2));
    assert(asset_cache_get(&filtered, f1 + tn, out, sizeof(out), &sz) == ASSET_CACHE_HIT &&
           sz == (int)sizeof(p1) && memcmp(out, p1, sizeof(p1)) == 0);
    assert(asset_cache_get(&filtered, f2 + tn, out, sizeof(out), &sz) == ASSET_CACHE_HIT &&
           sz == (int)sizeof(p2) && memcmp(out, p2, sizeof(p2)) == 0);
    assert(asset_cache_get(&filtered, f3 + tn, out, sizeof(out), &sz) == ASSET_CACHE_MISS);
    assert(asset_cache_get(&filtered, f1, out, sizeof(out), &sz) == ASSET_CACHE_MISS);
    asset_cache_destroy(&filtered);

    // Unfiltered pre-read caches all non-empty files.
    AssetCache pre = ASSET_CACHE_INIT(64 * 1024, 64);
    assert(asset_cache_start_preread(&pre, root, 0, NULL, 64 * 1024));
    assert(!asset_cache_start_preread(&pre, root, 0, NULL, 64 * 1024)); // single worker only
    assert(asset_cache_wait_preread(&pre, 5000));
    asset_cache_join_preread(&pre);
    assert(pre.preread_done == 1);
    assert(pre.preread_files == 3);
    assert(pre.preread_bytes == sizeof(p1) + sizeof(p2) + sizeof(p3));

    assert(asset_cache_get(&pre, f1, out, sizeof(out), &sz) == ASSET_CACHE_HIT &&
           sz == (int)sizeof(p1) && memcmp(out, p1, sizeof(p1)) == 0);
    // Slash/case normalization on pre-read key.
    char f2_alt[MAX_PATH];
    strcpy(f2_alt, f2);
    for (char *p = f2_alt; *p; ++p) {
        if (*p == '\\')
            *p = '/';
        else if (*p >= 'a' && *p <= 'z')
            *p = (char)(*p - 'a' + 'A');
    }
    assert(asset_cache_get(&pre, f2_alt, out, sizeof(out), &sz) == ASSET_CACHE_HIT &&
           sz == (int)sizeof(p2) && memcmp(out, p2, sizeof(p2)) == 0);
    assert(asset_cache_get(&pre, f3, out, sizeof(out), &sz) == ASSET_CACHE_HIT &&
           sz == (int)sizeof(p3) && memcmp(out, p3, sizeof(p3)) == 0);
    assert(asset_cache_get(&pre, fempty, out, sizeof(out), &sz) == ASSET_CACHE_MISS);
    asset_cache_destroy(&pre);

    // Budget cap + pre-stopped flag.
    AssetCache capped = ASSET_CACHE_INIT(64 * 1024, 64);
    assert(asset_cache_start_preread(&capped, root, 0, NULL, 60));
    assert(asset_cache_wait_preread(&capped, 5000));
    asset_cache_join_preread(&capped);
    assert(capped.preread_bytes <= 60 && capped.preread_files >= 1 && capped.preread_files < 3);
    asset_cache_destroy(&capped);

    AssetCache stopped = ASSET_CACHE_INIT(64 * 1024, 64);
    asset_cache_stop_preread(&stopped);
    assert(!asset_cache_start_preread(&stopped, root, 0, NULL, 64 * 1024));
    asset_cache_destroy(&stopped);

    DeleteFileA(f3);
    DeleteFileA(f2);
    DeleteFileA(f1);
    DeleteFileA(fempty);
    RemoveDirectoryA(deep);
    RemoveDirectoryA(sub);
    RemoveDirectoryA(root);
}

static void test_present_recovery(void) {
    assert(!present_is_recovering());
    present_note_sample();
    present_recovering(TRUE);
    assert(present_is_recovering());
    present_recovering(TRUE);
    assert(present_is_recovering());
    present_recovering(FALSE);
    assert(!present_is_recovering());
    present_recovering(FALSE);
    assert(!present_is_recovering());
}

// A released Podrace has to say this of mods made for later ones.
static void test_mod_versions(void) {
    Mod mod = {.made_for = MOD_INTERFACE, .memory_size = MOD_MEMORY_MAX};
    assert(!mod_wrong_version(&mod));
    mod.memory_size = MOD_MEMORY_MAX + 1;
    assert(strstr(mod_wrong_version(&mod), "needs a newer Podrace"));
    mod = (Mod){.made_for = MOD_INTERFACE + 1};
    assert(strstr(mod_wrong_version(&mod), "needs a newer Podrace"));
    mod.made_for = MOD_INTERFACE - 1;
    assert(strstr(mod_wrong_version(&mod), "made for an older Podrace"));
    assert(strstr(mod_wrong_version(NULL), "needs a newer Podrace"));
}

enum { SILENT, ANSWERS, KEYS_ONLY, LOOKS_ONLY, TAKES_ALL, WAYS };

typedef struct {
    int way;
    BOOL waiting; // A message that answer_windows leaves is waiting.
    HWND window;
    HANDLE made;
} Quiet;

// A window whose thread is busy for 7 seconds, as in a long load.
static DWORD WINAPI busy_window(void *data) {
    Quiet *quiet = data;
    MSG msg;
    quiet->window = CreateWindowExW(0, L"STATIC", L"busy", WS_OVERLAPPEDWINDOW | WS_VISIBLE, 0, 0, 200, 100, NULL,
                                    NULL, NULL, NULL);
    while (PeekMessageW(&msg, NULL, 0, 0, PM_REMOVE))
        DispatchMessageW(&msg);
    if (quiet->waiting)
        PostMessageW(quiet->window, WM_MOUSEMOVE, 0, 0);
    SetEvent(quiet->made);
    for (int i = 0; i < 70; ++i) {
        Sleep(100);
        if (quiet->way == ANSWERS)
            answer_windows();
        else if (quiet->way == KEYS_ONLY)
            PeekMessageW(&msg, NULL, WM_KEYDOWN, WM_KEYUP, PM_REMOVE);
        else if (quiet->way == LOOKS_ONLY)
            PeekMessageW(&msg, NULL, 0, 0, PM_NOREMOVE);
        else if (quiet->way == TAKES_ALL)
            while (PeekMessageW(&msg, NULL, 0, 0, PM_REMOVE))
                DispatchMessageW(&msg);
    }
    return 0;
}

// The window that answers isn't "Not Responding". The one that doesn't shows that this test could tell.
static void test_answers_windows(void) {
    if (on_wine()) // Where nothing counts as hung, and there may be no desktop.
        return;
    Quiet quiet[2 * WAYS] = {0};
    HANDLE threads[2 * WAYS];
    int hung[2 * WAYS] = {0};
    for (int i = 0; i < 2 * WAYS; ++i) {
        quiet[i].way = i / 2;
        quiet[i].waiting = i % 2;
        quiet[i].made = CreateEventW(NULL, FALSE, FALSE, NULL);
        threads[i] = CreateThread(NULL, 0, busy_window, &quiet[i], 0, NULL);
        assert(threads[i] && WaitForSingleObject(quiet[i].made, 10000) == WAIT_OBJECT_0 && quiet[i].window);
    }
    for (int i = 1; i <= 60; ++i) {
        Sleep(100);
        for (int n = 0; n < 2 * WAYS; ++n)
            if (!hung[n] && IsHungAppWindow(quiet[n].window))
                hung[n] = i;
    }
    static const char *const names[] = {"silent", "answers", "keys only", "looks only", "takes all"};
    for (int n = 0; n < 2 * WAYS; ++n)
        printf("%s%s: hung after %d ms\n", names[quiet[n].way], quiet[n].waiting ? ", message waiting" : "",
               hung[n] * 100);
    fflush(stdout);
    assert(!hung[2 * ANSWERS] && !hung[2 * ANSWERS + 1]);
    assert(hung[2 * SILENT] && hung[2 * SILENT + 1]);
    WaitForMultipleObjects(2 * WAYS, threads, TRUE, 10000);
}

// Whether Windows can do it differs, as Windows Server mostly can't. It mustn't get in the way of sending.
static void test_priority(void) {
    WSADATA data;
    assert(!WSAStartup(MAKEWORD(2, 2), &data));
    SOCKET from = socket(AF_INET, SOCK_DGRAM, IPPROTO_UDP), to = socket(AF_INET, SOCK_DGRAM, IPPROTO_UDP);
    SOCKADDR_IN at = {.sin_family = AF_INET, .sin_addr.s_addr = htonl(INADDR_LOOPBACK)}, public = at;
    int length = sizeof(at);
    assert(!bind(to, (SOCKADDR *)&at, sizeof(at)) && !getsockname(to, (SOCKADDR *)&at, &length));
    SOCKADDR_IN any = {.sin_family = AF_INET};
    assert(!bind(from, (SOCKADDR *)&any, sizeof(any)));
    public.sin_addr.s_addr = htonl(0x08080808);
    public.sin_port = htons(9);
    priority_follow(from, (SOCKADDR *)&public, sizeof(public));
    printf("network priority, a public address: %d\n", priority_marked(20000));
    priority_follow(from, (SOCKADDR *)&at, sizeof(at));
    printf("network priority, this PC: %d\n", priority_marked(20000));
    fflush(stdout);
    DWORD wait = 5000;
    setsockopt(to, SOL_SOCKET, SO_RCVTIMEO, (char *)&wait, sizeof(wait));
    char got[4] = "";
    assert(sendto(from, "pad", 4, 0, (SOCKADDR *)&at, sizeof(at)) == 4);
    assert(recv(to, got, 4, 0) == 4 && !strcmp(got, "pad"));
    closesocket(from);
    closesocket(to);
}

int main(void) {
    test_priority();
    test_answers_windows();
    test_stock_timing();
    test_math();
    test_latch();
    test_key_event();
    test_join_key();
    test_asked_to_close();
    // A held chord from the previous game must not retrigger on focus.
    assert(!take_reset(TRUE, FALSE));
    assert(!take_reset(TRUE, TRUE));
    assert(!take_reset(FALSE, TRUE));
    // Feed the game thread's keyboard hook a queued R with both modifiers.
    // Only the test thread's keyboard state changes.
    BYTE saved[256], chord[256] = {0};
    MSG msg;
    PeekMessageW(&msg, NULL, 0, 0, PM_NOREMOVE);
    assert(GetKeyboardState(saved));
    HHOOK hook = SetWindowsHookExW(WH_GETMESSAGE, key_event, NULL, GetCurrentThreadId());
    assert(hook);
    chord[VK_CONTROL] = chord[VK_SHIFT] = 0x80;
    assert(SetKeyboardState(chord));
    assert(PostThreadMessageW(GetCurrentThreadId(), WM_KEYDOWN, 'R', 1));
    assert(PeekMessageW(&msg, NULL, WM_KEYDOWN, WM_KEYUP, PM_REMOVE));
    assert(SetKeyboardState(saved));
    assert(UnhookWindowsHookEx(hook));
    assert(take_reset(FALSE, TRUE));
    assert(!take_reset(FALSE, TRUE));
    reset_queued = TRUE;
    assert(!take_reset(FALSE, FALSE));
    assert(!take_reset(FALSE, TRUE));
    assert(take_reset(TRUE, TRUE));

    assert(!parse_input("00"));
    assert(!parse_input("00414457534a4b4c491b51450d101112130c0e0d0f040809"));
    assert(!parse_input("00414457534a4b4c491b5145011a1112130c0e0d0f040809"));
    assert(parse_input("00414457534a4b4c491b514501101112130c0e0d0f040809"));

    BYTE keys[256] = {0};
    keys['D'] = keys['K'] = 0x80;
    Pad pad = {.buttons = XINPUT_GAMEPAD_X, .axis = {30000}};
    WORD expected = (1 << RIGHT) | (1 << ATTACK);
    assert(actions(&players[0], 0, keys) == expected);
    assert(actions(&players[1], pad_bits(&pad), keys) == expected);
    assert(actions(&players[1], 0, keys) == 0);

    // The triggers and the right stick bind too.
    pad = (Pad){.buttons = 1u << CODE_LEFT_TRIGGER, .axis = {0, 0, -32768, 32767}};
    assert(pad_bits(&pad) == (1u << 20 | 1u << 22 | 1u << 24));
    assert(parse_input("00414457534a4b4c491b51450c101112130c14150f190809"));
    assert(!parse_input("00414457534a4b4c491b51450d101112130c14150f190809"));
    assert(actions(&players[1], pad_bits(&pad), keys) == 1 << ATTACK);

    keys['A'] = 0x80;
    assert(actions(&players[0], 0, keys) == (1 << ATTACK));

    // Free Play's switches, past the stick's bits.
    keys['Q'] = 0x80;
    assert(actions(&players[0], 0, keys) == ((1 << ATTACK) | PAD_LEFT));
    pad = (Pad){.buttons = XINPUT_GAMEPAD_RIGHT_SHOULDER};
    assert(actions(&players[1], pad_bits(&pad), keys) == PAD_RIGHT);

    test_words();
    test_mod_versions();
    test_sticks();
    test_game_bytes();
    test_switches();
    test_adapter();
    test_calibration();
    test_dead_zones();
    test_automatic();
    test_gc2sdl();
    test_playstation();
    test_asset_cache();
    test_present_recovery();
    return 0;
}
