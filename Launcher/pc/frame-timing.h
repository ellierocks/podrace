// SPDX-License-Identifier: GPL-2.0-or-later
// Part of present.c. Keeps the GPU to one queued frame, and measures how long each picture took to show.
#pragma once

// Two event queries in turn: after each real Present we issue the current frame's
// query and wait for the previous frame's query so at most one frame is queued on the GPU.
static IDirect3DQuery9 *frame_done[2];
static IDirect3DQuery9 *frame_drawn; // the frame about to be shown
static BOOL frame_issued[2];
static int frame_query;
// A late frame costs one capped wait, not a freeze; in co-op the partner waits it out too.
// After repeated trouble the cap rests, then asks without waiting until the GPU answers,
// so a driver that never does costs nothing more. Only a lost device brings a Reset.
#define FRAME_WAIT_MS 50.0
#define FRAME_LATE_LIMIT 3
#define CAP_REST_PRESENTS 600
static unsigned frame_late;
static unsigned cap_rest;
static BOOL cap_probing;

typedef struct {
    unsigned count;
    double mean;
    double m2;
    double max_val;
} Metric;

static void metric_reset(Metric *m) {
    m->count = 0;
    m->mean = 0.0;
    m->m2 = 0.0;
    m->max_val = 0.0;
}

static void metric_add(Metric *m, double x) {
    if (x < 0.0)
        x = 0.0;
    ++m->count;
    double delta = x - m->mean;
    m->mean += delta / (double)m->count;
    double delta2 = x - m->mean;
    m->m2 += delta * delta2;
    if (m->count == 1 || x > m->max_val)
        m->max_val = x;
}

static double metric_stddev(const Metric *m) {
    if (m->count < 2)
        return 0.0;
    double var = m->m2 / (double)m->count;
    return var > 0.0 ? sqrt(var) : 0.0;
}

static struct {
    BOOL has_sample;
    double sample_ms;
    double render_start_ms;
    BOOL has_present;
    double last_present_ms;
    BOOL has_window_start;
    unsigned window_frames;
    unsigned catchup_skipped;
    double window_start_ms;
    Metric gpu_wait;
    Metric present_call;
    Metric interval;
    Metric sample_to_present;
} stats;

static void stats_reset_window(double now_ms) {
    stats.window_frames = 0;
    stats.catchup_skipped = 0;
    stats.window_start_ms = now_ms;
    metric_reset(&stats.gpu_wait);
    metric_reset(&stats.present_call);
    metric_reset(&stats.interval);
    metric_reset(&stats.sample_to_present);
}

static void stats_invalidate(void) {
    stats.has_present = FALSE;
    stats.has_sample = FALSE;
    stats.has_window_start = FALSE;
    stats.window_frames = 0;
    stats.catchup_skipped = 0;
}

void present_note_sample(void) {
    if (!stats.has_sample) {
        stats.sample_ms = pacing_now_ms();
        stats.has_sample = TRUE;
    }
}

void present_clear_sample(void) {
    stats.has_sample = FALSE;
}

void present_begin_render(void) {
    if (!stats.has_sample)
        stats.render_start_ms = pacing_now_ms();
}

void present_end_render(void) {
    present_clear_sample();
    stats.render_start_ms = 0.0;
    gpu_cancel();
}

static void release_frame_queries(void) {
    video_lost();
    replay_ui_lost();
    start_lost();
    movie_lost();
    if (replay_frozen) {
        replay_frozen->lpVtbl->Release(replay_frozen);
        replay_frozen = NULL;
    }
    for (int i = 0; i < 2; ++i) {
        if (frame_done[i]) {
            frame_done[i]->lpVtbl->Release(frame_done[i]);
            frame_done[i] = NULL;
        }
        frame_issued[i] = FALSE;
    }
    if (frame_drawn)
        frame_drawn->lpVtbl->Release(frame_drawn);
    frame_drawn = NULL;
    frame_query = 0;
}

