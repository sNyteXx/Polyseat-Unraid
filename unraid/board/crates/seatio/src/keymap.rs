//! Which keys type a character, read from the keymap sway hands to its clients.
//!
//! The keymap is a text of some seventy kilobytes in which xkbcommon has resolved everything: every
//! key with its number, every symbol on it, and for each type of key which modifiers lead to which
//! of them. Reading those three things is enough here. What the keymap does with the answers (its
//! compatibility section) is the compositor's business.

use std::collections::BTreeMap;

use crate::keysym::{self, Meaning, Then};

pub(crate) const SHIFT: u32 = 1;
pub(crate) const CONTROL: u32 = 4;
pub(crate) const ALT: u32 = 8;
pub(crate) const SUPER: u32 = 0x40;
/// What AltGr sets in every keymap of xkeyboard-config.
pub(crate) const LEVEL3: u32 = 0x80;

/// The names of the modifiers a keymap can hang keys on, in the order of their bits.
const MODIFIERS: [&str; 8] = [
    "Shift", "Lock", "Control", "Mod1", "Mod2", "Mod3", "Mod4", "Mod5",
];

const LEFT_SHIFT: u32 = 42;
const ALT_GR: u32 = 100;
const RETURN: u32 = 28;
const SPACE: u32 = 57;
/// A key no keyboard has. Keymaps use it to give AltGr a place.
const LEVEL3_KEY: u32 = 84;

/// xkb numbers keys from 8 because X11 did.
const OFFSET: u32 = 8;

/// One key press, with what has to be held for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Stroke {
    pub code: u32,
    pub shift: bool,
    pub level3: bool,
}

impl Stroke {
    const fn plain(code: u32) -> Stroke {
        Stroke {
            code,
            shift: false,
            level3: false,
        }
    }

    fn cost(self) -> u32 {
        // AltGr is the longer way in every hand, and the way more programs get wrong.
        u32::from(self.shift) + 2 * u32::from(self.level3)
    }
}

pub(crate) struct Keymap {
    /// In the order of the characters.
    chars: Vec<(char, Stroke)>,
    dead: Vec<(u8, Stroke)>,
    /// The key that leads to the third symbol, and the modifier it sets.
    pub level3: Option<(u32, u32)>,
}

impl Keymap {
    /// None if the text is no keymap, or one of a keyboard that is not laid out like others. An
    /// on-screen keyboard may bring its own, with keys numbered as it likes, and typing by those
    /// numbers would write nonsense into a game.
    pub fn parse(text: &str) -> Option<Keymap> {
        let mut reader = Reader::default();
        reader.read(text)?;
        reader.finish()
    }

    /// The keys that type a character, one after the other. Nothing if there are none.
    pub fn strokes(&self, c: char) -> Option<(Stroke, Option<Stroke>)> {
        match c {
            '\n' => return Some((Stroke::plain(RETURN), None)),
            '\t' => return Some((Stroke::plain(15), None)),
            _ => {}
        }
        if let Some(stroke) = self.direct(c) {
            return Some((stroke, None));
        }
        keysym::pairs(c).find_map(|(dead, then)| {
            let first = self.dead.iter().find(|(d, _)| *d == dead)?.1;
            let second = match then {
                Ok(letter) => self.direct(letter)?,
                Err(Then::Space) => self.direct(' ')?,
                Err(Then::Again) => first,
            };
            Some((first, Some(second)))
        })
    }

    fn direct(&self, c: char) -> Option<Stroke> {
        let at = self.chars.binary_search_by_key(&c, |(c, _)| *c).ok()?;
        Some(self.chars[at].1)
    }
}

