//! The programs somebody added to Steam themselves. Steam tells nobody about them, so a seat gives each an entry of its
//! own, from which Polyseat takes them into Moonlight's list: ../../../helper/shortcuts.py. Here is when that runs.

use std::time::SystemTime;

use crate::games;
use crate::host::Paths;
use crate::util;

const SCRIPT: &str = include_str!("../../../helper/shortcuts.py");
/// Where Steam keeps what belongs to its accounts, each in a folder that is a number.
const ACCOUNTS: &str = "/home/player/.local/share/Steam/userdata";
/// More nobody has, and whoever sits in the seat can make as many folders as they like.
const MOST: usize = 32;

/// When the files were written that the entries come from, and how long they are.
pub type Stamp = Vec<Option<(SystemTime, u64)>>;

/// Steam's lists, and Moonlight's: what is there by another way needs no second entry.
pub fn stamp(paths: &Paths, seat: &str) -> Stamp {
    let Ok(root) = util::open_root(&games::root(paths, seat)) else {
        return Stamp::new();
    };
    let time = |file: &str| {
        let about = util::open_in(&root, file).ok()?.metadata().ok()?;
        Some((about.modified().ok()?, about.len()))
    };
    util::names_in(&root, ACCOUNTS, MOST)
        .unwrap_or_default()
        .iter()
        .map(|account| time(&format!("{ACCOUNTS}/{account}/config/shortcuts.vdf")))
        .chain([time(games::APPS)])
        .collect()
}

/// What the seat runs, as one line for its shell. Nothing in it comes from outside.
pub fn command() -> String {
    format!("exec python3 -I -c '{}'", SCRIPT.replace('\'', r"'\''"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::process::Command;

    #[test]
    fn a_shell_gets_the_whole_script() {
        let line = command();
        // sway takes 30,000 bytes.
        assert!(line.len() < 25_000, "{}", line.len());
        let said = line.replacen("exec python3 -I -c", "printf %s", 1);
        let shell = Command::new("sh").args(["-c", &said]).output().unwrap();
        assert_eq!(String::from_utf8(shell.stdout).unwrap(), SCRIPT);
    }

    #[test]
    fn when_there_is_something_new() {
        let top = std::env::temp_dir().join(format!("board-shortcuts-{}", std::process::id()));
        let _ = fs::remove_dir_all(&top);
        let p = Paths {
            run: top.join("run"),
            state: top.join("s"),
            root: top.clone(),
        };
        let put = |file: &str, text: &str| {
            let f = games::root(&p, "seat1").join(&file[1..]);
            fs::create_dir_all(f.parent().unwrap()).unwrap();
            fs::write(f, text).unwrap();
        };
        let look = || stamp(&p, "seat1");
        assert!(look().is_empty());
        put(games::APPS, "{}");
        let first = look();
        assert_eq!((first.len(), first.clone()), (1, look()));
        // Somebody logs in, adds something, adds another one, and Polyseat writes its list anew.
        let list = |user: &str| format!("{ACCOUNTS}/{user}/config/shortcuts.vdf");
        put(&format!("{ACCOUNTS}/129/config/x"), "");
        let mut seen = vec![first, look()];
        for (file, text) in [
            (list("129"), "a"),
            (list("129"), "ab"),
            (list("7"), "a"),
            (games::APPS.into(), "{ }"),
        ] {
            put(&file, text);
            assert!(!seen.contains(&look()), "{file} {text}");
            seen.push(look());
            assert_eq!(seen.last(), Some(&look()));
        }
        // Without end, or out of the seat.
        for i in 0..100 {
            put(&list(&format!("9{i:03}")), "x");
        }
        assert_eq!(look().len(), MOST + 1);
        let folder = games::root(&p, "seat1").join(&ACCOUNTS[1..]);
        fs::remove_dir_all(&folder).unwrap();
        std::os::unix::fs::symlink("/etc", &folder).unwrap();
        assert_eq!(look().len(), 1);
        fs::remove_dir_all(&top).unwrap();
    }
}
