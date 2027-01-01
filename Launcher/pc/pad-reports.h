// SPDX-License-Identifier: GPL-2.0-or-later
// Part of devices.c. What the reports of a GameCube adapter and of PlayStation's controllers say.
#pragma once

static DWORD stick_bits(const SHORT *axis, SHORT dead) {
    return (axis[0] < -dead ? 1u : 0) | (axis[0] > dead ? 2u : 0) | (axis[1] > dead ? 4u : 0) |
           (axis[1] < -dead ? 8u : 0);
}

SHORT pad_dead_zone(const Pad *pad) {
    return pad->dead ? pad->dead : XINPUT_GAMEPAD_LEFT_THUMB_DEADZONE;
}

DWORD pad_bits(const Pad *pad) {
    return pad->buttons |
           stick_bits(pad->axis, pad_dead_zone(pad)) << CODE_LEFT_STICK |
           stick_bits(pad->axis + 2, XINPUT_GAMEPAD_RIGHT_THUMB_DEADZONE) << CODE_RIGHT_STICK;
}

static SHORT axis_from(BYTE value, int center, int range, BOOL up_is_low) {
    int delta = up_is_low ? center - value : value - center;
    int scaled = delta * 32767;
    int offset = (scaled >= 0 ? scaled + range / 2 : scaled - range / 2) / range;
    return (SHORT)(offset < -32767 ? -32767 : offset > 32767 ? 32767 : offset);
}

static SHORT axis(BYTE value, int range, BOOL up_is_low) {
    return axis_from(value, 128, range, up_is_low);
}

BOOL decode_adapter_origin(const BYTE *report, DWORD size, int port, AdapterOrigin *origin, Pad *pad) {
    if (size != ADAPTER_REPORT || report[0] != 0x21)
        return FALSE;
    const BYTE *p = report + 1 + 9 * port;
    if (!(p[0] & 0x30)) {
        if (origin)
            origin->ready = FALSE;
        return FALSE;
    }
    BYTE center[4] = {128, 128, 128, 128}, trigger[2] = {0, 0};
    if (origin) {
        if (!origin->ready) {
            // Capture each stick's resting center if near nominal neutral (128 +- 20),
            // so off-center GameCube pots stay symmetric without miscalibrating a held stick.
            for (int i = 0; i < 4; ++i) {
                int raw = p[3 + i];
                origin->center[i] = abs(raw - 128) <= 20 ? (BYTE)raw : 128;
            }
            memcpy(origin->trigger, p + 7, sizeof(trigger));
            origin->ready = TRUE;
        }
        // Some controllers' triggers rest far from 0. One that is held as it connects is right once it's let go.
        for (int i = 0; i < 2; ++i)
            trigger[i] = origin->trigger[i] = min(origin->trigger[i], p[7 + i]);
        memcpy(center, origin->center, sizeof(center));
    }
    static const DWORD face[8] = {A, B, X, Y, XINPUT_GAMEPAD_DPAD_LEFT, XINPUT_GAMEPAD_DPAD_RIGHT,
                                  XINPUT_GAMEPAD_DPAD_DOWN, XINPUT_GAMEPAD_DPAD_UP};
    memset(pad, 0, sizeof(*pad));
    for (int i = 0; i < 8; ++i)
        if (p[1] & 1 << i)
            pad->buttons |= face[i];
    // Start, Z, then R and L pressed all the way.
    pad->buttons |= (p[2] & 1 ? XINPUT_GAMEPAD_START : 0) |
                    (p[2] & 2 ? XINPUT_GAMEPAD_RIGHT_SHOULDER : 0) |
                    (p[2] & 4 || p[8] - trigger[1] > 120 ? RIGHT_TRIGGER : 0) |
                    (p[2] & 8 || p[7] - trigger[0] > 120 ? LEFT_TRIGGER : 0);
    pad->raw[0] = axis(p[3], 128, FALSE);
    pad->raw[1] = axis(p[4], 128, FALSE);
    // The stick's gate stops it well short of the full byte, the C-stick's a little shorter.
    pad->axis[0] = axis_from(p[3], center[0], 89, FALSE);
    pad->axis[1] = axis_from(p[4], center[1], 89, FALSE);
    pad->axis[2] = axis_from(p[5], center[2], 80, FALSE);
    pad->axis[3] = axis_from(p[6], center[3], 80, FALSE);
    return TRUE;
}

BOOL decode_adapter(const BYTE *report, DWORD size, int port, Pad *pad) {
    return decode_adapter_origin(report, size, port, NULL, pad);
}