static void init_frame_queries(IDirect3DDevice9 *device) {
    release_frame_queries();
    display_device = device;
    cap_rest = 0;
    cap_probing = FALSE;
    // Keep Direct3DCreate9; some implementations also expose IDirect3DDevice9Ex.
    IDirect3DDevice9Ex *ex = NULL;
    if (SUCCEEDED(device->lpVtbl->QueryInterface(device, &kIID_IDirect3DDevice9Ex, (void **)&ex)) && ex) {
        HRESULT r = ex->lpVtbl->SetMaximumFrameLatency(ex, 1);
        if (cfg_trace)
            fprintf(stderr, "Podrace PC: display: SetMaximumFrameLatency(1) -> %#lx\n", (unsigned long)r);
        ex->lpVtbl->Release(ex);
    }
    HRESULT r = device->lpVtbl->CreateQuery(device, D3DQUERYTYPE_EVENT, &frame_done[0]);
    if (SUCCEEDED(r))
        r = device->lpVtbl->CreateQuery(device, D3DQUERYTYPE_EVENT, &frame_done[1]);
    if (SUCCEEDED(r))
        r = device->lpVtbl->CreateQuery(device, D3DQUERYTYPE_EVENT, &frame_drawn);
    if (FAILED(r)) {
        if (cfg_trace)
            fprintf(stderr, "Podrace PC: display: event query unavailable (%#lx)\n", (unsigned long)r);
        release_frame_queries();
    } else if (cfg_trace) {
        fprintf(stderr, "Podrace PC: display: one-frame latency cap via D3D9 event queries\n");
    }
}

static void rest_cap(void) {
    release_frame_queries();
    frame_late = 0;
    cap_rest = CAP_REST_PRESENTS;
}

// After a rest: leave one query out, however many frames it takes, and look without waiting.
static BOOL frame_answered(void) {
    HRESULT result;
    if (!frame_issued[0]) {
        result = frame_done[0]->lpVtbl->Issue(frame_done[0], D3DISSUE_END);
        frame_issued[0] = SUCCEEDED(result);
    } else {
        result = frame_done[0]->lpVtbl->GetData(frame_done[0], NULL, 0, D3DGETDATA_FLUSH);
        if (result == S_OK) {
            frame_issued[0] = FALSE;
            cap_probing = FALSE;
            if (cfg_trace)
                fprintf(stderr, "Podrace PC: display: the GPU answers again, latency cap back on\n");
            return TRUE;
        }
    }
    if (FAILED(result))
        rest_cap();
    return FALSE;
}

// Issue an event query for the frame just presented and wait for the previous frame's
// query, so at most one frame is queued on the GPU while CPU and GPU still overlap.
static void wait_for_frame(BOOL measure) {
    if (cap_probing && !frame_answered())
        return;
    double start = pacing_now_ms();
    int current = frame_query;
    int prev = 1 - current;
    frame_query = prev;

    HRESULT result = frame_done[current]->lpVtbl->Issue(frame_done[current], D3DISSUE_END);
    BOOL waited = FALSE;
    if (SUCCEEDED(result)) {
        frame_issued[current] = TRUE;
        if (frame_issued[prev]) {
            waited = TRUE;
            DWORD flags = D3DGETDATA_FLUSH;
            int spins = 0;
            while ((result = frame_done[prev]->lpVtbl->GetData(frame_done[prev], NULL, 0, flags)) == S_FALSE) {
                flags = 0;
                double waited_ms = pacing_now_ms() - start;
                if (waited_ms >= FRAME_WAIT_MS)
                    break;
                if (++spins < 16)
                    YieldProcessor();
                else if (waited_ms >= 1.0)
                    Sleep(1);
                else
                    Sleep(0);
            }
            frame_issued[prev] = FALSE;
        }
    }
    if (measure && waited)
        metric_add(&stats.gpu_wait, pacing_now_ms() - start);
    if (result != S_FALSE && SUCCEEDED(result)) {
        frame_late = 0;
        return;
    }
    BOOL rest = FAILED(result) || ++frame_late >= FRAME_LATE_LIMIT;
    if (cfg_trace)
        fprintf(stderr, "Podrace PC: display: frame query %s (%#lx)%s\n",
                result == S_FALSE ? "timed out" : "failed", (unsigned long)result,
                rest ? ", resting the latency cap" : "");
    if (rest)
        rest_cap();
}

// Sends the frame to the GPU, waits for its moment and says when it was drawn. A frame that isn't
// drawn by then has missed it. One the GPU won't answer for goes out right away, at time 0.
static double hold_frame(double until, BOOL *missed, double *copy_end, PaceWake *wake) {
    if (!frame_drawn || FAILED(frame_drawn->lpVtbl->Issue(frame_drawn, D3DISSUE_END)))
        return 0.0;
    HRESULT result;
    double now;
    do {
        result = frame_drawn->lpVtbl->GetData(frame_drawn, NULL, 0, D3DGETDATA_FLUSH);
        now = pacing_now_ms();
        if (result == S_FALSE)
            Sleep(0);
    } while (result == S_FALSE && now < until);
    *copy_end = pacing_now_ms();
    *missed = result == S_FALSE;
    if (result != S_OK)
        return 0.0;
    *wake = pacing_sleep_until(until);
    return now;
}
