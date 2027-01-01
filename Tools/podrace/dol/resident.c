// SPDX-License-Identifier: GPL-2.0-or-later
#include "journal.h"
#include <stdbool.h>
typedef uint32_t u32;
typedef uint8_t u8;
#define MEM(a) (*(volatile u32*)(a))
// The game's functions, at the addresses in resident.ld
extern int EXILock(int channel, int device, void* unlocked);
extern int EXIUnlock(int channel);
extern int EXISelect(int channel, int device, int frequency);
extern int EXIDeselect(int channel);
extern u32 PADRead(volatile u8* pads);
extern void read_pads(void);
// The game's small data, which it keeps r13 at. Takes less code than a whole address. Only for code the
// game calls, not for a reset.
register u8* sda asm("r13");
#define SDA(a) (*(volatile u32*)(sda + (int)((a) - 0x8040fa40u)))

static inline u32 ticks(void)
{
  u32 t;
  asm volatile("mftb %0" : "=r"(t));
  return t;
}

// One EXI operation per step. Keep the game's EXI driver aware of ownership.
// Slot A and the disc have independent channels.
#ifdef MAILBOX
static volatile u32* const exi = (volatile u32*)0x800029e0;
#else
static volatile u32* const exi = (volatile u32*)0xcc006814;
#endif
#ifndef DIRECT
static void xfer(u32 value, u32 ctrl)
{
  exi[4] = value;
  exi[3] = ctrl;
}
#endif

#ifdef DIRECT
// The load test in the emulator: test-loads.py takes the blocks out of memory.
#define poll_card(s, library) (void)(s)
#define finish_write(s) (void)(s)
static u8 fault;
#else
// SPI uses CRC7 on the five command bytes and CRC16-CCITT on the data.
static u32 command_crc(u32 sector)
{
  u8 crc = 0;
  for (int i = 4; i >= 0; i--)
  {
    u8 x = i == 4 ? 0x58 : sector >> (i * 8);
    for (int bit = 0; bit < 8; bit++)
    {
      crc <<= 1;
      if ((x ^ crc) & 0x80)
        crc ^= 9;
      x <<= 1;
    }
  }
  return ((crc << 1) | 1) & 255;
}

static u32 data_crc(const Block* b)
{
  uint16_t crc = 0;
  for (int i = 0; i < 512; i++)
  {
    u8 x = (crc >> 8) ^ ((const u8*)b)[i];
    x ^= x >> 4;
    crc = (crc << 8) ^ (x << 12) ^ (x << 5) ^ x;
  }
  return crc;
}

// Attempts at the current block that failed, and the phase the last one failed in. Writing a sector
// again is harmless, so a bad answer only ends the recording if they keep coming or the queue fills.
static u8 tries, fault;

// One step of a block write. Without the game's EXI library, in a reset, it selects the card itself.
__attribute__((noinline)) static void poll_card(State* s, bool library)
{
  if (s->saved == s->produced || (s->error && !s->phase))
    return;
  Block* block = RING + s->saved % BLOCKS;
  if (s->limit >= SECTORS || s->saved >= s->limit || s->guard != ~s->sector)
  {
    s->error = 1;
    if (s->phase)
      goto release;
    return;
  }
  // Card gone. Before a write, the library's probe looks for it.
  if (s->phase && (exi[0] & 0x1800) != 0x1000)
    goto fail;
  if (exi[3] & 1)
  {
    if (s->phase && ++s->timeout >= 60)
      goto fail;
    return;
  }
  u32 r = exi[4] >> 24;
  u32 sector = s->sector + s->saved;
  switch (s->phase)
  {
  case 0:
#ifndef MAILBOX
    if (!library)
      exi[0] = (exi[0] & 0x405) | 0xc0;
    else if (!EXILock(1, 0, 0))
      return;
    else if (!EXISelect(1, 0, 4))
      goto fail;
#endif
    xfer(~0u, 0x31);  // Leading 0xff clocks before CMD24
    break;
  case 1:
    xfer(0x58000000 | (sector >> 8), 0x35);  // SDHC CMD24
    break;
  case 2:
    xfer((sector << 24) | (command_crc(sector) << 16), 0x15);
    break;
  case 3:
  case 7:
    xfer(~0u, 1);
    break;
  case 4:
    if ((r & 0x80) && ++s->timeout < 16)
      goto poll;
    if (r)
      goto fail;
    xfer(0xfffe0000, 0x15);
    break;
  case 5:
    for (int i = 0; i < 512; i += 32)
      asm volatile("dcbst 0,%0" : : "r"((u32)block + i) : "memory");
    asm volatile("sync" ::: "memory");
    exi[1] = (u32)block & 0x1ffffff;
    exi[2] = 512;
    exi[3] = 7;
    break;
  case 6:
    xfer(data_crc(block) << 16, 0x15);
    break;
  case 8:
    if ((r & 0x10) && ++s->timeout < 16)
      goto poll;
    if ((r & 31) != 5)
      goto fail;
    xfer(~0u, 1);
    break;
  case 9:
    if (r != 0xff)
    {
      if (++s->timeout < 120)
        goto poll;
      goto fail;
    }
    s->saved++;
    tries = fault = 0;
    goto release;
  }
  s->timeout = 0;
  ++s->phase;
  return;
poll:
  xfer(~0u, 1);
  return;
fail:
  fault = s->phase + !s->phase;
  if (++tries >= 60)
    s->error = fault;
release:
#ifdef MAILBOX
  (void)library;
#else
  if (library)
  {
    EXIDeselect(1);
    EXIUnlock(1);
  }
  else
    exi[0] &= 0x405;
#endif
  s->phase = 0;
}

