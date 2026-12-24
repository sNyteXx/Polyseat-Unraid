//! What a seat offers: the entries Moonlight shows, their covers, and who is paired. Read from the seat's own Sunshine
//! files, which are there whether the seat runs or not.

use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read, Seek};
use std::path::PathBuf;
use std::time::SystemTime;

use serde::Serialize;
use serde_json::Value;

use crate::daemon::DATA;
use crate::host::Paths;
use crate::util;

pub const APPS: &str = "/home/player/.config/sunshine/apps.json";
const STATE: &str = "/home/player/.config/sunshine/sunshine_state.json";
/// Where Sunshine looks for a cover that is only a file name.
const ASSETS: &str = "/usr/share/sunshine";
/// The owner's own covers, beside the board's settings.
const OWN: &str = "covers";
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";
const JPEG: &[u8] = b"\xff\xd8\xff";
/// The most bytes a picture may have, and all covers of a seat together.
const MAX: u64 = 16 << 20;
const COVERS: u64 = 256 << 20;

/// The most bytes one of Sunshine's two files may have. As values, text can take a hundred times the room it had.
const FILE: u64 = 1 << 20;
/// More entries nobody finds anything in, and more paired devices no household has.
const ENTRIES: usize = 200;
const CLIENTS: usize = 64;
/// The longest an entry's line may be. sway takes 30,000 bytes, and screens.rs puts something before it.
const LONGEST: usize = 29_000;

#[derive(Serialize, Clone, PartialEq, Debug)]
pub struct Game {
    /// Sunshine's own number for the entry; Moonlight starts it by this.
    pub id: u32,
    pub n: String,
    /// Changes with the picture, so a browser may keep it for good. Empty: Sunshine's placeholder.
    pub art: String,
    /// What the entry does, as one line for a shell in a seat that is already on a screen. Empty: nothing. None: it is
    /// too long for that.
    #[serde(skip)]
    pub run: Option<String>,
    /// The number Steam knows the game by.
    #[serde(skip)]
    pub steam: Option<u64>,
    /// Started by Steam or by polyseat-game, so the seat's processes tell whether it runs.
    #[serde(skip)]
    pub seen: bool,
    #[serde(skip)]
    pic: Option<Pic>,
}

/// Where a cover lies.
#[derive(Clone, PartialEq, Debug)]
enum Pic {
    Seat(String),
    Own(PathBuf),
}

#[cfg(test)]
impl Game {
    pub fn plain(id: u32, name: &str) -> Game {
        Game {
            id,
            n: name.into(),
            art: String::new(),
            run: Some(String::new()),
            steam: None,
            seen: false,
            pic: None,
        }
    }
}

#[derive(Serialize, Clone, PartialEq, Debug)]
pub struct Client {
    pub n: String,
    pub id: String,
    pub on: bool,
}

#[derive(Clone, Default, PartialEq, Debug)]
pub struct Shelf {
    pub games: Vec<Game>,
    pub clients: Vec<Client>,
    /// Moonlight knows the seat by this.
    pub uuid: String,
}

/// The seat's file system as the host sees it.
pub fn root(paths: &Paths, seat: &str) -> PathBuf {
    paths.at(&format!(
        "{DATA}/incus/incus/storage-pools/default/containers/{seat}/rootfs"
    ))
}

/// Whether more than one device can show the seat. Sunshine 2026.914 loads CUDA's functions anew for every stream, while the
/// streams that are there call them, and one time in three that is the end of all of them.
pub fn shares(paths: &Paths, seat: &str) -> bool {
    let all = util::open_root(&root(paths, seat))
        .and_then(|root| util::names_in(&root, "/var/lib/pacman/local", 8192));
    all.unwrap_or_default()
        .iter()
        .filter_map(|n| n.strip_prefix("sunshine-"))
        .any(loads_once)
}

/// "2026.914.233613-1.2", as pacman has it. Polyseat's own build of that release loads them once from 1.3 on, and
/// Sunshine itself does since the 8th of November.
fn loads_once(version: &str) -> bool {
    let numbers = |s: &str| -> Option<Vec<u32>> { s.split('.').map(|n| n.parse().ok()).collect() };
    version
        .split_once('-')
        .and_then(|(v, build)| Some((numbers(v)?, numbers(build)?)))
        .is_some_and(|(v, build)| {
            v[..] >= [2026, 1109][..] || v == [2026, 914, 233_613] && build[..] >= [1, 3][..]
        })
}

pub type Stamp = Vec<(PathBuf, Option<SystemTime>)>;

/// Changes when one of the two files does, or one of the owner's covers.
pub fn stamp(paths: &Paths, seat: &str) -> Stamp {
    let root = root(paths, seat);
    [APPS, STATE]
        .iter()
        .map(|f| root.join(&f[1..]))
        .chain(own(paths).into_iter().map(|(_, file)| file))
        .map(|f| {
            let time = fs::symlink_metadata(&f).and_then(|m| m.modified()).ok();
            (f, time)
        })
        .collect()
}