static BOOL dualsense(DWORD product) {
    return product == 0x0ce6 || product == 0x0df2;
}

BOOL is_playstation(DWORD vendor, DWORD product) {
    // DualSense, DualSense Edge, both DualShock 4s and its USB adaptor.
    return vendor == 0x054c && (dualsense(product) || product == 0x05c4 || product == 0x09cc ||
                                product == 0x0ba0);
}

BOOL is_playstation_report_length(DWORD length) {
    // Sony's own reports are 64 bytes over USB and longer over Bluetooth. Wine's made-up ones, from
    // evdev or SDL, are shorter and laid out differently.
    return length >= 64;
}

BOOL is_playstation_hid(HANDLE file) {
    HIDD_ATTRIBUTES what = {.Size = sizeof(what)};
    PHIDP_PREPARSED_DATA data;
    if (!HidD_GetAttributes(file, &what) || !is_playstation(what.VendorID, what.ProductID) ||
        !HidD_GetPreparsedData(file, &data))
        return FALSE;
    HIDP_CAPS caps;
    BOOL ok = HidP_GetCaps(data, &caps) == HIDP_STATUS_SUCCESS && caps.UsagePage == 1 &&
              (caps.Usage == 4 || caps.Usage == 5) &&
              is_playstation_report_length(caps.InputReportByteLength);
    HidD_FreePreparsedData(data);
    return ok;
}

BOOL decode_playstation(WORD product, DWORD length, const BYTE *report, DWORD size, Pad *pad) {
    if (!is_playstation_report_length(length))
        return FALSE;
    const BYTE *stick, *held, *trigger;
    if (dualsense(product) && ((report[0] == 0x01 && length == 64) || report[0] == 0x31)) {
        // USB, or Bluetooth after something has asked for its full reports.
        stick = report + (report[0] == 0x31 ? 2 : 1);
        trigger = stick + 4;
        held = stick + 7;
    } else if (report[0] == 0x01 || (!dualsense(product) && report[0] == 0x11)) {
        stick = report + (report[0] == 0x11 ? 3 : 1);
        held = stick + 4;
        trigger = stick + 7;
    } else {
        return FALSE;
    }
    if (size < (DWORD)(held - report) + 2 || size < (DWORD)(trigger - report) + 2)
        return FALSE;
    static const DWORD hat[8] = {
        XINPUT_GAMEPAD_DPAD_UP,
        XINPUT_GAMEPAD_DPAD_UP | XINPUT_GAMEPAD_DPAD_RIGHT,
        XINPUT_GAMEPAD_DPAD_RIGHT,
        XINPUT_GAMEPAD_DPAD_DOWN | XINPUT_GAMEPAD_DPAD_RIGHT,
        XINPUT_GAMEPAD_DPAD_DOWN,
        XINPUT_GAMEPAD_DPAD_DOWN | XINPUT_GAMEPAD_DPAD_LEFT,
        XINPUT_GAMEPAD_DPAD_LEFT,
        XINPUT_GAMEPAD_DPAD_UP | XINPUT_GAMEPAD_DPAD_LEFT,
    };
    // Square, cross, circle and triangle by position, then the second byte. L2 and R2 are read
    // from how far they're pulled.
    static const DWORD face[4] = {X, A, B, Y};
    static const DWORD rest[8] = {XINPUT_GAMEPAD_LEFT_SHOULDER, XINPUT_GAMEPAD_RIGHT_SHOULDER, 0, 0,
                                  XINPUT_GAMEPAD_BACK, XINPUT_GAMEPAD_START, XINPUT_GAMEPAD_LEFT_THUMB,
                                  XINPUT_GAMEPAD_RIGHT_THUMB};
    memset(pad, 0, sizeof(*pad));
    if ((held[0] & 15) < 8)
        pad->buttons |= hat[held[0] & 15];
    for (int i = 0; i < 4; ++i)
        if (held[0] & 0x10 << i)
            pad->buttons |= face[i];
    for (int i = 0; i < 8; ++i)
        if (held[1] & 1 << i)
            pad->buttons |= rest[i];
    pad->buttons |= (trigger[0] > XINPUT_GAMEPAD_TRIGGER_THRESHOLD ? LEFT_TRIGGER : 0) |
                    (trigger[1] > XINPUT_GAMEPAD_TRIGGER_THRESHOLD ? RIGHT_TRIGGER : 0);
    for (int i = 0; i < 4; ++i)
        pad->axis[i] = axis(stick[i], 127, i & 1);
    memcpy(pad->raw, pad->axis, sizeof(pad->raw));
    return TRUE;
}
