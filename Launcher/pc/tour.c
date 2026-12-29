#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "pad-word.h"
#include "tour.h"

// As in pair.py. The opening text comes before the first room, and the last is the diner.
enum { FIRST_ROOM = 3250, LAST_ROOM = 123, OBJECT_SIZE = 0x1080 };
static int mode, rooms[128], room_count, room_frames = 1500, room_end;
static BOOL roam;

BOOL tour_init(void) {
    const char *text = getenv("PODRACE_PC_TOUR");
    mode = text ? atoi(text) : 0;
    if (mode == 3) {
        // The rooms to play one after another, as numbers in the game's own list of them.
        const char *list = getenv("PODRACE_PC_ROOMS");
        for (char *end; list && *list && room_count < 128; list = *end ? end + 1 : end) {
            rooms[room_count] = strtol(list, &end, 10);
            if (end == list || rooms[room_count] < 0 || rooms[room_count] > LAST_ROOM)
                break;
            room_count++;
        }
        const char *frames = getenv("PODRACE_PC_ROOM_FRAMES");
        if (frames && atoi(frames) > 0)
            room_frames = atoi(frames);
        const char *end = getenv("PODRACE_PC_ROOM_END");
        room_end = end ? atoi(end) : 0;
        roam = getenv("PODRACE_PC_ROAM") != NULL;
    }
    return mode >= 1 && mode <= 3;
}

static void open_door(int room) {
    *(int *)0x772438 = room;
    *(float *)0x7732d0 = 1;
}

// The rest finds its way by the game's own state, so both games and every replay do the same.
#define PLAYERS ((BYTE **)0x78b2b4)
#define ROOM (*(BYTE **)0x7731fc)

// In a room, with nothing on the way that the game wouldn't expect a move in.
static BOOL in_play(void) {
    return ROOM && PLAYERS[0] && PLAYERS[1] && !*(DWORD *)0x32a02e8 && !*(DWORD *)0x77b248 &&
           !*(DWORD *)0x78b348 && !*(DWORD *)0x2f53ccc && *(int *)0x772438 == -1 && *(float *)0x7732d0 < 0;
}

static void put(BYTE *who, const float *at, float beside) {
    // Every place Action_SnapToPosition (43b190) writes it to.
    static const unsigned places[] = {0x68, 0xa4, 0x8c, 0x98, 0x1d8, 0x1c0};
    const float to[3] = {at[0] + beside, at[1] + 0.1f, at[2]};
    for (unsigned i = 0; i < sizeof(places) / sizeof(*places); ++i)
        memcpy(who + places[i], to, sizeof(to));
    memset(who + 0x74, 0, 12);                       // its speed
    ((void (*)(BYTE *))0x4134c0)(who);               // InitPlayerShadow
    ((void (*)(BYTE *, int))0x413640)(who, 0);       // SetPlayerOnSurface
}

// One of the players' own party. The game crashes when a player changes to one who was killed.
static BOOL friendly(const BYTE *who) {
    unsigned kind = *(const unsigned *)(who + 0xf10);
    return who[0x204] & 0x80 || (kind && !(kind & 8) && !(who[0x204] & 2));
}

// Someone alive for the players to fight, another one at each turn.
static BYTE *opponent(unsigned turn) {
    BYTE *objects = *(BYTE **)0x792bcc, *found[256];
    unsigned count = 0;
    for (int i = 0; objects && i < *(int *)0x329be00 && count < 256; ++i) {
        BYTE *who = objects + i * OBJECT_SIZE;
        if (who[0x204] & 1 && !who[0x286] && !friendly(who))
            found[count++] = who;
    }
    return count ? found[turn % count] : NULL;
}

// Takes both players to every opponent in the room in turn, bosses too, and hits them there.
static void roam_step(unsigned since) {
    BYTE *who = opponent(since / 120);
    if (!who)
        return;
    if (since % 120 == 0) {
        put(PLAYERS[0], (const float *)(who + 0x68), 0.4f);
        put(PLAYERS[1], (const float *)(who + 0x68), -0.4f);
    } else if (since % 120 >= 60 && since % 20 == 0) {
        ((void (*)(BYTE *, BYTE *, int))0x42fff0)(PLAYERS[since / 20 % 2], who, 1); // ObjHitObj
    }
}

// Leaves by a door, onwards if there is one that way, or ends the chapter if there is none.
static void end_room(void) {
    int here = *(int *)(ROOM + 0x198), count = *(int *)(ROOM + 0x244);
    BYTE *doors = *(BYTE **)(ROOM + 0x240), *way = NULL;
    for (int i = 0; doors && i < count; ++i) {
        BYTE *door = doors + i * 0x94;
        int to = *(short *)(door + 0x80);
        if (to >= 0 && to != here && (!way || (to > here && *(short *)(way + 0x80) < here)))
            way = door;
    }
    if (way)
        ((void (*)(BYTE *, int))0x4510b0)(way, 1); // What CheckDoors calls for someone who walked through.
    else
        ((void (*)(void))0x445450)();
}

void tour_step(unsigned frame) {
    if (mode == 3 && room_count && frame > FIRST_ROOM && (roam || room_end) && in_play()) {
        unsigned since = (frame - FIRST_ROOM) % room_frames;
        if (roam)
            roam_step(since);
        if (room_end && since == (unsigned)room_end)
            end_room();
    }
    if (mode != 1 || frame != 1450)
        return;
    // Turn on autosaves and ask for one.
    *(int *)0x77be74 = 0;
    *(int *)0x2f53ba0 = 1;
    ((int (*)(void))0x4fe2d0)();
}

void tour_door(unsigned frame, int late) {
    // Ask the same outer loop as a story door to load the room, with no save-file edits, intro
    // movie or unlock requirement.
    if (mode == 3) {
        unsigned since = frame - FIRST_ROOM, next = since / room_frames;
        if (frame == 1650 && room_count)
            open_door(rooms[0]);
        else if (frame > FIRST_ROOM && since % room_frames == 0 && next < (unsigned)room_count)
            open_door(rooms[next]);
    }
    if (mode != 1 && mode != 2)
        return;
    unsigned chapter1 = (mode == 2 ? 4800 : 1650) + late, chapter2 = mode == 2 ? 12900 : 3750;
    if (frame != chapter1 && frame != chapter2)
        return;
    open_door(frame == chapter1 ? 2 : 8);
}

BOOL tour_script(unsigned frame, PadWord *mask) {
    static FILE *file;
    static unsigned next, value, current;
    if (frame == 1 && getenv("PODRACE_PC_SCRIPT")) {
        file = fopen(getenv("PODRACE_PC_SCRIPT"), "r");
        if (!file)
            return FALSE;
    }
    if (!file)
        return TRUE;
    while (next <= frame) {
        current = value;
        int fields = fscanf(file, "%u %x", &next, &value);
        if (fields == EOF) {
            next = UINT32_MAX;
            break;
        }
        if (fields != 2 || !pad_valid(value))
            return FALSE;
    }
    *mask = current;
    return TRUE;
}
