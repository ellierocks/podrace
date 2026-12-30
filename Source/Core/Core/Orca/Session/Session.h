// Copyright 2026 YouGame
// SPDX-License-Identifier: GPL-2.0-or-later

#pragma once

#include <algorithm>
#include <array>
#include <chrono>
#include <climits>
#include <cstddef>
#include <deque>
#include <map>
#include <optional>
#include <set>
#include <string>
#include <utility>
#include <vector>

#include "Common/CommonTypes.h"

// The rollback session between two players: the input exchange and the decision of which frame the
// emulator runs next. It knows nothing about Dolphin; the emulator implements Game and the network
// side Transport. The emulator calls OnBoundary after every frame and does what the returned Step
// says.
namespace Orca::Net
{
// One player's controller for one frame, as the SI device reports it (opaque to the session).
using Pad = std::array<u8, 8>;
// The console's controller ports. A session's players have the first two; the others stay
// unplugged.
constexpr int MAX_SEATS = 4;
// Marks a port with no controller: the top bit of the first byte, outside PAD_WIRE_BUTTONS so a
// real pad never has it.
constexpr u8 PAD_WIRE_UNPLUGGED = 0x80;
constexpr u8 PAD_WIRE_START_HIGH = 0x10;
constexpr Pad UNPLUGGED_PAD{PAD_WIRE_UNPLUGGED, 0, 0, 0, 0, 0, 0, 0};
inline bool IsUnplugged(const Pad& pad)
{
  return (pad[0] & PAD_WIRE_UNPLUGGED) != 0;
}
// A frame that never comes (about 200 days of play). Not INT_MAX: on Apple Silicon the JIT leaves
// FPCR.AH set on the CPU thread, and clang builds a {0, INT_MAX} pair with movi + FNEG, which then
// yields {0, -1}. 0x3fffffff uses plain MOV immediates.
constexpr int NEVER = 0x3fffffff;
// Bounds on what a peer may send: inputs per packet, and how far ahead its frames may be (input
// delay plus the rollback window, generously).
constexpr int MAX_PADS_IN_PACKET = 64;
constexpr int MAX_FRAMES_AHEAD = 240;
// Most predicted frames between two snapshots (Config::snapshot_every). A rollback may load a
// snapshot up to MAX_SNAPSHOT_EVERY - 1 frames before the first wrong frame and re-run from there.
constexpr int MAX_SNAPSHOT_EVERY = 4;
// Round trips whose median the adaptive delay covers (one per second, so the last 15 s).
constexpr int RTT_SAMPLES = 15;
// No working link takes ten seconds.
constexpr int MAX_RTT_MS = 10000;
// Delay-change notes kept for the log until taken (Session::TakeDelayNotes).
constexpr size_t MAX_DELAY_NOTES = 16;
// How many extra frames of the other player's delay a stall's length is judged against
// (Packet::spared). A longer stall couldn't be spared by any raise within max_delay anyway.
constexpr int SPARED_FRAMES = 4;
// The delays a late correction is judged at (Packet::overruns): a frame less than now, now, and one
// and two frames more.
constexpr int OVERRUN_DELAYS = 4;
// Tight (half-frame, > 25 ms picture interval) corrections judged at delay - 1, delay, delay + 1,
// used to decide when Auto delay may drop below input_delay (to 1) and rise back before stops.
constexpr int TIGHT_DELAYS = 3;
// Windows of late corrections the adaptive delay looks at (Session::AdaptDelay).
constexpr int OVERRUN_WINDOWS = 10;
// Windows of the adaptive delay's history (Session::AdaptDelay): the last 45 seconds.
constexpr int NEED_WINDOWS = 45;
using Pads = std::array<Pad, MAX_SEATS>;

// What the session needs from the emulator. Frames count from 0. "The state at the start of frame
// f" is what the emulator holds at the boundary after frame f-1 completes.
class Game
{
public:
  virtual ~Game() = default;
  // Snapshot the current state as the start of `frame`. Only frames the session may roll back to or
  // checksum are saved; Load is never asked for an unsaved frame.
  virtual bool Save(int frame) = 0;
  // Restore the state at the start of `frame`; the next boundary reached is the end of `frame`.
  virtual bool Load(int frame) = 0;
  // The pads every port reports while `frame` runs.
  virtual void SetPads(int frame, const Pads& pads) = 0;
  // True while already-shown frames are re-run (the emulator skips rendering).
  virtual void SetResimulating(bool resimulating) = 0;
  // A hash of the saved state at the start of `frame`, for desync detection (nullopt if not saved).
  // Only asked every Config::checksum_every frames; it may be computed at Save time.
  virtual std::optional<u64> SnapshotChecksum(int frame) = 0;
  // After a stall: restart frame pacing from now, so the emulator doesn't race to make up the time.
  virtual void ResetPacing() = 0;
  // Move the next host deadline later without holding the boundary or changing emulated time.
  virtual void DelayPacing(std::chrono::microseconds /*delta*/) {}
  // Records only the RAM checksum at the start of `frame` when `frame` is already final (needs no
  // rollback snapshot). Default falls back to Save(frame) for test mocks.
  virtual bool SaveChecksum(int frame) { return Save(frame); }
  // Releases held rollback snapshots (e.g. disarming copy-on-write) when no rollback can occur
  // until a future unpark frame. Default is a no-op.
  virtual void ReleaseSnapshots() {}
  // What one Save costs on this machine, smoothed, in ms (0: not measured). Picks
  // Config::snapshot_every: a full RAM copy is cheap on some machines and costly on others, where
  // it also evicts the cache the next frame needs.
  virtual double SaveMs() const { return 0; }
  // Steady-clock time in ms from any origin, for measuring stalls (Packet::spared). Tests with a
  // simulated game may supply their own clock.
  virtual double NowMs() const;
};

// A parked seat (LSW1's drop-out co-op): while `seat` is parked on frames
// [from, until), its pad is deterministically Pad{} (connected neutral) on both machines. The
// active seat (1 - seat) is the sole authority for that interval, runs without rollback snapshots
// or stalls, and streams its finalized pads one-way to the parked peer.
struct ParkPlan
{
  int epoch = 0;
  int seat = -1;
  int from = NEVER;
  int until = NEVER;
  // Deterministic wake pad applied on [until, until + wake_frames) on both machines so a
  // dropped-out player's Start / Reset press takes effect in a single one-way trip without an
  // extra round-trip or rollback on the active machine.
  int wake_frames = 0;
  Pad wake_pad{};
  // The first frame past the park and its wake frames (NEVER while no end is chosen).
  int End() const { return until == NEVER ? NEVER : until + wake_frames; }
  bool operator==(const ParkPlan&) const = default;
};

// One message from one player: its recent inputs, what it has received, and a checksum.
struct Packet
{
  int seat = 0;
  // The sender's packet count, from 1 (0: unsequenced). A packet can arrive twice and out of order;
  // only one newer than all before it says where the sender is now (Session::ReceiveOne).
  int sequence = 0;
  // pads[i] is the input for frame first_frame + i.
  int first_frame = 0;
  std::vector<Pad> pads;
  // Highest contiguous input received for each seat (-1: none, and for the sender's own).
  std::array<int, MAX_SEATS> ack{-1, -1, -1, -1};
  // The frame this sender is at, for time sync.
  int current_frame = 0;
  // Frames the sender re-ran in its last one-second window, counted from each rollback's first
  // wrong frame (-1: no window yet). Telemetry only; the delay adapts to `overruns` instead.
  int resimulated = -1;
  // The sender's stalls that count for the delay, over the whole match (-1: not reported): only
  // once the other player's inputs were arriving, and not coinciding with a hitch on either
  // machine. The receiver raises its own delay on this count. A running total can't be missed or
  // double counted.
  int stalls = -1;
  // The sender's hitches (Session::OnLocalHitch) over the whole match (-1: not reported).
  int hitches = -1;
  // Of those counted stalls, how many ended within k + 1 frames, for k = 0 .. SPARED_FRAMES - 1: k
  // + 1 more frames of the receiver's delay would have prevented them. A running total per k, like
  // `stalls` (nullopt: not reported).
  std::optional<std::array<int, SPARED_FRAMES>> spared;
  // The sender's corrections that ran on so long that a picture was missed (Session::OnCorrected),
  // had the receiver's delay been k - 1 frames more, for k = 0 .. OVERRUN_DELAYS - 1. A running
  // total per k (nullopt: not reported).
  std::optional<std::array<int, OVERRUN_DELAYS>> overruns;
  // Corrections that ended over half a frame late (> 25 ms between pictures, before a full missed
  // frame), had the receiver's delay been k - 1 frames more, for k = 0 .. TIGHT_DELAYS - 1.
  std::optional<std::array<int, TIGHT_DELAYS>> tight_overruns;
  // The sender's smoothed lead over the receiver, in tenths of a frame (nullopt:
  // nothing received yet). Both leads include the same transit time, so time sync halves their
  // difference and transit cancels out.
  std::optional<int> advantage;
  // The sender's typical round trip: the median of its latest ones, in ms (nullopt: too few
  // measured).
  std::optional<int> rtt;
  std::optional<int> checksum_frame;
  u64 checksum = 0;
  // Seat parking (Config::allow_park): the active seat's current plan, the peer's request to
  // park in epoch `park_want`, and parked seat's request to end epoch `park_wake` (optionally
  // carrying the wake button pad to apply immediately at `until`).
  std::optional<ParkPlan> park;
  int park_want = 0;
  int park_wake = 0;
  std::optional<Pad> park_wake_pad;
  bool operator==(const Packet&) const = default;
};

class Transport
{
public:
  virtual ~Transport() = default;
  virtual void Send(const Packet& packet) = 0;
  // Packets received since the last call, in arrival order.
  virtual std::vector<Packet> Receive() = 0;
  virtual bool Connected() const = 0;
};

// Optional. While pending, keep exchanging inputs and correcting predictions. Only Advance may run
// toward the agreed frame. Hold must not speculate past it, replace queued pads, or count time
// spent repairing as network lag for adaptive delay.
class ChecksumRepair
{
public:
  enum class Action
  {
    Advance,
    Hold,
    Restored,
    Failed
  };
  virtual ~ChecksumRepair() = default;
  virtual void Mismatch(int frame, u64 local, u64 remote) = 0;
  virtual Action Poll(int frame, int final, const std::map<int, u64>& checksums) = 0;
  bool pending = false;
  std::string error;
};

struct Config
{
  // This player's seat, 0 or 1. The other player has the other one.
  int local_seat = 0;
  bool skip_save_before_rollback = false;
  // Frames between sampling a local input and the frame it applies to: the default starting delay
  // (and the adaptive floor unless min_delay is set lower). Two, like Slippi: rollback hides the
  // rest of a normal link.
  int input_delay = 2;
  // Optional adaptive floor below input_delay (e.g. 1 on a good link with cheap re-runs). 0 uses
  // input_delay, preserving the classic floor.
  int min_delay = 0;
  // Maximum direct round trip (ms) at which Auto may run below input_delay (0: no RTT gate beyond
  // the rollback window). Hysteresis of +/- 2 * LINK_DEAD_BAND_MS applies around this threshold.
  int low_delay_max_rtt_ms = 0;
  // Optional connection-time RTT measurement (ms) to seed the adaptive delay from frame 0 instead
  // of starting at input_delay and shifting early in the run. Ignored when fixed_delay is set.
  std::optional<int> initial_rtt_ms;
  // Ceiling of the adaptive or chosen delay (100 ms at 60 Hz). At or below input_delay the adaptive
  // delay never changes. Each player's delay is its own: every input travels explicitly, so two
  // different delays still agree on every frame.
  int max_delay = 6;
  // How far above input_delay late corrections may raise the adaptive delay (0: they never do).
  int correction_delay = 0;
  // The delay this player chose (the app's "delay N"), used exactly from the first frame (clamped
  // to 1..max_delay). nullopt: adaptive.
  std::optional<int> fixed_delay;
  // Game frames per second. Frames are the session's only clock: "a second" for delay and time-sync
  // windows is this many frames, so sessions fed the same packets decide alike. Also converts round
  // trips from ms to frames.
  int frame_rate = 60;
  // Slow down when this player runs ahead of the other. Above this many frames of lead, give
  // back a whole frame (StepKind::Wait). A clock that only supports whole frames can set this to 1.
  bool time_sync = true;
  int time_sync_wait_lead = 3;
  // Deepest rollback allowed; beyond it the session stalls until inputs arrive.
  int max_rollback = 7;
  // Rollback depth LatencyDelay targets in steady state (0: max_rollback). Setting this below
  // max_rollback keeps normal rollbacks shallow while reserving the remaining frames of
  // max_rollback to absorb latency spikes without stalling.
  int target_rollback = 0;
  // Players exchange a state checksum every this many confirmed frames (a full RAM hash costs a few
  // ms, so not every frame).
  int checksum_every = 60;
  // Most inputs repeated in one packet.
  int max_pads_per_packet = 16;
  // Predicted frames per snapshot, 1 to MAX_SNAPSHOT_EVERY. 0 picks from Game::SaveMs each
  // "second": 1 while a save costs under about 3 ms, then one more per 3 ms. Checksum frames are
  // always saved. A rollback loads the newest snapshot at or before the first wrong frame, trading
  // up to k - 1 extra re-run frames for k times fewer snapshots.
  int snapshot_every = 0;
  // Allow drop-out parking (ParkPlan): while one seat is parked, rollback snapshots and
  // stalls pause on the active seat and the parked peer replays inputs live without speculating.
  bool allow_park = false;
  ChecksumRepair* repair = nullptr;
};

enum class StepKind
{
  // Run the next frame (pads have been set).
  Run,
  // A rollback started: the state was loaded and the next frame's pads are set.
  Rollback,
  // Waiting for remote inputs: after a short wait, call OnBoundary again with the same frame
  // without running anything (give up if the emulator is stopping).
  Stall,
  // Time sync: this player is ahead, so it gives one frame back. Hold for one frame period, then
  // call OnBoundary again with the same frame; pacing resets so the frame isn't made up.
  Wait,
  // The session ended (see Session::Error).
  Ended,
};

struct Step
{
  StepKind kind = StepKind::Run;
  int frame = 0;  // the frame that runs next (Run, Rollback), or the stalled frame
};

struct Stats
{
  int rollbacks = 0;
  // Those of them CorrectEarly started.
  int early_rollbacks = 0;
  // Frames re-run, and the most in one rollback, counted from the loaded snapshot, so sparse
  // snapshots' extra frames are included.
  int resimulated_frames = 0;
  int deepest_rollback = 0;
  // Snapshots taken, and the current predicted frames per snapshot (Config::snapshot_every).
  int saves = 0;
  int snapshot_every = 1;
  int stalls = 0;
  int checksums_matched = 0;
  int confirmed_frame = -1;
  // The current input delay, whether the player chose it (Config::fixed_delay), and how the
  // adaptive one got there: raises (for the link or the other's stalls), lowers, and raises that
  // undid a lower.
  int delay = 0;
  bool delay_fixed = false;
  int delay_raises = 0;
  int delay_lowers = 0;
  int delay_reverts = 0;
  // Time-sync waits, and the last averaged (our lead - their lead) / 2, in frames.
  int waits = 0;
  double frame_advantage = 0;
  // Slow frames this machine reported (OnLocalHitch), and those the other player's did.
  int hitches = 0;
  int peer_hitches = 0;
  // Slow frames a game load explained (OnLoadHitch), not in `hitches`.
  int load_hitches = 0;
  // Stalls that count toward the other player's delay (no hitch nearby on either machine, not
  // caused by the other side's own stall, not while settling), as reported (Packet::stalls), and
  // how many a frame more of that delay would have spared (Packet::spared).
  int counted_stalls = 0;
  int spared_stalls = 0;
  // Corrections that missed a picture (Packet::overruns), at the other's delay as it was.
  int overruns = 0;
  // The typical round trip in ms (-1: not known yet). The link part of the delay follows it; single
  // samples are too noisy.
  int rtt_median = -1;
  // Times the other player's inputs were found to keep coming late against its own frame
  // (Session::UpdateLateness).
  int late_spells = 0;
  // Drop-out parking telemetry: whether either seat is currently parked, how many park intervals
  // have engaged, and how many frames ran with rollback paused.
  bool parked = false;
  int park_episodes = 0;
  int parked_frames = 0;
};

class Session
{
public:
  Session(const Config& config, Game& game, Transport& transport);