/// The owner's own covers: what the names of their entries begin with, in small letters, and the file. An entry for a
/// tool or a launcher of its own often has only an icon in the seat, or nothing at all.
fn own(paths: &Paths) -> Vec<(String, PathBuf)> {
    let files = fs::read_dir(paths.state.join(OWN));
    let mut all: Vec<_> = files
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|f| {
            let f = f.path();
            let kind = f.extension()?.to_str()?.to_lowercase();
            let name = f.file_stem()?.to_str()?.to_lowercase();
            (["png", "jpg", "jpeg"].contains(&kind.as_str()) && !name.starts_with('.'))
                .then_some((name, f))
        })
        .collect();
    all.sort();
    all
}

fn hash(picture: &[u8]) -> String {
    util::hex(ring::digest::digest(&ring::digest::SHA256, picture).as_ref())
}

pub fn load(paths: &Paths, seat: &str) -> io::Result<Shelf> {
    let root = util::open_root(&root(paths, seat))?;
    let json = |path: &str| -> Value {
        util::read_in(&root, path, FILE)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or(Value::Null)
    };
    let (apps, state) = (json(APPS), json(STATE));
    let covers: Vec<(String, String, PathBuf)> = own(paths)
        .into_iter()
        .filter_map(|(name, f)| {
            let mut b = Vec::new();
            File::open(&f).ok()?.take(MAX).read_to_end(&mut b).ok()?;
            (b.starts_with(PNG) || b.starts_with(JPEG)).then(|| (name, hash(&b), f))
        })
        .collect();
    let none = Vec::new();
    let env = exports(&apps["env"]);
    let mut left = COVERS;
    let mut games: Vec<Game> = Vec::new();
    for (i, app) in apps["apps"]
        .as_array()
        .unwrap_or(&none)
        .iter()
        .enumerate()
        .take(ENTRIES)
    {
        // As Sunshine reads it, see `expand`: the number is made from this.
        let Some(name) = app["name"].as_str().map(|n| n.replace("$$", "$")) else {
            continue;
        };
        let found = cover(app["image-path"].as_str().unwrap_or("")).and_then(|p| {
            let b = util::read_in(&root, &p, MAX.min(left)).ok()?;
            left -= b.len() as u64;
            b.starts_with(PNG).then(|| (hash(&b), Pic::Seat(p)))
        });
        // Sunshine's number comes from its own picture, whatever the board shows.
        let (hash, pic) = found.map_or_else(Default::default, |(h, p)| (h, Some(p)));
        let small = name.to_lowercase();
        let mine = covers
            .iter()
            .filter(|(n, ..)| small.starts_with(n))
            .max_by_key(|(n, ..)| n.len());
        let (shown, pic) = mine.map_or((&hash, pic), |(_, h, f)| (h, Some(Pic::Own(f.clone()))));
        let taken = |id: u32| games.iter().any(|g| g.id == id);
        let id = Some(number(&format!("{name}{hash}")))
            .filter(|id| !taken(*id))
            .unwrap_or_else(|| number(&format!("{name}{hash}{i}")));
        let steam = starts(app).find_map(steam);
        games.push(Game {
            id,
            art: shown.get(..12).unwrap_or("").into(),
            run: script(&env, app),
            steam,
            seen: steam.is_some() || starts(app).any(|c| c.contains("polyseat-game run ")),
            n: util::cut(&name),
            pic,
        });
    }
    let clients = state["root"]["named_devices"]
        .as_array()
        .unwrap_or(&none)
        .iter()
        .take(CLIENTS)
        .filter_map(|d| {
            Some(Client {
                n: util::cut(d["name"].as_str()?),
                id: util::cut(d["uuid"].as_str().unwrap_or("")),
                on: d["enabled"].as_bool().unwrap_or(true),
            })
        })
        .collect();
    Ok(Shelf {
        games,
        clients,
        uuid: util::cut(state["root"]["uniqueid"].as_str().unwrap_or("")),
    })
}

/// What an entry leaves running. A command of its own ends the stream when it is over; here there is none to end.
fn starts(app: &Value) -> impl Iterator<Item = &str> {
    app["detached"]
        .as_array()
        .into_iter()
        .flatten()
        .chain([&app["cmd"]])
        .filter_map(Value::as_str)
        .filter(|c| !c.is_empty())
}

/// The number Steam's processes carry for what a command starts. A program somebody added to Steam themselves is started by
/// a longer one, which has that in its upper half; see shortcuts.rs.
fn steam(command: &str) -> Option<u64> {
    let marks = ["steam://rungameid/", "/polyseat-board/steam-game "];
    let number = |mark| command.rsplit_once(mark)?.1.parse::<u64>().ok();
    let id = marks.into_iter().find_map(number)?;
    Some(if id > u32::MAX.into() { id >> 32 } else { id })
}

