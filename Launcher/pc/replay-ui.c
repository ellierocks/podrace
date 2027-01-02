// SPDX-License-Identifier: GPL-2.0-or-later
// The controls of a replay and what they answer to: mouse, keyboard and controller. The GameCube player
// (LinkReplay.cpp) has the same ones, which look, show and hide by the same rules. Change both together.
#include "replay-ui.h"
#include "pacing.h"
#include "present.h"
#include "replay-art.h"
#include "replay.h"

#include <math.h>
#include <stdio.h>
#include <string.h>
#include <windowsx.h>
#include <xinput.h>

enum {
    STEP_SKIP_FRAMES = 60 * 5,  // 5 s (Left/Right)
    BIG_SKIP_FRAMES = 60 * 10,  // 10 s (J/L)
    AUTO_HIDE_MS = 2500,
    DRAG_REST_MS = 80,
    MAX_VERTS = 32768,
    MAX_CHAPTERS = 256,
};

// The game's own colours: its menus' and its captions'.
enum {
    WHITE = 0xffffff,
    GREY = 0xafb1ae,
    BLUE = 0x007fff,
    CYAN = 0x00ffff,
    GOLD = 0xfcb400,
    RED = 0xff3c28,
    GREEN = 0x66dd72,
    LILAC = 0xb794f4,
    TRACK = 0x3c4446, // Dexter's Diner's steel.
    READY = 0x687476,
};

typedef struct {
    float x, y, z, rhw;
    D3DCOLOR color;
    float u, v;
} UiVert;

typedef struct {
    float x0, y0, x1, y1;
} NRect;

static BOOL nrect_hit(NRect r, float x, float y) {
    return r.x1 > r.x0 && r.y1 > r.y0 && x >= r.x0 && x <= r.x1 && y >= r.y0 && y <= r.y1;
}

enum {
    PREVIOUS, BACK, STEP_BACK, PLAY, STEP, FORWARD, NEXT, // About the middle.
    SLOWER, SPEED, FASTER, HIDE, CLOSE,                   // At the right.
    BUTTONS,
};

// What the run was in for a while, with a portrait to go there by if there is room for one.
typedef struct {
    uint32_t from, to;
    const char *name;
    int level;
    NRect face;
} Chapter;

typedef struct {
    BOOL valid;
    NRect bar;
    NRect track_hit;
    float track_x0, track_x1;
    NRect buttons[BUTTONS];
} UiLayout;

static HWND ui_hwnd;
static WNDPROC orig_wndproc;
static IDirect3DStateBlock9 *saved_state;
static UiVert verts[MAX_VERTS];
static UINT vert_count;

static volatile LONG ui_dirty;
static double last_activity_ms;
static double last_draw_ms = -1.0;
static float bar_alpha = 1.0f;
static BOOL put_away; // Until someone brings them back.

static float ptr_x = -1.0f, ptr_y = -1.0f;
static BOOL ptr_inside;
static BOOL dragging;
static uint32_t drag_frame;
static double last_drag_ms;
static BOOL drag_rested;
static UiLayout cur_layout;
static Chapter chapters[MAX_CHAPTERS];
static unsigned chapter_count;
static WORD prev_xinput_buttons;
static double next_pad_poll_ms;

static float clamp(float value, float low, float high) { return value < low ? low : value > high ? high : value; }

// A part of the art, or with ART_WHITE a plain box.
static void push_piece(const ArtPiece *piece, float x0, float y0, float x1, float y1, unsigned rgb, float alpha,
                       BOOL mirrored) {
    if (!piece || vert_count + 6 > MAX_VERTS || x1 <= x0 || y1 <= y0)
        return;
    alpha = clamp(alpha * bar_alpha, 0, 1);
    D3DCOLOR c = D3DCOLOR_ARGB((int)(255 * alpha + 0.5f), (int)((rgb >> 16) * alpha + 0.5f),
                               (int)((rgb >> 8 & 255) * alpha + 0.5f), (int)((rgb & 255) * alpha + 0.5f));
    float u0 = mirrored ? piece->u1 : piece->u0, u1 = mirrored ? piece->u0 : piece->u1;
    UiVert a = {x0, y0, 0, 1, c, u0, piece->v0}, b = {x1, y0, 0, 1, c, u1, piece->v0};
    UiVert d = {x1, y1, 0, 1, c, u1, piece->v1}, e = {x0, y1, 0, 1, c, u0, piece->v1};
    UiVert both[] = {a, b, d, a, d, e};
    memcpy(verts + vert_count, both, sizeof(both));
    vert_count += 6;
}

static void push_rect(float x0, float y0, float x1, float y1, unsigned rgb, float alpha) {
    push_piece(replay_art_piece(ART_WHITE), x0, y0, x1, y1, rgb, alpha, FALSE);
}

static void push_middle(const ArtPiece *piece, float x, float y, float size, unsigned rgb, BOOL mirrored) {
    push_piece(piece, x - size / 2, y - size / 2, x + size / 2, y + size / 2, rgb, 1, mirrored);
}

static float text_width(const char *s, float size) {
    float width = 0;
    for (; *s; ++s) {
        const ArtPiece *letter = replay_art_letter(*s);
        width += letter ? letter->width + 1 : 12;
    }
    return width * size / ART_LINE;
}