// A reset can come in the middle of a block. The card still waits for the rest and would take the next
// command for data, so finish the block before the game starts again and sets up EXI. Write the others
// too, for an empty queue while it boots.
static void finish_write(State* s)
{
  tries = 0;
  u32 start = ticks();
  bool late = false;
  while (s->phase || (s->saved != s->produced && !s->error && !tries && !late))
  {
    // Up to 250 ms, the longest a card may be busy. Most blocks take under one.
    late = ticks() - start > 10125000;
    if (late)
      s->timeout = 120;
    else if (s->phase == 9 || (exi[3] & 1))
      s->timeout = 0;
    poll_card(s, false);
  }
}

#endif

static u8 (*const raw)[12] = (void*)0x800029c0;
#ifndef SCRIPT  // The scripted test has no picture, and needs the room.
__attribute__((noinline)) static void draw_status(State* s)
{
  u32 err = s->error, stopped = s->stopped, held = s->held;
  if (!(held | stopped | err))
    return;
  // The game draws over the bar every frame, so it flickers. After an error, show it for ten seconds and
  // then only while the stop buttons are held.
  if (err)
  {
    if (held >= 600 && (raw[0][1] & 0x74) != 0x74)
      return;
    s->held = held + 1;
  }
  u32 wpl = (*(volatile uint16_t*)0xcc002048 >> 8) & 0x7f;
  if (wpl - 20u > 28u)
    return;
  u32 stride = wpl * 8;
  u32 fill = stopped || err ? 90 : held;
  u32 color = err ? 0x515a51f0u
                  : (stopped && s->saved == s->produced && !s->phase ? 0x91369122u : 0xd210d292u);
  u32 reg = MEM(0xcc00201c);
  u32 phys = (reg & 0x10000000u) ? ((reg & 0xffffffu) << 5) : (reg & 0x01ffffe0u);
  if (phys - 0x3100u > 0x01600000u)
    return;
  // The game has one framebuffer.
  volatile u32* fb = (volatile u32*)(0xc0000000u | phys) + 40 * stride + 24;
  for (u32 y = 0; y < 16; y++, fb += stride)
  {
    u32 top = !y || y == 15;
    fb[0] = fb[91] = 0xeb80eb80u;
    for (u32 x = 1; x <= 90; x++)
      fb[x] = top ? 0xeb80eb80u : (x <= fill ? color : 0x10801080u);
    if (err && y - 4u < 8u)
      for (u32 t = 0; t < err; t++)
        fb[3 + t * 8] = 0xeb80eb80u;
  }
}
#endif

static void commit(State* s, Block* b)
{
  b->length = s->frame - b->first;
  b->crc = block_crc(b);
  asm volatile("sync" ::: "memory");
  ++s->produced;
}

#ifdef SCRIPT
enum
{
#ifdef ATTEMPTS
  RESET = 2600,
  RESET_AGAIN = 8600
#else
  RESET = 8450  // Just after the save, like a runner after an episode
#endif
};
#endif
#ifdef TEST_STARTS
#include "load-test.h"
#endif
static u32 pad_read(volatile u8* pads)
{
  u32 result = PADRead(pads);
#ifdef SCRIPT
#ifdef ATTEMPTS
  u32 f = STATE->frame;
#else
  u32 f = STATE->frame + (STATE->boot ? 8900 - RESET : 0);
#endif
#include "script.h"
#endif
#ifdef TEST_STARTS
  load_test_pads(pads);
#endif
  for (int i = 0; i < 24; i++)
    ((u8*)raw)[i] = pads[i];
  return result;
}

