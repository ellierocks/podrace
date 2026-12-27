// SPDX-License-Identifier: GPL-2.0-or-later
// The disc replaces libogc, including its stack. Run from a temporary gap below
// the apploader.
typedef unsigned int u32;
#define WORD(addr) (*(volatile u32*)(addr))

asm(".section .text.start,\"ax\"\n"
    ".global start\nstart:\n"
    "lis 1,0x811f\n"
    "b boot\n.previous");

static void stop(void)
{
  for (;;)
    ;
}

static void read_disc(u32 address, u32 length, u32 offset)
{
  volatile u32* di = (volatile u32*)0xcc006000;
  if ((address | length) & 31 || offset & 3 || !length || address < 0x80000000 ||
      address >= 0x81800000 || length > 0x81800000 - address ||
      (address < 0x81200000 && address + length > 0x81000000))
    stop();
  for (u32 p = address; p < address + length; p += 32)
    asm volatile("dcbi 0,%0" : : "r"(p) : "memory");
  asm volatile("sync" ::: "memory");
  di[0] = 0x54;
  di[2] = 0xa8000000;
  di[3] = offset >> 2;
  di[4] = length;
  di[5] = address & 0x1ffffff;
  di[6] = length;
  di[7] = 3;
  while (di[7] & 1)
    ;
  if (di[0] & 4)
    stop();
  for (u32 p = address; p < address + length; p += 32)
    asm volatile("icbi 0,%0" : : "r"(p) : "memory");
  asm volatile("sync; isync" ::: "memory");
}

static void report(const char* format, ...)
{
  (void)format;
}

typedef void (*Init)(void (*)(const char*, ...));
typedef int (*Next)(u32*, u32*, u32*);
typedef void (*Game)(void);
typedef Game (*Close)(void);
typedef void (*Entry)(Init*, Next*, Close*);

void boot(void)
{
  // The apploader uses sc after cache writeback. libogc has shut down, so
  // restore the IPL return stub before it can dispatch through a dead handler.
  WORD(0x80000c00) = 0x4c000064;
  asm volatile("dcbst 0,%0; sync; icbi 0,%0; sync; isync" : : "r"(0x80000c00) : "memory");
  WORD(0x800030f0) = 0;  // No saved region from a previous reset.
  WORD(0x80000020) = 0x0d15ea5e;
  WORD(0x80000028) = 0x01800000;
  WORD(0x80000030) = 0;
  WORD(0x80000034) = 0;
  WORD(0x800000cc) = 0;
  WORD(0x800000f8) = 162000000;
  WORD(0x800000fc) = 486000000;
  read_disc(0x81200000, 32, 0x2440);
  u32 entry = WORD(0x81200010);
  u32 size = WORD(0x81200014);
  u32 trailer = WORD(0x81200018);
  if (size > 0x100000 || trailer > 0x100000 || entry < 0x81200000 || entry >= 0x81200000 + size ||
      (entry & 3))
    stop();
  read_disc(0x81200000, (size + trailer + 31) & ~31u, 0x2460);
  Init init;
  Next next;
  Close close;
  ((Entry)entry)(&init, &next, &close);
  init(report);
  u32 address, length, offset;
  while (next(&address, &length, &offset))
    read_disc(address, length, offset);
  Game game = close();
  if (WORD(0x80025c0c) != 0x4800e4d5)
    stop();
  ((void (*)(void))SETUP)();
  game();
  stop();
}