  // Called at every boundary. `completed_frame` is the frame that just finished (-1 at the very
  // first boundary). `local_pad` is the local controller now; it applies to frame (next frame +
  // Delay()). Re-run boundaries also call this; the pad is ignored there.
  Step OnBoundary(int completed_frame, const Pad& local_pad);
  // True at a boundary whose OnBoundary call will sample the local pad for a new frame: neither a
  // re-run still under way nor the end of one that a sample had already gone into.
  bool AwaitsSample(int completed_frame) const
  {
    return m_resim_until < 0 || (m_sample_owed && completed_frame >= m_resim_until);
  }
  // True where no more frames of a re-run follow: normal flow, or the end of a re-run.
  bool AtNewestFrame(int completed_frame) const
  {
    return m_resim_until < 0 || completed_frame >= m_resim_until;
  }
  // For a caller that waits at the boundary before it samples: takes in the packets that have
  // arrived and, if they show a wrong guess, starts the rollback now instead of after the wait.
  // Returns its Rollback step, to be run like OnBoundary's; the boundary the re-run ends at awaits
  // its sample again. nullopt: nothing to correct, so wait on, then call OnBoundary. Does nothing
  // where AwaitsSample is false, during a stall or a time-sync wait, or while a seat is parked.
  std::optional<Step> CorrectEarly(int completed_frame);
  // At a boundary inside a re-run CorrectEarly started: samples the local pad for the new frame and
  // sends it now, because the wait it was started in is over. The other player then gets this
  // player's input on time however long the re-run takes. Does nothing if it was already sampled.
  void SampleInRerun(const Pad& local_pad);
  bool SampleOwed() const { return m_sample_owed; }
  // For the next OnBoundary only: a re-run just ended past the time its new frame was due. If a
  // packet that came meanwhile shows another wrong guess, run the new frame first and correct at
  // the boundary after it, while the depth limit allows, so re-runs don't follow one another with
  // no frame shown between them.
  void ShowFrameFirst() { m_show_frame_first = true; }
  // A measured round trip to the other player. Call on the OnBoundary thread, once per measurement.
  void OnRoundTrip(int rtt_ms);
  // This machine just had a slow frame (a disc read, a shader compile: over two frame periods
  // outside the session's own stalls and waits). Only the emulator can tell, since the session has
  // no wall clock; the other player hears of it and excludes the stalls it caused from its delay.
  void OnLocalHitch();
  // A frame that was slow only because the game itself held it (a load, the same on every machine).
  // Counted apart and not reported; stalls around it still don't count.
  void OnLoadHitch();
  // A re-run just caught up: it ended `late_ms` after its new frame was due (negative: in time), at
  // `frame_ms` for each frame re-run. The other player hears of the ones that missed a picture.
  void OnCorrected(double late_ms, double frame_ms);

