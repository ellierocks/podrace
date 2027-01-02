// SPDX-License-Identifier: GPL-2.0-or-later
// The part of zstd that unpacks, from the emulator's copy. The launcher packs (jump_pack.rs).
#pragma once
#define ZSTD_DISABLE_ASM 1
#define ZSTD_LEGACY_SUPPORT 0
#define ZSTD_NO_TRACE 1
#define ZSTD_TRACE 0
#define ZSTD_STRIP_ERROR_STRINGS 1
#define XXH_NAMESPACE ZSTD_
#define DEBUGLEVEL 0
#pragma GCC diagnostic push
#pragma GCC diagnostic ignored "-Wunused-function"
#include "../../Externals/zstd/zstd/lib/common/debug.c"
#include "../../Externals/zstd/zstd/lib/common/entropy_common.c"
#include "../../Externals/zstd/zstd/lib/common/error_private.c"
#include "../../Externals/zstd/zstd/lib/common/fse_decompress.c"
#include "../../Externals/zstd/zstd/lib/common/xxhash.c"
#include "../../Externals/zstd/zstd/lib/common/zstd_common.c"
#include "../../Externals/zstd/zstd/lib/decompress/huf_decompress.c"
#include "../../Externals/zstd/zstd/lib/decompress/zstd_ddict.c"
#include "../../Externals/zstd/zstd/lib/decompress/zstd_decompress.c"
#include "../../Externals/zstd/zstd/lib/decompress/zstd_decompress_block.c"
#pragma GCC diagnostic pop
