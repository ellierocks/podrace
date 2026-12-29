# SPDX-License-Identifier: GPL-2.0-or-later
"""The options that a mod declares in its mod.json, for both kits. docs/pc-modding.md describes them.

podrace/src/mod_options.rs checks and lays them out the same way. testdata/mod-options.json keeps the two alike.
"""
import re

# Rust's limits, and the loaders': see mod_options.rs.
OPTIONS, NAME, ABOUT, UNIT, CHOICES, TEXT, NUMBER, SIZE = 32, 40, 200, 8, 32, 40, 1_000_000, 1024
BUTTONS = {name: 0x10 << i for i, name in enumerate(("jump", "attack", "special", "tag", "pause", "l", "r", "z"))}
# What each type has besides these: whether it's needed.
FIELDS = {"id": True, "name": True, "type": True, "default": True, "about": False, "when": False}
TYPES = {
    "switch": {},
    "choice": {"choices": True},
    "number": {"min": True, "max": True, "step": False, "unit": False},
    "colour": {},
    "buttons": {"from": False},
    "text": {"max": True},
}
RESERVED = set("""alignas alignof asm auto bool break case char const constexpr continue default do double else enum
extern false float for goto if inline int long nullptr register restrict return short signed sizeof static struct
switch thread_local true typedef typeof union unsigned void volatile while near far""".split())


def shown(text, longest):
    return (isinstance(text, str) and 0 < len(text) <= longest and text == text.strip() and text.isprintable()
            and '"' not in text and "\\" not in text)


def valid_id(name):
    return isinstance(name, str) and len(name) <= 40 and re.fullmatch(r"[a-z][a-z0-9]*(-[a-z0-9]+)*", name)


def whole(n):
    return type(n) is int and abs(n) <= NUMBER  # A bool is an int too.


def buttons(text):
    """The bits of tag+pause, or None. Empty is no button."""
    names = text.split("+") if text else []
    if names != [n for n in BUTTONS if n in names]:
        return None
    return sum(BUTTONS[n] for n in names)


def text_size(option):
    return (4 * option["max"] + 1 + 3) // 4 * 4