  // Both players' confirmed pads for `frame`, or nullptr if it isn't confirmed yet.
  const Pads* LoggedPads(int frame) const
  {
    return frame >= 0 && frame < LogEnd() ? &m_log[frame] : nullptr;
  }

  // Each change of this player's delay since the last call, one line each: frame, from, to, and
  // why, with the numbers the rule used. For the log; only the newest MAX_DELAY_NOTES are kept.
  std::vector<std::string> TakeDelayNotes() { return std::exchange(m_delay_notes, {}); }

  // ---- Seat parking (Config::allow_park) ----
  // Called before OnBoundary with this machine's game-level eligibility:
  //   local_can_park: local seat is dropped out and idle (ready to park as spectator)
  //   peer_can_park:  peer seat is dropped out and gameplay allows parking it
  //   local_wants_wake: local parked seat wants to wake immediately (e.g. Start/Reset pressed)
  void SetParkPolicy(bool local_can_park, bool peer_can_park, bool local_wants_wake,
                     std::optional<Pad> wake_pad = std::nullopt);
  bool LocalSeatParked() const;
  bool PeerSeatParked() const;
  bool AnySeatParked() const;
  // True while the local parked seat is actively waking/unparking toward `until + wake_frames`.
  bool ParkUnparking() const;
  // Confirmed frames from the active seat already buffered ahead of `m_frame` on a parked peer.
  int ParkBufferedFrames() const;
  // True when the local parked seat is pacing on the active seat's stream (not a rollback stall).
  bool ParkWaiting() const { return m_park_waiting; }
  // First frame where the current park ends (NEVER if still open or no park is active).
  int ParkUntilFrame() const { return m_park.epoch > 0 ? m_park.until : NEVER; }
  int ParkEpoch() const { return m_park.epoch; }