// `size` is the height of a line, whose letters are about `y`. Gives where the text ends.
static float push_text(float x, float y, float size, unsigned rgb, const char *s) {
    float scale = size / ART_LINE;
    y -= 21 * scale;
    for (; *s; ++s) {
        const ArtPiece *letter = replay_art_letter(*s);
        if (letter)
            push_piece(letter, x, y, x + letter->width * scale, y + size, rgb, 1, FALSE);
        x += (letter ? letter->width + 1 : 12) * scale;
    }
    return x;
}

static float fitting(const char *s, float size, float room) {
    return size * clamp(room / fmaxf(1, text_width(s, size)), 0, 1);
}

static void fmt_time(uint32_t ms, char *out, size_t cap) {
    uint32_t secs = ms / 1000;
    uint32_t h = secs / 3600, m = (secs / 60) % 60, s = secs % 60;
    if (h)
        snprintf(out, cap, "%u:%02u:%02u", h, m, s);
    else
        snprintf(out, cap, "%u:%02u", m, s);
}

static void fmt_split_time(uint32_t ms, char *out, size_t cap) {
    uint32_t cs = ms / 10 % 100;
    uint32_t secs = ms / 1000;
    uint32_t h = secs / 3600, m = (secs / 60) % 60, s = secs % 60;
    if (h)
        snprintf(out, cap, "%u:%02u:%02u.%02u", h, m, s, cs);
    else
        snprintf(out, cap, "%u:%02u.%02u", m, s, cs);
}

static uint32_t frame_for_x(float x, const ReplayUiState *st) {
    if (st->last <= st->first || cur_layout.track_x1 <= cur_layout.track_x0)
        return st->first;
    float frac = clamp((x - cur_layout.track_x0) / (cur_layout.track_x1 - cur_layout.track_x0), 0, 1);
    return min(st->first + (uint32_t)(frac * (float)(st->last - st->first) + 0.5f), st->last);
}

// How long after the start of what is shown.
static uint32_t since_start(const ReplayUiState *st, uint32_t ms) {
    uint32_t start = replay_time(st->first);
    return ms > start ? ms - start : 0;
}

void replay_ui_touch(void) {
    last_activity_ms = pacing_now_ms();
    InterlockedExchange(&ui_dirty, 1);
}

BOOL replay_ui_take_dirty(void) { return InterlockedExchange(&ui_dirty, 0) != 0; }

void replay_ui_lost(void) {
    if (saved_state) {
        saved_state->lpVtbl->Release(saved_state);
        saved_state = NULL;
    }
    replay_art_lost();
}

BOOL replay_ui_dragging(void) { return dragging; }

static void find_chapters(const ReplayUiState *st) {
    chapter_count = 0;
    Chapter *last = NULL;
    BOOL restarted = FALSE;
    for (uint32_t i = 0; i < st->marker_count && chapter_count < MAX_CHAPTERS; ++i) {
        const ReplayMarker *m = &st->markers[i];
        restarted |= m->kind == REPLAY_MARKER_RESTART;
        const char *name = m->kind == REPLAY_MARKER_LEVEL ? replay_level_name(m->value) : NULL;
        if (!name || !m->frame || m->frame > st->last || (last && !restarted && !strcmp(last->name, name)))
            continue;
        // What is shown can start in the middle of one.
        uint32_t from = max(m->frame, st->first);
        if (last && last->from == from)
            --chapter_count;
        else if (last)
            last->to = from;
        last = &chapters[chapter_count++];
        *last = (Chapter){.from = from, .to = st->last + 1, .name = name, .level = m->value};
        restarted = FALSE;
    }
}

static const Chapter *chapter_at(uint32_t frame) {
    for (unsigned i = 0; i < chapter_count; ++i)
        if (frame >= chapters[i].from && frame < chapters[i].to)
            return &chapters[i];
    return NULL;
}

static const Chapter *face_under(float x, float y) {
    for (unsigned i = 0; i < chapter_count; ++i)
        if (nrect_hit(chapters[i].face, x, y))
            return &chapters[i];
    return NULL;
}

static int button_under(float x, float y) {
    for (int i = 0; i < BUTTONS; ++i)
        if (nrect_hit(cur_layout.buttons[i], x, y))
            return i;
    return -1;
}

// What something under the pointer is, above the controls. The portrait and the lower line are optional.
static void draw_label(float x, float bottom, float left, float right, const ArtPiece *face, const char *name,
                       unsigned colour, const char *first, const char *second) {
    float inset = face ? 72.0f : 12.0f;
    float width = fmaxf(name ? text_width(name, 28) : 0, text_width(first, 24) + 14 + text_width(second, 20));
    float scale = clamp((right - left) / (width + inset + 14), 0, 1);
    float height = (name ? 68.0f : 38.0f) * scale;
    width = (width + inset + 14) * scale;
    x = clamp(x - width / 2, left, right - width);
    float y = bottom - 8 - height;
    push_rect(x, y, x + width, y + height, 0, 0.8f);
    push_middle(face, x + 38 * scale, y + height / 2, 58 * scale, WHITE, FALSE);
    if (name)
        push_text(x + inset * scale, y + 21 * scale, 28 * scale, colour, name);
    float line = y + (name ? 49 : 19) * scale;
    float end = push_text(x + inset * scale, line, 24 * scale, WHITE, first);
    push_text(end + 14 * scale, line, 20 * scale, GREY, second);
}

