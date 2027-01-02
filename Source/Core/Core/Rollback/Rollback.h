// Copyright 2026 YouGame
// SPDX-License-Identifier: GPL-2.0-or-later

// Orca rollback core: exact whole-machine snapshots, saved and restored at the frame boundary.
//
// A snapshot is RAM (MEM1, MEM2, the locked L1 cache) plus everything else through Dolphin's
// DoState with RAM skipped. In a session RAM is kept copy-on-write (Cow.h); otherwise, or with
// ORCA_TEST_FULL_SNAPSHOTS=1, it is copied whole. Because saves and loads happen at the same
// instruction, CPU, DSP, timing and device state all come back exactly. Subsystems check
// InSnapshotDoState() to skip what a rollback must not touch: RAM inside DoState, JIT clears on
// load.

#pragma once

#include <cstddef>
#include <optional>
#include <span>
#include <vector>

#include "Common/Buffer.h"
#include "Common/CommonTypes.h"
#include "Core/Rollback/UnusedMemory.h"
#include "InputCommon/GCPadStatus.h"

class PointerWrap;

namespace Core
{
class CPUThreadGuard;
class System;
}  // namespace Core

namespace Rollback
{
// True while a rollback snapshot is being saved or loaded (CPU thread; single core only).
bool InSnapshotDoState();
// True only for SnapshotRing saves/loads (not a MachineImage, which must be self-contained).
bool InRingSnapshotDoState();
// True when the active ring snapshot tracks GameCube FakeVMEM via Cow / ARAM via UndoLog.
bool InRingSnapshotWithCowFakeVMem();
bool InRingSnapshotWithAram();

// True while frames are re-run after a load: host rendering is skipped and their audio dropped.
bool IsResimulating();
void SetResimulating(bool resimulating);
// Monotonic count of rollback re-runs started (host audio thread telemetry).
u64 ResimulationCount();
// True while a link session is held at a boundary (stall or desync repair hold).
// Host audio uses this to fade cleanly instead of looping stale audio or growing the buffer.
bool IsLinkHeld();
void SetLinkHeld(bool held);

// Fast loads host pacing bypass: active in a solo or link run with Fast loads once 100 ms of
// emulated time pass without a frame boundary, or in a live solo LSW1 Fast loads run during
// confirmed chapter crawl loading (while the load worker has not finished and Start is not yet
// accepted). Emulation runs unthrottled and its sound is dropped until the next non-load boundary.
// Host-side only. The no-argument form returns the last answer, for the audio mixer and presenter.
bool IsFastLoad(u64 ticks);
bool IsFastLoad();

// Holds InSnapshotDoState() true for its lifetime.
class SnapshotScope
{
public:
  explicit SnapshotScope(bool ring = false, bool cow_fake_vmem = false, bool aram_undo = false,
                         u64 tmem_snapshot = 0);
  ~SnapshotScope();
  SnapshotScope(const SnapshotScope&) = delete;
  SnapshotScope& operator=(const SnapshotScope&) = delete;
};

// A full machine image at a frame boundary: a replay's states to seek to.
struct MachineImage
{
  // A part of `state` that isn't the game's: see HostOnlyScope.
  struct HostOnly
  {
    u32 offset = 0;
    u32 size = 0;
  };

  std::vector<u8> state;
  std::vector<u8> mem1;
  std::vector<u8> mem2;
  std::vector<u8> l1_cache;
  // Only in a replay's states to seek to (SeekCapture.h): the large memories that `state` leaves
  // out.
  std::vector<u8> beside;
  // In order. Only known while the state is captured.
  std::vector<HostOnly> host_only;
  // The same, of `mem1`: what isn't in it, but zeros instead (UnusedMemory.h).
  std::vector<MemoryRange> left_out;
};

// A memory that a state to seek to keeps beside its savestate, as it seldom changes.
struct BesideRegion
{
  u8* data = nullptr;
  u32 size = 0;
  bool operator==(const BesideRegion&) const = default;
};
// For DoState of such a memory: true if a replay's state to seek to takes care of it (BesideScope),
// so it isn't written or read here. Always false in co-op.
bool KeepBeside(PointerWrap& p, u8* data, u32 size);

struct SeekLayout
{
  std::vector<BesideRegion> beside;
  std::vector<MachineImage::HostOnly> host_only;
};

// What a savestate gets in its lifetime depends on the computer or on how the game was run (with
// pictures or without) and can't reach the game. Two states are of the same moment of a run if all
// the rest is the same. It changes nothing in what is saved or loaded.
class HostOnlyScope
{
public:
  explicit HostOnlyScope(PointerWrap& p);
  ~HostOnlyScope();
  HostOnlyScope(const HostOnlyScope&) = delete;
  HostOnlyScope& operator=(const HostOnlyScope&) = delete;

private:
  PointerWrap& m_p;
  u32 m_begin;
};

// The same for bytes that `p` has already passed.
void MarkHostOnly(const PointerWrap& p, u32 offset, u32 size);

// Holds snapshots to that for its lifetime. Saving lists the memories; loading copies them from
// `beside`.
class BesideScope
{
public:
  explicit BesideScope(SeekLayout* save);
  explicit BesideScope(const std::vector<u8>& beside);
  ~BesideScope();
  BesideScope(const BesideScope&) = delete;
  BesideScope& operator=(const BesideScope&) = delete;
};

// A ring of snapshots keyed by frame number. Saving overwrites the oldest slot.
class SnapshotRing
{
public:
  explicit SnapshotRing(std::size_t slots);
  ~SnapshotRing();
  SnapshotRing(const SnapshotRing&) = delete;
  SnapshotRing& operator=(const SnapshotRing&) = delete;