  const std::string& Error() const { return m_error; }
  const Stats& GetStats() const { return m_stats; }
  int CurrentFrame() const { return m_frame; }
  bool Resimulating() const { return m_resim_until >= 0; }
  // Rollback can return from a boundary while its original input stall is still ongoing.
  bool InputStalled() const { return m_stalling && m_stall_ended_ms < 0; }
  int Delay() const { return m_delay; }
  // The newest frame whose inputs are known for both players (every frame through it ran, or will
  // re-run, with real inputs).
  int ConfirmedFrame() const;
  // Frames before this one are final: confirmed for both players, run with those inputs, and not
  // waiting to re-run (as CheckChecksums takes its checksums). A replay stream records only these.
  int FinalFrame() const { return std::min({m_frame, ConfirmedFrame() + 1, m_dirty}); }
  // This machine's RAM checksums of final frames (every Config::checksum_every), the newest 600
  // frames' worth: (frame, RamChecksum of the state at that frame's start).
  const std::map<int, u64>& LocalChecksums() const { return m_local_checksums; }

private:
  int LogEnd() const { return static_cast<int>(m_log.size()); }
  Step Fail(std::string error);

  // Lets a repair under way decide this boundary (nullopt: run on).
  std::optional<Step> PollRepair();

  // Snapshots and re-runs.
  bool SaveOnce(int frame);
  bool SaveForBoundary(int frame);
  bool NeedsSnapshot(int frame) const;
  void ChooseSnapshotEvery();
  // Loads the newest snapshot at or before the first wrong frame and starts the re-run.
  Step StartRollback();