static void draw_track(const ReplayUiState *st, float x0, float x1, float y, uint32_t shown, const Chapter *pointed) {
    const float span = (float)max(st->last - st->first, 1), width = x1 - x0;
#define AT(FRAME) (x0 + width * clamp(((float)(FRAME) - (float)st->first) / span, 0, 1))
    // On the way to a place it fills up towards the stud, which is there already.
    float now = AT(dragging ? shown : min(st->frame, shown));
    for (unsigned i = 0; i <= chapter_count; ++i) {
        // Before the first there can be a little that has no name.
        const Chapter *c = i ? &chapters[i - 1] : NULL;
        float from = c ? AT(c->from) : x0, to = c ? AT(c->to) : chapter_count ? AT(chapters[0].from) : x1;
        if (to - from > 6 && i < chapter_count)
            to -= 3;
        float half = c && c == pointed ? 8.0f : 5.5f;
        push_rect(from, y - half, to, y + half, TRACK, 1);
        for (unsigned r = 0; r < st->ready_count; ++r)
            push_rect(fmaxf(from, AT(st->ready[r][0])), y - half, fminf(to, AT(st->ready[r][1])), y + half, READY, 1);
        push_rect(from, y - half, fminf(to, now), y + half, c && c == pointed ? CYAN : BLUE, 1);
    }
    // Half of the room is for the rest, however much happened.
    for (uint32_t i = 0; i < st->room_count && vert_count < MAX_VERTS / 2; ++i) {
        const ReplayRoom *r = &st->rooms[i];
        if (r->start_frame < st->first || r->start_frame > st->last)
            continue;
        float x = AT(r->start_frame);
        if (r->kind == ROOM_KIND_NEW_GAME)
            push_rect(x - 1, y - 10, x + 1, y + 10, GREEN, 1);
        else if (r->kind == ROOM_KIND_RUN_END)
            push_rect(x - 1.5f, y - 10, x + 1.5f, y + 10, GOLD, 1);
        else if (r->kind == ROOM_KIND_SPLIT || r->kind == ROOM_KIND_CHAPTER_END)
            push_rect(x - 0.75f, y - 5.5f, x + 0.75f, y + 5.5f, 0, 0.7f);
    }
    for (uint32_t i = 0; i < st->marker_count && vert_count < MAX_VERTS / 2; ++i) {
        const ReplayMarker *m = &st->markers[i];
        if (m->frame < st->first || m->frame > st->last)
            continue;
        float x = AT(m->frame);
        if (m->kind == REPLAY_MARKER_LOAD)
            push_rect(x - 1, y + 7, x + 1, y + 12, GOLD, 0.8f);
        else if (m->kind == REPLAY_MARKER_PAUSE)
            push_rect(x - 1, y + 7, x + 1, y + 12, LILAC, 0.8f);
        else if (m->kind == REPLAY_MARKER_RESTART)
            push_rect(x - 1.5f, y - 10, x + 1.5f, y + 10, WHITE, 1);
        else if (m->kind == REPLAY_MARKER_DESYNC)
            push_rect(x - 1.5f, y - 10, x + 1.5f, y + 10, RED, 1);
    }
#undef AT
}

static void describe_place(const ReplayUiState *st, uint32_t frame, float x, float bottom, float left, float right) {
    const Chapter *chapter = chapter_at(frame);
    char time[32], more[128] = "", duration[32];
    fmt_time(since_start(st, replay_time(frame)), time, sizeof(time));
    const ReplayRoom *room = NULL;
    for (uint32_t i = 0; i < st->room_count; ++i) {
        const ReplayRoom *r = &st->rooms[i];
        if ((r->kind == ROOM_KIND_SPLIT || r->kind == ROOM_KIND_CHAPTER_END) && r->start_frame <= frame &&
            (r->end_frame == 0 || frame <= r->end_frame))
            room = r;
    }
    if (room && room->name[0]) {
        // "Theed · Hangar": the chapter's name is above it already.
        const char *dot = strstr(room->name, "\xc2\xb7");
        const char *name = !dot ? room->name : dot[2] == ' ' ? dot + 3 : dot + 2;
        if (room->end_frame > room->start_frame) {
            fmt_split_time(replay_time(room->end_frame) - replay_time(room->start_frame), duration, sizeof(duration));
            snprintf(more, sizeof(more), "%s %s", name, duration);
        } else {
            snprintf(more, sizeof(more), "%s", name);
        }
    }
    uint32_t near_frames = max((st->last - st->first) / 80, 30);
    for (uint32_t i = 0; i < st->marker_count; ++i) {
        const ReplayMarker *m = &st->markers[i];
        if (m->kind == REPLAY_MARKER_LEVEL || m->frame < st->first || m->frame > st->last ||
            max(m->frame, frame) - min(m->frame, frame) > near_frames)
            continue;
        size_t used = strlen(more);
        snprintf(more + used, sizeof(more) - used, "%s%s", used ? "  " : "",
                 m->kind == REPLAY_MARKER_RESTART  ? "Restart"
                 : m->kind == REPLAY_MARKER_DESYNC ? "Desync"
                 : m->kind == REPLAY_MARKER_LOAD   ? "Load"
                                                   : "Paused");
        break;
    }
    draw_label(x, bottom, left, right, chapter ? replay_art_face(chapter->level) : NULL, chapter ? chapter->name : NULL,
               GOLD, time, more);
}

static void draw_controls(IDirect3DDevice9 *device, IDirect3DTexture9 *art, UINT width, UINT height);