// DVDLowRead has saved LR and still has the request size in r4 and byte offset in r5. r8 and r9 are
// volatile scratch. Replay the displaced mr-equivalent without altering CR.
// No DI access, waits, calls or journal writes in the SDK's read path.
extern void count_read(void);
volatile u32 dvd_totals[3];
static u8 timing;
asm(".global count_read\ncount_read:\n"
    "lis 8,dvd_totals@ha\n lwz 9,dvd_totals@l(8)\n addi 9,9,1\n stw 9,dvd_totals@l(8)\n"
    "lwz 9,dvd_totals+4@l(8)\n add 9,9,4\n stw 9,dvd_totals+4@l(8)\n"
    "stw 5,dvd_totals+8@l(8)\n addi 25,4,0\n blr");

#ifdef MAILBOX
static Step last;
#else
// The test mailbox occupies this otherwise unused 32-byte slot before RING.
#define last (*(Step*)0x800029e0)
#endif
static u32 used;
static void record(State* s, u32 rng)
{
  u32 queued = SDA(0x80408e80);
  u32 busy = queued != 0;
  u32 job = (SDA(0x80408e7c) - queued) & 15;
  u32 retraces = SDA(0x8040a3f0);
  u32 lag = SDA(0x80408fb0);
  u32 load = busy | ((SDA(0x804093e4) != 0) << 1) | (job << 2) | ((lag > 2 ? 2 : lag) << 6);
  // Leave the loader the whole CPU while there is room to wait.
  if (!busy || s->phase || s->stopped || s->produced - s->saved >= BLOCKS / 2)
    poll_card(s, true);
  if (s->error || s->stopped)
    return;
  if (s->produced - s->saved >= BLOCKS || s->produced >= s->limit)
  {
    s->error = fault ? fault : 10;
    return;
  }
  Block* b = RING + s->produced % BLOCKS;
  u32 level = SDA(0x804093ac), target = SDA(0x804093b0);
  u8 music = *(volatile u8*)0x803e02a1;
  if (b->seq != s->produced || b->magic != DATA)
  {
    b->magic = DATA;
    b->seq = s->produced;
    b->run = s->run;
    b->first = s->frame;
    b->count = 0;
    used = 0;
    b->flags = 2 | NO_MOVIE;
    b->boot = s->boot;
    b->level = level;
    b->timing = timing;
    b->snapshots = 0;
    b->busy = busy;
    b->music = music;
    b->rng = rng;
    b->random = SDA(0x80407b48);
    b->seed = SDA(0x80409134);
    b->cost = s->cost;
    for (int i = 0; i < 2; i++)
    {
#ifndef TEST_STARTS  // Nobody plays a load test back, and the script needs the room.
      u32 obj = MEM(0x801d5338 + 4 * i);
#endif
      b->positions[i] = 0;
      b->hearts[i] = 255;
#ifndef TEST_STARTS
      if (obj - 0x80003100u <= 0x017fbf00u && !(obj & 3))
      {
        b->positions[i] = MEM(obj + 0x6c) ^ MEM(obj + 0x70) ^ MEM(obj + 0x74);
        u32 owner = MEM(obj + 0xeec);
        if (owner - 0x80003100u <= 0x017fc700u && !(owner & 3))
          b->hearts[i] = *(volatile u8*)(owner + 0x7d7);
      }
#endif
    }
  }
  Step next;
  Step* f = &next;
  f->level = level;
  f->target = target;
  f->load = load;
#ifdef TEST_STARTS
  u32 published = 0;
  for (int i = 0; i < 2; i++)
    f->animations[i] = 0;
  f->card = SDA(0x8040a434);
  for (int i = 0; i < 8; i++)
    f->pushes[i] = 0;
#else
  // While the game goes on, the loader adds a model's texture animations, then the model of a
  // streamed character, and only then reports the job done.
  int streaming = SDA(0x8040907c);
  u32 published = 0;
  u32 models = SDA(0x80408df0);
  if ((u32)streaming < 256 && models - 0x80003100u <= 0x017fcee0u && !(models & 3))
  {
    u32 table = MEM(models + 28);
    if (table - 0x80003100u <= 0x017fcd00u && !(table & 1))
      published = ((volatile int16_t*)table)[streaming] != -1;
  }
  u32 animations = SDA(0x80407bf4) >> 4;
  f->animations[0] = animations >> 8;
  f->animations[1] = animations;
  f->card = SDA(0x8040a434);
  for (int i = 0; i < 8; i++)
    f->pushes[i] = ((volatile u8*)PUSHES)[i];
#endif
  // Two threads show loading screens, so the count jumps about there and means nothing.
  if (busy || retraces > 3)
    retraces = busy ? 1 : 3;
  f->music = (music != 0) | (retraces << 1) | (published << 3) | ((SDA(0x804080f8) & 7) << 4) |
             ((SDA(0x8040a770) != 0) << 7);
  for (int p = 0; p < 2; p++)
  {
    const volatile u8* pad = raw[p];
    for (int j = 0; j < 8; j++)
      f->pads[p][j] = pad[10] ? 0 : pad[j];
    if (pad[10])
      f->pads[p][0] = 0x80;
    else
    {
      f->pads[p][0] &= 0x1f;
      f->pads[p][1] &= 0x7f;
    }
  }
#ifdef SCRIPT
  if (s->frame >= 8900 && s->frame < 8930)
    f->pads[0][0] |= 0x40;
#endif
  if (!(MEM(0xcc003000) & 0x10000))
    f->pads[0][0] |= 0x40;
  ++s->frame;
  s->held = (f->pads[0][1] & 0x74) == 0x74 ? s->held + 1 : 0;
#ifdef TEST_STARTS
  if (test.finished)
    s->held = 90;
#endif
  if (s->held >= 90)
  {
    s->stopped = 1;
    b->flags |= 1;
  }
  // A held pad costs nothing until the heartbeat, even on a long loading screen.
  u32 mask = b->count ? 0 : TICK;
  for (u32 i = 0; i < sizeof(Step); i++)
    if (!b->count || ((u8*)f)[i] != ((u8*)&last)[i])
    {
      mask |= 1u << i;
      // Pads need no time of their own.
      if (i < 4 || (i >= 20 && i < 23))
        mask |= TICK;
    }
  if (mask)
  {
    u8* out = b->events + used;
    u32 tick = ticks();
    if ((mask & 2) || ((load ^ last.load) & 3))
    {
      u32* totals = b->totals + PAYLOAD / 4 - 3 * ++b->snapshots;
      totals[0] = dvd_totals[0];
      totals[1] = dvd_totals[1];
      totals[2] = dvd_totals[2];
    }
    *out++ = s->frame - 1 - b->first;
    for (int i = 24; i >= 0; i -= 8)
      *out++ = mask >> i;
    if (mask & TICK)
      for (int i = 24; i >= 0; i -= 8)
        *out++ = tick >> i;
    for (u32 i = 0; i < sizeof(Step); i++)
      if (mask >> i & 1)
        *out++ = ((u8*)f)[i];
    used = out - b->events;
    ++b->count;
    last = next;
  }
  u32 steps = s->frame - b->first;
  if (used + 12 * b->snapshots > PAYLOAD - EVENT - 12 || (!busy && steps >= 90) ||
      steps >= STEPS || s->stopped)
    commit(s, b);
}