  // Inputs and packets.
  void SampleLocal(const Pad& local_pad);
  Pads PadsFor(int frame);
  void AppendConfirmedToLog();
  void AdvanceReceived();
  void ReceivePackets();
  void ReceiveOne(const Packet& packet);
  void SendPacket();
  void AddPeerChecksum(const Packet& packet);
  void CheckChecksums();

  // The adaptive delay (SessionDelay.cpp).
  void StartDelay();
  int SettleFrom() const;
  int EffectiveMinDelay() const;
  double FramesFromMs(double ms) const;
  int RoundTripFrames() const;
  std::optional<int> LatencyDelay(double margin_ms) const;
  void RaiseToLink();
  void AdaptDelay();
  void TakeOverruns();
  void ResetCorrectionHistory();
  int OverrunWindows(int from, int to) const;
  int TightOverrunWindows(int from, int to) const;
  int DelayOfInput(int frame) const;
  void NoteDelay(int from, std::string why);
  // Counts the stall that just ended, if a longer delay could have helped.
  void JudgeStall();
  // Whether either machine hitched shortly before `frame`, or since.
  bool HitchNear(int frame) const;

  // Time sync (SessionSync.cpp).
  void TrackAdvantage();
  void ResetSyncWindow();
  void ClearTimeSync();
  // How far past the other player's inputs this one may run, and whether they keep coming late
  // against that player's own frame (it holds them back): then it is fewer frames.
  int StallLimit() const;
  void UpdateLateness();
  void ResetLateness();