// A live run has no controls, only a word in the corner about why nothing moves, or as the pointer does.
static void draw_live(IDirect3DDevice9 *device, const char *text, UINT width, UINT height) {
    static double noticed;
    const double now = pacing_now_ms();
    if (strcmp(text, "Live"))
        noticed = now;
    const BOOL shown = !put_away && now - fmax(last_activity_ms, noticed) < AUTO_HIDE_MS;
    if (!shown && ptr_inside)
        SetCursor(NULL);
    IDirect3DTexture9 *art = shown ? replay_art(device) : NULL;
    if (!art)
        return;
    const float unit = fminf(height / 900.0f, width / 960.0f), size = 28 * unit;
    bar_alpha = 1;
    vert_count = 0;
    push_rect(20 * unit, height - 62 * unit, 44 * unit + text_width(text, size), height - 20 * unit, 0, 0.6f);
    push_text(32 * unit, height - 41 * unit, size, strcmp(text, "Live") ? WHITE : GOLD, text);
    draw_controls(device, art, width, height);
}

void replay_ui_draw(IDirect3DDevice9 *device, IDirect3DSurface9 *source, IDirect3DSurface9 *real,
                    UINT width, UINT height) {
    if (!replay_playing() || !device || width < 160 || height < 140)
        return;
    const char *live = replay_live();
    if (live) {
        draw_live(device, live, width, height);
        return;
    }
    ReplayUiState st;
    replay_ui_snapshot(&st);
    if (!st.last)
        return;

    double now = pacing_now_ms();
    if (last_activity_ms == 0.0)
        last_activity_ms = now;
    BOOL pointed_at = ptr_inside && cur_layout.valid && nrect_hit(cur_layout.bar, ptr_x, ptr_y);
    BOOL stays = st.paused || st.seeking || dragging || pointed_at || st.frame == st.last;
    float dt = last_draw_ms < 0.0 || now < last_draw_ms ? 0.016f : (float)((now - last_draw_ms) / 1000.0);
    dt = fminf(dt, 0.1f);
    last_draw_ms = now;
    if (put_away)
        bar_alpha = 0.0f;
    else if (stays)
        bar_alpha = 1.0f;
    else if (now - last_activity_ms < AUTO_HIDE_MS)
        bar_alpha = fminf(1.0f, bar_alpha + dt / 0.12f);
    else
        bar_alpha = fmaxf(0.0f, bar_alpha - dt / 0.25f);
    if (bar_alpha <= 0.01f) {
        // The pointer goes with them. Windows only asks again once it moves.
        if (cur_layout.valid && ptr_inside)
            SetCursor(NULL);
        cur_layout.valid = FALSE;
        return;
    }

    // Wine scales the back buffer to whatever shape a tiling desktop gives the
    // window. Lay out and hit-test in client space, then map vertices back once.
    RECT client;
    if (!GetClientRect(ui_hwnd, &client) || IsRectEmpty(&client))
        client = (RECT){0, 0, (LONG)width, (LONG)height};
    const float unit = fminf(client.bottom / 900.0f, client.right / 960.0f);
    const float w = client.right / unit, h = client.bottom / unit;
    const float room = 132.0f, top = h - room * bar_alpha;

    // The clean back buffer already includes the game's letterboxing. Shrink it
    // uniformly, so that the controls never cover the run.
    if (source) {
        LONG bottom = (LONG)roundf(height * top / h);
        LONG side = ((LONG)width - MulDiv(width, bottom, height)) / 2;
        RECT dest = {side, 0, (LONG)width - side, bottom};
        if (SUCCEEDED(device->lpVtbl->StretchRect(device, source, NULL, real, &dest, D3DTEXF_LINEAR))) {
            RECT bars[] = {{0, 0, side, bottom}, {dest.right, 0, (LONG)width, bottom},
                           {0, bottom, (LONG)width, (LONG)height}};
            for (unsigned i = 0; i < ARRAYSIZE(bars); ++i)
                if (!IsRectEmpty(&bars[i]))
                    device->lpVtbl->ColorFill(device, real, &bars[i], D3DCOLOR_XRGB(0, 0, 0));
        }
    }

    const float bar = fminf(w - 52.0f, 1600.0f), left = (w - bar) / 2, right = left + bar;
    const float track_y = top + 54.0f, row = top + 98.0f;
    find_chapters(&st);
    UiLayout l = {.valid = TRUE, .bar = {0, top / h, 1, 1}, .track_x0 = left / w, .track_x1 = right / w};
    l.track_hit = (NRect){(left - 8) / w, (track_y - 14) / h, (right + 8) / w, (track_y + 14) / h};

    // The right side first: its words are as wide as they are, and the middle keeps clear of them.
    char speed[8];
    static const char *const speeds[] = {"0.25x", "0.5x", "1x", "2x", "4x", "8x"};
    snprintf(speed, sizeof(speed), "%s", speeds[max(0, min(st.speed_index, 5))]);
    const char *const words[BUTTONS] = {[BACK] = "-5s", [STEP_BACK] = "-1f", [STEP] = "+1f", [FORWARD] = "+5s",
                                        [SLOWER] = "<", [SPEED] = speed, [FASTER] = ">", [HIDE] = "Hide", [CLOSE] = "Close"};
    float middles[BUTTONS], halves[BUTTONS];
    float x = right;
    for (int i = CLOSE; i >= SLOWER; --i) {
        halves[i] = i == SPEED ? 43 : i >= HIDE ? text_width(words[i], 28) / 2 + 9 : 19;
        middles[i] = x + (i == CLOSE ? 9 : 0) - halves[i];
        x = middles[i] - halves[i] - (i == HIDE ? 12 : 0);
    }
    static const float apart[] = {-171, -114, -58, 0, 58, 114, 171};
    const float middle = fminf(w / 2, x - 200);
    for (int i = PREVIOUS; i <= NEXT; ++i) {
        middles[i] = middle + apart[i];
        halves[i] = 28;
    }
    for (int i = 0; i < BUTTONS; ++i)
        l.buttons[i] = (NRect){(middles[i] - halves[i]) / w, (row - 26) / h, (middles[i] + halves[i]) / w, (row + 26) / h};

    // Portraits where they fit, but always that of the chapter that is playing.
    const uint32_t shown = dragging && drag_frame >= 1 ? drag_frame : st.seeking ? st.target : st.frame;
    const Chapter *playing = chapter_at(shown);
    const float span = (float)max(st.last - st.first, 1), face = 40.0f;
    float playing_at = playing ? left + bar * (playing->from - st.first) / span : 0, free_from = left;
    for (unsigned i = 0; i < chapter_count; ++i) {
        Chapter *c = &chapters[i];
        float at = clamp(left + bar * (c->from - st.first) / span, left, right - face);
        if (!replay_art_face(c->level) || (c != playing && at < free_from) ||
            (playing && replay_art_face(playing->level) && c < playing && at + face > playing_at))
            continue;
        c->face = (NRect){at / w, (track_y - 50) / h, (at + face) / w, (track_y - 10) / h};
        free_from = at + face + 2;
    }
    cur_layout = l;

    const BOOL on_track = ptr_inside && nrect_hit(l.track_hit, ptr_x, ptr_y);
    const int button = ptr_inside && !dragging ? button_under(ptr_x, ptr_y) : -1;
    const Chapter *on_face = ptr_inside && !dragging && !on_track ? face_under(ptr_x, ptr_y) : NULL;
    const uint32_t pointed = dragging && drag_frame >= 1 ? drag_frame
                             : on_face                   ? on_face->from
                             : on_track                  ? frame_for_x(ptr_x, &st)
                                                         : 0;
    vert_count = 0;
    draw_track(&st, left, right, track_y, shown, pointed ? chapter_at(pointed) : NULL);
    for (unsigned i = 0; i < chapter_count; ++i) {
        const Chapter *c = &chapters[i];
        if (c->face.x1 > 0)
            push_middle(replay_art_face(c->level), (c->face.x0 + c->face.x1) / 2 * w, track_y - 30, c == on_face ? 46 : face,
                        WHITE, FALSE);
    }
    push_middle(replay_art_piece(ART_STUD), left + bar * (shown > st.first ? (shown - st.first) / span : 0), track_y,
                dragging || on_track ? 36 : 30, WHITE, FALSE);

    // The time and where that is.
    const float space = middles[PREVIOUS] - halves[PREVIOUS] - 10 - left;
    char time[32], more[48];
    fmt_time(since_start(&st, shown == st.frame ? st.ms : replay_time(shown)), time, sizeof(time));
    fmt_time(since_start(&st, replay_time(st.last)), more + 2, sizeof(more) - 2);
    memcpy(more, "/ ", 2);
    float end = push_text(left, row - 13, fitting(time, 32, space), WHITE, time) + 8;
    if (st.percent >= 0 && !dragging) {
        snprintf(more, sizeof(more), "%d%%", st.percent);
    } else if (st.paused) {
        char exact[48];
        const unsigned number = max(shown, st.first) - st.first + 1;
        snprintf(exact, sizeof(exact), "%s  Frame %u", more, number);
        if (end + text_width(exact, 21) <= left + space)
            memcpy(more, exact, sizeof(more));
        else
            snprintf(more, sizeof(more), "Frame %u", number);
    }
    push_text(end, row - 10.5f, fitting(more, 21, left + space - end), GREY, more);
    const char *where = st.frame == st.last && !st.seeking ? "End of replay" : playing ? playing->name : "";
    end = push_text(left, row + 17, fitting(where, 24, space), GOLD, where) + 12;
    if (st.seeked && end + text_width("Unverified", 19) <= left + space)
        push_text(end, row + 18, 19, GREY, "Unverified");

    BOOL off[BUTTONS] = {[SLOWER] = st.speed_index <= 0, [FASTER] = st.speed_index >= 5};
    off[PREVIOUS] = off[BACK] = off[STEP_BACK] = shown <= st.first;
    off[STEP] = off[FORWARD] = off[NEXT] = shown >= st.last;
    for (int i = 0; i < BUTTONS; ++i) {
        const BOOL lit = i == button && !off[i];
        const float grow = lit ? 1.12f : 1.0f;
        unsigned colour = off[i] ? READY : lit ? CYAN : WHITE;
        if (i == PLAY) {
            push_middle(replay_art_piece(st.paused ? ART_PLAY : ART_PAUSE), middles[i], row, 58 * grow,
                        st.paused ? CYAN : colour, FALSE);
        } else if (i == PREVIOUS || i == NEXT) {
            push_middle(replay_art_piece(ART_SKIP), middles[i], row, 48 * grow, colour, i == PREVIOUS);
        } else {
            float size = 28 * grow;
            if (i == SPEED && st.speed_index != 2 && !lit)
                colour = GOLD; // Not as it was played.
            push_text(middles[i] - text_width(words[i], size) / 2, row, size, colour, words[i]);
        }
    }

    if (pointed) {
        describe_place(&st, pointed, left + bar * (pointed - st.first) / span, top, left, right);
    } else if (button >= 0) {
        static const char *const does[BUTTONS][2] = {
            [PREVIOUS] = {"Previous room", "P"},
            [BACK] = {"Back 5 seconds", "Left"},
            [STEP_BACK] = {"Back one frame", "Comma"},
            [PLAY] = {"Pause", "Space"},
            [STEP] = {"Forward one frame", "Period"},
            [FORWARD] = {"Forward 5 seconds", "Right"},
            [NEXT] = {"Next room", "N"},
            [SLOWER] = {"Slower", "Minus"},
            [SPEED] = {"Normal speed", "0"},
            [FASTER] = {"Faster", "Plus"},
            [HIDE] = {"Hide until you press H", ""},
            [CLOSE] = {"Close the replay", "Esc"},
        };
        draw_label(middles[button], top, left, right, NULL, NULL, 0,
                   button == PLAY && st.paused ? "Play" : does[button][0], does[button][1]);
    }

    for (UINT i = 0; i < vert_count; ++i) {
        verts[i].x = verts[i].x * width / w - 0.5f;
        verts[i].y = verts[i].y * height / h - 0.5f;
    }
    IDirect3DTexture9 *art = replay_art(device);
    if (vert_count && art)
        draw_controls(device, art, width, height);
}

