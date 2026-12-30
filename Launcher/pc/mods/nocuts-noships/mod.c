// SPDX-License-Identifier: GPL-2.0-or-later
// coolestto's Nocuts Noships for the PC game, from the GameCube version in
// Launcher/podrace/assets/nocuts.s, which explains each rule at length.
#include "mod.h"

// Replays need the mod as it was when they were recorded, so mods.py also builds the versions before this one.
#ifndef NOCUTS_VERSION
#define NOCUTS_VERSION 21
#endif

// Up to 1.3 there were no options, and Story's status screens never showed.
#if NOCUTS_VERSION >= 21
#include "options.h"
#define SKIP_STATUS mod_options->skip_status
#else
#define SKIP_STATUS 1
#endif

typedef struct {
#if NOCUTS_VERSION >= 13
    uint8_t picked;     // Jedi_B has drawn its first random number in this step.
    uint8_t to_counter; // The next time the diner loads, start in front of the doors.
#else
    uint8_t seeded;        // Jedi_B's seed has been written since the Diner.
    uint8_t dooku_restart; // 1 when Dooku_C has been loaded, 2 once it runs, 0 after its restart.
#endif
} State;
MOD_KEEP(State, state);

enum {
    PODRACE_ARRIVAL = 0x17,
    PODRACE_STATUS = 0x20,
    JEDI_B = 0x49,
    GUNSHIP_A = 0x4c,
    GUNSHIP_STATUS = 0x4e,
    DOOKU_C = 0x51,
    DOOKU_OUTRO = 0x52,
    DOOKU_STATUS = 0x53,
    DOGFIGHT_A = 0x56,
    DOGFIGHT_STATUS = 0x57,
    DINER = 0x7b,
    TITLE = 0x7c,
};
enum { PODRACE = 3, MAUL = 5, GUNSHIP = 10, DOGFIGHT = 13, CHAPTERS = 19, BONUS = 20 };

#define AREA MOD_VALUE(int, 0x772434)     // The room the game is in.
#define TARGET MOD_VALUE(int, 0x772438)   // The room to load next, or -1.
#define PREVIOUS MOD_VALUE(int, 0x77243c) // The room before this one.
#define NEXT MOD_VALUE(int, 0x772440)     // The room this one leads to, or -1.
#define CHAPTER MOD_VALUE(int, 0x7731a8)
#define DOOR MOD_VALUE(int, 0x76b028) // The door to restart the room from, or -1.
#define PAUSED MOD_VALUE(int, 0x78b348)
#define FREE_PLAY MOD_VALUE(int, 0x7992f8)
#define STUDS MOD_VALUE(int, 0x329c324)
#define TRUE_JEDI MOD_VALUE(uint8_t, 0x329c122) // In how many chapters.
// 1 once the diner has started you between the Episode II and III doors, which it does the first time you return
// with Negotiations completed.
#define DOORS_SEEN MOD_VALUE(uint8_t, 0x329c123)
#define MINIKITS_FOUND(ROOM) MOD_VALUE(uint16_t, 0x329c130 + 2 * (ROOM)) // A bit for each.

static int among(int value, const uint8_t *list, unsigned count) {
    for (unsigned i = 0; i < count; i++)
        if (list[i] == value)
            return 1;
    return 0;
}

// --- Cutscenes --------------------------------------------------------------------------------------