/// The variables Sunshine gives to everything it starts. One by one: a later one may use an earlier one.
fn exports(env: &Value) -> String {
    env.as_object()
        .into_iter()
        .flatten()
        .filter(|(k, _)| variable(k))
        .filter_map(|(k, v)| Some(format!("export {k}={}; ", expand(v.as_str()?))))
        .collect()
}

/// Does in a shell what Sunshine does without one: the variables, the folder, one preparation after the other as long as
/// they succeed, then everything else side by side. `parse` and `execute` in its `process.cpp`. None if that is more than
/// can be handed over: the variables come again with every entry, so nothing may be kept that is of no use.
fn script(env: &str, app: &Value) -> Option<String> {
    let command = |c: &str| {
        let words: Vec<String> = words(c).iter().map(|w| expand(w)).collect();
        words.join(" ")
    };
    let first = app["prep-cmd"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| p["do"].as_str())
        .filter(|c| !c.is_empty());
    let mut steps: Vec<String> = first.map(command).collect();
    let rest: Vec<String> = starts(app).map(|c| command(c) + " &").collect();
    if !rest.is_empty() {
        steps.push(format!("{{ {} }}", rest.join(" ")));
    }
    if steps.is_empty() {
        return Some(String::new());
    }
    if let Some(dir) = app["working-dir"].as_str().filter(|d| !d.is_empty()) {
        steps.insert(0, format!("cd {}", expand(dir)));
    }
    let steps = steps.join(" && ");
    (env.len() + steps.len() <= LONGEST).then(|| env.to_owned() + &steps)
}