/// The keys that letters and signs are on. A keymap has a character in other places too, on the
/// number block or on keys only a few keyboards have, and not every program knows those.
fn is_typing_key(code: u32) -> bool {
    matches!(code, 2..=13 | 16..=27 | 30..=41 | 43..=53 | SPACE | 86 | 89 | 124)
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Token<'a> {
    Word(&'a str),
    /// `<AE01>`, without the brackets.
    Key(&'a str),
    Text(&'a str),
    Sign(u8),
}

/// Cuts a keymap into tokens. Bytes that are no part of any are skipped.
struct Tokens<'a> {
    text: &'a str,
    at: usize,
}

impl<'a> Iterator for Tokens<'a> {
    type Item = Token<'a>;

    fn next(&mut self) -> Option<Token<'a>> {
        let bytes = self.text.as_bytes();
        loop {
            let start = self.at;
            let first = *bytes.get(start)?;
            self.at += 1;
            let until = |end: &dyn Fn(u8) -> bool| {
                bytes[start + 1..]
                    .iter()
                    .position(|b| end(*b))
                    .map_or(bytes.len(), |n| start + 1 + n)
            };
            let line = first == b'#' || first == b'/' && bytes.get(start + 1) == Some(&b'/');
            return Some(match first {
                _ if line => {
                    self.at = until(&|b| b == b'\n');
                    continue;
                }
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'_' => {
                    self.at = until(&|b| !b.is_ascii_alphanumeric() && b != b'_');
                    Token::Word(&self.text[start..self.at])
                }
                b'<' | b'"' => {
                    let last = if first == b'<' { b'>' } else { b'"' };
                    let end = until(&|b| b == last);
                    self.at = (end + 1).min(bytes.len());
                    // Both ends are at ASCII characters, so this never cuts one in half.
                    let inner = &self.text[start + 1..end];
                    if first == b'<' {
                        Token::Key(inner)
                    } else {
                        Token::Text(inner)
                    }
                }
                b'{' | b'}' | b'[' | b']' | b'=' | b',' | b';' | b'+' | b'!' => Token::Sign(first),
                _ => continue,
            });
        }
    }
}

/// The parts of a list, cut at a sign outside of all brackets.
fn split<'t, 'a>(tokens: &'t [Token<'a>], at: u8) -> impl Iterator<Item = &'t [Token<'a>]> {
    let mut depth = 0;
    tokens.split(move |token| {
        match token {
            Token::Sign(b'{' | b'[') => depth += 1,
            Token::Sign(b'}' | b']') => depth -= 1,
            _ => {}
        }
        depth == 0 && *token == Token::Sign(at)
    })
}

/// What stands between the first bracket of this kind and the last one.
fn within<'t, 'a>(tokens: &'t [Token<'a>], open: u8, close: u8) -> Option<&'t [Token<'a>]> {
    let start = tokens.iter().position(|t| *t == Token::Sign(open))? + 1;
    let end = tokens.iter().rposition(|t| *t == Token::Sign(close))?;
    tokens.get(start..end)
}

/// One key: its name, its type if it is told, and the symbol on each level of its first group.
struct Key<'a> {
    name: &'a str,
    kind: Option<&'a str>,
    symbols: Vec<Option<u32>>,
}

/// What a keymap says, by the names it uses. They refer to each other in any order.
#[derive(Default)]
struct Reader<'a> {
    codes: BTreeMap<&'a str, u32>,
    aliases: Vec<(&'a str, &'a str)>,
    /// For every type of key the cheapest way to each level, as (shift, level3).
    types: BTreeMap<&'a str, Vec<Option<(bool, bool)>>>,
    keys: Vec<Key<'a>>,
    modifiers: Vec<(u32, &'a str)>,
}

impl<'a> Reader<'a> {
    fn read(&mut self, text: &'a str) -> Option<()> {
        let mut tokens = Tokens { text, at: 0 };
        if tokens.next()? != Token::Word("xkb_keymap") {
            return None;
        }
        let mut section = "";
        let mut statement = Vec::new();
        // 1 is inside the keymap, 2 inside a section; what is deeper belongs to a statement.
        let mut depth = 0;
        for token in tokens {
            match token {
                Token::Sign(b'{') => depth += 1,
                Token::Sign(b'}') => depth -= 1,
                Token::Word(word) if depth == 1 && word.starts_with("xkb_") => section = word,
                _ => {}
            }
            match (depth, token) {
                (2, Token::Sign(b';')) => {
                    self.statement(section, &statement);
                    statement.clear();
                }
                (2, Token::Sign(b'{')) if statement.is_empty() => {}
                (2.., _) => statement.push(token),
                _ => statement.clear(),
            }
        }
        Some(())
    }