def check(options, z=True):
    """Raises ValueError for the first thing that's wrong with mod.json's "options". `z` is for a mod of the
    GameCube game, whose controller has that button."""
    if not isinstance(options, list):
        raise ValueError('"options" in mod.json must be a list')  # noqa: TRY004
    ids, switches = set(), set()
    for i, option in enumerate(options):
        if not isinstance(option, dict):
            raise ValueError(f"option {i + 1} in mod.json isn't right: it has to be in braces")  # noqa: TRY004
        if "section" in option:
            if set(option) != {"section"} or not shown(option["section"], NAME):
                raise ValueError(f'option {i + 1} in mod.json isn\'t right: a section is {{"section": "Its name"}}, '
                                 f"with up to {NAME} characters")
            continue
        label = option["id"] if valid_id(option.get("id")) else f"number {i + 1}"

        def wrong(why, label=label):
            return ValueError(f"the option {label} in mod.json isn't right: {why}")

        kind = option.get("type")
        if not isinstance(kind, str) or kind not in TYPES:
            raise wrong(f'"type" is one of {", ".join(TYPES)}')
        fields = {**FIELDS, **TYPES[kind]}
        missing = [name for name, needed in fields.items() if needed and name not in option]
        more = [name for name in option if name not in fields]
        if missing or more:
            raise wrong(f"a {kind} needs {', '.join(missing)}" if missing else f"a {kind} has no {', '.join(more)}")
        if not valid_id(option["id"]):
            raise wrong('"id" is up to 40 lowercase letters, digits and hyphens, and starts with a letter')
        if option["id"] in RESERVED:
            raise wrong("C uses that word itself, so it needs another id")
        if option["id"] in ids:
            raise wrong("another one has this id")
        for name, longest in (("name", NAME), ("about", ABOUT)):
            if name in option and not shown(option[name], longest):
                raise wrong(f'"{name}" is 1 to {longest} characters, without quotes, backslashes or line breaks')
        if "when" in option and option["when"] not in switches:
            raise wrong('"when" is the id of a switch that comes before it')
        if kind == "choice":
            choices = option["choices"]
            good = isinstance(choices, list) and 2 <= len(choices) <= CHOICES and all(
                isinstance(c, dict) and set(c) == {"id", "name"} and valid_id(c["id"]) and shown(c["name"], NAME)
                for c in choices)
            if not good or len({c["id"] for c in choices}) != len(choices):
                raise wrong(f'"choices" is a list of 2 to {CHOICES} like {{"id": "small", "name": "Small"}}, each '
                            "with its own id")
        if kind == "number":
            low, high, step = option["min"], option["max"], option.get("step", 1)
            if not (whole(low) and whole(high) and whole(step)) or low >= high or step < 1 or (high - low) % step:
                raise wrong('"min", "max" and "step" are whole numbers up to a million, and steps from "min" have to '
                            'reach "max"')
            if option.get("unit", "") != "" and not shown(option["unit"], UNIT):
                raise wrong(f'"unit" is up to {UNIT} characters')
        if kind == "buttons":
            names = [n for n in BUTTONS if z or n != "z"]
            for name in ("from", "default"):
                bits = buttons(option[name]) if isinstance(option.get(name, ""), str) and name in option else 0
                if bits is None or bits & ~sum(BUTTONS[n] for n in names) or name == "from" in option and not bits:
                    raise wrong(f'"{name}" is buttons in this order, with + between: {", ".join(names)}')
        if kind == "text" and not (whole(option["max"]) and 1 <= option["max"] <= TEXT):
            raise wrong(f'"max" is 1 to {TEXT} characters')
        try:
            encode_one(option, option["default"], "big")
        except ValueError as error:
            raise wrong(f'"default" {error}') from None
        ids.add(option["id"])
        if kind == "switch":
            switches.add(option["id"])
    if len(ids) > OPTIONS or len(options) > 2 * OPTIONS or size(options) > SIZE:
        raise ValueError(f"mod.json has too many options: {OPTIONS} is the most, and {SIZE} bytes in all")


def real(options):
    return [option for option in options if "section" not in option]


def size(options):
    """Of ModOptions, in bytes."""
    return sum(text_size(o) if o["type"] == "text" else 4 for o in real(options))


def encode_one(option, value, order):
    kind = option["type"]
    if kind == "switch":
        if not isinstance(value, bool):
            raise ValueError("is true or false")
        number = int(value)
    elif kind == "choice":
        ids = [c["id"] for c in option["choices"]]
        if value not in ids:
            raise ValueError(f"is one of {', '.join(ids)}")
        number = ids.index(value)
    elif kind == "number":
        low, high, step = option["min"], option["max"], option.get("step", 1)
        if not whole(value) or not low <= value <= high or (value - low) % step:
            raise ValueError(f"is a whole number from {low} to {high}" + (f" in steps of {step}" if step > 1 else ""))
        number = value & 0xFFFFFFFF
    elif kind == "colour":
        if not isinstance(value, str) or not re.fullmatch(r"#[0-9a-f]{6}", value):
            raise ValueError('is like "#ffd200", in lowercase')
        number = int(value[1:], 16)
    elif kind == "buttons":
        number = buttons(value) if isinstance(value, str) else None
        allowed = buttons(option["from"]) if "from" in option else sum(BUTTONS.values())
        if number is None or number & ~allowed:
            raise ValueError(f"is buttons in this order, with + between: "
                             f"{', '.join(n for n, bit in BUTTONS.items() if bit & allowed)}")
        if not number and option["default"]:
            raise ValueError("needs a button")
    else:
        if not isinstance(value, str) or len(value) > option["max"] or value and not value.isprintable():
            raise ValueError(f"is text of up to {option['max']} characters")
        return value.encode().ljust(text_size(option), b"\0")
    return number.to_bytes(4, order)