fn variable(name: &str) -> bool {
    !name.starts_with(|c: char| c.is_ascii_digit())
        && !name.is_empty()
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// One word for a shell: `$(NAME)` is a variable, `$$` is one dollar, everything else is what it is. `parse_env_val` in
/// Sunshine's `process.cpp`.
fn expand(text: &str) -> String {
    let (mut out, mut plain, mut rest) = (String::new(), String::new(), text);
    while let Some((before, after)) = rest.split_once('$') {
        plain.push_str(before);
        let name = after.strip_prefix('(').and_then(|a| a.split_once(')'));
        if let Some((name, after)) = name.filter(|(n, _)| variable(n)) {
            if !plain.is_empty() {
                out.push_str(&util::quote(&plain));
                plain.clear();
            }
            out.push_str(&format!("\"${{{name}}}\""));
            rest = after;
        } else {
            plain.push('$');
            rest = after.strip_prefix('$').unwrap_or(after);
        }
    }
    plain.push_str(rest);
    if !plain.is_empty() || out.is_empty() {
        out.push_str(&util::quote(&plain));
    }
    out
}

/// `build_args` in Boost's `basic_cmd.hpp`: spaces separate, except between quotes; quotes around a whole word go away.
fn words(command: &str) -> Vec<String> {
    let (mut out, mut quoted, mut from) = (Vec::new(), false, 0);
    let mut word = |w: &str| {
        if !w.is_empty() {
            let bare = w.strip_prefix('"').and_then(|w| w.strip_suffix('"'));
            out.push(bare.unwrap_or(w).replace("\\\"", "\""));
        }
    };
    for (i, c) in command.char_indices() {
        if c == '"' {
            quoted = !quoted;
        } else if c == ' ' && !quoted {
            word(&command[from..i]);
            from = i + 1;
        }
    }
    word(&command[from..]);
    out
}

/// The file Sunshine would show, or None for its placeholder. `validate_app_image_path` in its `process.cpp`.
fn cover(path: &str) -> Option<String> {
    if !path.to_lowercase().ends_with(".png") {
        return None;
    }
    Some(match path {
        p if p.starts_with('/') => p.to_owned(),
        "./assets/steam.png" => format!("{ASSETS}/steam.png"),
        p => format!("{ASSETS}/{p}"),
    })
}

/// `calculate_app_id` in Sunshine's `process.cpp`: a CRC over the name and the picture's hash, cut to what a signed
/// 32 bit number can hold because clients keep it in one.
fn number(text: &str) -> u32 {
    (util::crc32(text.as_bytes()) as i32).unsigned_abs()
}

/// The cover of one entry as a JPEG. None: there is nothing on it worth showing.
pub fn art(paths: &Paths, seat: &str, game: &Game) -> io::Result<Option<Vec<u8>>> {
    let (file, own) = match &game.pic {
        Some(Pic::Seat(path)) => (
            util::open_in(&util::open_root(&root(paths, seat))?, path)?,
            false,
        ),
        Some(Pic::Own(path)) => (File::open(path)?, true),
        None => return Ok(None),
    };
    let mut file = BufReader::new(file);
    if own && file.fill_buf()?.starts_with(JPEG) {
        let mut b = Vec::new();
        file.take(MAX).read_to_end(&mut b)?;
        return Ok(Some(b));
    }
    let (w, h, mut rgb) = util::contain(move || shrink(file, 320))?;
    if !own {
        if blank(w, h, &rgb) {
            return Ok(None);
        }
        nameless(w, h, &mut rgb);
    }
    let mut out = Vec::new();
    jpeg_encoder::Encoder::new(&mut out, 82)
        .encode(&rgb, w as u16, h as u16, jpeg_encoder::ColorType::Rgb)
        .map_err(io::Error::other)?;
    Ok(Some(out))
}

/// Decodes a PNG row by row and averages it down to at most `max` pixels in width. The whole picture is never in memory.
fn shrink(file: impl io::BufRead + Seek, max: usize) -> io::Result<(usize, usize, Vec<u8>)> {
    // The largest row there can be takes 64 KB.
    let mut d = png::Decoder::new_with_limits(file, png::Limits { bytes: 4 << 20 });
    d.set_ignore_text_chunk(true);
    d.set_ignore_iccp_chunk(true);
    d.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut r = d.read_info().map_err(io::Error::other)?;
    let info = r.info();
    let (w, h) = (info.width as usize, info.height as usize);
    // The library falls over a palette with half a colour in it.
    let whole = info
        .palette
        .as_ref()
        .is_none_or(|p| p.len().is_multiple_of(3));
    if info.interlaced || !whole || w == 0 || h == 0 || w > 8192 || h > 8192 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "ein Bild in einer Form, die das Board nicht liest",
        ));
    }
    let channels = r.output_color_type().0.samples();
    let (tw, th) = if w > max {
        (max, (h * max / w).max(1))
    } else {
        (w, h)
    };
    let mut out = Vec::with_capacity(tw * th * 3);
    let mut sum = vec![[0u32; 4]; tw];
    for y in 0..h {
        let Some(row) = r.next_row().map_err(io::Error::other)? else {
            break;
        };
        for (x, px) in row.data().chunks_exact(channels).enumerate().take(w) {
            let (rgb, a) = match px {
                [g] => ([*g; 3], 255),
                [g, a] => ([*g; 3], u32::from(*a)),
                [r, g, b] => ([*r, *g, *b], 255),
                [r, g, b, a, ..] => ([*r, *g, *b], u32::from(*a)),
                [] => continue,
            };
            let s = &mut sum[x * tw / w];
            for i in 0..3 {
                // Transparent parts take the colour of the board's cards.
                s[i] += (u32::from(rgb[i]) * a + 0x1c * (255 - a)) / 255;
            }
            s[3] += 1;
        }
        if (y + 1) * th / h > y * th / h {
            for s in &mut sum {
                out.extend((0..3).map(|i| (s[i] / s[3].max(1)) as u8));
                *s = [0; 4];
            }
        }
    }
    out.resize(tw * th * 3, 0);
    Ok((tw, th, out))
}

/// The rows of the upper part, where Polyseat's own cards have the icon. `compose` in its `boxart.py`: below comes the name
/// of the entry, and an entry without an icon has only that.
fn upper(h: usize) -> usize {
    h * 11 / 20
}

/// The board writes the name itself, so it goes from such a card, and the icon comes into the middle. A cover fills its
/// edges with something else.
fn nameless(w: usize, h: usize, rgb: &mut [u8]) {
    const GROUND: [u8; 3] = [27, 36, 48];
    let bare = |p: &[u8]| p.iter().zip(GROUND).all(|(a, b)| a.abs_diff(b) < 5);
    let row = w * 3;
    let empty = |rgb: &[u8], y: usize| {
        rgb[y * row..][..row]
            .as_chunks::<3>()
            .0
            .iter()
            .all(|p| bare(p))
    };
    let card = empty(rgb, 0)
        && empty(rgb, h - 1)
        && rgb
            .chunks_exact(row)
            .all(|r| bare(&r[..3]) && bare(&r[row - 3..]));
    let icon = |y: &usize| !empty(rgb, *y);
    let (Some(from), Some(last)) = ((0..upper(h)).find(icon), (0..upper(h)).rfind(icon)) else {
        return;
    };
    if card {
        let (n, to) = (last + 1 - from, (h - (last + 1 - from)) / 2);
        rgb.copy_within(from * row..(from + n) * row, to * row);
        rgb[..to * row].as_chunks_mut::<3>().0.fill(GROUND);
        rgb[(to + n) * row..].as_chunks_mut::<3>().0.fill(GROUND);
    }
}