  // Seat parking (SessionPark.cpp).
  bool IsParkedAt(int seat, int frame) const;
  std::optional<Pad> ParkedPadAt(int seat, int frame) const;
  void ApplyPark(const ParkPlan& incoming);
  void UpdatePark();
  void EnsureUnparkedLocalInputs(const Pad& local_pad);
  void MaybeReleaseSnapshots();
  // Whether the parked player waits for the active one's next input.
  bool MustWaitForActiveSeat();
  // Whether the active player is as far ahead of a silent parked one as it may get.
  bool ParkLeadCapped() const;
  void RebalanceAfterPark();

  Config m_config;
  // The other player's seat.
  int m_peer;
  Game& m_game;
  Transport& m_transport;

  // The next frame to run in normal flow.
  int m_frame = 0;
  // While re-running: the last frame of the re-run (the newest frame run before it).
  int m_resim_until = -1;
  // The re-run came from CorrectEarly, so the boundary it ends at hasn't sampled the local pad.
  bool m_sample_owed = false;
  bool m_show_frame_first = false;
  // Earliest frame that ran with a wrong guess (INT_MAX: none).
  int m_dirty = INT_MAX;

  // This player's inputs, and the other's as received.
  std::map<int, Pad> m_local;
  std::map<int, Pad> m_remote;
  // Highest frame of the other player's input received contiguously, and highest of this one's it
  // acknowledged.
  int m_received = -1;
  int m_acked = -1;
  // The pads each frame actually ran with.
  std::map<int, Pads> m_used;
  // Both players' pads for every confirmed frame, from frame 0.
  std::vector<Pads> m_log;
  // The other player's frame, as it last reported it.
  int m_remote_frame = 0;