__attribute__((section(".text.start"))) void hook(void)
{
  // Showing the frame can draw a random number, and playback looks before that.
  u32 rng = SDA(0x80407b40);
  read_pads();
#ifdef CONTROL_RUN
  // Same scripted pad and reset. Only log loader edges, without the journal or
  // EXI.
  u32 busy = SDA(0x80408e80) != 0;
  if (busy != STATE->held && STATE->produced < 384)
  {
    MEM(0x80002a00 + STATE->produced * 4) = STATE->frame;
    ++STATE->produced;
    STATE->held = busy;
  }
  ++STATE->frame;
  (void)rng;
  return;
#endif
  u32 start = ticks();
  State* s = STATE;
  asm("" : "+r"(s));  // Keep it in a register.
  record(s, rng);
#ifdef TEST_STARTS
  load_test_step(TEST_STARTS);
#endif
  u32 elapsed = ticks() - start;
  if (elapsed > s->cost)
    s->cost = elapsed;
#ifndef SCRIPT
  draw_status(s);
#endif
}

typedef struct
{
  u32 addr, original;
  void (*dest)(void);
} Patch;
static bool patch(const Patch* p)
{
  u32 addr = p->addr;
  if (MEM(addr) != p->original)
    return false;
  u32 word = (u32)p->dest;
  if (word >> 31)  // A function to call, or else the new word itself
    word = 0x48000001 | ((word - addr) & 0x03fffffc);
  MEM(addr) = word;
  asm volatile("dcbst 0,%0; sync; icbi 0,%0; sync; isync" : : "r"(addr) : "memory");
  return true;
}