def encode(options, values, order):
    """ModOptions as the game reads it: `order` is "big" on GameCube and "little" on PC. Options that `values`
    doesn't have are at their defaults."""
    out = b""
    for option in real(options):
        try:
            out += encode_one(option, values.get(option["id"], option["default"]), order)
        except ValueError as error:
            raise ValueError(f"{option['id']} {error}") from None
    return out


def parse(options, text):
    """The id and value in "size=120", as a person types it after --set."""
    name, equals, value = text.partition("=")
    option = next((o for o in real(options) if o["id"] == name), None)
    if not option or not equals:
        ids = ", ".join(o["id"] for o in real(options)) or "none"
        raise ValueError(f'"{text}" isn\'t OPTION=VALUE with one of its options, which are {ids}')
    if option["type"] == "switch":
        value = {"on": True, "true": True, "off": False, "false": False}.get(value.lower(), value)
    elif option["type"] == "number" and re.fullmatch(r"-?[0-9]{1,9}", value):
        value = int(value)
    try:
        encode_one(option, value, "big")
    except ValueError as error:
        raise ValueError(f"{name} {error}") from None
    return name, value


def chosen(sets, mods):
    """What --set asks for, by mod: `sets` is a list of [MOD:]OPTION=VALUE, and `mods` maps the ids of the mods
    that are on to their options. Without MOD: it's the first of them."""
    values = {}
    for text in sets or ():
        name, colon, rest = text.partition(":")
        if not colon or "=" in name:
            name, rest = next(iter(mods)), text
        if name not in mods:
            raise ValueError(f"--set {text}: {name} isn't one of the mods to test")
        try:
            key, value = parse(mods[name], rest)
        except ValueError as error:
            raise ValueError(f"--set for {name}: {error}") from None
        values.setdefault(name, {})[key] = value
    return values


def c_text(text):
    # Octal, which ends after three digits, so that the next letter can't become part of it.
    return '"' + "".join(chr(b) if 0x20 <= b < 0x7F and b not in b'"\\?' else f"\\{b:03o}" for b in text.encode()) + '"'


def header(options):
    """options.h, which mod.c includes."""
    names, fields, defaults = [], [], []
    for option in real(options):
        field, kind, value = option["id"].replace("-", "_"), option["type"], option["default"]
        note = option["name"]
        if kind == "choice":
            ids = [f"OPTION_{field}_{c['id'].replace('-', '_')}".upper() for c in option["choices"]]
            names.append(f"enum {{ {', '.join(ids)} }};\n")
            value, note = ids[[c["id"] for c in option["choices"]].index(value)], f"{note}: {ids[0]} and so on"
        elif kind == "switch":
            value, note = int(value), f"{note}: 1 is on"
        elif kind == "number":
            note += f": {option['min']} to {option['max']}{' ' + option['unit'] if option.get('unit') else ''}"
        elif kind == "colour":
            value, note = f"0x{value[1:]}", f"{note}, as MOD_RGB makes them"
        elif kind == "buttons":
            value, note = f"{buttons(value):#x}", f"{note}: bits of MOD_JUMP and so on"
        else:
            value, note = c_text(value), f"{note}, in UTF-8"
        spec = {"colour": f"uint32_t {field}", "buttons": f"unsigned {field}",
                "text": f"char {field}[{text_size(option) if kind == 'text' else 0}]"}.get(kind, f"int {field}")
        fields.append(f"    {spec + ';':<28} // {note}\n")
        defaults.append(f"    .{field} = {value},\n")
    return ("// The options in mod.json, written by modkit.py. Read them as mod_options->name, at any time.\n"
            "#pragma once\n#include <stdint.h>\n\n" + "".join(names) + "typedef struct {\n" + "".join(fields) +
            "} ModOptions;\n"
            f'_Static_assert(sizeof(ModOptions) == {size(options)}, "Podrace lays them out without gaps");\n\n'
            "static const ModOptions mod_option_defaults = {\n" + "".join(defaults) + "};\n"
            "// Podrace points it at what the player set before anything of the mod runs. It never changes in a run.\n"
            '__attribute__((section(".modptr"))) const ModOptions *mod_options = &mod_option_defaults;\n')
