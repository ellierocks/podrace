  // Frames count from the first pad read and carry across a reset.
  static const struct
  {
    uint16_t from, frames, buttons;
    signed char x, y;
  } keys[] = {
      // Blank slot A: New Game is selected.
      {1100, 4, 0x0100, 0, 0},
      // Diner: collect 110 studs, Episode I door, Chapter 1 door, Story.
      {2110, 110, 0x0000, 40, 90},
      {2290, 60, 0x0000, 90, 0},
      {2350, 90, 0x0000, 0, 90},
      {2500, 4, 0x0100, 0, 0},
      // Skip the crawl. The cutscenes play in full; Negotiations starts near 5560.
      {2800, 4, 0x1000, 0, 0},
      // Move, jump and swing.
      {5600, 30, 0x0000, 90, 0},
      {5630, 40, 0x0000, 0, -90},
      {5680, 4, 0x0100, 0, 0},
      {5720, 4, 0x0400, 0, 0},
      {5740, 4, 0x0400, 0, 0},
      {5760, 40, 0x0000, -90, 0},
      {5800, 40, 0x0000, 0, 90},
      // Pause, Dexter's Diner, Yes.
      {5860, 4, 0x1000, 0, 0},
      {5900, 4, 0x0004, 0, 0},
      {5940, 4, 0x0004, 0, 0},
      {5980, 4, 0x0004, 0, 0},
      {6020, 4, 0x0004, 0, 0},
      {6060, 4, 0x0100, 0, 0},
      {6120, 4, 0x0008, 0, 0},
      {6160, 4, 0x0100, 0, 0},
      // Leave the Episode I room and walk to the shop.
      {6660, 45, 0x0000, -90, 0},
      {6705, 70, 0x0000, 0, 90},
      {6860, 52, 0x0000, 0, -90},
      {6930, 141, 0x0000, 127, 0},
      {7071, 30, 0x0000, 72, 127},
      {7101, 10, 0x0000, 127, -28},
      {7111, 60, 0x0000, 40, 127},
      // Hints: buy a locked one for 20 studs, then leave to open the save menu.
      {7280, 4, 0x0100, 0, 0},
      {7420, 4, 0x0002, 0, 0},
      {7460, 4, 0x0002, 0, 0},
      {7500, 4, 0x0002, 0, 0},
      {7560, 4, 0x0100, 0, 0},
      {7640, 6, 0x0800, 0, 0},
      {7720, 6, 0x0800, 0, 0},
      // Create the file, Game 1, confirm. The save ends near 8405.
      {7840, 4, 0x0008, 0, 0},
      {7880, 4, 0x0100, 0, 0},
      {8220, 5, 0x0100, 0, 0},
      {8320, 4, 0x0008, 0, 0},
      {8360, 4, 0x0100, 0, 0},
      // Reset is held for 8900-8929. Load Game, Game 1, confirm.
      {10120, 4, 0x0100, 0, 0},
      {10240, 4, 0x0100, 0, 0},
      {10360, 4, 0x0008, 0, 0},
      {10400, 4, 0x0100, 0, 0},
      // Walk into Episode I again, then hold L+R+Z+Down to finish the recording.
      {11110, 110, 0x0000, 40, 90},
      {11300, 100, 0x0074, 0, 0},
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