static void draw_controls(IDirect3DDevice9 *device, IDirect3DTexture9 *art, UINT width, UINT height) {
    if (!saved_state && FAILED(device->lpVtbl->CreateStateBlock(device, D3DSBT_ALL, &saved_state))) {
        saved_state = NULL;
        return;
    }
    saved_state->lpVtbl->Capture(saved_state);

    D3DVIEWPORT9 vp = {0, 0, width, height, 0.0f, 1.0f};
    device->lpVtbl->SetViewport(device, &vp);
    device->lpVtbl->SetVertexShader(device, NULL);
    device->lpVtbl->SetPixelShader(device, NULL);
    device->lpVtbl->SetTexture(device, 0, (IDirect3DBaseTexture9 *)art);
    device->lpVtbl->SetFVF(device, D3DFVF_XYZRHW | D3DFVF_DIFFUSE | D3DFVF_TEX1);
    static const DWORD render[][2] = {
        {D3DRS_ZENABLE, D3DZB_FALSE},          {D3DRS_LIGHTING, FALSE},
        {D3DRS_CULLMODE, D3DCULL_NONE},        {D3DRS_FILLMODE, D3DFILL_SOLID},
        {D3DRS_ALPHABLENDENABLE, TRUE},        {D3DRS_SEPARATEALPHABLENDENABLE, FALSE},
        {D3DRS_BLENDOP, D3DBLENDOP_ADD},       {D3DRS_SRCBLEND, D3DBLEND_ONE},
        {D3DRS_DESTBLEND, D3DBLEND_INVSRCALPHA}, {D3DRS_ALPHATESTENABLE, FALSE},
        {D3DRS_SPECULARENABLE, FALSE},         {D3DRS_COLORWRITEENABLE, 15},
        {D3DRS_SCISSORTESTENABLE, FALSE},      {D3DRS_FOGENABLE, FALSE},
        {D3DRS_STENCILENABLE, FALSE},          {D3DRS_SRGBWRITEENABLE, FALSE},
        {D3DRS_WRAP0, 0},
    };
    for (unsigned i = 0; i < ARRAYSIZE(render); ++i)
        device->lpVtbl->SetRenderState(device, render[i][0], render[i][1]);
    static const DWORD stage[][2] = {
        {D3DTSS_COLOROP, D3DTOP_MODULATE},   {D3DTSS_COLORARG1, D3DTA_TEXTURE}, {D3DTSS_COLORARG2, D3DTA_DIFFUSE},
        {D3DTSS_ALPHAOP, D3DTOP_MODULATE},   {D3DTSS_ALPHAARG1, D3DTA_TEXTURE}, {D3DTSS_ALPHAARG2, D3DTA_DIFFUSE},
        {D3DTSS_RESULTARG, D3DTA_CURRENT},   {D3DTSS_TEXCOORDINDEX, 0},
        {D3DTSS_TEXTURETRANSFORMFLAGS, D3DTTFF_DISABLE},
    };
    for (unsigned i = 0; i < ARRAYSIZE(stage); ++i)
        device->lpVtbl->SetTextureStageState(device, 0, stage[i][0], stage[i][1]);
    device->lpVtbl->SetTextureStageState(device, 1, D3DTSS_COLOROP, D3DTOP_DISABLE);
    device->lpVtbl->SetTextureStageState(device, 1, D3DTSS_ALPHAOP, D3DTOP_DISABLE);
    const float sharper = -0.5f;
    DWORD bias;
    memcpy(&bias, &sharper, sizeof(bias));
    const DWORD sampler[][2] = {
        {D3DSAMP_ADDRESSU, D3DTADDRESS_CLAMP}, {D3DSAMP_ADDRESSV, D3DTADDRESS_CLAMP},
        {D3DSAMP_MINFILTER, D3DTEXF_LINEAR},   {D3DSAMP_MAGFILTER, D3DTEXF_LINEAR},
        {D3DSAMP_MIPFILTER, D3DTEXF_LINEAR},   {D3DSAMP_MIPMAPLODBIAS, bias},
        {D3DSAMP_MAXMIPLEVEL, 0},              {D3DSAMP_SRGBTEXTURE, FALSE},
    };
    for (unsigned i = 0; i < ARRAYSIZE(sampler); ++i)
        device->lpVtbl->SetSamplerState(device, 0, sampler[i][0], sampler[i][1]);

    if (SUCCEEDED(device->lpVtbl->BeginScene(device))) {
        device->lpVtbl->DrawPrimitiveUP(device, D3DPT_TRIANGLELIST, vert_count / 3, verts, sizeof(UiVert));
        device->lpVtbl->EndScene(device);
    }

    saved_state->lpVtbl->Apply(saved_state);
}

