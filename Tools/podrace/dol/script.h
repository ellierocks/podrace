  // Frames count from the first pad read and carry across a reset.
  static const struct
  {
    uint16_t from, value;
    uint8_t frames;
    // Bit 15 of from selects stick coordinates instead of buttons.
  } __attribute__((packed)) keys[] = {
#ifdef ATTEMPTS
      // Three attempts: a reset in the Diner, one in Negotiations, then a last short one.
      {1100, 0x0100, 4},
      {2110 | 0x8000, 0x285a, 110},
      // Reset at RESET. New Game is selected again on the blank card.
      {3820, 0x0100, 4},
      {4830 | 0x8000, 0x285a, 110},
      {5010 | 0x8000, 0x5a00, 60},
      {5070 | 0x8000, 0x5a, 90},
      {5220, 0x0100, 4},
      {5520, 0x1000, 4},
      {8320 | 0x8000, 0x5a00, 30},
      {8350 | 0x8000, 0xa6, 40},
      {8400, 0x0100, 4},
      {8440, 0x0400, 4},
      {8480 | 0x8000, 0xa600, 40},
      // Reset at RESET_AGAIN.
      {9820, 0x0100, 4},
      {10830 | 0x8000, 0x285a, 110},
      {11300, 0x0074, 100},
#else
      // Blank slot A: New Game is selected.
      {1100, 0x0100, 4},
      // Diner: collect 110 studs, Episode I door, Chapter 1 door, Story.
      {2110 | 0x8000, 0x285a, 110},
      {2290 | 0x8000, 0x5a00, 60},
      {2350 | 0x8000, 0x5a, 90},
      {2500, 0x0100, 4},
      // Skip the crawl. The cutscenes play in full; Negotiations starts near 5560.
      {2800, 0x1000, 4},
      // Move, jump and swing.
      {5600 | 0x8000, 0x5a00, 30},
      {5630 | 0x8000, 0xa6, 40},
      {5680, 0x0100, 4},
      {5720, 0x0400, 4},
      {5740, 0x0400, 4},
      {5760 | 0x8000, 0xa600, 40},
      {5800 | 0x8000, 0x5a, 40},
      // Pause, Dexter's Diner, Yes.
      {5860, 0x1000, 4},
      {5900, 0x0004, 4},
      {5940, 0x0004, 4},
      {5980, 0x0004, 4},
      {6020, 0x0004, 4},
      {6060, 0x0100, 4},
      {6120, 0x0008, 4},
      {6160, 0x0100, 4},
      // Leave the Episode I room and walk to the shop.
      {6660 | 0x8000, 0xa600, 45},
      {6705 | 0x8000, 0x5a, 70},
      {6860 | 0x8000, 0xa6, 52},
      {6930 | 0x8000, 0x7f00, 141},
      {7071 | 0x8000, 0x487f, 30},
      {7101 | 0x8000, 0x7fe4, 10},
      {7111 | 0x8000, 0x287f, 60},
      // Hints: buy a locked one for 20 studs, then leave to open the save menu.
      {7280, 0x0100, 4},
      {7420, 0x0002, 4},
      {7460, 0x0002, 4},
      {7500, 0x0002, 4},
      {7560, 0x0100, 4},
      {7640, 0x0800, 6},
      {7720, 0x0800, 6},
      // Create the file, Game 1, confirm. The save ends near 8405.
      {7840, 0x0008, 4},
      {7880, 0x0100, 4},
      {8220, 0x0100, 5},
      {8320, 0x0008, 4},
      {8360, 0x0100, 4},
      // Reset is held for 30 steps from RESET. Later steps count as if that were 8900.
      // Load Game, Game 1, confirm.
      {10120, 0x0100, 4},
      {10240, 0x0100, 4},
      {10360, 0x0008, 4},
      {10400, 0x0100, 4},
      // Walk into Episode I again, then hold L+R+Z+Down to finish the recording.
      {11110 | 0x8000, 0x285a, 110},
      {11300, 0x0074, 100},
#endif
  };
  for (u32 i = 0; i < sizeof(keys) / sizeof(keys[0]); i++)
  {
    if (f - (keys[i].from & 0x7fff) >= keys[i].frames)
      continue;
    u32 at = keys[i].from & 0x8000 ? 2 : 0;
    pads[at] = keys[i].value >> 8;
    pads[at + 1] = keys[i].value;
  }
