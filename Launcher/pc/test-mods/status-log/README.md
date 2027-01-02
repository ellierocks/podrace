# Test: status log

Writes each step of a status screen to the game's log, so that `status-test.py` can compare two runs. The studs that Player 1
brings there are an option.

## Evidence

| Function or data | PC | Confidence | What it does |
| --- | --- | --- | --- |
| Area, and the room to load | `0x772434`, `0x772438` | read | Rooms, as in Nocuts Noships. |
| This room | `0x7731fc` | read | Its level info is at `+0x1a8`, with the flags at `+4`: 0x4000 is a status screen. |
| Player 1 | `0x78b294` | read | `+0xed8` has the player's own record, where status init (`0x48f300`) takes the studs from `+0x140`. |
| Status screen | `0x79b0be`, `0x79b0a0`, `0x79b0bf`, `0x79b0b4`, `0x79b0b8`, `0x79b088`, `0x79b0d8` | read | The entry that is showing, the list of entries, how far this one is, its time and how long it takes, Player 1's studs still to count, and the first-time flag. |
| Autosave | `0x77be74`, `0x2f53ba0` | read | The slot, and 1 when it is on. |
| The save | `0x329c120`, `0x329c324`, `0x329c330` | read | Its progress from here on, and the studs. The last is past the part that is compared. |
