# Every option

An example with one of each kind of option: a switch, a choice, a number, a colour, buttons and text, under two
headings. `mod.json` declares them, the Mods page makes the menu, and `mod.c` reads what the player set from
`mod_options`. All but the switch itself hide while the panel is off.

Copy what you need, or try it with other values:

    python3 modkit.py new my-mod --from every-option
    python3 modkit.py test my-mod --set size=150 --set corner=right

## Evidence

It uses no address of the game's.
