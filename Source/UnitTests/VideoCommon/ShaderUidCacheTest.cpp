// Copyright 2026 Podrace
// SPDX-License-Identifier: GPL-2.0-or-later

#include <array>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <vector>

#include <gtest/gtest.h>

#include "VideoCommon/GXPipelineTypes.h"
#include "VideoCommon/TextureConverterShaderGen.h"

namespace
{
std::vector<u8> ReadFileBytes(const std::filesystem::path& path)
{
  std::ifstream in(path, std::ios::binary);
  return std::vector<u8>(std::istreambuf_iterator<char>(in), {});
}

std::filesystem::path SeedDir()
{
  const std::filesystem::path rel = std::filesystem::path("Data") / "Sys" / "Orca" / "ShaderUIDs";
  if (std::filesystem::exists(rel))
    return rel;
  const std::filesystem::path parent_rel = std::filesystem::path("..") / rel;
  if (std::filesystem::exists(parent_rel))
    return parent_rel;
  return std::filesystem::path(__FILE__).parent_path().parent_path().parent_path().parent_path() /
         rel;
}

TEST(ShaderUidCache, EfbCopyUidIsFiveBytesAndMatchesSeed)
{
  static_assert(sizeof(TextureConversionShaderGen::UidData) == 5);

  const auto bytes = ReadFileBytes(SeedDir() / "GL5E4F.efbcopy.uidcache");
  ASSERT_GE(bytes.size(), 12u);
  u32 header[3] = {};
  std::memcpy(header, bytes.data(), sizeof(header));
  EXPECT_EQ(header[0], 0x59504345u);  // ECPY
  EXPECT_EQ(header[1], 1u);
  EXPECT_EQ(header[2], sizeof(TextureConversionShaderGen::UidData));
  EXPECT_EQ((bytes.size() - 12u) % sizeof(TextureConversionShaderGen::UidData), 0u);
  EXPECT_GT((bytes.size() - 12u) / sizeof(TextureConversionShaderGen::UidData), 0u);
}

TEST(ShaderUidCache, PortablePipelineUidRoundTripsShippedSeed)
{
  const auto bytes = ReadFileBytes(SeedDir() / "GL5E4F.uidcache");
  ASSERT_GE(bytes.size(), 8u);
  constexpr size_t HEADER_SIZE = 8;
  ASSERT_EQ((bytes.size() - HEADER_SIZE) % VideoCommon::PORTABLE_GX_PIPELINE_UID_SIZE, 0u);

  const size_t count = (bytes.size() - HEADER_SIZE) / VideoCommon::PORTABLE_GX_PIPELINE_UID_SIZE;
  ASSERT_GT(count, 0u);

  for (size_t i = 0; i < count; ++i)
  {
    std::array<u8, VideoCommon::PORTABLE_GX_PIPELINE_UID_SIZE> raw{};
    std::memcpy(raw.data(), bytes.data() + HEADER_SIZE + i * raw.size(), raw.size());

    VideoCommon::SerializedGXPipelineUid unpacked;
    ASSERT_TRUE(VideoCommon::UnpackSerializedGXPipelineUid(raw, unpacked)) << "record " << i;

    std::array<u8, VideoCommon::PORTABLE_GX_PIPELINE_UID_SIZE> repacked{};
    VideoCommon::PackSerializedGXPipelineUid(unpacked, repacked);
    EXPECT_EQ(repacked, raw) << "round-trip mismatch on record " << i;

#if !defined(_MSC_VER)
    // On GCC/Clang the native packed struct matches format 9 byte for byte.
    static_assert(sizeof(VideoCommon::SerializedGXPipelineUid) ==
                  VideoCommon::PORTABLE_GX_PIPELINE_UID_SIZE);
    std::array<u8, VideoCommon::PORTABLE_GX_PIPELINE_UID_SIZE> native_bytes{};
    std::memcpy(native_bytes.data(), &unpacked, native_bytes.size());
    EXPECT_EQ(native_bytes, raw) << "native layout mismatch on record " << i;
#endif
  }
}

TEST(ShaderUidCache, UnpackRejectsInvalidOrLegacyMsvcRecords)
{
  // A zeroed record has num_values == 0, which is invalid.
  std::array<u8, VideoCommon::PORTABLE_GX_PIPELINE_UID_SIZE> zero{};
  VideoCommon::SerializedGXPipelineUid out;
  EXPECT_FALSE(VideoCommon::UnpackSerializedGXPipelineUid(zero, out));

  // Take a real seed record and corrupt num_values to an MSVC-padded stage size.
  const auto bytes = ReadFileBytes(SeedDir() / "GL5E4F.uidcache");
  ASSERT_GE(bytes.size(), 8u + VideoCommon::PORTABLE_GX_PIPELINE_UID_SIZE);
  std::array<u8, VideoCommon::PORTABLE_GX_PIPELINE_UID_SIZE> bad{};
  std::memcpy(bad.data(), bytes.data() + 8, bad.size());
  const u32 bad_num_values = 20 + 20 * 2;
  std::memcpy(bad.data() + 273, &bad_num_values, sizeof(bad_num_values));
  EXPECT_FALSE(VideoCommon::UnpackSerializedGXPipelineUid(bad, out));
}
}  // namespace