  // Returns true when the save had to allocate (a slot's first use, or a bigger state).
  bool Save(Core::System& system, s64 frame);
  // Restores the snapshot taken at `frame`; false if missing or the state fails to restore.
  // Only call from the frame-boundary hook: snapshots resume at the hook's pc, so loading elsewhere
  // would run the boundary twice.
  bool Load(Core::System& system, s64 frame);
  bool Has(s64 frame) const;
  // Forgets every snapshot. Call while emulation is still running.
  void Reset(Core::System& system);
  // Like Reset, but keeps copy-on-write page heat and undo-log buffers warm so resuming rollback
  // after a parked period avoids a cold page-fault storm.
  void Pause(Core::System& system);
  // RamChecksum of the snapshot taken at `frame`, or nullopt if it is not in the ring.
  std::optional<u64> RamChecksum(s64 frame) const;
  // The same, hashed on a worker thread for a copy-on-write snapshot (Cow::StartChecksum): the
  // first call for `frame` starts it and returns nullopt, later calls return nullopt until it is
  // done, then the checksum once. Other snapshots, or when no worker can start, are hashed at once
  // as RamChecksum.
  std::optional<u64> RamChecksumAsync(s64 frame);

  // The non-RAM state from the most recent Save, for hashing and diagnostics.
  std::span<const u8> LastState() const;

  // Writes what Save would into `image`; call it from the frame-boundary hook. `scratch`, kept between captures, saves making room for the state every time.
  static bool Capture(Core::System& system, MachineImage* image,
                      Common::UniqueBuffer<u8>* scratch = nullptr);
  // Restores an image Capture made on this machine, without keeping it. Forgets every snapshot.
  bool RestoreImage(Core::System& system, const MachineImage& image);

private:
  struct Slot
  {
    s64 frame = -1;
    std::vector<u8> mem1;
    std::vector<u8> mem2;
    std::vector<u8> l1_cache;
    Common::UniqueBuffer<u8> state;
    std::size_t state_size = 0;
    // Copy-on-write snapshot id for MEM1/MEM2/FakeVMEM, or 0 when they are copied whole.
    u64 cow_id = 0;
    // Software UndoLog snapshot id for GameCube ARAM, or 0 when serialized in `state`.
    u64 aram_id = 0;
    u64 tmem_id = 0;
    // How `state` was serialized (SnapshotScope flags), so Load decodes it identically.
    bool ring_state = false;
    bool cow_fake_vmem = false;
    bool aram_undo = false;
    // The state holds a next-gen dual core stream snapshot (VideoCommon_IsStreamSnapshot) rather
    // than a full state; a load must read it the way it was written.
    bool stream = false;
  };

  Slot* Find(s64 frame);
  const Slot* Find(s64 frame) const;
  // Empties a slot; its copy-on-write pages merge into the previous snapshot.
  void Forget(Slot* slot, Core::System* system = nullptr);
  // Whether saves are copy-on-write; decided, and tracking armed, at the first save.
  bool UseCow(Core::System& system, bool* armed_now);

  std::vector<Slot> m_slots;
  std::size_t m_next = 0;
  std::size_t m_last = 0;
  std::optional<bool> m_cow;
  Core::System* m_system = nullptr;
  // The worker checksum in flight (RamChecksumAsync): its snapshot and frame (0, -1: none).
  u64 m_checksum_cow_id = 0;
  s64 m_checksum_frame = -1;
};

// XXH3 of MEM1 then MEM2: the checksum players compare to detect a desync.
u64 RamChecksum(std::span<const u8> mem1, std::span<const u8> mem2);

// The pad a GameCube port (0-based) reports to the game this frame: RawInputOverride without the
// reset bit. It fully replaces the host controller's status, so nothing local
// leaks into the emulated machine.
std::optional<GCPadStatus> InputOverride(int port);
// The session's pad, the test harness's, or a neutral pad during boot
// in a session. This is what YG_PADREC records.
std::optional<GCPadStatus> RawInputOverride(int port);
// Whether the player's base configuration maps the first port to the GameCube adapter.
bool UsesLocalGameCubeAdapter();
// Whether the local pad is read from it now. With no pad in its port 1, Dolphin's port 1 mapping is
// read instead.
bool ReadsLocalGameCubeAdapter();

// Any thread: this player pressed reset in a session. Their pad carries PAD_SYNCED_RESET for the
// next half second of sampled frames, and every machine holds the reset button on exactly the
// frames whose synced pads carry it. Link matches and solo runs only; elsewhere it is logged and
// dropped.
void RequestSyncedReset();

// Called by the game profile's frame-boundary hook once per frame. Runs in the host's
// floating-point mode and restores the guest's (from FPSCR) on exit.
void OnFrameBoundary(const Core::CPUThreadGuard& guard);
// At a boundary, on the CPU thread: how long the game itself held the shown frame that just ended
// past one video frame (Events::GameHeldMs; 0 for a re-run).
double LastFrameHeldMs();
}  // namespace Rollback