BOOL replay_ui_hidden(void) { return put_away; }

void replay_ui_hide(BOOL hidden) {
    if (put_away != hidden)
        tell_launcher("controls", hidden ? "hidden" : "shown");
    put_away = hidden;
    if (ptr_inside)
        SetCursor(hidden ? NULL : LoadCursorA(NULL, IDC_ARROW));
    replay_ui_touch();
}

// --- Window input subclass (mouse drag + unified keyboard shortcuts) -----------------------------

static BOOL handle_key(WPARAM vk, BOOL repeat) {
    switch (vk) {
    case VK_SPACE:
    case 'K':
        if (!repeat) replay_toggle_pause();
        return TRUE;
    case VK_LEFT:
        replay_request_relative(-STEP_SKIP_FRAMES);
        return TRUE;
    case VK_RIGHT:
        replay_request_relative(STEP_SKIP_FRAMES);
        return TRUE;
    case 'J':
        replay_request_relative(-BIG_SKIP_FRAMES);
        return TRUE;
    case 'L':
        replay_request_relative(BIG_SKIP_FRAMES);
        return TRUE;
    case VK_OEM_COMMA:
        replay_step_frame(-1);
        return TRUE;
    case VK_OEM_PERIOD:
        replay_step_frame(1);
        return TRUE;
    case VK_OEM_MINUS:
    case VK_OEM_4: // '['
        if (!repeat) replay_adjust_speed(-1);
        return TRUE;
    case VK_OEM_PLUS:
    case VK_OEM_6: // ']'
        if (!repeat) replay_adjust_speed(1);
        return TRUE;
    case '0':
        if (!repeat) replay_reset_speed();
        return TRUE;
    case 'P':
    case VK_PRIOR:
        if (!repeat) replay_jump_level(-1);
        return TRUE;
    case 'N':
    case VK_NEXT:
        if (!repeat) replay_jump_level(1);
        return TRUE;
    case VK_END:
        if (!repeat) replay_request_seek(UINT32_MAX);
        return TRUE;
    case VK_HOME:
        if (!repeat) replay_request_seek(1);
        return TRUE;
    case 'H':
        if (!repeat) replay_ui_hide(!put_away);
        return TRUE;
    case 'Q':
    case VK_ESCAPE:
        if (!repeat) replay_stop_now();
        return TRUE;
    default:
        return FALSE;
    }
}

