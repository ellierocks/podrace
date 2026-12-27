  // Frames count from the first pad read and carry across a reset.
  static const struct
  {
    uint16_t from, buttons;
    uint8_t frames;
    signed char x, y;
  } __attribute__((packed)) keys[] = {
      // Blank slot A: New Game is selected.
      {1100, 0x0100, 4, 0, 0},
      // Diner: collect 110 studs, Episode I door, Chapter 1 door, Story.
      {2110, 0x0000, 110, 40, 90},
      {2290, 0x0000, 60, 90, 0},
      {2350, 0x0000, 90, 0, 90},
      {2500, 0x0100, 4, 0, 0},
      // Skip the crawl. The cutscenes play in full; Negotiations starts near 5560.
      {2800, 0x1000, 4, 0, 0},
      // Move, jump and swing.
      {5600, 0x0000, 30, 90, 0},
      {5630, 0x0000, 40, 0, -90},
      {5680, 0x0100, 4, 0, 0},
      {5720, 0x0400, 4, 0, 0},
      {5740, 0x0400, 4, 0, 0},
      {5760, 0x0000, 40, -90, 0},
      {5800, 0x0000, 40, 0, 90},
      // Pause, Dexter's Diner, Yes.
      {5860, 0x1000, 4, 0, 0},
      {5900, 0x0004, 4, 0, 0},
      {5940, 0x0004, 4, 0, 0},
      {5980, 0x0004, 4, 0, 0},
      {6020, 0x0004, 4, 0, 0},
      {6060, 0x0100, 4, 0, 0},
      {6120, 0x0008, 4, 0, 0},
      {6160, 0x0100, 4, 0, 0},
      // Leave the Episode I room and walk to the shop.
      {6660, 0x0000, 45, -90, 0},
      {6705, 0x0000, 70, 0, 90},
      {6860, 0x0000, 52, 0, -90},
      {6930, 0x0000, 141, 127, 0},
      {7071, 0x0000, 30, 72, 127},
      {7101, 0x0000, 10, 127, -28},
      {7111, 0x0000, 60, 40, 127},
      // Hints: buy a locked one for 20 studs, then leave to open the save menu.
      {7280, 0x0100, 4, 0, 0},
      {7420, 0x0002, 4, 0, 0},
      {7460, 0x0002, 4, 0, 0},
      {7500, 0x0002, 4, 0, 0},
      {7560, 0x0100, 4, 0, 0},
      {7640, 0x0800, 6, 0, 0},
      {7720, 0x0800, 6, 0, 0},
      // Create the file, Game 1, confirm. The save ends near 8405.
      {7840, 0x0008, 4, 0, 0},
      {7880, 0x0100, 4, 0, 0},
      {8220, 0x0100, 5, 0, 0},
      {8320, 0x0008, 4, 0, 0},
      {8360, 0x0100, 4, 0, 0},
      // Reset is held for 8900-8929. Load Game, Game 1, confirm.
      {10120, 0x0100, 4, 0, 0},
      {10240, 0x0100, 4, 0, 0},
      {10360, 0x0008, 4, 0, 0},
      {10400, 0x0100, 4, 0, 0},
      // Walk into Episode I again, then hold L+R+Z+Down to finish the recording.
      {11110, 0x0000, 110, 40, 90},
      {11300, 0x0074, 100, 0, 0},
  };
  for (u32 i = 0; i < sizeof(keys) / sizeof(keys[0]); i++)
  {
    if (f - keys[i].from >= keys[i].frames)
      continue;
    pads[0] |= keys[i].buttons >> 8;
    pads[1] |= keys[i].buttons;
    if (keys[i].x || keys[i].y)
    {
      pads[2] = keys[i].x;
      pads[3] = keys[i].y;
    }
  }