fn blank(w: usize, h: usize, rgb: &[u8]) -> bool {
    let top = &rgb[..w * upper(h) * 3];
    let first = top.get(..3).unwrap_or(&[0; 3]);
    let (pixels, _) = top.as_chunks::<3>();
    pixels
        .iter()
        .all(|p| p.iter().zip(first).all(|(a, b)| a.abs_diff(*b) < 12))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(w: u32, h: u32, color: png::ColorType, f: impl Fn(u32, u32) -> Vec<u8>) -> Vec<u8> {
        let mut out = Vec::new();
        let mut e = png::Encoder::new(&mut out, w, h);
        e.set_color(color);
        e.set_depth(png::BitDepth::Eight);
        let data: Vec<u8> = (0..h)
            .flat_map(|y| (0..w).map(move |x| (x, y)))
            .flat_map(|(x, y)| f(x, y))
            .collect();
        e.write_header().unwrap().write_image_data(&data).unwrap();
        out
    }

    fn fake(name: &str) -> Paths {
        let root = std::env::temp_dir().join(format!("board-games-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        Paths {
            run: root.join("run"),
            state: root.join("s"),
            root,
        }
    }

    fn put(p: &Paths, file: &str, data: &[u8]) {
        let f = root(p, "seat1").join(file);
        fs::create_dir_all(f.parent().unwrap()).unwrap();
        fs::write(f, data).unwrap();
    }

    #[test]
    fn which_sunshine_can_show_two_pictures() {
        for good in [
            "2026.914.233613-1.3",
            "2026.914.233613-2",
            "2026.1109.4-1",
            "2027.101.1-1",
        ] {
            assert!(loads_once(good), "{good}");
        }
        for bad in [
            "2026.914.233613-1.2",
            "2026.914.233613-1",
            "2026.1108.233613-9",
            "2025.1231.1-1",
            "2026.914.233613",
            "git-r12-1",
            "",
        ] {
            assert!(!loads_once(bad), "{bad}");
        }
    }

    #[test]
    fn numbers_like_sunshine() {
        // Without a picture only the name counts. CRC-32 of "Desktop" is 0x7ac0c9b4, below 2^31.
        assert_eq!(number("123456789"), (0xcbf4_3926_u32 as i32).unsigned_abs());
        assert_eq!(number("123456789"), 873_187_034);
    }

    #[test]
    fn a_shelf() {
        let p = fake("shelf");
        let art = picture(4, 4, png::ColorType::Rgb, |x, _| vec![x as u8 * 60, 0, 0]);
        put(&p, "home/player/.local/share/polyseat/art/a.png", &art);
        put(&p, "usr/share/sunshine/desktop.png", &art);
        put(&p, "usr/share/sunshine/fake.png", b"no picture");
        put(
            &p,
            "home/player/.config/sunshine/apps.json",
            br#"{"env":{},"apps":[
              {"name":"GTA VI","image-path":"/home/player/.local/share/polyseat/art/a.png","detached":["setsid steam steam://rungameid/7"],"prep-cmd":[{"do":"polyseat-workspace 2","undo":"x"}]},
              {"name":"Desktop","image-path":"desktop.png"},{"name":"Desktop","image-path":"desktop.png"},{"name":"Fake","image-path":"fake.png"},{"name":"Out","image-path":"../../../../etc/passwd.png"},{"no":"name"}]}"#,
        );
        put(&p, "home/player/.config/sunshine/sunshine_state.json", br#"{"root":{"uniqueid":"ab-cd","named_devices":[{"name":"SHIELD","uuid":"u1","cert":"secret","enabled":true},{"name":"alt","uuid":"u2","enabled":false}]}}"#);
        let s = load(&p, "seat1").unwrap();
        let hash = util::hex(ring::digest::digest(&ring::digest::SHA256, &art).as_ref());
        assert_eq!(
            s.games.iter().map(|g| g.id).collect::<Vec<_>>(),
            [
                number(&format!("GTA VI{hash}")),
                number(&format!("Desktop{hash}")),
                number(&format!("Desktop{hash}2")),
                number("Fake"),
                number("Out")
            ]
        );
        assert_eq!(
            s.games[0].run.as_deref(),
            Some("'polyseat-workspace' '2' && { 'setsid' 'steam' 'steam://rungameid/7' & }")
        );
        assert_eq!(
            (
                s.games[0].steam,
                s.games[1].steam,
                s.games[1].run.as_deref()
            ),
            (Some(7), None, Some(""))
        );
        assert_eq!(
            (s.games[0].art.as_str(), s.games[3].art.as_str()),
            (&hash[..12], "")
        );
        assert_eq!(
            (s.uuid.as_str(), s.clients.len(), s.clients[1].on),
            ("ab-cd", 2, false)
        );
        assert!(
            !serde_json::to_string(&s.clients)
                .unwrap()
                .contains("secret")
        );
        let jpg = super::art(&p, "seat1", &s.games[0]).unwrap().unwrap();
        assert!(jpg.starts_with(&[0xff, 0xd8, 0xff]));
        assert!(super::art(&p, "seat1", &s.games[3]).unwrap().is_none());
        assert!(load(&p, "seat9").is_err());
        fs::remove_dir_all(&p.root).unwrap();
    }

    /// Whoever sits in a seat can write there what they like.
    #[test]
    fn nothing_in_a_seat_is_without_end() {
        let p = fake("endless");
        let art = picture(4, 4, png::ColorType::Rgb, |_, _| vec![7; 3]);
        put(&p, "usr/share/sunshine/a.png", &art);
        let write = |apps: Value| put(&p, &APPS[1..], &serde_json::to_vec(&apps).unwrap());
        let entry = |i: u32| serde_json::json!({"name": format!("G{i}"), "cmd": "x"});
        // The variables are written into every entry, and a quote becomes four characters.
        let entries: Vec<Value> = (0..5000).map(entry).collect();
        write(serde_json::json!({"env": {"A": "'".repeat(400_000)}, "apps": entries}));
        let s = load(&p, "seat1").unwrap();
        assert_eq!(s.games.len(), ENTRIES);
        assert!(s.games.iter().all(|g| g.run.is_none()));
        // One that has to say more than there is room for, beside one that fits.
        let long = |n: usize| serde_json::json!({"name": "L", "cmd": "x".repeat(n)});
        write(serde_json::json!({"env": {"A": "1"}, "apps": [long(LONGEST), long(LONGEST - 40)]}));
        let s = load(&p, "seat1").unwrap();
        assert_eq!(s.games[0].run, None);
        assert!(
            s.games[1]
                .run
                .as_ref()
                .is_some_and(|r| r.len() > LONGEST - 40)
        );
        // Moonlight's number comes from the whole name, whatever is shown of it.
        let name = format!("{}\n", "ä".repeat(2000));
        write(serde_json::json!({"apps": [{"name": name, "image-path": "a.png"}]}));
        let s = load(&p, "seat1").unwrap();
        assert_eq!(s.games[0].n, "ä".repeat(120));
        assert_eq!(s.games[0].id, number(&format!("{name}{}", hash(&art))));
        let device = |i: u32| serde_json::json!({"name": format!("{i}{name}"), "uuid": name});
        let devices: Vec<Value> = (0..70).map(device).collect();
        let state = serde_json::json!({"root": {"uniqueid": name, "named_devices": devices}});
        put(&p, &STATE[1..], &serde_json::to_vec(&state).unwrap());
        let s = load(&p, "seat1").unwrap();
        assert_eq!(s.clients.len(), CLIENTS);
        let long = |t: &str| t.chars().count() > 120;
        assert!(!s.clients.iter().any(|c| long(&c.n) || long(&c.id)) && !long(&s.uuid));
        // A file that is too large is as good as none.
        put(&p, &APPS[1..], &vec![b' '; FILE as usize + 1]);
        assert!(load(&p, "seat1").unwrap().games.is_empty());
        fs::remove_dir_all(&p.root).unwrap();
    }

    /// 83 bytes that end a program: the library takes three bytes for each colour without looking.
    #[test]
    fn a_picture_that_is_a_trap() {
        let chunk = |kind: &[u8; 4], data: &[u8]| {
            let body = [kind, data].concat();
            let (size, sum) = (data.len() as u32, util::crc32(&body));
            [&size.to_be_bytes()[..], &body, &sum.to_be_bytes()].concat()
        };
        let with = |palette: &[u8]| {
            // One point, eight bits, colours from a palette. Its only row: no filter, colour 0.
            let head = [0, 0, 0, 1, 0, 0, 0, 1, 8, 3, 0, 0, 0];
            let row = [0x78, 0x9c, 0x63, 0x60, 0x00, 0x00, 0x00, 0x02, 0x00, 0x01];
            [
                PNG,
                &chunk(b"IHDR", &head),
                &chunk(b"PLTE", palette),
                &chunk(b"IDAT", &row),
                &chunk(b"IEND", &[]),
            ]
            .concat()
        };
        let read = |palette: &[u8]| shrink(io::Cursor::new(with(palette)), 100);
        assert_eq!(read(&[1, 2, 3]).unwrap(), (1, 1, vec![1, 2, 3]));
        assert_eq!(read(&[1, 2, 3, 4, 5, 6]).unwrap().2, [1, 2, 3]);
        for trap in [&[1, 2, 3, 4][..], &[1, 2, 3, 4, 5]] {
            assert!(read(trap).is_err());
        }
    }

    #[test]
    fn covers_of_the_owner() {
        let p = fake("covers");
        let plain = |r| picture(4, 6, png::ColorType::Rgb, move |_, _| vec![r, 0, 0]);
        put(&p, "usr/share/sunshine/a.png", &plain(1));
        put(
            &p,
            &APPS[1..],
            br#"{"apps":[{"name":"GTA VI","image-path":"a.png"},{"name":"GTA VI Online"},{"name":"GTA V"},{"name":"Desktop","image-path":"a.png"},{"name":"Tool"}]}"#,
        );
        let look = || load(&p, "seat1").unwrap().games;
        let (before, first) = (look(), stamp(&p, "seat1"));
        assert_eq!(first, stamp(&p, "seat1"));
        let dir = p.state.join(OWN);
        fs::create_dir_all(&dir).unwrap();
        let photo = b"\xff\xd8\xff and so on";
        for (name, data) in [
            ("gta.PNG", plain(200).as_slice()),
            ("GTA VI.jpg", photo),
            ("Desktop.txt", b"no cover"),
            ("Tool.png", b"no picture"),
            (".GTA VI Online.png", &plain(9)),
        ] {
            fs::write(dir.join(name), data).unwrap();
        }
        let now = look();
        // What Moonlight starts them by stays.
        let ids = |g: &[Game]| g.iter().map(|g| g.id).collect::<Vec<_>>();
        assert_eq!(ids(&now), ids(&before));
        assert_eq!(
            now.iter().map(|g| g.art.as_str()).collect::<Vec<_>>(),
            [
                &hash(photo)[..12],
                &hash(photo)[..12],
                &hash(&plain(200))[..12],
                &hash(&plain(1))[..12],
                ""
            ]
        );
        let art = |g: &Game| super::art(&p, "seat1", g).unwrap();
        assert_eq!(art(&now[0]).as_deref(), Some(photo.as_slice()));
        // One colour is what the owner wants, but not what a seat makes of an entry without a cover.
        assert!(art(&now[2]).unwrap().starts_with(JPEG));
        assert_eq!((art(&now[3]), art(&now[4])), (None, None));
        let second = stamp(&p, "seat1");
        assert_ne!(first, second);
        File::open(dir.join("gta.PNG"))
            .unwrap()
            .set_modified(SystemTime::UNIX_EPOCH)
            .unwrap();
        assert_ne!(second, stamp(&p, "seat1"));
        fs::remove_dir_all(&p.root).unwrap();
    }

    #[test]
    fn numbers_of_steam() {
        let start = "setsid /usr/local/bin/polyseat-game run /home/player/.local/share/polyseat-board/steam-game 11717081734582370304";
        for (command, number) in [
            ("setsid steam steam://rungameid/2139460", Some(2_139_460)),
            (
                "steam steam://rungameid/11717081734582370304",
                Some(2_728_095_682),
            ),
            (start, Some(2_728_095_682)),
            ("setsid polyseat-game run lutris lutris:rungameid/3", None),
            ("steam steam://rungameid/", None),
            ("steam steam://open/bigpicture", None),
        ] {
            assert_eq!(steam(command), number, "{command}");
        }
    }

    #[test]
    fn words_like_sunshine() {
        let w = |c: &str| words(c);
        assert_eq!(w("setsid  heroic "), ["setsid", "heroic"]);
        assert_eq!(w(r#"a "b  c" "" d"#), ["a", "b  c", "", "d"]);
        // Only quotes around the whole word go away.
        assert_eq!(w(r#"--t="a b" x\"y"#), [r#"--t="a b""#, r#"x"y"#]);
        assert!(w("  ").is_empty());
        assert_eq!(expand("/usr/$LIB/x.so"), "'/usr/$LIB/x.so'");
        assert_eq!(
            expand("$(PATH):$(HOME)/a b"),
            r#""${PATH}"':'"${HOME}"'/a b'"#
        );
        assert_eq!(expand("$$5 $ $(a;b) $("), "'$5 $ $(a;b) $('");
        assert_eq!(
            (expand(""), expand("$(X)")),
            ("''".into(), r#""${X}""#.into())
        );
    }

    #[test]
    fn starts_like_sunshine() {
        let dir = std::env::temp_dir().join(format!("board-script-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("a game's folder")).unwrap();
        // Says what it was given: its words, its folder and what Sunshine sets for it.
        let tool = |name: &str, more: &str| {
            use std::os::unix::fs::PermissionsExt;
            let f = dir.join(name);
            fs::write(&f, format!("#!/bin/sh\n{{ for a; do printf '[%s]' \"$a\"; done; printf ' %s %s %s' \"${{PWD##*/}}\" \"$MANGOHUD\" \"$SHIM\"; }} >> \"$OUT/{name}\"\n{more}\n")).unwrap();
            fs::set_permissions(&f, fs::Permissions::from_mode(0o755)).unwrap();
        };
        tool("prep", "");
        tool("game", "");
        tool("other", "");
        tool("broken", "exit 3");
        let env = serde_json::json!({"MANGOHUD": "1", "PATH": "$(PATH):$(TOOLS)", "SHIM": "/usr/$LIB/x.so", "no name": "x"});
        let start = |app: Value| {
            for f in ["prep", "game", "other", "broken"] {
                let _ = fs::remove_file(dir.join("out").join(f));
            }
            fs::create_dir_all(dir.join("out")).unwrap();
            let line = format!(
                "export OUT={} TOOLS={}; {}\nwait",
                util::quote(&dir.join("out").to_string_lossy()),
                util::quote(&dir.to_string_lossy()),
                script(&exports(&env), &app).unwrap()
            );
            util::run(
                std::path::Path::new("/bin/sh"),
                &["-c", &line],
                std::time::Duration::from_secs(5),
                false,
            )
            .unwrap();
            ["prep", "game", "other"]
                .map(|f| fs::read_to_string(dir.join("out").join(f)).unwrap_or_default())
        };
        // Heroic starts by an address with an ampersand.
        let said = start(serde_json::json!({
            "prep-cmd": [{"do": "prep 2", "undo": "never"}, {"do": ""}],
            "detached": ["game heroic://launch?appName=x&runner=y;z", "other \"a  b\" $HOME `id` it's $$"],
            "working-dir": dir.join("a game's folder"),
        }));
        assert_eq!(
            said,
            [
                "[2] a game's folder 1 /usr/$LIB/x.so",
                "[heroic://launch?appName=x&runner=y;z] a game's folder 1 /usr/$LIB/x.so",
                "[a  b][$HOME][`id`][it's][$] a game's folder 1 /usr/$LIB/x.so",
            ]
        );
        // What fails before the game keeps it from starting, and so does a folder that is gone.
        let detached = serde_json::json!(["game"]);
        assert_eq!(
            start(serde_json::json!({"prep-cmd": [{"do": "broken"}], "detached": detached}))[1],
            ""
        );
        assert_eq!(
            start(serde_json::json!({"working-dir": dir.join("gone"), "detached": detached}))[1],
            ""
        );
        assert!(start(serde_json::json!({"cmd": "game x"}))[1].starts_with("[x] "));
        let nothing = serde_json::json!({"cmd": ""});
        assert_eq!(script(&exports(&env), &nothing).as_deref(), Some(""));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn shrinks() {
        // Left half red, right half transparent.
        let b = picture(1000, 500, png::ColorType::Rgba, |x, _| {
            if x < 500 {
                vec![255, 0, 0, 255]
            } else {
                vec![9, 9, 9, 0]
            }
        });
        let (w, h, rgb) = shrink(io::Cursor::new(b), 100).unwrap();
        assert_eq!((w, h, rgb.len()), (100, 50, 15000));
        assert_eq!(
            (&rgb[..3], &rgb[14997..]),
            ([255u8, 0, 0].as_slice(), [0x1cu8; 3].as_slice())
        );
        assert!(!blank(w, h, &rgb));
        let b = picture(3, 2, png::ColorType::Grayscale, |x, y| {
            vec![(x + y) as u8 * 10]
        });
        assert_eq!(
            shrink(io::Cursor::new(b), 100).unwrap(),
            (
                3,
                2,
                vec![
                    0, 0, 0, 10, 10, 10, 20, 20, 20, 10, 10, 10, 20, 20, 20, 30, 30, 30
                ]
            )
        );
        assert!(shrink(io::Cursor::new(b"\x89PNG\r\n\x1a\nrubbish".to_vec()), 100).is_err());
        // Only a name in the lower half.
        let b = picture(60, 90, png::ColorType::Rgb, |x, y| {
            if y == 60 && x > 20 {
                vec![255; 3]
            } else {
                vec![0x1e, 0x24, 0x30]
            }
        });
        let (w, h, rgb) = shrink(io::Cursor::new(b), 60).unwrap();
        assert!(blank(w, h, &rgb));
        // An icon and a name: the name goes, the icon comes into the middle. A cover stays as it is.
        for (ground, card) in [([27, 36, 48], true), ([9, 9, 9], false)] {
            let b = picture(60, 90, png::ColorType::Rgb, |x, y| {
                let on = (20..40).contains(&x) && ((10..20).contains(&y) || y == 60);
                if on { vec![255; 3] } else { ground.to_vec() }
            });
            let (w, h, mut rgb) = shrink(io::Cursor::new(b), 60).unwrap();
            nameless(w, h, &mut rgb);
            let light: Vec<usize> = (0..90).filter(|y| rgb[(y * w + 30) * 3] == 255).collect();
            let kept: Vec<usize> = (10..20).chain([60]).collect();
            assert_eq!(light, if card { (40..50).collect() } else { kept });
            assert!((0..90).all(|y| rgb[y * w * 3..][..3] == ground));
        }
    }
}