extern void wrap(void);
extern void pushes(void);
#ifdef SCRIPT
static int reset_button(void)
{
#ifdef ATTEMPTS
  if (STATE->frame - RESET_AGAIN < 30)
    return true;
#endif
  return STATE->frame >= RESET && STATE->frame < RESET + 30;
}
#endif
static const Patch patches[] = {
#ifdef SCRIPT
    {0x800385ec, 0x48128ea1, (void (*)(void))reset_button},
#endif
    {0x800341b0, 0x4813acd9, (void (*)(void))pad_read},
    {0x80025c0c, 0x4800e4d5, hook},
#ifndef TEST_STARTS
    {0x80129c48, 0x80c10430, pushes},
    {0x80129c68, 0x80c10430, pushes},
#endif
    {0x8015f244, 0x3860001c, wrap},
    // The title screen's movie returns at once (blr), as in Podrace's own patches.
    {0x8010ca18, 0x9421ffc0, (void (*)(void))0x4e800020},
    // The SDK's default sampling rate for controllers on NTSC: every 246 lines, twice a field. The game
    // reads them once a frame, as late as its drawing makes it, so what it gets can be most of a frame
    // old. Use the SDK's own 1 ms rate instead, every 14 lines and 19 times. No interrupts come with it.
    {0x801f5b40, 0x00f60200, (void (*)(void))0x000e1300},
#ifndef CONTROL_RUN
    {0x8016b5fc, 0x3b240000, count_read},  // Last, for its result
#endif
};
static const Patch reboot = {0x8130402c, 0x3860001c, wrap};
static void install(void)
{
  // When slot B's device was first seen, which outlives a reset. The SDK asks a device it has seen for
  // its ID as it starts, and an SD card takes the zeros it sends for a broken command.
  MEM(0x800030c4) = 0;
  asm volatile("dcbst 0,%0" : : "r"(0x800030c4) : "memory");
  for (u32 i = 0; i < sizeof(patches) / sizeof(patches[0]); i++)
    timing = patch(&patches[i]);
}

// The SDK reloads its own text. Keep the original close callback in low memory
// and wrap the stack slot that survives that reload.
u32 finish_boot(void)
{
  State* s = STATE;
  asm("" : "+r"(s));
  u32 entry = ((u32 (*)(void))s->close)();
  if (s->produced - s->saved < BLOCKS && !s->error)
  {
    Block* b = RING + s->produced % BLOCKS;
    if (b->magic == DATA && b->seq == s->produced)
      commit(s, b);
  }
  finish_write(s);
  if (entry == 0x81300000 && patch(&reboot))
    return entry;
  ++s->boot;
  install();
  return entry;
}
asm(".text\n.global wrap\nwrap:\n"
    "lwz 3,200(1)\n lis 4,0x8000\n stw 3,0x29bc(4)\n"
    "lis 3,finish_boot@ha\n addi 3,3,finish_boot@l\n stw 3,200(1)\n"
    "li 3,28\n blr");
#ifndef TEST_STARTS
// The game pushes apart characters that overlap, and reads which of them may move from a list on the
// stack that it never fills in. So what an interrupt left there decides. Note which of the r4 words
// are not zero. The caller has saved LR and needs only r1, r4 and r9 kept, and the list in r6.
asm(".global pushes\npushes:\n"
    "lwz 6,1072(1)\n cmpwi 4,0\n blelr\n mtctr 4\n slwi 10,4,2\n add 10,10,6\n"
    "li 7,0\n li 8,0\n"
    "1: lwzu 0,-4(10)\n addic 0,0,-1\n adde 7,7,7\n adde 8,8,8\n bdnz 1b\n"
    "lis 10,0x8000\n stw 8,0x29d8(10)\n stw 7,0x29dc(10)\n blr");
#endif
__attribute__((section(".text.init"))) void setup(void)
{
#ifdef MAILBOX
  exi[3] = 0;
  exi[0] = 0x1000;
#endif
  PUSHES[0] = PUSHES[1] = 0;
  install();
}
