//! Steam's own formats, as much of them as it takes to find the name of a game.

/// Every `"key" "value"` of a text file, with the number of blocks it is in.
///
/// Whatever is wrong with a file, there is an answer: these files are the player's.
pub(crate) fn pairs(text: &str) -> impl Iterator<Item = (usize, String, String)> {
    let mut chars = text.chars().peekable();
    let mut depth = 0usize;
    let mut key: Option<String> = None;
    std::iter::from_fn(move || {
        loop {
            let c = chars.next()?;
            let word = match c {
                '{' | '}' => {
                    key = None;
                    depth = if c == '{' {
                        depth + 1
                    } else {
                        depth.saturating_sub(1)
                    };
                    continue;
                }
                '"' => {
                    let mut word = String::new();
                    while let Some(c) = chars.next().filter(|c| *c != '"') {
                        word.push(if c == '\\' {
                            unescape(chars.next()?)
                        } else {
                            c
                        });
                    }
                    word
                }
                '/' if chars.peek() == Some(&'/') => {
                    while chars.next().is_some_and(|c| c != '\n') {}
                    continue;
                }
                c if c.is_whitespace() => continue,
                c => {
                    let mut word = String::from(c);
                    while let Some(c) =
                        chars.next_if(|c| !c.is_whitespace() && !"{}\"".contains(*c))
                    {
                        word.push(c);
                    }
                    word
                }
            };
            match key.take() {
                None => key = Some(word),
                Some(key) => return Some((depth, key, word)),
            }
        }
    })
}

fn unescape(c: char) -> char {
    match c {
        'n' => '\n',
        't' => '\t',
        c => c,
    }
}

/// The name of a program the player added to Steam, from the binary file it keeps those in.
pub(crate) fn shortcut(bytes: &[u8], appid: u32) -> Option<String> {
    let mut rest = bytes;
    let mut depth = 0;
    let mut id = None;
    let mut name: Option<String> = None;
    loop {
        let kind = take(&mut rest, 1)?[0];
        if kind == 8 {
            // The end of a block: of one program, if it is the second level.
            if depth == 2 && id == Some(appid) && name.is_some() {
                return name;
            }
            depth -= 1;
            if depth <= 0 {
                return None;
            }
            continue;
        }
        let key = text(&mut rest)?;
        match kind {
            0 => {
                depth += 1;
                if depth == 2 {
                    (id, name) = (None, None);
                }
            }
            1 => {
                let value = text(&mut rest)?;
                if depth == 2 && key.eq_ignore_ascii_case(b"appname") {
                    name = Some(String::from_utf8_lossy(value).into_owned());
                }
            }
            2 => {
                let value = take(&mut rest, 4)?;
                if depth == 2 && key.eq_ignore_ascii_case(b"appid") {
                    id = Some(u32::from_le_bytes(value.try_into().ok()?));
                }
            }
            // A number with a point, a pointer, a colour; and the two long ones.
            3 | 4 | 6 => {
                take(&mut rest, 4)?;
            }
            7 | 10 => {
                take(&mut rest, 8)?;
            }
            _ => return None,
        }
    }
}

fn take<'a>(rest: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
    let (first, last) = rest.split_at_checked(n)?;
    *rest = last;
    Some(first)
}

fn text<'a>(rest: &mut &'a [u8]) -> Option<&'a [u8]> {
    let end = rest.iter().position(|b| *b == 0)?;
    let text = take(rest, end)?;
    take(rest, 1)?;
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(text: &str) -> Vec<(usize, String, String)> {
        pairs(text).collect()
    }

    #[test]
    fn a_manifest() {
        let text = "\"AppState\"\n{\n\t\"appid\"\t\t\"413080\"\n\t\"name\"\t\t\"A \\\"quoted\\\" name\"\n\t\"UserConfig\"\n\t{\n\t\t\"name\"\t\t\"no\"\n\t}\n}\n";
        let pairs = all(text);
        assert_eq!(pairs[0], (1, "appid".into(), "413080".into()));
        assert_eq!(pairs[1], (1, "name".into(), "A \"quoted\" name".into()));
        assert_eq!(pairs[2].0, 2);
        assert_eq!(pairs.len(), 3);
    }

    #[test]
    fn libraries() {
        let text = "\"libraryfolders\" { // comment \" {\n \"0\" { \"path\" \"/home/player/.local/share/Steam\" \"apps\" { \"228980\" \"1\" } }\n 1 { path \"/mnt/a\\\\b\" } }";
        let paths: Vec<_> = all(text)
            .into_iter()
            .filter(|(depth, key, _)| *depth == 2 && key == "path")
            .map(|p| p.2)
            .collect();
        assert_eq!(paths, ["/home/player/.local/share/Steam", "/mnt/a\\b"]);
    }

    #[test]
    fn broken_text_ends() {
        for text in [
            "",
            "\"",
            "\"a\" \"b",
            "\"a\\",
            "}}}} \"a\" \"b\"",
            "{{{{",
            "\"a\" { \"b\" } \"c\"",
            "/",
            "//",
            "\u{0}\u{ffff}",
        ] {
            all(text);
        }
        assert_eq!(all("}}}} \"a\" \"b\""), [(0, "a".into(), "b".into())]);
        // A key without a value does not take the next block's first word for one.
        assert_eq!(all("\"a\" { \"b\" \"c\" }"), [(1, "b".into(), "c".into())]);
    }

    fn shortcuts() -> Vec<u8> {
        let mut bytes = b"\x00shortcuts\x00".to_vec();
        for (n, id, name) in [(0, 0x8000_0001u32, "First"), (1, 0xbf00_0002, "S\u{f6}hne")] {
            bytes.extend(format!("\0{n}\0").as_bytes());
            bytes.extend(b"\x02appid\0");
            bytes.extend(id.to_le_bytes());
            bytes.extend(format!("\x01AppName\0{name}\0\x01Exe\0\"/usr/bin/x\"\0").as_bytes());
            bytes.extend(b"\x02IsHidden\0\0\0\0\0\x07Time\0\x01\x02\x03\x04\x05\x06\x07\x08");
            bytes.extend(b"\0tags\0\x010\0AppName\0\x08\x08");
        }
        bytes.extend(b"\x08\x08");
        bytes
    }

    #[test]
    fn programs_added_to_steam() {
        let bytes = shortcuts();
        assert_eq!(shortcut(&bytes, 0x8000_0001).unwrap(), "First");
        assert_eq!(shortcut(&bytes, 0xbf00_0002).unwrap(), "S\u{f6}hne");
        assert_eq!(shortcut(&bytes, 7), None);
    }

    #[test]
    fn a_broken_file_of_programs_ends() {
        let bytes = shortcuts();
        for end in 0..bytes.len() {
            shortcut(&bytes[..end], 0xbf00_0002);
        }
        for at in 0..bytes.len() {
            for byte in [0, 1, 2, 7, 8, 9, 255] {
                let mut broken = bytes.clone();
                broken[at] = byte;
                shortcut(&broken, 0xbf00_0002);
            }
        }
        assert_eq!(shortcut(&[8; 100], 1), None);
        assert_eq!(shortcut(&b"\0a\0".repeat(50_000), 1), None);
    }
}