    fn statement(&mut self, section: &str, tokens: &[Token<'a>]) {
        match (section, tokens) {
            ("xkb_keycodes", [Token::Key(name), Token::Sign(b'='), Token::Word(code)]) => {
                if let Some(code) = code.parse::<u32>().ok().and_then(|c| c.checked_sub(OFFSET)) {
                    self.codes.insert(name, code);
                }
            }
            (
                "xkb_keycodes",
                [
                    Token::Word("alias"),
                    Token::Key(name),
                    Token::Sign(b'='),
                    Token::Key(real),
                ],
            ) => {
                self.aliases.push((name, real));
            }
            ("xkb_types", [Token::Word("type"), Token::Text(name), rest @ ..]) => {
                self.types.insert(name, levels(rest));
            }
            ("xkb_symbols", [Token::Word("key"), Token::Key(name), rest @ ..]) => {
                self.key(name, rest)
            }
            (
                "xkb_symbols",
                [
                    Token::Word("modifier_map" | "modmap" | "mod_map"),
                    Token::Word(modifier),
                    rest @ ..,
                ],
            ) => {
                let Some(bit) = MODIFIERS.iter().position(|m| m == modifier) else {
                    return;
                };
                let keys = rest.iter().filter_map(|t| {
                    if let Token::Key(name) = t {
                        Some(*name)
                    } else {
                        None
                    }
                });
                self.modifiers.extend(keys.map(|name| (1 << bit, name)));
            }
            _ => {}
        }
    }

    fn key(&mut self, name: &'a str, tokens: &[Token<'a>]) {
        let Some(body) = within(tokens, b'{', b'}') else {
            return;
        };
        let mut kind = None;
        let mut symbols = None;
        for part in split(body, b',') {
            match part {
                // Without a name, and the first of them is the first group.
                [Token::Sign(b'['), list @ .., Token::Sign(b']')] => {
                    symbols.get_or_insert_with(|| symbols_of(list));
                }
                [
                    Token::Word("type"),
                    index @ ..,
                    Token::Sign(b'='),
                    Token::Text(name),
                ] if is_first(index) => {
                    kind = Some(*name);
                }
                [Token::Word("symbols"), rest @ ..] => {
                    let Some(at) = rest.iter().position(|t| *t == Token::Sign(b'=')) else {
                        continue;
                    };
                    if let (true, [Token::Sign(b'['), list @ .., Token::Sign(b']')]) =
                        (is_first(&rest[..at]), &rest[at + 1..])
                    {
                        symbols = Some(symbols_of(list));
                    }
                }
                _ => {}
            }
        }
        self.keys.push(Key {
            name,
            kind,
            symbols: symbols.unwrap_or_default(),
        });
    }

