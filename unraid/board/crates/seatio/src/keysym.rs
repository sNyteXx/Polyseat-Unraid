//! From the symbols on keys to characters, and what two keys in a row make.
//!
//! A keymap has numbers for its symbols, `0xe4` or `0x20ac`, or names if an older xkbcommon wrote
//! it, `adiaeresis` or `EuroSign`. Numbers, names and characters are those of xkbcommon-keysyms.h
//! for the scripts that use Latin letters, the pairs those of X11's own compose table
//! (en_US.UTF-8/Compose), which the seat's programs use or have copied.

/// The keys that are known by what they do.
pub(crate) const SHIFT_L: u32 = 0xffe1;
pub(crate) const RETURN: u32 = 0xff0d;
pub(crate) const LEVEL3_SHIFT: u32 = 0xfe03;

/// From this number on, a symbol is a character of Unicode.
const UNICODE: u32 = 0x0100_0000;

/// `name=character`, or `name:number=character` for those whose number is not that of the
/// character.
const NAMES: &str = "\
    exclam=! quotedbl=\" numbersign=# dollar=$ percent=% ampersand=& apostrophe=' parenleft=(
    parenright=) asterisk=* plus=+ comma=, minus=- period=. slash=/ colon=: semicolon=; less=<
    equal== greater=> question=? at=@ bracketleft=[ backslash=\\ bracketright=] asciicircum=^
    underscore=_ grave=` braceleft={ bar=| braceright=} asciitilde=~ exclamdown=¡ cent=¢
    sterling=£ currency=¤ yen=¥ brokenbar=¦ section=§ diaeresis=¨ copyright=© ordfeminine=ª
    guillemetleft=« notsign=¬ registered=® macron=¯ degree=° plusminus=± twosuperior=²
    threesuperior=³ acute=´ mu=µ paragraph=¶ periodcentered=· cedilla=¸ onesuperior=¹
    ordmasculine=º guillemetright=» onequarter=¼ onehalf=½ threequarters=¾ questiondown=¿ Agrave=À
    Aacute=Á Acircumflex=Â Atilde=Ã Adiaeresis=Ä Aring=Å AE=Æ Ccedilla=Ç Egrave=È Eacute=É
    Ecircumflex=Ê Ediaeresis=Ë Igrave=Ì Iacute=Í Icircumflex=Î Idiaeresis=Ï ETH=Ð Ntilde=Ñ
    Ograve=Ò Oacute=Ó Ocircumflex=Ô Otilde=Õ Odiaeresis=Ö multiply=× Oslash=Ø Ugrave=Ù Uacute=Ú
    Ucircumflex=Û Udiaeresis=Ü Yacute=Ý THORN=Þ ssharp=ß agrave=à aacute=á acircumflex=â atilde=ã
    adiaeresis=ä aring=å ae=æ ccedilla=ç egrave=è eacute=é ecircumflex=ê ediaeresis=ë igrave=ì
    iacute=í icircumflex=î idiaeresis=ï eth=ð ntilde=ñ ograve=ò oacute=ó ocircumflex=ô otilde=õ
    odiaeresis=ö division=÷ oslash=ø ugrave=ù uacute=ú ucircumflex=û udiaeresis=ü yacute=ý thorn=þ
    ydiaeresis=ÿ guillemotleft=« guillemotright=» masculine=º
    Aogonek:1a1=Ą breve:1a2=˘ Lstroke:1a3=Ł Lcaron:1a5=Ľ Sacute:1a6=Ś Scaron:1a9=Š Scedilla:1aa=Ş
    Tcaron:1ab=Ť Zacute:1ac=Ź Zcaron:1ae=Ž Zabovedot:1af=Ż aogonek:1b1=ą ogonek:1b2=˛
    lstroke:1b3=ł lcaron:1b5=ľ sacute:1b6=ś caron:1b7=ˇ scaron:1b9=š scedilla:1ba=ş tcaron:1bb=ť
    zacute:1bc=ź doubleacute:1bd=˝ zcaron:1be=ž zabovedot:1bf=ż Racute:1c0=Ŕ Abreve:1c3=Ă
    Lacute:1c5=Ĺ Cacute:1c6=Ć Ccaron:1c8=Č Eogonek:1ca=Ę Ecaron:1cc=Ě Dcaron:1cf=Ď Dstroke:1d0=Đ
    Nacute:1d1=Ń Ncaron:1d2=Ň Odoubleacute:1d5=Ő Rcaron:1d8=Ř Uring:1d9=Ů Udoubleacute:1db=Ű
    Tcedilla:1de=Ţ racute:1e0=ŕ abreve:1e3=ă lacute:1e5=ĺ cacute:1e6=ć ccaron:1e8=č eogonek:1ea=ę
    ecaron:1ec=ě dcaron:1ef=ď dstroke:1f0=đ nacute:1f1=ń ncaron:1f2=ň odoubleacute:1f5=ő
    rcaron:1f8=ř uring:1f9=ů udoubleacute:1fb=ű tcedilla:1fe=ţ abovedot:1ff=˙ Hstroke:2a1=Ħ
    Hcircumflex:2a6=Ĥ Iabovedot:2a9=İ Gbreve:2ab=Ğ Jcircumflex:2ac=Ĵ hstroke:2b1=ħ
    hcircumflex:2b6=ĥ idotless:2b9=ı gbreve:2bb=ğ jcircumflex:2bc=ĵ Cabovedot:2c5=Ċ
    Ccircumflex:2c6=Ĉ Gabovedot:2d5=Ġ Gcircumflex:2d8=Ĝ Ubreve:2dd=Ŭ Scircumflex:2de=Ŝ
    cabovedot:2e5=ċ ccircumflex:2e6=ĉ gabovedot:2f5=ġ gcircumflex:2f8=ĝ ubreve:2fd=ŭ
    scircumflex:2fe=ŝ kra:3a2=ĸ Rcedilla:3a3=Ŗ Itilde:3a5=Ĩ Lcedilla:3a6=Ļ Emacron:3aa=Ē
    Gcedilla:3ab=Ģ Tslash:3ac=Ŧ rcedilla:3b3=ŗ itilde:3b5=ĩ lcedilla:3b6=ļ emacron:3ba=ē
    gcedilla:3bb=ģ tslash:3bc=ŧ ENG:3bd=Ŋ eng:3bf=ŋ Amacron:3c0=Ā Iogonek:3c7=Į Eabovedot:3cc=Ė
    Imacron:3cf=Ī Ncedilla:3d1=Ņ Omacron:3d2=Ō Kcedilla:3d3=Ķ Uogonek:3d9=Ų Utilde:3dd=Ũ
    Umacron:3de=Ū amacron:3e0=ā iogonek:3e7=į eabovedot:3ec=ė imacron:3ef=ī ncedilla:3f1=ņ
    omacron:3f2=ō kcedilla:3f3=ķ uogonek:3f9=ų utilde:3fd=ũ umacron:3fe=ū OE:13bc=Œ oe:13bd=œ
    Ydiaeresis:13be=Ÿ
    EuroSign:20ac=€ emdash:aa9=\u{2014} endash:aaa=\u{2013} ellipsis:aae=… leftsinglequotemark:ad0=‘
    rightsinglequotemark:ad1=’ singlelowquotemark:afd=‚ leftdoublequotemark:ad2=“
    rightdoublequotemark:ad3=” doublelowquotemark:afe=„ leftsingleanglequotemark=‹
    rightsingleanglequotemark=› oneeighth:ac3=⅛ threeeighths:ac4=⅜ fiveeighths:ac5=⅝
    seveneighths:ac6=⅞ trademark:ac9=™ permille:ad5=‰ enfilledcircbullet:ae6=• dagger:af1=†
    doubledagger:af2=‡ leftarrow:8fb=← uparrow:8fc=↑ rightarrow:8fd=→ downarrow:8fe=↓
    lessthanequal:8bc=≤ notequal:8bd=≠ greaterthanequal:8be=≥ infinity:8c2=∞ function:8f6=ƒ
    Greek_OMEGA:7d9=Ω Greek_pi:7f0=π Greek_mu:7ec=μ SSHARP=ẞ";

/// A dead key: its name, the sign it stands for, what has to follow to get just that sign, the
/// letters it goes on, and what they become.
struct Accent {
    name: &'static str,
    number: u32,
    sign: char,
    then: Then,
    on: &'static str,
    gives: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Then {
    Space,
    /// The dead key once more, because with a space it makes something else.
    Again,
}

const ACCENTS: [Accent; 13] = [
    Accent {
        name: "dead_grave",
        number: 0xfe50,
        sign: '`',
        then: Then::Space,
        on: "AEINOUaeinou",
        gives: "ÀÈÌǸÒÙàèìǹòù",
    },
    Accent {
        name: "dead_acute",
        number: 0xfe51,
        sign: '´',
        then: Then::Again,
        on: "ACEGILNORSUYZacegilnorsuyz",
        gives: "ÁĆÉǴÍĹŃÓŔŚÚÝŹáćéǵíĺńóŕśúýź",
    },
    Accent {
        name: "dead_circumflex",
        number: 0xfe52,
        sign: '^',
        then: Then::Space,
        on: "ACEGHIJOSUWYaceghijosuwy",
        gives: "ÂĈÊĜĤÎĴÔŜÛŴŶâĉêĝĥîĵôŝûŵŷ",
    },
    Accent {
        name: "dead_tilde",
        number: 0xfe53,
        sign: '~',
        then: Then::Space,
        on: "AINOUainou",
        gives: "ÃĨÑÕŨãĩñõũ",
    },
    Accent {
        name: "dead_diaeresis",
        number: 0xfe57,
        sign: '¨',
        then: Then::Again,
        on: "AEIOUYaeiouy",
        gives: "ÄËÏÖÜŸäëïöüÿ",
    },
    Accent {
        name: "dead_abovering",
        number: 0xfe58,
        sign: '°',
        then: Then::Space,
        on: "AUau",
        gives: "ÅŮåů",
    },
    Accent {
        name: "dead_caron",
        number: 0xfe5a,
        sign: 'ˇ',
        then: Then::Space,
        on: "CDELNRSTZcdelnrstz",
        gives: "ČĎĚĽŇŘŠŤŽčďěľňřšťž",
    },
    Accent {
        name: "dead_cedilla",
        number: 0xfe5b,
        sign: '¸',
        then: Then::Space,
        on: "CGKLNRSTcgklnrst",
        gives: "ÇĢĶĻŅŖŞŢçģķļņŗşţ",
    },
    Accent {
        name: "dead_ogonek",
        number: 0xfe5c,
        sign: '˛',
        then: Then::Space,
        on: "AEIUaeiu",
        gives: "ĄĘĮŲąęįų",
    },
    Accent {
        name: "dead_doubleacute",
        number: 0xfe59,
        sign: '˝',
        then: Then::Space,
        on: "OUou",
        gives: "ŐŰőű",
    },
    Accent {
        name: "dead_macron",
        number: 0xfe54,
        sign: '¯',
        then: Then::Space,
        on: "AEIOUaeiou",
        gives: "ĀĒĪŌŪāēīōū",
    },
    Accent {
        name: "dead_breve",
        number: 0xfe55,
        sign: '˘',
        then: Then::Space,
        on: "AGUagu",
        gives: "ĂĞŬăğŭ",
    },
    Accent {
        name: "dead_abovedot",
        number: 0xfe56,
        sign: '˙',
        then: Then::Space,
        on: "CEGIZcegz",
        gives: "ĊĖĠİŻċėġż",
    },
];