// The cutscene update asks whether the scene that holds up the game has finished. The game can seek a scene
// to its end, with everyone where it leaves them, and then goes on as if it had been watched.
static int cutscene_finished(uint8_t *scene) {
#if NOCUTS_VERSION >= 13
    if (!(MOD_VALUE(uint32_t, scene + 0x84) & 0x1000)) {
#else // Dooku_C's opening scene was skipped by restarting the room, in step().
    if (!(MOD_VALUE(uint32_t, scene + 0x84) & 0x1000) && AREA != DOOKU_C) {
#endif
        MOD_GAME(void, 0x4b0350, (void *))(scene);
        // Set while a scene waits for its music, and otherwise left to block the pause menu.
        MOD_VALUE(int, 0x32a0314) = 0;
        MOD_VALUE(int, 0x78b2f4) = 0;
    }
    return MOD_GAME(int, 0x4accc0, (void *))(scene);
}

// --- Progress ---------------------------------------------------------------------------------------

static void count_true_jedi(void) {
    int count = 0;
    for (int i = 0; i < CHAPTERS; i++)
        count += MOD_VALUE(uint8_t, 0x329c232 + 8 * i) == 1;
    TRUE_JEDI = count;
}

// Completes a vehicle chapter and gives the studs for it, the first time.
static void complete_vehicle(int chapter) {
    uint32_t record = 0x329c230 + 8 * chapter;
    if (MOD_VALUE(uint32_t, record) == 0x01010101)
        return;
    MOD_VALUE(uint32_t, record) = 0x01010101; // Open, completed, true Jedi and minikits.
    MOD_VALUE(uint8_t, record + 4) = 10;      // All its minikits.
    MOD_VALUE(uint8_t, record + 8) = 1;       // The next chapter is open.
#if NOCUTS_VERSION >= 13
    // Which ones, as a save that has them all says it. Podrace's stay 0 there.
    if (chapter == GUNSHIP)
        MINIKITS_FOUND(GUNSHIP_A) = MINIKITS_FOUND(GUNSHIP_A + 1) = 0x1f;
    else if (chapter == DOGFIGHT)
        MINIKITS_FOUND(DOGFIGHT_A) = 0x3ff;
#endif
    STUDS += chapter == PODRACE ? 75000 : 70000;
    count_true_jedi();
}

// --- From one room to the next ----------------------------------------------------------------------

// Runs the status screen of a chapter at once: its progress, its rewards, and Continue Story.
// Returns 0 if the game finds fewer than two players and has no screen to show.
static int run_status(int chapter) {
    MOD_GAME(void, 0x48f300, (int, int))(chapter, 0);
    if (MOD_VALUE(uint8_t, 0x79b070) != 2)
        return 0;
    for (const int8_t *kind = (const int8_t *)0x79b0a0; *kind != 10 && *kind != -1; kind++) {
        if (*kind == 3) { // The players' studs.
            STUDS += MOD_VALUE(int, 0x79b088) + MOD_VALUE(int, 0x79b08c);
            MOD_VALUE(int, 0x79b088) = MOD_VALUE(int, 0x79b08c) = 0;
        } else if (*kind == 4) { // All the minikits.
            if (MOD_VALUE(uint8_t, 0x79b0c3))
                STUDS += 50000;
        } else if (*kind == 5) { // New characters.
            for (int i = 0; i < 8 && MOD_VALUE(uint8_t, 0x79ad78 + i) != 0xff; i++)
                MOD_GAME(int, 0x418270, (int))(MOD_VALUE(uint8_t, 0x79ad78 + i));
        }
    }
    MOD_GAME(void, 0x492ba0, (int))(0); // To status_exit.
    return 1;
}

// Goes past status screens, the outros before them and vehicle chapters, until there is a room to play.
static void skip_to_next_chapter(void) {
    // Every status screen but the bonus level's.
    static const uint8_t statuses[] = {0x06, 0x0d, 0x16, 0x20, 0x2b, 0x32, 0x3d, 0x47, 0x4b,
                                       0x4e, 0x53, 0x57, 0x61, 0x63, 0x68, 0x6e, 0x73};
    static const uint8_t outros[] = {0x05, 0x0c, 0x15, 0x1e, 0x1f, 0x2a, 0x3b, 0x3c, 0x4a, 0x52, 0x5f, 0x60};
    for (;;) {
        int chapter = CHAPTER;
        if (TARGET == PODRACE_ARRIVAL)
            complete_vehicle(chapter = PODRACE);
        else if (TARGET == GUNSHIP_A)
            complete_vehicle(chapter = GUNSHIP);
        else if (TARGET == DOGFIGHT_A)
            complete_vehicle(chapter = DOGFIGHT);
        else if (!among(TARGET, statuses, sizeof(statuses)) && !among(TARGET, outros, sizeof(outros)))
            return;
        // The game only gets here from a room of a chapter. The diner has no record to write.
        if (chapter < 0 || chapter >= CHAPTERS || !run_status(chapter))
            return;
        // It still names the screen that was skipped, and a room without its own would go back there.
        NEXT = -1;
        if (TARGET == DINER) {
#if NOCUTS_VERSION >= 12
            // Status exit updates P1 before P2 and refuses duplicates. After Vader, for example,
            // Obi-Wan can still be in P2's slot when P1 asks for him. Retry with the same pair
            // now that P2 has moved, keeping the game's own unlock and duplicate checks.
            MOD_GAME(void, 0x4186b0, (int, int, int))(1, MOD_VALUE(int16_t, 0x79b07c),
                                                     MOD_VALUE(int16_t, 0x79b07e));
#endif
            CHAPTER = -1; // To start in front of the doors, as after loading a save.
            return;
        }
    }
}

// The level switch, just before it reads which room to load.
static void before_switch(void *level) {
    // Loaded, played instead: the opening crawl and the intros.
    static const uint8_t intros[][2] = {{0x00, 0x02}, {0x07, 0x08}, {0x0e, 0x11}, {0x21, 0x24}, {0x2c, 0x2d},
                                        {0x34, 0x36}, {0x3e, 0x41}, {0x48, 0x49}, {0x4f, 0x50}, {0x69, 0x6b},
                                        {0x6f, 0x70}, {0x77, 0x78}, {0x17, 0x1f}, {0x4c, 0x4d}};
    MOD_GAME(void, 0x450bc0, (void *))(level);
    // Set by now, whether a chapter was picked in the diner or the last one led here. Without the option an outro
    // and one room of a vehicle chapter load, and end at once. Sending an outro to its status screen here doesn't
    // work: the game has already loaded the outro behind the last room, and shows that.
    if (!FREE_PLAY && SKIP_STATUS)
        skip_to_next_chapter();
    for (unsigned i = 0; i < sizeof(intros) / sizeof(*intros); i++)
        if (TARGET == intros[i][0]) {
            TARGET = intros[i][1];
            break;
        }
#if NOCUTS_VERSION >= 13
    if (TARGET == DINER && state->to_counter) {
#if NOCUTS_VERSION >= 21
        // After Episode I always start between those doors, even if an earlier return already did.
        if (CHAPTER == MAUL && !FREE_PLAY)
            DOORS_SEEN = 0;
#endif
        CHAPTER = -1;
    }
    state->to_counter = 0;
#else
    state->dooku_restart = TARGET == DOOKU_C;
#endif
}

// Leaving a status screen. The endings and the credits, which the stock game loads next, only have scenes.
MOD_ORIGINAL(void, status_exit_original, (int to_diner));
static void status_exit(int to_diner) {
    int bonus = MOD_VALUE(uint8_t, 0x79b075) == BONUS, next = MOD_VALUE(int8_t, 0x79b076);
    int credits[2] = {MOD_VALUE(int, 0x799590), MOD_VALUE(int, 0x799594)};
    status_exit_original(to_diner);
    if (bonus) {
        TARGET = DINER;
        MOD_VALUE(int, 0x799590) = credits[0];
        MOD_VALUE(int, 0x799594) = credits[1];
#if NOCUTS_VERSION >= 13
        state->to_counter = 1; // Not at the bonus level's own door.
#endif
    } else if (next != -1 && MOD_VALUE(uint8_t, 0x7728ea + 0x68 * next) & 4) {
        TARGET = DINER;
#if NOCUTS_VERSION >= 21
        state->to_counter |= !to_diner; // Nor at the last chapter's, as after the ending.
#endif
    }
}

#if NOCUTS_VERSION >= 13
// --- Player 2 ---------------------------------------------------------------------------------------

// The camera drops a player who is out of its view. While a room is about to load it can be anywhere, and
// the status screen would then save that Player 2 had left. Found by Joeyfordayz and Sonic7.
static void drop_player(int player, int how) {
    if (TARGET == -1)
        MOD_GAME(void, 0x42daa0, (int, int))(player, how);
}

// --- Jedi Battle ------------------------------------------------------------------------------------

// In phases 4 and 5 the arena picks which droids play, all in one step, from random numbers that the whole game
// shares. Seeding the pick itself, as Joeyfordayz and Sonic7's NoCut does, gives the same droids however the
// room was entered. The first is coolestto's seed, the second what the game has in phase 5 after it.
static int arena_random(void *numbers) {
    int phase = MOD_VALUE(int16_t, 0x798d54);
    if (!state->picked && (phase == 4 || phase == 5))
        MOD_VALUE(uint32_t, 0x77a0ec) = phase == 4 ? 0x0bd22dc6 : 0x4a71d3aa;
    state->picked = 1;
    return MOD_GAME(int, 0x4c3ad0, (void *))(numbers);
}
#endif

// --- Each step --------------------------------------------------------------------------------------

static void step(const ModStep *now) {
    // Rooms that only lead to a status screen, and the screens themselves.
    static const uint8_t endings[] = {0x06, 0x0d, 0x16, 0x20, 0x2b, 0x3c, 0x3d, 0x4b, 0x4e, 0x60, 0x61};
    const unsigned to_title = MOD_PAUSE | MOD_JUMP | MOD_ATTACK | MOD_SPECIAL;

    MOD_VALUE(int, 0x79a050) = 0; // The wipe after leaving a chapter for the Diner.

    if (!FREE_PLAY && among(NEXT, endings, sizeof(endings)))
        TARGET = NEXT;
    if ((now->pads[0].buttons & to_title) == to_title)
        TARGET = TITLE;

    // A vehicle chapter that skip_to_next_chapter() didn't go past ends at once. These have no Free Play.
    if (AREA == DOGFIGHT_A)
        TARGET = DOGFIGHT_STATUS;
    if (TARGET == PODRACE_STATUS)
        complete_vehicle(PODRACE);
    else if (TARGET == GUNSHIP_STATUS)
        complete_vehicle(GUNSHIP);
    else if (TARGET == DOGFIGHT_STATUS)
        complete_vehicle(DOGFIGHT);

#if NOCUTS_VERSION >= 21
    // The game doesn't let Jump skip through the first status screen of a new game, Negotiations'. With no studs
    // to count it can. Up to 1.3 it always could.
    if (MOD_VALUE(uint8_t, 0x79b075) || MOD_VALUE(float, 0x79b0c4) == 0)
        MOD_VALUE(uint8_t, 0x79b0d8) = 0;
#endif

    // The game's own "Loading" text, in the rooms that load the next one as you walk.
    MOD_VALUE(int, 0x799624) = AREA == 0x04 || AREA == 0x0a || AREA == 0x2f || AREA == 0x5c || AREA == 0x6c ||
                               (AREA == 0x59 && NEXT != 0x5c) || (PREVIOUS == 0x59 && NEXT != 0x58);

#if NOCUTS_VERSION >= 13
    state->picked = 0;
    if (AREA == DINER)
        count_true_jedi();
#else
    if (AREA == JEDI_B && !state->seeded) {
        MOD_VALUE(uint32_t, 0x77a0ec) = 0x0bd22dc6; // The game's random numbers.
        state->seeded = 1;
    }
    // Restarting skips the opening scene, and leaves Dooku without the phases of his fight. It has to
    // come one step after the game has set NEXT: any earlier, and the scene plays after the restart.
    if (AREA == DOOKU_C && state->dooku_restart == 2) {
        state->dooku_restart = 0;
        PAUSED = 1;
        NEXT = DOOKU_STATUS;
        DOOR = 0;
    } else if (AREA == DOOKU_C && state->dooku_restart && NEXT == DOOKU_OUTRO) {
        state->dooku_restart = 2;
    }
    if (AREA == DOOKU_OUTRO)
        TARGET = DOOKU_STATUS;
    if (AREA == DINER) {
        count_true_jedi();
        state->seeded = 0;
    }
#endif
}

static const ModChange changes[] = {
    MOD_CALL(0x41d35c, 0x4accc0, cutscene_finished),
    MOD_CALL(0x458c8b, 0x450bc0, before_switch),
#if NOCUTS_VERSION >= 13
    MOD_CALL(0x431724, 0x42daa0, drop_player),
    MOD_CALL(0x44c048, 0x4c3ad0, arena_random),
#endif
    MOD_WRAP(0x492ba0, status_exit, &status_exit_original, 0x0f, 0xbf, 0x05, 0x7e, 0xb0, 0x79, 0x00),
    // Status screens that still show go by as if Jump was held: a jump over the checks for it.
#if NOCUTS_VERSION >= 21
    MOD_BYTES(0x492e0a, (0x74, 0x08), (0x74, 0x34)), // Only if step() cleared the flag that turns it off.
#else
    MOD_BYTES(0x492e0a, (0x74, 0x08), (0xeb, 0x34)),
#endif
    // The save menu after one opens at once: a wait of 0 seconds, not 1.
    MOD_BYTES(0x493c37, (0xc7, 0x05, 0xb8, 0xb0, 0x79, 0x00, 0x00, 0x00, 0x80, 0x3f),
              (0xc7, 0x05, 0xb8, 0xb0, 0x79, 0x00, 0x00, 0x00, 0x00, 0x00)),
};

const Mod mod = {.made_for = MOD_INTERFACE, MOD_CHANGES(changes), MOD_MEMORY(state), .step = step};