    fn finish(mut self) -> Option<Keymap> {
        for (name, real) in &self.aliases {
            if let Some(code) = self.codes.get(real).copied() {
                self.codes.entry(name).or_insert(code);
            }
        }
        let code = |name: &str| self.codes.get(name).copied();
        let symbol = |wanted: u32| {
            *self
                .keys
                .iter()
                .find(|key| code(key.name) == Some(wanted))?
                .symbols
                .first()?
        };
        // The keys this crate presses by number have to be what they are everywhere else.
        let expected = [
            (LEFT_SHIFT, keysym::SHIFT_L),
            (RETURN, keysym::RETURN),
            (SPACE, 0x20),
        ];
        if expected
            .iter()
            .any(|(code, wanted)| symbol(*code) != Some(*wanted))
        {
            return None;
        }
        let level3 = self.level3();
        let mut chars: BTreeMap<char, Stroke> = BTreeMap::new();
        let mut dead: BTreeMap<u8, Stroke> = BTreeMap::new();
        for Key {
            name,
            kind,
            symbols,
        } in &self.keys
        {
            let Some(code) = code(name).filter(|code| is_typing_key(*code)) else {
                continue;
            };
            let ways = kind.and_then(|kind| self.types.get(kind));
            for (level, symbol) in symbols.iter().enumerate() {
                let way = match ways {
                    Some(ways) => ways.get(level).copied().flatten(),
                    None => usual(level),
                };
                let (Some((shift, third)), Some(symbol)) = (way, symbol) else {
                    continue;
                };
                if third && level3.is_none() {
                    continue;
                }
                let stroke = Stroke {
                    code,
                    shift,
                    level3: third,
                };
                let cheaper = |old: &mut Stroke| {
                    if stroke.cost() < old.cost() {
                        *old = stroke;
                    }
                };
                match keysym::meaning(*symbol) {
                    Some(Meaning::Char(c)) => {
                        chars.entry(c).and_modify(cheaper).or_insert(stroke);
                    }
                    Some(Meaning::Dead(d)) => {
                        dead.entry(d).and_modify(cheaper).or_insert(stroke);
                    }
                    None => {}
                }
            }
        }
        Some(Keymap {
            chars: chars.into_iter().collect(),
            dead: dead.into_iter().collect(),
            level3,
        })
    }

    /// The key to hold for the third symbol: AltGr wherever that is one, as games expect it.
    fn level3(&self) -> Option<(u32, u32)> {
        let keys = || {
            self.keys
                .iter()
                .filter(|key| key.symbols.first() == Some(&Some(keysym::LEVEL3_SHIFT)))
        };
        let codes = keys().filter_map(|key| self.codes.get(key.name)).copied();
        let code = codes
            .filter(|code| *code < 256)
            .min_by_key(|code| match *code {
                ALT_GR => 0,
                LEVEL3_KEY => 2,
                _ => 1,
            })?;
        // The modifier hangs on one of these keys, and it need not be the one that is pressed.
        let bit = keys()
            .find_map(|key| Some(self.modifiers.iter().find(|(_, name)| *name == key.name)?.0));
        Some((code, bit.unwrap_or(LEVEL3)))
    }
}

