// SPDX-License-Identifier: GPL-2.0-or-later
// What most of an unseen replay's time goes into. None of this is in a game that someone plays, alone or in
// co-op. replay-speed-test.c compares each with the game's own way of doing it.
#include "replay-speed.h"
#include "code.h"
#include "replay.h"
#include "replay-speed-math.h"

// 4965f0 multiplies two matrices, for every joint and every model. EDX comes out as it went in, as in the
// game's own, which its callers were compiled along with.
__attribute__((naked)) static void multiply(void) {
    __asm__("pushl %edx\n\t"
            "pushl 16(%esp)\n\tpushl 16(%esp)\n\tpushl 16(%esp)\n\t"
            "call _replay_multiply\n\t"
            "addl $12, %esp\n\t"
            "movl 16(%esp), %eax\n\t"
            "popl %edx\n\t"
            "ret");
}

// 63221c turns the float in ST0 into an integer in EDX:EAX, leaving out the fraction.
__attribute__((naked)) static void to_integer(void) {
    __asm__("subl $8, %esp\n\t"
            "fisttpll (%esp)\n\t"
            "popl %eax\n\t"
            "popl %edx\n\t"
            "ret");
}

// 530ec0 places one letter of a text for the renderer. Nothing else reads what it writes.
static void letter(int a, int b, int c, int d, int e, int f, int g, int h) {
    if (!replay_skip_render())
        ((void (*)(int, int, int, int, int, int, int, int))0x530ec0)(a, b, c, d, e, f, g, h);
}

BOOL replay_speed_install(Redirect redirect) {
    if (IsProcessorFeaturePresent(PF_SSE3_INSTRUCTIONS_AVAILABLE) &&
        !jump(0x63221c, (const BYTE[]){0x55, 0x8b, 0xec, 0x83, 0xec, 0x20}, 6, to_integer))
        return FALSE;
    return jump(0x4965f0, (const BYTE[]){0x83, 0xec, 0x40, 0x8b, 0x4c, 0x24, 0x48}, 7, multiply) &&
           redirect((BYTE *)0x531455, 0x530ec0, letter) && redirect((BYTE *)0x53147c, 0x530ec0, letter);
}
