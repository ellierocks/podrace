// SPDX-License-Identifier: GPL-2.0-or-later
//! The options that a mod declares in its `mod.json`, which the Mods page makes a menu of. The game gets
//! them as the `ModOptions` structure that `Launcher/mod_options.py` writes into the mod's `options.h`, so
//! the two have to lay it out alike. A mod's file can come from a stranger, and so can values, which arrive
//! from the other player, a replay or an older build of the mod: nothing here takes one that doesn't fit.

use std::collections::HashSet;

pub use podrace_proto::{OptionValue as Value, OptionValues as Values};
use podrace_proto::{MAX_MOD_OPTIONS, MAX_OPTION_ID};
use serde::Deserialize;

use crate::mod_files::hidden;
use crate::RoomMode;

// `mod_options.py` has these too.
const NAME_MAX: usize = 40;
const ABOUT_MAX: usize = 200;
const UNIT_MAX: usize = 8;
const CHOICES_MAX: usize = 32;
const TEXT_MAX: usize = 40;
const NUMBER_MAX: i32 = 1_000_000;
/// Of the whole structure, in bytes. The two games' loaders have it as well.
pub const SIZE_MAX: usize = 1024;

/// What a mod calls the buttons, from the bit of `MOD_JUMP` up. Only the GameCube has `z`.
const BUTTONS: [&str; 8] = ["jump", "attack", "special", "tag", "pause", "l", "r", "z"];
const FIRST_BUTTON: u32 = 0x10;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Item {
    /// A heading above the options that follow.
    Section(String),
    Option(Opt),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Opt {
    pub id: String,
    pub name: String,
    pub about: String,
    /// Only shown while this switch, which comes before it, is on.
    pub when: Option<String>,
    pub kind: Kind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    Switch { default: bool },
    Choice { choices: Vec<Choice>, default: String },
    Number { min: i32, max: i32, step: i32, unit: String, default: i32 },
    /// As in `MOD_RGB`.
    Colour { default: u32 },
    /// The bits of `MOD_JUMP` and so on, all of which are held at once.
    Buttons { from: u32, default: u32 },
    Text { max: usize, default: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Choice {
    pub id: String,
    pub name: String,
}

/// What the types of option, an entry and a choice are called in `mod.json`.
pub const TYPES: [&str; 6] = ["switch", "choice", "number", "colour", "buttons", "text"];
pub const FIELDS: [&str; 13] = [
    "section", "id", "name", "type", "about", "when", "default", "choices", "min", "max", "step", "unit", "from",
];
pub const CHOICE_FIELDS: [&str; 2] = ["id", "name"];

/// One entry as `mod.json` has it.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Raw {
    section: Option<String>,
    id: Option<String>,
    name: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    about: Option<String>,
    when: Option<String>,
    default: Option<Value>,
    choices: Option<Vec<Choice>>,
    min: Option<i32>,
    max: Option<i32>,
    step: Option<i32>,
    unit: Option<String>,
    from: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(try_from = "Vec<Raw>")]
pub struct Options(Vec<Item>);

fn shown(text: &str, longest: usize) -> bool {
    !text.is_empty()
        && text.trim() == text
        && text.chars().count() <= longest
        && !text.chars().any(|c| hidden(c) || c == '"' || c == '\\')
}

fn valid_id(id: &str) -> bool {
    id.len() <= MAX_OPTION_ID
        && id.starts_with(|c: char| c.is_ascii_lowercase())
        && id.split('-').all(|part| {
            !part.is_empty() && part.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        })
}

fn parse_colour(text: &str) -> Option<u32> {
    let digits = text.strip_prefix('#').filter(|d| d.len() == 6)?;
    let hex = |b: u8| b.is_ascii_digit() || (b'a'..=b'f').contains(&b);
    digits.bytes().all(hex).then(|| u32::from_str_radix(digits, 16).ok())?
}

pub fn colour_text(colour: u32) -> String {
    format!("#{:06x}", colour & 0xff_ffff)
}

/// `tag+pause`. Empty is no button.
fn parse_buttons(text: &str) -> Option<u32> {
    let mut bits = 0;
    for name in text.split('+').filter(|_| !text.is_empty()) {
        bits |= FIRST_BUTTON << BUTTONS.iter().position(|b| *b == name)?;
    }
    (buttons_text(bits) == text).then_some(bits)
}

pub fn buttons_text(bits: u32) -> String {
    each_button(bits).map(|i| BUTTONS[i]).collect::<Vec<_>>().join("+")
}

fn each_button(bits: u32) -> impl Iterator<Item = usize> {
    (0..BUTTONS.len()).filter(move |i| bits & FIRST_BUTTON << i != 0)
}

/// These buttons' bits, and what players of this version call them.
pub fn button_names(game: RoomMode, bits: u32) -> impl Iterator<Item = (u32, &'static str)> {
    let names: [&str; 8] = match game {
        RoomMode::GameCube => ["A", "B", "X", "Y", "Start", "L", "R", "Z"],
        RoomMode::Pc => ["Jump", "Attack", "Special", "Tag", "Pause", "Switch left", "Switch right", "Z"],
    };
    each_button(bits).map(move |i| (FIRST_BUTTON << i, names[i]))
}

impl Kind {
    fn new(raw: &mut Raw) -> Option<Self> {
        let default = raw.default.take()?;
        Some(match (raw.kind.as_deref()?, default) {
            ("switch", Value::Switch(default)) => Self::Switch { default },
            ("choice", Value::Text(default)) => {
                let choices = raw.choices.take()?;
                let mut seen = HashSet::new();
                let good = |c: &Choice| valid_id(&c.id) && shown(&c.name, NAME_MAX);
                if !(2..=CHOICES_MAX).contains(&choices.len())
                    || !choices.iter().all(|c| good(c) && seen.insert(&c.id))
                {
                    return None;
                }
                Self::Choice { choices, default }
            }
            ("number", Value::Number(default)) => {
                let (min, max, step) = (raw.min.take()?, raw.max.take()?, raw.step.take().unwrap_or(1));
                let unit = raw.unit.take().unwrap_or_default();
                let within = -NUMBER_MAX..=NUMBER_MAX;
                if !within.contains(&min)
                    || !within.contains(&max)
                    || min >= max
                    || step < 1
                    || (max - min) % step != 0
                    || !(unit.is_empty() || shown(&unit, UNIT_MAX))
                {
                    return None;
                }
                Self::Number { min, max, step, unit, default }
            }
            ("colour", Value::Text(default)) => Self::Colour { default: parse_colour(&default)? },
            ("buttons", Value::Text(default)) => {
                let all = (0..BUTTONS.len()).fold(0, |bits, i| bits | FIRST_BUTTON << i);
                let from = match raw.from.take() {
                    Some(from) => parse_buttons(&from).filter(|from| *from != 0)?,
                    None => all,
                };
                Self::Buttons { from, default: parse_buttons(&default)? }
            }
            ("text", Value::Text(default)) => {
                let max = raw.max.take().and_then(|max| usize::try_from(max).ok())?;
                if !(1..=TEXT_MAX).contains(&max) {
                    return None;
                }
                Self::Text { max, default }
            }
            _ => return None,
        })
    }

    pub fn default(&self) -> Value {
        match self {
            Self::Switch { default } => Value::Switch(*default),
            Self::Number { default, .. } => Value::Number(*default),
            Self::Choice { default, .. } | Self::Text { default, .. } => Value::Text(default.clone()),
            Self::Colour { default } => Value::Text(colour_text(*default)),
            Self::Buttons { default, .. } => Value::Text(buttons_text(*default)),
        }
    }

    pub fn accepts(&self, value: &Value) -> bool {
        self.encoded(value).is_some()
    }

    /// How the mod sees this value: 4 bytes, or its text. None if it doesn't fit.
    fn encoded(&self, value: &Value) -> Option<Encoded> {
        Some(Encoded::Word(match (self, value) {
            (Self::Switch { .. }, Value::Switch(on)) => u32::from(*on),
            (Self::Choice { choices, .. }, Value::Text(id)) => {
                choices.iter().position(|c| c.id == *id)? as u32
            }
            (Self::Number { min, max, step, .. }, Value::Number(n)) => {
                ((min..=max).contains(&n) && (n - min) % step == 0).then_some(*n as u32)?
            }
            (Self::Colour { .. }, Value::Text(text)) => parse_colour(text)?,
            (Self::Buttons { from, default }, Value::Text(text)) => {
                // A mod that starts with a button may take none for being pressed all the time.
                parse_buttons(text).filter(|bits| bits & !from == 0 && (*bits != 0 || *default == 0))?
            }
            (Self::Text { max, .. }, Value::Text(text)) => {
                if text.chars().count() > *max || text.chars().any(hidden) {
                    return None;
                }
                let mut bytes = text.as_bytes().to_vec();
                bytes.resize(text_size(*max), 0);
                return Some(Encoded::Text(bytes));
            }
            _ => return None,
        }))
    }

    fn size(&self) -> usize {
        if let Self::Text { max, .. } = self { text_size(*max) } else { 4 }
    }

    /// For people: `120%`, `Large` or `#ffd200`.
    pub fn text(&self, value: &Value, game: RoomMode) -> String {
        match (self, value) {
            (_, Value::Switch(on)) => if *on { "On" } else { "Off" }.into(),
            (Self::Number { unit, .. }, Value::Number(n)) => format!("{n}{}", suffix(unit)),
            (Self::Choice { choices, .. }, Value::Text(id)) => {
                choices.iter().find(|c| c.id == *id).map_or(id, |c| &c.name).clone()
            }
            (Self::Buttons { .. }, Value::Text(text)) => {
                let bits = parse_buttons(text).unwrap_or(0);
                let names: Vec<_> = button_names(game, bits).map(|(_, name)| name).collect();
                if names.is_empty() { "None".into() } else { names.join("+") }
            }
            (_, Value::Text(text)) if text.is_empty() => "empty".into(),
            (_, Value::Text(text)) => text.clone(),
            (_, Value::Number(n)) => n.to_string(),
        }
    }
}

enum Encoded {
    Word(u32),
    Text(Vec<u8>),
}

/// With room for its end, and up to a multiple of 4.
fn text_size(max: usize) -> usize {
    (max * 4 + 1).next_multiple_of(4)
}

/// What goes after a number: `%`, or a space and the unit.
pub fn suffix(unit: &str) -> String {
    if unit.is_empty() || unit == "%" { unit.into() } else { format!(" {unit}") }
}

impl TryFrom<Vec<Raw>> for Options {
    type Error = String;

    fn try_from(list: Vec<Raw>) -> Result<Self, String> {
        let (mut items, mut seen, mut switches) = (Vec::new(), HashSet::new(), HashSet::new());
        let mut size = 0;
        for (i, mut raw) in list.into_iter().enumerate() {
            let label = raw.id.clone().filter(|id| valid_id(id)).unwrap_or_else(|| format!("number {}", i + 1));
            let bad = || format!("the option {label} isn't right");
            if let Some(name) = raw.section.take() {
                if !shown(&name, NAME_MAX) || !raw.is_empty() {
                    return Err(bad());
                }
                items.push(Item::Section(name));
                continue;
            }
            let kind = Kind::new(&mut raw).filter(|kind| kind.accepts(&kind.default())).ok_or_else(bad)?;
            let option = Opt {
                id: raw.id.take().filter(|id| valid_id(id)).ok_or_else(bad)?,
                name: raw.name.take().filter(|name| shown(name, NAME_MAX)).ok_or_else(bad)?,
                about: raw.about.take().unwrap_or_default(),
                when: raw.when.take(),
                kind,
            };
            raw.kind = None;
            if !raw.is_empty()
                || !(option.about.is_empty() || shown(&option.about, ABOUT_MAX))
                || option.when.as_ref().is_some_and(|id| !switches.contains(id))
                || !seen.insert(option.id.clone())
            {
                return Err(bad());
            }
            if matches!(option.kind, Kind::Switch { .. }) {
                switches.insert(option.id.clone());
            }
            size += option.kind.size();
            items.push(Item::Option(option));
        }
        if seen.len() > MAX_MOD_OPTIONS || items.len() > 2 * MAX_MOD_OPTIONS || size > SIZE_MAX {
            return Err("it has too many options".into());
        }
        Ok(Self(items))
    }
}

impl Raw {
    /// Nothing is left that its type has no use for.
    fn is_empty(&self) -> bool {
        self.id.is_none()
            && self.name.is_none()
            && self.kind.is_none()
            && self.about.is_none()
            && self.when.is_none()
            && self.default.is_none()
            && self.choices.is_none()
            && self.min.is_none()
            && self.max.is_none()
            && self.step.is_none()
            && self.unit.is_none()
            && self.from.is_none()
    }
}

impl Options {
    pub fn items(&self) -> &[Item] {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.iter().next().is_none()
    }

    pub fn iter(&self) -> impl Iterator<Item = &Opt> {
        self.0.iter().filter_map(|item| match item {
            Item::Option(option) => Some(option),
            Item::Section(_) => None,
        })
    }

    /// Of the mod's `ModOptions`, in bytes.
    pub fn size(&self) -> usize {
        self.iter().map(|o| o.kind.size()).sum()
    }

    /// Those of `values` that fit and aren't the default. An update of the mod can have changed or taken
    /// away an option, which is then at its default.
    pub fn changed(&self, values: &Values) -> Values {
        self.iter()
            .filter_map(|o| Some((o.id.clone(), values.get(&o.id)?.clone())).filter(|(_, v)| o.kind.accepts(v) && *v != o.kind.default()))
            .collect()
    }

    /// Whether every one of `values` is for an option here and fits it.
    pub fn accept(&self, values: &Values) -> bool {
        values.iter().all(|(id, value)| self.iter().any(|o| o.id == *id && o.kind.accepts(value)))
    }

    /// What an option is set to.
    pub fn value(&self, option: &Opt, values: &Values) -> Value {
        values.get(&option.id).filter(|v| option.kind.accepts(v)).cloned().unwrap_or_else(|| option.kind.default())
    }

    /// What every option is set to.
    pub fn all(&self, values: &Values) -> Values {
        self.iter().map(|o| (o.id.clone(), self.value(o, values))).collect()
    }

    /// Those that aren't at their defaults, for people: `Size 120%`.
    pub fn describe(&self, values: &Values, game: RoomMode) -> Vec<String> {
        let changed = self.changed(values);
        self.iter()
            .filter_map(|o| changed.get(&o.id).map(|v| format!("{} {}", o.name, o.kind.text(v, game))))
            .collect()
    }

    /// The mod's `ModOptions` as its game reads it, in hex. None with everything at its default, which the
    /// mod has itself.
    pub fn encode(&self, values: &Values, game: RoomMode) -> Option<String> {
        if self.changed(values).is_empty() {
            return None;
        }
        let bytes = self.iter().flat_map(|o| match (o.kind.encoded(&self.value(o, values)), game) {
            (Some(Encoded::Word(word)), RoomMode::GameCube) => word.to_be_bytes().to_vec(),
            (Some(Encoded::Word(word)), RoomMode::Pc) => word.to_le_bytes().to_vec(),
            (Some(Encoded::Text(text)), _) => text,
            (None, _) => unreachable!("the default fits"),
        });
        Some(bytes.map(|b| format!("{b:02x}")).collect())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::json;

    /// `Launcher/mod-options-test.py` checks the same file against the same bytes.
    const EVERY: &str = include_str!("../../testdata/mod-options.json");

    fn every() -> (Options, serde_json::Value) {
        let mut file: serde_json::Value = serde_json::from_str(EVERY).unwrap();
        (serde_json::from_value(file["options"].take()).unwrap(), file)
    }

    #[test]
    fn lays_them_out_as_the_kit_does() {
        let (options, file) = every();
        let values: Values = serde_json::from_value(file["values"].clone()).unwrap();
        assert!(options.accept(&values));
        for (game, name) in [(RoomMode::GameCube, "gc"), (RoomMode::Pc, "pc")] {
            let hex = options.encode(&values, game).unwrap();
            assert_eq!(hex, file[name].as_str().unwrap(), "{name}");
            assert_eq!(hex.len(), options.size() * 2);
            assert_eq!(options.encode(&Values::new(), game), None);
            assert_eq!(options.encode(&options.all(&Values::new()), game), None, "all at their defaults");
        }
    }

    #[test]
    fn refuses_what_the_kit_refuses() {
        let (_, file) = every();
        for bad in file["refused"].as_array().unwrap() {
            assert!(serde_json::from_value::<Options>(bad["options"].clone()).is_err(), "{bad}");
        }
        let many = |n| (0..n).map(|i| json!({"id": format!("o{i}"), "name": "O", "type": "switch", "default": true})).collect::<Vec<_>>();
        assert!(serde_json::from_value::<Options>(many(32).into()).is_ok());
        assert!(serde_json::from_value::<Options>(many(33).into()).is_err());
    }

    #[test]
    fn values_that_no_longer_fit_go_back_to_the_default() {
        let (options, _) = every();
        let values: Values = serde_json::from_value(json!({
            "on": false, "gone": 3, "size": "mid", "amount": 7, "tint": "#FFFFFF", "press": "pause+tag", "label": "a\u{202e}b",
        })).unwrap();
        assert_eq!(options.changed(&values), Values::from([("on".into(), Value::Switch(false))]));
        assert!(!options.accept(&values));
        let all = options.all(&values);
        assert_eq!(all["on"], Value::Switch(false));
        assert_eq!(all["size"], options.iter().find(|o| o.id == "size").unwrap().kind.default());
        assert_eq!(all.len(), options.iter().count());
        // None at all would be pressed all the time.
        let none = Values::from([("press".into(), Value::Text(String::new()))]);
        assert!(!options.accept(&none));
    }

    #[test]
    fn takes_every_mod_and_example_in_the_kits() {
        let kits = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let mut with_options = 0;
        for folder in ["gc/mods", "gc/examples", "pc/mods", "pc/examples"] {
            for entry in std::fs::read_dir(kits.join(folder)).unwrap() {
                let path = entry.unwrap().path().join("mod.json");
                let Ok(text) = std::fs::read_to_string(&path) else { continue };
                let file: serde_json::Value = serde_json::from_str(&text).unwrap();
                let Some(options) = file.get("options") else { continue };
                let options: Options = serde_json::from_value(options.clone()).unwrap_or_else(|e| panic!("{path:?}: {e}"));
                with_options += usize::from(options.size() > 0);
            }
        }
        assert!(with_options >= 12, "{with_options}");
    }

    #[test]
    fn says_what_was_changed() {
        let (options, file) = every();
        let values: Values = serde_json::from_value(file["values"].clone()).unwrap();
        assert_eq!(
            options.describe(&values, RoomMode::GameCube),
            ["On Off", "Size Large", "Amount -20%", "Tint #0a0b0c", "Press L+R", "Label é1"]
        );
        assert!(options.describe(&values, RoomMode::Pc).contains(&"Press Switch left+Switch right".into()));
    }
}