/// What a symbol types.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Meaning {
    Char(char),
    /// Waits for the next key. The number says which one it is.
    Dead(u8),
}

/// Every entry of [`NAMES`]: name, number, character.
fn names() -> impl Iterator<Item = (&'static str, u32, char)> {
    NAMES.split_whitespace().filter_map(|entry| {
        // The character may be the sign that separates it.
        let (name, c) = entry.split_once('=')?;
        let c = c.chars().next()?;
        match name.split_once(':') {
            Some((name, number)) => Some((name, u32::from_str_radix(number, 16).ok()?, c)),
            None => Some((
                name,
                if u32::from(c) < 0x100 {
                    c.into()
                } else {
                    UNICODE + u32::from(c)
                },
                c,
            )),
        }
    })
}

/// The number of a symbol, from the way a keymap writes it. None for those nothing here cares for.
pub(crate) fn number(symbol: &str) -> Option<u32> {
    let hex = |digits: &str| {
        // The conversion would also take a sign.
        let plain = !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_hexdigit());
        u32::from_str_radix(digits, 16).ok().filter(|_| plain)
    };
    if let Some(digits) = symbol.strip_prefix("0x") {
        return hex(digits);
    }
    if let [letter] = symbol.as_bytes()
        && letter.is_ascii_alphanumeric()
    {
        return Some(u32::from(*letter));
    }
    if let Some(code) = symbol
        .strip_prefix('U')
        .filter(|n| (4..=6).contains(&n.len()))
        .and_then(hex)
    {
        return Some(UNICODE + code);
    }
    match symbol {
        "space" => Some(0x20),
        "nobreakspace" => Some(0xa0),
        "Return" => Some(RETURN),
        "Shift_L" => Some(SHIFT_L),
        "ISO_Level3_Shift" => Some(LEVEL3_SHIFT),
        _ => {
            let dead = ACCENTS.iter().find(|a| a.name == symbol).map(|a| a.number);
            dead.or_else(|| {
                names()
                    .find(|(name, ..)| *name == symbol)
                    .map(|(_, number, _)| number)
            })
        }
    }
}

