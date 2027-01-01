// Copyright 2014 Dolphin Emulator Project
// SPDX-License-Identifier: GPL-2.0-or-later

#pragma once

#include <deque>
#include <memory>
#include <mutex>
#include <optional>
#include <span>
#include <string>
#include <thread>
#include <utility>
#include <vector>
#include "Common/Event.h"
#include "Common/Flag.h"
#include "Common/WorkQueueThread.h"
#include "Core/HW/GCMemcard/GCMemcard.h"
#include "Core/HW/GCMemcard/GCMemcardBase.h"

class PointerWrap;

class MemoryCard : public MemoryCardBase
{
public:
  MemoryCard(std::string filename, ExpansionInterface::Slot card_slot,
             u16 size_mbits = Memcard::MBIT_SIZE_MEMORY_CARD_2043);
  // A card that lives only in memory: no file is read or written. An Orca session's card,
  // formatted from the session's own values so it is the same on every machine, with optional
  // starting saves.
  MemoryCard(ExpansionInterface::Slot card_slot, u16 size_mbits, const Memcard::HeaderData& header,
             std::span<const Memcard::Savefile> initial_saves = {});
  ~MemoryCard() override;
  void FlushThread();
  void MakeDirty();
  // For a card that lives in memory: writes it whole to `path` whenever the game has saved. Call
  // KeepAtBoundary once per forward frame. A save counts once the card has stayed the same for
  // KEEP_AFTER_FRAMES, so that neither half of one nor a guess that is rolled back stays in the
  // file.
  void KeepIn(std::string path);
  void KeepAtBoundary();
  static constexpr int KEEP_AFTER_FRAMES = 30;

  std::span<u8> SessionBytesForRepair()
  {
    if (!m_filename.empty() || m_flush_thread.joinable())
      return {};
    // The first post-repair snapshot must hash the new content.
    m_rollback_hash = 0;
    return {m_memcard_data.get(), m_memory_card_size};
  }

  s32 Read(u32 src_address, s32 length, u8* dest_address) override;
  s32 Write(u32 dest_address, s32 length, const u8* src_address) override;
  void ClearBlock(u32 address) override;
  void ClearAll() override;
  void DoState(PointerWrap& p) override;

private:
  bool IsAddressInBounds(u32 address, u32 length) const
  {
    const u64 end_address = static_cast<u64>(address) + static_cast<u64>(length);
    return end_address <= static_cast<u64>(m_memory_card_size);
  }

  std::string m_filename;
  std::unique_ptr<u8[]> m_memcard_data;
  std::unique_ptr<u8[]> m_flush_buffer;
  std::thread m_flush_thread;
  std::mutex m_flush_mutex;
  Common::Event m_flush_trigger;
  Common::Flag m_dirty;
  u32 m_memory_card_size;
  std::string m_keep_path;
  // Frames since the card last changed, while that change isn't in the file.
  std::optional<int> m_unkept_frames;
  Common::AsyncWorkThread m_keeper;
  // Content-hash-keyed snapshots for rollback ring states so untouched cards copy 0 bytes per
  // frame and identical card bytes always produce the same ring state token.
  u64 m_rollback_hash = 0;
  std::deque<std::pair<u64, std::vector<u8>>> m_rollback_versions;
};
