//! The board's own settings, one JSON file on the flash drive. It holds secrets (the push key, a Home Assistant token), so
//! nothing of it goes to a client except through the views made for that.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::util;

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct Config {
    pub schema: u32,
    /// Who may use the board.
    pub keys: Vec<Key>,
    pub devices: Vec<Device>,
    /// Paired names the owner does not want to see as devices.
    pub hidden: Vec<String>,
    pub notify: Notify,
    /// The key notifications are signed with, as crates/push stores it.
    pub vapid: String,
    pub home: Home,
    /// The owner's own script that hands the card to a virtual machine and takes it back. Only ever set in this file:
    /// a program to run is nothing a web page may choose.
    pub vm_script: String,
    /// The seats are not to tell how long the pictures of a game take.
    pub unmeasured: bool,
    /// Nor is there to be a picture of a game that stutters.
    pub unseen: bool,
    /// Games do not come first when all cores have work.
    pub equal: bool,
    /// Whoever has to make do with less while somebody plays, by the names crowd.rs has for them.
    pub quiet: Vec<String>,
    /// So many pictures a second a game may draw at the most, by its name.
    pub limits: BTreeMap<String, u32>,
    pub last: Option<Last>,
}

impl Config {
    /// Whether a device that is to have a helper ever got one.
    pub fn helped(&self, d: &Device) -> bool {
        d.open == Open::Helper && self.keys.iter().any(|k| k.device == d.id)
    }
}

/// What somebody has played last, and on which device.
#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Debug)]
#[serde(default)]
pub struct Last {
    pub device: String,
    pub seat: String,
    /// The entry of the seat. Its number changes with its cover, so the name is there, too.
    pub app: u32,
    pub name: String,
    /// When the game began.
    pub at: i64,
}

/// Something with a screen and Moonlight on it.
#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Debug)]
#[serde(default)]
pub struct Device {
    pub id: String,
    pub name: String,
    /// tv, laptop, tablet or pc: the symbol, and which helper the page has for it.
    pub kind: String,
    /// The names it is paired under in the seats' Sunshine.
    pub clients: Vec<String>,
    pub open: Open,
    /// The size it asked for when it last started something itself, as polyseat-resize takes it.
    pub mode: String,
    /// Moonlight was opened there by the board at least once.
    pub proven: bool,
}

/// How the board gets Moonlight to open there.
#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Debug)]
#[serde(tag = "by", rename_all = "lowercase")]
pub enum Open {
    /// Not at all: the person opens it, the board prepares everything and waits.
    #[default]
    Hand,
    Adb {
        addr: String,
        package: String,
    },
    /// The helper on a Windows machine or an Android device, which asks the board for work.
    Helper,
    /// The Home Assistant app on an Android device, told by a notification command.
    Home {
        service: String,
        package: String,
    },
}

#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(default)]
pub struct Notify {
    pub pair: bool,
    pub ram: bool,
    pub end: bool,
    pub ready: bool,
    pub broken: bool,
    /// How a game ran, when it is over.
    pub report: bool,
    /// Gigabytes left at which the warning comes.
    pub ram_gb: f64,
}

impl Default for Notify {
    fn default() -> Notify {
        Notify {
            pair: true,
            ram: true,
            end: true,
            ready: true,
            broken: true,
            report: true,
            ram_gb: 7.0,
        }
    }
}

/// A browser that was connected with a code, or a helper on a PC or a tablet.
#[derive(Serialize, Deserialize, Clone, Default, PartialEq)]
#[serde(default)]
pub struct Key {
    pub id: String,
    pub name: String,
    /// SHA-256 of the key. The key itself is only over there.
    pub hash: String,
    pub added: i64,
    /// Written once a day at most, to spare the flash drive.
    pub seen: i64,
    /// The helper's: the device it opens Moonlight on. Such a key is good for nothing else.
    pub device: String,
    /// Where its notifications go, if it wants them.
    pub push: Option<Push>,
}

#[derive(Serialize, Deserialize, Clone, PartialEq)]
pub struct Push {
    pub endpoint: String,
    pub p256dh: String,
    pub auth: String,
}