pub(crate) fn meaning(number: u32) -> Option<Meaning> {
    if let Some(at) = ACCENTS.iter().position(|a| a.number == number) {
        return Some(Meaning::Dead(at as u8));
    }
    let c = match number {
        // Latin-1 has the same numbers.
        0x20..=0xff => char::from_u32(number),
        UNICODE.. => char::from_u32(number - UNICODE),
        _ => names().find(|(_, n, _)| *n == number).map(|(.., c)| c),
    };
    c.filter(|c| !c.is_control()).map(Meaning::Char)
}

/// The dead key and the key after it that make a character. None as the second means a sign on its
/// own, see [`Then`]. More than one pair can lead there, and a keymap need not have the first.
pub(crate) fn pairs(c: char) -> impl Iterator<Item = (u8, Result<char, Then>)> {
    ACCENTS.iter().enumerate().filter_map(move |(at, accent)| {
        if accent.sign == c {
            return Some((at as u8, Err(accent.then)));
        }
        let on = accent
            .on
            .chars()
            .zip(accent.gives.chars())
            .find(|(_, gives)| *gives == c)?
            .0;
        Some((at as u8, Ok(on)))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn character(symbol: &str) -> Option<char> {
        match meaning(number(symbol)?)? {
            Meaning::Char(c) => Some(c),
            Meaning::Dead(_) => None,
        }
    }

    #[test]
    fn symbols_that_are_characters() {
        for (name, number, c) in [
            ("a", "0x61", 'a'),
            ("Z", "0x5a", 'Z'),
            ("7", "0x37", '7'),
            ("U", "0x55", 'U'),
            ("space", "0x20", ' '),
            ("nobreakspace", "0xa0", '\u{a0}'),
            ("equal", "0x3d", '='),
            ("colon", "0x3a", ':'),
            ("backslash", "0x5c", '\\'),
            ("quotedbl", "0x22", '"'),
            ("adiaeresis", "0xe4", 'ä'),
            ("Uring", "0x1d9", 'Ů'),
            ("ssharp", "0xdf", 'ß'),
            ("SSHARP", "0x1001e9e", 'ẞ'),
            ("EuroSign", "0x20ac", '€'),
            ("trademark", "0xac9", '™'),
            ("guillemotright", "0xbb", '»'),
            ("guillemetright", "0xbb", '»'),
            ("U017F", "0x100017f", 'ſ'),
            ("U2026", "0x1002026", '…'),
            ("U1F600", "0x101f600", '😀'),
        ] {
            assert_eq!(character(name), Some(c), "{name}");
            assert_eq!(character(number), Some(c), "{number}");
        }
    }

    #[test]
    fn symbols_that_are_none() {
        let names = [
            "",
            "NoSymbol",
            "VoidSymbol",
            "0xffffff",
            "Return",
            "0xff0d",
            "KP_7",
            "0xffb7",
            "XF86AudioMute",
            "0x1008ff12",
            "Shift_L",
            "adiaeresi",
            "diaeresis=",
            "=",
            ":",
            "U1",
            "U12",
            "U0007",
            "0x1000007",
            "0x7f",
            "0x85",
            "UD800",
            "0x100d800",
            "U+0041",
            "U110000",
            "UFFFFFFFFF",
            "0x",
            "0x+41",
            "0xfffffffff",
            "0xffffffff",
            "dead_",
            "dead_acute",
            "0xfe51",
            "Aogonek:1a1",
            "%",
            "ä",
        ];
        for name in names {
            assert_eq!(character(name), None, "{name:?}");
        }
    }

    #[test]
    fn the_tables_fit_together() {
        let mut numbers = 0;
        for (name, value, c) in names() {
            assert!(
                name.len() > 1 && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'),
                "{name}"
            );
            assert_eq!(number(name), Some(value));
            assert_eq!(meaning(value), Some(Meaning::Char(c)), "{name}");
            numbers += 1;
        }
        assert_eq!(numbers, NAMES.split_whitespace().count());
        for (at, accent) in ACCENTS.iter().enumerate() {
            assert_eq!(
                accent.on.chars().count(),
                accent.gives.chars().count(),
                "{}",
                accent.name
            );
            assert_eq!(
                number(accent.name).and_then(meaning),
                Some(Meaning::Dead(at as u8))
            );
        }
        assert_eq!(pairs('é').collect::<Vec<_>>(), [(1, Ok('e'))]);
        assert_eq!(pairs('^').collect::<Vec<_>>(), [(2, Err(Then::Space))]);
        assert_eq!(pairs('´').collect::<Vec<_>>(), [(1, Err(Then::Again))]);
        assert_eq!(pairs('e').count(), 0);
    }
}