  // Checksums by frame, the last one this machine took, and one still to send.
  std::map<int, u64> m_local_checksums;
  std::map<int, u64> m_peer_checksums;
  int m_last_checksum_frame = 0;
  std::optional<int> m_pending_checksum;

  bool m_stalling = false;
  // The frame last saved since the last load (-1: none), so a repeated boundary on a stalled or
  // waiting frame doesn't snapshot it again.
  int m_last_saved = -1;
  // Frames whose snapshot matches this session's history. A rollback forgets those after the frame
  // it loads until the re-run saves them again.
  std::set<int> m_saved;
  // Predicted frames per snapshot (Config::snapshot_every, or chosen from Game::SaveMs).
  int m_snapshot_every = 1;

  // Input delay: adapted once per window of frame_rate frames, unless the player chose one.
  int m_delay;
  std::optional<int> m_fixed_delay;
  int m_window_start = 0;
  // Frames re-run from the first wrong one, over the match and as of the last window, and the last
  // window's count (sent as telemetry).
  int m_guessed_frames = 0;
  int m_window_resimulated = 0;
  int m_last_resimulated = -1;
  // Stalls that count for the delay (sent), and how many ended within k + 1 frames (sent as
  // Packet::spared). The current stall's start and end times (Game::NowMs; -1 until judged, when
  // the frame after it runs).
  int m_link_stalls = 0;
  std::array<int, SPARED_FRAMES> m_spared{};
  double m_stall_began_ms = 0;
  double m_stall_ended_ms = -1;
  // The other player's reported counts, whether it reports lengths, and how much the last window
  // already took; the least delay carried by inputs its newest stalls waited on (INT_MAX: none this
  // window).
  int m_peer_stalls = 0;
  int m_peer_stalls_seen = 0;
  std::array<int, SPARED_FRAMES> m_peer_spared{};
  std::array<int, SPARED_FRAMES> m_peer_spared_seen{};
  bool m_peer_reports_spared = false;
  int m_peer_stall_delay = INT_MAX;
  // Late corrections, as sent (Packet::overruns), the other player's reported counts and how much
  // the last window already took. Then the last OVERRUN_WINDOWS windows' counts, how many of the
  // newest were played at the current delay, and that delay.
  std::array<int, OVERRUN_DELAYS> m_overruns{};
  std::array<int, OVERRUN_DELAYS> m_peer_overruns{};
  std::array<int, OVERRUN_DELAYS> m_peer_overruns_seen{};
  std::array<std::array<int, OVERRUN_DELAYS>, OVERRUN_WINDOWS> m_overrun_history{};
  std::array<int, TIGHT_DELAYS> m_tight_overruns{};
  std::array<int, TIGHT_DELAYS> m_peer_tight_overruns{};
  std::array<int, TIGHT_DELAYS> m_peer_tight_overruns_seen{};
  std::array<std::array<int, TIGHT_DELAYS>, OVERRUN_WINDOWS> m_tight_history{};
  int m_overrun_windows = 0;
  int m_overrun_delay = -1;
  // The delay this player's inputs carry from each frame on, as (first frame, delay), oldest first.
  std::deque<std::pair<int, int>> m_delay_marks;
  // The furthest the other player ran ahead of this one's sampling this window (its lag on these
  // inputs plus the delay those carried). Then, for each of the last NEED_WINDOWS windows, the
  // least delay at which it wouldn't have stalled on this player's inputs, and how many of the
  // newest count toward a raise (none from before the last step down).
  int m_window_peer_reach = 0;
  std::array<int, NEED_WINDOWS> m_need_history{};
  int m_evidence_windows = 0;
  // The frame at which the other player's lag on our inputs last reached max_rollback (it was
  // waiting on them): only then are its stalls ours to answer.
  int m_edge_frame = INT_MIN / 2;
  // The frame at which the other player's counted stall was last heard of: a stall here around then
  // was caused by theirs (they stopped sending new inputs while stalled).
  int m_last_peer_stall_frame = INT_MIN / 2;
  // Whether the link raised the delay to its current value (so it may follow the link back down),
  // and consecutive windows in which the link wanted less.
  bool m_delay_from_link = false;
  int m_link_below_windows = 0;
  // Consecutive quiet windows (none where a frame less would have left under two frames of room),
  // how many a step down needs (doubled by each one undone), and windows since the last step down.
  int m_quiet_windows = 0;
  int m_hold_windows = 0;
  int m_windows_since_lower = INT_MAX / 2;
  // The frame the current stall began at, and whether it may count: the other player's inputs had
  // started arriving, and the match had settled (SettleFrom).
  int m_stall_frame = 0;
  bool m_stall_after_input = false;
  // This machine's hitches (sent), the other's, and the frame the latest was heard of.
  int m_hitches = 0;
  int m_peer_hitches = 0;
  int m_last_hitch_frame = INT_MIN / 2;
  std::vector<std::string> m_delay_notes;