static void press(int button) {
    switch (button) {
    case PREVIOUS: replay_jump_level(-1); break;
    case BACK: replay_request_relative(-STEP_SKIP_FRAMES); break;
    case STEP_BACK: replay_step_frame(-1); break;
    case PLAY: replay_toggle_pause(); break;
    case STEP: replay_step_frame(1); break;
    case FORWARD: replay_request_relative(STEP_SKIP_FRAMES); break;
    case NEXT: replay_jump_level(1); break;
    case SLOWER: replay_adjust_speed(-1); break;
    case SPEED: replay_reset_speed(); break;
    case FASTER: replay_adjust_speed(1); break;
    case HIDE: replay_ui_hide(TRUE); break;
    case CLOSE: replay_stop_now(); break;
    }
}

static LRESULT CALLBACK replay_wndproc(HWND hwnd, UINT msg, WPARAM wParam, LPARAM lParam) {
    if (replay_playing()) {
        RECT client;
        if (msg == WM_CLOSE) {
            replay_stop_now();
            return 0;
        }
        if (msg == WM_CAPTURECHANGED && dragging) {
            dragging = FALSE;
            drag_frame = 0;
            replay_ui_touch();
        }
        if (msg == WM_MOUSELEAVE) {
            ptr_inside = FALSE;
            replay_ui_touch();
        }
        if (msg == WM_MOUSEMOVE && GetClientRect(hwnd, &client) && client.right > 0 && client.bottom > 0) {
            float nx = (float)GET_X_LPARAM(lParam) / (float)client.right;
            float ny = (float)GET_Y_LPARAM(lParam) / (float)client.bottom;
            if (!ptr_inside) {
                TRACKMOUSEEVENT track = {sizeof(track), TME_LEAVE, hwnd, 0};
                TrackMouseEvent(&track);
            }
            BOOL moved = !ptr_inside || fabsf(nx - ptr_x) > 0.0015f || fabsf(ny - ptr_y) > 0.0015f;
            ptr_x = nx;
            ptr_y = ny;
            ptr_inside = (nx >= 0.0f && nx <= 1.0f && ny >= 0.0f && ny <= 1.0f);
            if (dragging && cur_layout.valid) {
                ReplayUiState st;
                replay_ui_snapshot(&st);
                uint32_t to = frame_for_x(nx, &st);
                if (to != drag_frame) {
                    drag_frame = to;
                    last_drag_ms = pacing_now_ms();
                    drag_rested = FALSE;
                    replay_request_drag(drag_frame);
                }
                replay_ui_touch();
                return 0;
            }
            if (moved)
                replay_ui_touch();
        } else if (msg == WM_LBUTTONDOWN && GetClientRect(hwnd, &client) && client.right > 0 && client.bottom > 0) {
            float nx = (float)GET_X_LPARAM(lParam) / (float)client.right;
            float ny = (float)GET_Y_LPARAM(lParam) / (float)client.bottom;
            ptr_x = nx;
            ptr_y = ny;
            ptr_inside = TRUE;
            if (cur_layout.valid && nrect_hit(cur_layout.bar, nx, ny)) {
                replay_ui_touch();
                const Chapter *chapter = face_under(nx, ny);
                if (nrect_hit(cur_layout.track_hit, nx, ny)) {
                    ReplayUiState st;
                    replay_ui_snapshot(&st);
                    dragging = TRUE;
                    drag_frame = frame_for_x(nx, &st);
                    drag_rested = TRUE;
                    SetCapture(hwnd);
                    replay_request_seek(drag_frame);
                } else if (chapter) {
                    replay_request_seek(chapter->from);
                } else {
                    press(button_under(nx, ny));
                }
                return 0;
            }
        } else if (msg == WM_LBUTTONUP && dragging) {
            dragging = FALSE;
            if (GetCapture() == hwnd)
                ReleaseCapture();
            if (GetClientRect(hwnd, &client) && client.right > 0 && client.bottom > 0) {
                float nx = (float)GET_X_LPARAM(lParam) / (float)client.right;
                ReplayUiState st;
                replay_ui_snapshot(&st);
                drag_frame = frame_for_x(nx, &st);
            }
            replay_ui_touch();
            if (drag_frame >= 1)
                replay_request_seek(drag_frame);
            drag_frame = 0;
            return 0;
        } else if (msg == WM_SETCURSOR && LOWORD(lParam) == HTCLIENT) {
            // It moves, so the controls are about to show, unless they are put away.
            SetCursor(put_away ? NULL : LoadCursorA(NULL, IDC_ARROW));
            return TRUE;
        } else if (msg == WM_KEYDOWN) {
            BOOL repeat = (lParam & (1 << 30)) != 0;
            if (handle_key(wParam, repeat))
                return 0;
        }
    }
    return CallWindowProcW(orig_wndproc, hwnd, msg, wParam, lParam);
}

