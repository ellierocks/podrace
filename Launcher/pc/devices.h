// SPDX-License-Identifier: GPL-2.0-or-later
// The controllers Podrace reads for the PC game: XInput's, a GameCube adapter's (Wii U mode, on
// WinUSB) and PlayStation's. The game and the launcher's controls page share them, so a button
// the launcher shows is one the game reads.
#ifndef PODRACE_DEVICES_H
#define PODRACE_DEVICES_H
#include <windows.h>
#include <xinput.h>

// Device numbers, as the launcher saves them (0 is the keyboard).
enum { DEV_XINPUT = 1, DEV_GAMECUBE = 5, DEV_PLAYSTATION = 9, DEV_LAST = 12 };

// Button codes: 0 to 15 are XInput's own bits, 16 to 19 the left stick, 20 and 21 the triggers and
// 22 to 25 the right stick (left, right, up, down).
enum { CODE_LEFT_STICK = 16, CODE_LEFT_TRIGGER = 20, CODE_RIGHT_TRIGGER, CODE_RIGHT_STICK, PAD_CODES = 26 };

typedef struct {
    DWORD buttons; // Codes 0 to 15, 20 and 21.
    SHORT axis[4]; // Left x and y, right x and y. Right and up are positive.
    SHORT raw[2];  // The left stick as the controller says it, for calibration.
    SHORT dead;    // How far the left stick goes before it counts. 0 is the usual: pad_dead_zone().
} Pad;

// A player's own dead zone for the left stick, or Podrace's usual 24%.
SHORT pad_dead_zone(const Pad *pad);

// Every code held, sticks included.
DWORD pad_bits(const Pad *pad);

// Reads a device's latest state (plus any button taps latched since the last read), or returns
// FALSE while it isn't connected. The first read of each controller family starts its background
// watcher thread so disconnected controllers never stall the game thread.
BOOL device_read(BYTE device, Pad *pad);
// The same, but only looks for new adapters and PlayStation controllers with `search`.
BOOL device_peek(BYTE device, Pad *pad, BOOL search);

// How a controller's left stick was measured (Launcher/podrace/src/pc_stick.rs), as Pad's `raw`.
typedef struct {
    SHORT rest[2];
    SHORT way[8][2]; // The furthest it goes to the right, then on every 45 degrees counterclockwise.
} StickShape;

// Uses the calibrations in PODRACE_PC_STICKS, as in "5:0,0,...;6:...": a device, then 18 numbers. FALSE, and
// none of them, if it can't be read.
BOOL device_sticks(const char *text);
BOOL stick_shape_valid(const StickShape *shape);
// Uses the dead zones in PODRACE_PC_DEAD_ZONES, as in "1:12,5:30": a device, then percent of full tilt. FALSE,
// and none of them, if it can't be read.
BOOL device_dead_zones(const char *text);
// Where a stick without wear would be, which rests at 0 and goes 32767 each way.
void stick_calibrate(const StickShape *shape, const SHORT raw[2], SHORT axis[2]);

// Discards any latched button presses for a device (used while the game window is unfocused).
void device_clear_latch(BYTE device);

// Per-slot hardware state and rising-edge button latch, exposed for unit tests.
typedef struct {
    BOOL connected;
    Pad pad;
    DWORD latched;
} PadLatch;

void pad_latch_update(PadLatch *slot, BOOL connected, const Pad *pad);
BOOL pad_latch_consume(PadLatch *slot, Pad *pad);
void pad_latch_clear(PadLatch *slot);

// What the controller is, where XInput can say.
void device_identify(BYTE device, WORD *vendor, WORD *product);
// Whether an XInput device is really a GameCube controller, from gc2sdl on Linux.
BOOL device_is_gc2sdl(BYTE device);
// The two halves of that, for tests: whether every Xbox 360 controller in Linux's list of input devices is
// gc2sdl's, and what such a controller's buttons mean.
BOOL all_gc2sdl(const char *devices);
DWORD gc2sdl_buttons(DWORD buttons, BYTE right_trigger);
BOOL is_playstation(DWORD vendor, DWORD product);
BOOL is_playstation_report_length(DWORD length);
BOOL is_playstation_hid(HANDLE file);

typedef enum { ADAPTER_NONE, ADAPTER_READY, ADAPTER_NO_DRIVER, ADAPTER_BUSY, ADAPTER_DENIED } AdapterState;
AdapterState adapter_state(void);

// Report decoding, separate for its tests. `length` is the size the device declares for reports.
enum { ADAPTER_REPORT = 37 };
typedef struct {
    BOOL ready;
    BYTE center[4]; // Main X, Y, C X, Y resting bytes captured on port connect.
    BYTE trigger[2]; // The least L and R were pressed since then.
} AdapterOrigin;
BOOL decode_adapter(const BYTE *report, DWORD size, int port, Pad *pad);
BOOL decode_adapter_origin(const BYTE *report, DWORD size, int port, AdapterOrigin *origin, Pad *pad);
BOOL decode_playstation(WORD product, DWORD length, const BYTE *report, DWORD size, Pad *pad);
#endif