  // The latest round trips (oldest first), their median in ms (nullopt: too few), and the median
  // the other player reported.
  std::deque<int> m_rtts;
  std::optional<int> m_typical_rtt;
  std::optional<int> m_peer_rtt;

  // Time sync, in frames: our latest lead over the other player, that lead smoothed, and its own
  // smoothed lead over us as reported. The balance (ours - theirs) / 2 is averaged over a window,
  // and a small one is given back over the next frames.
  std::optional<double> m_advantage;
  std::optional<double> m_smoothed_advantage;
  std::optional<double> m_remote_advantage;
  double m_balance_sum = 0;
  int m_balance_samples = 0;
  int m_sync_start = 0;
  int m_slow_frames = 0;
  std::chrono::microseconds m_slow_nudge{};
  bool m_wait_pending = false;
  bool m_waiting = false;

  // Input lateness (UpdateLateness): this window's start, sum and samples, late and on-time windows
  // in a row, and whether the other player counts as late.
  int m_late_window_start = 0;
  int m_late_sum = 0;
  int m_late_samples = 0;
  int m_late_windows = 0;
  int m_clean_windows = 0;
  bool m_late = false;

  // Packets: the last sequence number sent, the newest received and the newest checksum frame taken
  // (a duplicate packet carries the same one), and the newest inputs sent.
  int m_send_sequence = 0;
  int m_peer_sequence = 0;
  int m_peer_checksum_frame = -1;
  int m_last_sent_newest = -1;
  int m_last_sent_pad = -1;

  // Seat parking (Config::allow_park): the newest plan, the older ones a rollback may still reach,
  // what each player's game allows or asks for, and what the last packet said about it.
  ParkPlan m_park;
  std::vector<ParkPlan> m_prev_parks;
  bool m_local_can_park = false;
  bool m_peer_can_park = false;
  bool m_local_wants_wake = false;
  std::optional<Pad> m_local_wake_pad;
  int m_peer_park_want = 0;
  int m_peer_park_wake = 0;
  std::optional<Pad> m_peer_wake_pad;
  int m_wake_wait_frames = 0;
  int m_last_unpark_frame = INT_MIN / 2;
  int m_last_sent_park_want = 0;
  int m_last_sent_park_wake = 0;
  std::optional<Pad> m_last_sent_park_wake_pad;
  ParkPlan m_last_sent_park;
  bool m_snapshots_released = false;
  bool m_park_waiting = false;
  bool m_park_buffering = false;
  int m_park_rebalance_waits = 0;
  int m_park_rebalance_next = 0;
  int m_last_checksum_saved = -1;

  Stats m_stats;
  std::string m_error;
};
}  // namespace Orca::Net