void replay_ui_attach(HWND hwnd) {
    if (!hwnd || !replay_playing() || hwnd == ui_hwnd)
        return;
    if (!replay_preparing())
        replay_art_load();
    WNDPROC prev = (WNDPROC)SetWindowLongPtrW(hwnd, GWLP_WNDPROC, (LONG_PTR)replay_wndproc);
    if (prev && prev != replay_wndproc) {
        orig_wndproc = prev;
        ui_hwnd = hwnd;
        replay_ui_touch();
    }
}

// Holding the pointer still is enough to see exactly that frame.
void replay_ui_poll_drag(void) {
    if (dragging && !drag_rested && pacing_now_ms() - last_drag_ms >= DRAG_REST_MS) {
        drag_rested = TRUE;
        replay_request_seek(drag_frame);
    }
}

void replay_ui_poll_pad(void) {
    // A check or a video plays where nobody sees it, and the player may be using the pad for a game.
    if (!replay_playing() || replay_unseen())
        return;
    double now = pacing_now_ms();
    if (now < next_pad_poll_ms)
        return;
    next_pad_poll_ms = now + 16.0;
    XINPUT_STATE st;
    if (XInputGetState(0, &st) != ERROR_SUCCESS)
        return;
    WORD buttons = st.Gamepad.wButtons;
    WORD pressed = buttons & (WORD)~prev_xinput_buttons;
    prev_xinput_buttons = buttons;
    if (!pressed)
        return;
    if (pressed & (XINPUT_GAMEPAD_A | XINPUT_GAMEPAD_START))
        replay_toggle_pause();
    else if (pressed & XINPUT_GAMEPAD_DPAD_LEFT)
        replay_request_relative(-STEP_SKIP_FRAMES);
    else if (pressed & XINPUT_GAMEPAD_DPAD_RIGHT)
        replay_request_relative(STEP_SKIP_FRAMES);
    else if (pressed & XINPUT_GAMEPAD_LEFT_SHOULDER)
        replay_jump_level(-1);
    else if (pressed & XINPUT_GAMEPAD_RIGHT_SHOULDER)
        replay_jump_level(1);
    else if (pressed & XINPUT_GAMEPAD_X)
        replay_step_frame(-1);
    else if (pressed & XINPUT_GAMEPAD_Y)
        replay_step_frame(1);
    else if (pressed & XINPUT_GAMEPAD_BACK)
        replay_cycle_speed();
    else if (pressed & XINPUT_GAMEPAD_B)
        replay_ui_hide(!put_away && cur_layout.valid); // Away if they show, or back.
}
