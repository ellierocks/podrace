// SPDX-License-Identifier: GPL-2.0-or-later

#include <algorithm>
#include <cstring>
#include <span>

#include <gtest/gtest.h>

// gtest's TEST macro conflicts with the emitter's TEST method. The tests below use GTEST_TEST.
#undef TEST

#include "Common/CommonTypes.h"
#include "Common/MemoryUtil.h"
#include "Common/x64Emitter.h"

#ifdef __linux__
#include <vector>

#include <sys/mman.h>
#include <unistd.h>
#endif

namespace
{
constexpr size_t PAGES = 64 * 1024;  // Whole pages on every system.

class TestBlock : public Gen::X64CodeBlock
{
public:
  std::span<u8> Space() { return {region, region_size}; }

  // Code that returns `value`.
  int (*Emit(u32 value))()
  {
    const u8* const start = GetCodePtr();
    MOV(32, R(Gen::EAX), Gen::Imm32(value));
    RET();
    return reinterpret_cast<int (*)()>(const_cast<u8*>(start));
  }
};

bool HoldsOnly(std::span<const u8> space, u8 value)
{
  return std::ranges::all_of(space, [value](u8 byte) { return byte == value; });
}
}  // namespace

GTEST_TEST(CodeBlock, ClearLeavesNoOldCodeAndKeepsChildren)
{
  TestBlock parent;
  TestBlock child;
  parent.AllocCodeSpace(16 * PAGES);
  parent.AddChildCodeSpace(&child, 4 * PAGES);

  // Old code at the start and, as in a free range, far into the space.
  parent.Emit(1);
  const std::span<u8> space = parent.Space();
  parent.SetCodePtr(space.data() + 9 * PAGES, space.data() + space.size());
  parent.Emit(2);
  const auto kept = child.Emit(3);

  parent.ClearCodeSpace();
  EXPECT_TRUE(HoldsOnly(space, space[0]));
  EXPECT_TRUE(space[0] == 0 || space[0] == 0xCC);
  EXPECT_EQ(parent.GetCodePtr(), space.data());
  EXPECT_EQ(kept(), 3);

  // It can be written and run again, all the way to the end.
  EXPECT_EQ(parent.Emit(4)(), 4);
  parent.SetCodePtr(space.data() + space.size() - 16, space.data() + space.size());
  EXPECT_EQ(parent.Emit(5)(), 5);
  parent.FreeCodeSpace();
}

GTEST_TEST(CodeBlock, ClearFillsASpaceThatSharesAPage)
{
  TestBlock parent;
  TestBlock child;
  parent.AllocCodeSpace(2 * PAGES);
  parent.AddChildCodeSpace(&child, PAGES + 100);
  const auto kept = child.Emit(1);

  parent.Emit(2);
  parent.ClearCodeSpace();
  EXPECT_TRUE(HoldsOnly(parent.Space(), 0xCC));
  EXPECT_EQ(kept(), 1);
  EXPECT_EQ(parent.Emit(3)(), 3);
  parent.FreeCodeSpace();
}

GTEST_TEST(CodeBlock, DiscardedPagesAreEmpty)
{
  void* const memory = Common::AllocateMemoryPages(4 * PAGES);
  std::memset(memory, 0x55, 4 * PAGES);
  u8* const bytes = static_cast<u8*>(memory);

  // Never part of a page.
  EXPECT_FALSE(Common::DiscardMemoryPages(bytes + 1, PAGES, false));
  EXPECT_FALSE(Common::DiscardMemoryPages(bytes, PAGES + 1, false));
  EXPECT_TRUE(HoldsOnly({bytes, 4 * PAGES}, 0x55));

  if (Common::DiscardMemoryPages(bytes + PAGES, 2 * PAGES, false))
  {
#ifdef __linux__
    std::vector<unsigned char> resident(2 * PAGES / sysconf(_SC_PAGESIZE));
    ASSERT_EQ(mincore(bytes + PAGES, 2 * PAGES, resident.data()), 0);
    EXPECT_TRUE(std::ranges::none_of(resident, [](unsigned char page) { return page & 1; }));
#endif
    EXPECT_TRUE(HoldsOnly({bytes + PAGES, 2 * PAGES}, 0));
  }
  EXPECT_TRUE(HoldsOnly({bytes, PAGES}, 0x55));
  EXPECT_TRUE(HoldsOnly({bytes + 3 * PAGES, PAGES}, 0x55));
  Common::FreeMemoryPages(memory, 4 * PAGES);
}