impl Push {
    pub fn address(&self) -> push::Subscription {
        push::Subscription {
            endpoint: self.endpoint.clone(),
            p256dh: self.p256dh.clone(),
            auth: self.auth.clone(),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct Home {
    pub url: String,
    pub token: String,
}

pub struct Store {
    path: PathBuf,
    now: Mutex<Config>,
}

impl Store {
    pub fn load(dir: &std::path::Path) -> Store {
        let path = dir.join("board.json");
        let config = match fs::read(&path) {
            Ok(b) => serde_json::from_slice(&b).unwrap_or_else(|e| {
                // Kept, so that nothing the owner set up is lost to a slip in a hand edit.
                let bad = path.with_extension("json.bad");
                crate::log!(
                    "board.json is not readable ({e}); it is kept as {}",
                    bad.display()
                );
                let _ = fs::rename(&path, bad);
                Config::default()
            }),
            Err(_) => Config::default(),
        };
        Store {
            path,
            now: Mutex::new(config),
        }
    }

    /// `f` is brief and asks nobody else: everybody needs the settings, often while they hold a lock of their own.
    pub fn get<T>(&self, f: impl FnOnce(&Config) -> T) -> T {
        f(&util::lock(&self.now))
    }

    pub fn free(&self) -> bool {
        util::free(&self.now)
    }

    /// Changes the settings and writes them. If they cannot be written, nothing is changed.
    pub fn edit<T>(&self, f: impl FnOnce(&mut Config) -> Result<T, String>) -> Result<T, String> {
        let mut now = util::lock(&self.now);
        let mut new = now.clone();
        let out = f(&mut new)?;
        new.schema = 1;
        let text = serde_json::to_vec_pretty(&new).map_err(|e| e.to_string())?;
        if let Some(dir) = self.path.parent() {
            let _ = fs::create_dir_all(dir);
        }
        util::write_atomic(&self.path, &text, 0o600)
            .map_err(|e| format!("Einstellungen nicht gespeichert: {e}"))?;
        *now = new;
        Ok(out)
    }
}

/// A short id for something the owner named.
pub fn slug(name: &str, taken: impl Fn(&str) -> bool) -> String {
    let base: String = name
        .to_lowercase()
        .chars()
        .filter_map(|c| match c {
            'a'..='z' | '0'..='9' => Some(c),
            'ä' => Some('a'),
            'ö' => Some('o'),
            'ü' => Some('u'),
            _ => None,
        })
        .take(16)
        .collect();
    let base = if base.is_empty() {
        "geraet".into()
    } else {
        base
    };
    (1..)
        .map(|i| {
            if i == 1 {
                base.clone()
            } else {
                format!("{base}{i}")
            }
        })
        .find(|s| !taken(s))
        .unwrap_or(base)
}

/// What a paired name probably is. Only a first guess, the owner can change it.
pub fn guess(client: &str) -> (String, &'static str) {
    let l = client.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| l.contains(w));
    if l == "roth" {
        // What Moonlight says on every device whose owner did not type a name.
        ("Unbenannt".into(), "pc")
    } else if has(&["shield"]) {
        ("Shield".into(), "tv")
    } else if has(&["surface"]) {
        ("Surface".into(), "laptop")
    } else if has(&["tab", "pad"]) {
        ("Tablet".into(), "tablet")
    } else if has(&["tv", "fernseh", "chromecast"]) {
        (client.into(), "tv")
    } else if has(&["book", "laptop"]) {
        (client.into(), "laptop")
    } else {
        (client.into(), "pc")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn keeps_what_it_is_told() {
        let dir = std::env::temp_dir().join(format!("board-config-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let s = Store::load(&dir);
        let tv = Device {
            id: "shield".into(),
            name: "Shield".into(),
            kind: "tv".into(),
            clients: vec!["SHIELD".into()],
            open: Open::Adb {
                addr: "192.168.1.5:5555".into(),
                package: "com.limelight".into(),
            },
            ..Device::default()
        };
        s.edit(|c| {
            c.devices.push(tv.clone());
            c.notify.ram_gb = 8.0;
            Ok(())
        })
        .unwrap();
        assert_eq!(
            s.edit(|c| {
                c.devices.clear();
                Err::<(), _>("nein".into())
            }),
            Err("nein".into())
        );
        let mode = fs::metadata(dir.join("board.json"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        let s = Store::load(&dir);
        assert!(s.get(|c| c.devices == [tv.clone()] && c.notify.ram_gb == 8.0 && c.notify.pair));
        // An older or a hand-written file with less in it.
        fs::write(
            dir.join("board.json"),
            r#"{"devices":[{"id":"x","name":"X"}],"future":1}"#,
        )
        .unwrap();
        assert!(Store::load(&dir).get(|c| c.devices[0].open == Open::Hand
            && c.notify.ram
            && !c.unmeasured
            && c.last.is_none()));
        fs::write(dir.join("board.json"), "{broken").unwrap();
        assert!(Store::load(&dir).get(|c| c.devices.is_empty()));
        assert!(dir.join("board.json.bad").exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn names() {
        assert_eq!(slug("Mein Gerät!", |_| false), "meingerat");
        assert_eq!(slug("Shield", |s| s == "shield"), "shield2");
        assert_eq!(slug("日本", |_| false), "geraet");
        assert_eq!(guess("SHIELDAndroidTV"), ("Shield".into(), "tv"));
        assert_eq!(guess("TabS9-Ultra").1, "tablet");
        assert_eq!(guess("whatever"), ("whatever".into(), "pc"));
        assert_eq!(guess("roth"), ("Unbenannt".into(), "pc"));
    }
}