/// Whether `[1]` or nothing: only the first of several layouts is used.
fn is_first(index: &[Token<'_>]) -> bool {
    matches!(
        index,
        [] | [
            Token::Sign(b'['),
            Token::Word("1" | "Group1" | "group1"),
            Token::Sign(b']')
        ]
    )
}

/// The symbol on every level. None for a level without one, or with several at once.
fn symbols_of(list: &[Token<'_>]) -> Vec<Option<u32>> {
    split(list, b',')
        .map(|part| {
            if let [Token::Word(name)] = part {
                keysym::number(name)
            } else {
                None
            }
        })
        .collect()
}

/// Where a key of the types that xkbcommon does not write down has its symbols: plain, with Shift,
/// with AltGr, with both.
fn usual(level: usize) -> Option<(bool, bool)> {
    (level < 4).then_some((level & 1 != 0, level & 2 != 0))
}

/// From a type of key, the cheapest way to each level that needs Shift and AltGr at most.
fn levels(tokens: &[Token<'_>]) -> Vec<Option<(bool, bool)>> {
    let mut levels = vec![Some((false, false))];
    let Some(body) = within(tokens, b'{', b'}') else {
        return levels;
    };
    for part in split(body, b';') {
        let [
            Token::Word("map"),
            Token::Sign(b'['),
            modifiers @ ..,
            Token::Sign(b']'),
            Token::Sign(b'='),
            Token::Word(level),
        ] = part
        else {
            continue;
        };
        let level = level
            .strip_prefix("Level")
            .or(level.strip_prefix("level"))
            .unwrap_or(level);
        let Some(level) = level
            .parse::<usize>()
            .ok()
            .filter(|level| (1..=8).contains(level))
        else {
            continue;
        };
        let mut way = (false, false);
        let known = modifiers.iter().all(|token| match token {
            Token::Word("Shift") => {
                way.0 = true;
                true
            }
            Token::Word("LevelThree") => {
                way.1 = true;
                true
            }
            Token::Word("none" | "None") | Token::Sign(b'+') => true,
            _ => false,
        });
        if !known {
            continue;
        }
        if way == (false, false) && level != 1 {
            // Nothing held leads somewhere else than to the first symbol.
            levels[0] = None;
        }
        if levels.len() < level {
            levels.resize(level, None);
        }
        let cost = |way: (bool, bool)| u32::from(way.0) + 2 * u32::from(way.1);
        if levels[level - 1].is_none_or(|old| cost(way) < cost(old)) {
            levels[level - 1] = Some(way);
        }
    }
    levels
}

/// A keymap for a seat that has no keyboard to copy it from. sway fills in the rest from the same
/// files every other keymap of the seat comes from.
///
/// The names become part of a program sway runs, so nothing but a plain name gets through.
pub(crate) fn for_layout(layout: &str, variant: &str) -> String {
    let plain = |name: &str| {
        let good = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'-';
        name.len() <= 32 && !name.is_empty() && name.bytes().all(good)
    };
    // Of several layouts the first is the one a keyboard starts with.
    let first = |names: &str| {
        names
            .split(',')
            .next()
            .unwrap_or_default()
            .trim()
            .to_string()
    };
    let (layout, variant) = (first(layout), first(variant));
    let symbols = match (plain(&layout), plain(&variant)) {
        (false, _) => "us".to_string(),
        (true, false) => layout,
        (true, true) => format!("{layout}({variant})"),
    };
    format!(
        "xkb_keymap {{\n\
         xkb_keycodes {{ include \"evdev+aliases(qwerty)\" }};\n\
         xkb_types {{ include \"complete\" }};\n\
         xkb_compatibility {{ include \"complete\" }};\n\
         xkb_symbols {{ include \"pc+{symbols}+inet(evdev)\" }};\n\
         }};\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What xkbcommon 1.13 writes for xkb_layout de with xkeyboard-config 2.49, cut down to the
    /// keys and types looked at here: the way sway 1.12 asks for it, and with names for the
    /// symbols.
    const NUMBERS: &str = include_str!("keymap/sway-de.xkb");
    const GERMAN: &str = include_str!("keymap/names-de.xkb");

    fn key(code: u32) -> Stroke {
        Stroke::plain(code)
    }

    fn shift(code: u32) -> Stroke {
        Stroke {
            shift: true,
            ..key(code)
        }
    }

    fn third(code: u32) -> Stroke {
        Stroke {
            level3: true,
            ..key(code)
        }
    }

    #[test]
    fn a_german_keyboard() {
        let keymap = Keymap::parse(NUMBERS).unwrap();
        assert_eq!(keymap.level3, Some((100, LEVEL3)));
        for (c, stroke) in [
            ('a', key(30)),
            ('Z', shift(21)),
            ('y', key(44)),
            ('1', key(2)),
            (' ', key(57)),
            ('\u{e4}', key(40)),
            ('\u{d6}', shift(39)),
            ('\u{fc}', key(26)),
            ('\u{df}', key(12)),
            (
                '\u{1e9e}',
                Stroke {
                    shift: true,
                    ..third(31)
                },
            ),
            ('\u{20ac}', third(18)),
            ('@', third(16)),
            ('{', third(8)),
            ('}', third(11)),
            ('\\', third(12)),
            ('|', third(86)),
            ('~', third(27)),
            ('<', key(86)),
            // There are easier ways to type these two, on keys no keyboard has.
            ('(', shift(9)),
            (
                '\u{b1}',
                Stroke {
                    shift: true,
                    ..third(10)
                },
            ),
            ('&', shift(7)),
            ('\u{17f}', third(17)),
            ('\u{2026}', third(52)),
            ('\n', key(28)),
            ('\t', key(15)),
        ] {
            assert_eq!(keymap.strokes(c), Some((stroke, None)), "{c:?}");
        }
    }

    #[test]
    fn names_and_numbers_are_the_same() {
        let (names, numbers) = (
            Keymap::parse(GERMAN).unwrap(),
            Keymap::parse(NUMBERS).unwrap(),
        );
        assert!(names.chars.len() > 150);
        assert_eq!(names.chars, numbers.chars);
        assert_eq!(names.dead, numbers.dead);
        assert_eq!(names.level3, numbers.level3);
    }

    #[test]
    fn two_keys_for_one_character() {
        let keymap = Keymap::parse(NUMBERS).unwrap();
        for (c, first, second) in [
            ('^', key(41), key(57)),
            ('`', shift(13), key(57)),
            ('\u{b4}', key(13), key(13)),
            ('\u{e9}', key(13), key(18)),
            ('\u{c8}', shift(13), shift(18)),
            ('\u{ee}', key(41), key(23)),
            (
                '\u{e5}',
                Stroke {
                    shift: true,
                    ..third(26)
                },
                key(30),
            ),
            ('\u{e7}', third(13), key(46)),
        ] {
            assert_eq!(keymap.strokes(c), Some((first, Some(second))), "{c:?}");
        }
    }

    #[test]
    fn what_cannot_be_typed_is_not_guessed() {
        let keymap = Keymap::parse(NUMBERS).unwrap();
        for c in [
            '\u{f1}',
            '\u{1f3ae}',
            '\u{436}',
            '\u{1b}',
            '\u{8}',
            '\0',
            '\u{7f}',
            '\u{301}',
            '\u{a0}',
        ] {
            assert_eq!(keymap.strokes(c), None, "{c:?}");
        }
    }

    #[test]
    fn a_keyboard_without_a_third_symbol() {
        let plain = GERMAN.replace("ISO_Level3_Shift", "Alt_R");
        let keymap = Keymap::parse(&plain).unwrap();
        assert_eq!(keymap.level3, None);
        assert_eq!(keymap.strokes('a'), Some((key(30), None)));
        assert_eq!(keymap.strokes('@'), None);
        // Caps Lock in its place, as one of the options of xkeyboard-config has it.
        let moved = plain
            .replace("Caps_Lock ]", "ISO_Level3_Shift ]")
            .replace("modifier_map Lock {", "modifier_map Mod3 {");
        assert_eq!(Keymap::parse(&moved).unwrap().level3, Some((58, 0x20)));
    }

    #[test]
    fn other_ways_to_write_the_same() {
        // Older versions of xkbcommon name the type of every key and number levels and groups in
        // words.
        let words = GERMAN
            .replace("]= 2;", "]= Level2;")
            .replace("]= 3;", "]= Level3;")
            .replace("]= 4;", "]= Level4;")
            .replace("symbols[1]= [", "symbols[Group1]= [")
            .replace(
                "key <AD01>               {\t[               q,               Q,              at,     Greek_OMEGA ] };",
                "key <AD01> { type[group1]= \"FOUR_LEVEL\", symbols[Group1]= [ q, Q, at, Greek_OMEGA ], symbols[Group2]= [ x, X ] };",
            )
            .replace(
                "key <AD02>               {\t[               w,               W,           U017F,         section ] };",
                "// a comment { [\nkey <AD02> { repeat= No, [ w, W, { U017F, a }, section ], [ Cyrillic_tse, Cyrillic_TSE ] };",
            );
        assert_ne!(words, GERMAN);
        let keymap = Keymap::parse(&words).unwrap();
        for (c, stroke) in [
            ('@', third(16)),
            ('Q', shift(16)),
            ('w', key(17)),
            ('\\', third(12)),
            // Two symbols at once are no way to type one of them.
            ('\u{17f}', third(31)),
            ('a', key(30)),
        ] {
            assert_eq!(keymap.strokes(c), Some((stroke, None)), "{c:?}");
        }
    }

    #[test]
    fn a_type_decides_what_shift_does() {
        // A keyboard that needs Shift for its digits.
        let french = GERMAN.replace(
            "[               1,          exclam,     onesuperior,      exclamdown ]",
            "type= \"MINE\", symbols[1]= [ 1, ampersand, U2460 ]",
        );
        let kind = "type \"MINE\" { modifiers= Shift+Lock; map[None]= 2; map[Shift]= 1; map[Lock]= 3; map[Shift+Lock]= 9; };\n";
        let french = french.replace(
            "\ttype \"ONE_LEVEL\"",
            &format!("\t{kind}\ttype \"ONE_LEVEL\""),
        );
        let keymap = Keymap::parse(&french).unwrap();
        assert_eq!(keymap.strokes('1'), Some((shift(2), None)));
        assert_eq!(keymap.strokes('&'), Some((key(2), None)));
        // Only with Caps Lock.
        assert_eq!(keymap.strokes('\u{2460}'), None);
    }

    #[test]
    fn keymaps_nobody_should_type_by() {
        assert!(Keymap::parse("").is_none());
        assert!(Keymap::parse("xkb_keymap {").is_none());
        assert!(Keymap::parse("xkb_keymap { }; ").is_none());
        // What this crate sends has to be resolved first.
        assert!(Keymap::parse(&for_layout("de", "")).is_none());
        // Keys numbered as an on-screen keyboard likes it.
        assert!(
            Keymap::parse(
                &GERMAN.replace("<LFSH>               = 50", "<LFSH>               = 90")
            )
            .is_none()
        );
        assert!(
            Keymap::parse(
                &GERMAN.replace("<RTRN>               = 36", "<RTRN>               = 999")
            )
            .is_none()
        );
    }

    #[test]
    fn broken_text_ends() {
        let step = 37;
        for end in (0..GERMAN.len()).step_by(step) {
            let _ = Keymap::parse(&GERMAN[..end]);
        }
        // Swapped signs, brackets that never close, letters that are no ASCII.
        let signs = [
            "{", "}", "[", "]", ";", ",", "=", "\"", "<", ">", "\u{e4}", "//", "0", "+",
        ];
        for (n, at) in (0..GERMAN.len()).step_by(step).enumerate() {
            let broken = format!(
                "{}{}{}",
                &GERMAN[..at],
                signs[n % signs.len()],
                &GERMAN[at + 1..]
            );
            let _ = Keymap::parse(&broken);
        }
        for bomb in ["{", "}", "[", "key <", "\"", "xkb_symbols {", "key <A> {["] {
            let _ = Keymap::parse(&format!(
                "xkb_keymap {{ xkb_symbols {{ {}",
                bomb.repeat(20_000)
            ));
        }
    }

    #[test]
    fn only_a_plain_name_gets_into_a_keymap() {
        let symbols = |layout, variant| {
            let text = for_layout(layout, variant);
            text.split("pc+")
                .nth(1)
                .unwrap()
                .split("+inet")
                .next()
                .unwrap()
                .to_string()
        };
        assert_eq!(symbols("de", ""), "de");
        assert_eq!(symbols("de", "nodeadkeys"), "de(nodeadkeys)");
        assert_eq!(symbols("ch,us", "fr,"), "ch(fr)");
        for bad in [
            "",
            ",",
            "de\" }; }; xkb_x { \"",
            "../../etc/x",
            "de)",
            "d e",
            "\u{e4}",
            &"a".repeat(33),
        ] {
            assert_eq!(symbols(bad, "nodeadkeys"), "us", "{bad}");
            assert_eq!(symbols("de", bad), "de", "{bad}");
        }
    }
}
