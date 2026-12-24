//! The keyboards, mice and controllers plugged into this server that the owner gave to a seat.
//!
//! polyseatd lists what a seat has as well, but as the kernel sees it: several input devices for every keyboard and every
//! controller, one for each thing it could be, and among them those that Sunshine and Polyseat make by software.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::host::Paths;
use crate::seats::name_ok;
use crate::util::{cut, read};

/// The owner's list. polyseatd's broker gives a seat nothing of this server's own hardware but what stands in it.
const GIVEN: &str = "/boot/config/plugins/polyseat-unraid/assign.json";

#[derive(Serialize, Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct InputView {
    pub n: String,
    /// keyboard, mouse or controller
    pub kind: &'static str,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Given {
    vendor: String,
    product: String,
    seat: String,
    /// Only some of its interfaces, which does not make it another device.
    #[serde(default, rename = "interfaces")]
    _interfaces: Option<Vec<u8>>,
}

/// The list, or nothing at all if anything is wrong with it. The broker is as strict.
fn given(text: &str) -> Vec<Given> {
    let list: Vec<Given> = serde_json::from_str(text).unwrap_or_default();
    let hex = |s: &str| {
        s.len() == 4
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    };
    let fine = list.iter().enumerate().all(|(i, g)| {
        let twice = |o: &Given| o.vendor == g.vendor && o.product == g.product;
        hex(&g.vendor) && hex(&g.product) && name_ok(&g.seat) && !list[..i].iter().any(twice)
    });
    if fine { list } else { Vec::new() }
}

/// What is plugged in right now, by seat, each device once.
pub fn plugged(paths: &Paths) -> BTreeMap<String, Vec<InputView>> {
    let mut out: BTreeMap<String, Vec<InputView>> = BTreeMap::new();
    let given = given(&read(&paths.at(GIVEN), 1 << 16).unwrap_or_default());
    if given.is_empty() {
        return out;
    }
    for dir in children(&paths.at("/sys/bus/usb/devices")) {
        let (vendor, product) = (word(&dir, "idVendor"), word(&dir, "idProduct"));
        let mine = |g: &&Given| g.vendor == vendor && g.product == product;
        if let Some(g) = given.iter().find(mine) {
            out.entry(g.seat.clone()).or_default().push(InputView {
                n: name(&word(&dir, "manufacturer"), &word(&dir, "product")),
                kind: kind(&dir),
            });
        }
    }
    for list in out.values_mut() {
        list.sort();
        *list = list
            .chunk_by(|a, b| a == b)
            .map(|same| match same.len() {
                1 => same[0].clone(),
                n => InputView {
                    n: format!("{n} × {}", same[0].n),
                    kind: same[0].kind,
                },
            })
            .collect();
    }
    out
}

fn children(dir: &Path) -> Vec<PathBuf> {
    let mut all: Vec<PathBuf> = fs::read_dir(dir)
        .map(|d| d.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    all.sort();
    all
}

/// One of the device's own words about itself, without the spaces some of them are filled up with.
fn word(dir: &Path, file: &str) -> String {
    let text = read(&dir.join(file), 1024).unwrap_or_default();
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// What its maker calls it. A short name says little without the maker: "USB Receiver".
fn name(maker: &str, product: &str) -> String {
    let first = |s: &str| s.split(' ').next().unwrap_or("").to_lowercase();
    if product.is_empty() {
        return "Ein Gerät ohne Namen".into();
    }
    if maker.is_empty() || first(maker) == first(product) || product.split(' ').count() > 2 {
        return cut(product);
    }
    cut(&format!("{maker} {product}"))
}

/// What its first part for input offers to a computer that is still starting up. A controller offers nothing there.
fn kind(dir: &Path) -> &'static str {
    let part = children(dir)
        .into_iter()
        .find(|p| word(p, "bInterfaceClass") == "03");
    match part.map(|p| word(&p, "bInterfaceProtocol")).as_deref() {
        Some("01") => "keyboard",
        Some("02") => "mouse",
        _ => "controller",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_device_once() {
        let dir = std::env::temp_dir().join(format!("board-inputs-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let paths = Paths {
            root: dir.clone(),
            run: dir.clone(),
            state: dir.clone(),
        };
        let put = |path: String, text: &str| {
            let p = paths.at(&path);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, text).unwrap();
        };
        // Class and protocol of each interface, as the real ones have them.
        let plug = |at: &str, id: &str, maker: &str, product: &str, parts: &[(&str, &str)]| {
            let usb = format!("/sys/bus/usb/devices/{at}");
            let (v, p) = id.split_once(':').unwrap();
            for (file, text) in [("idVendor", v), ("idProduct", p), ("product", product)] {
                put(format!("{usb}/{file}"), &format!("{text}\n"));
            }
            if !maker.is_empty() {
                put(format!("{usb}/manufacturer"), &format!("{maker}\n"));
            }
            for (i, (class, protocol)) in parts.iter().enumerate() {
                put(
                    format!("{usb}/{at}:1.{i}/bInterfaceClass"),
                    &format!("{class}\n"),
                );
                put(
                    format!("{usb}/{at}:1.{i}/bInterfaceProtocol"),
                    &format!("{protocol}\n"),
                );
            }
        };
        let seat = |seat: &str| -> Vec<String> {
            let mut all = plugged(&paths);
            let list = all.remove(seat).unwrap_or_default();
            list.iter()
                .map(|i| format!("{}: {}", i.kind, i.n))
                .collect()
        };
        let give = |text: &str| put(GIVEN.into(), text);

        plug(
            "3-3",
            "1532:0226",
            "Razer",
            "Razer Huntsman Elite",
            &[("03", "01"), ("03", "01"), ("03", "02")],
        );
        plug(
            "3-4",
            "1532:008f",
            "",
            "Razer Naga Pro",
            &[("03", "02"), ("03", "01")],
        );
        plug(
            "3-1.3",
            "28de:1304",
            "Valve Software",
            "Steam Controller Puck",
            &[("02", "00"), ("0a", "00"), ("03", "00"), ("03", "00")],
        );
        plug(
            "3-5",
            "046d:c52b",
            "Logitech",
            "USB  Receiver   ",
            &[("03", "01"), ("03", "02")],
        );
        plug(
            "3-6",
            "045e:0b12",
            "Microsoft",
            "Controller",
            &[("ff", "d0")],
        );
        plug(
            "3-7",
            "045e:0b12",
            "Microsoft",
            "Controller",
            &[("ff", "d0")],
        );
        plug("3-8", "1111:2222", "", "", &[]);
        plug(
            "3-9",
            "1d6b:0104",
            "JetKVM",
            "USB Emulation Device",
            &[("03", "01")],
        );

        // Nothing is given to a seat before the owner says so.
        assert!(plugged(&paths).is_empty());
        give(
            r#"[{"vendor":"1532","product":"0226","seat":"seat1"},{"vendor":"28de","product":"1304","seat":"seat1","interfaces":[2,3]},
                {"vendor":"1532","product":"0090","seat":"seat1"},{"vendor":"1532","product":"008f","seat":"seat2"},{"vendor":"046d","product":"c52b","seat":"seat2"},
                {"vendor":"045e","product":"0b12","seat":"seat2"},{"vendor":"1111","product":"2222","seat":"seat2"}]"#,
        );
        assert_eq!(
            seat("seat1"),
            [
                "keyboard: Razer Huntsman Elite",
                "controller: Steam Controller Puck"
            ]
        );
        assert_eq!(
            seat("seat2"),
            [
                "controller: Ein Gerät ohne Namen",
                "keyboard: Logitech USB Receiver",
                "controller: 2 × Microsoft Controller",
                "mouse: Razer Naga Pro",
            ]
        );
        assert!(seat("seat3").is_empty());

        // A list the broker would refuse gives nothing to anybody.
        for wrong in [
            "",
            "{}",
            r#"[{"vendor":"1532","product":"0226","seat":"seat1"},{"vendor":"1532","product":"0226","seat":"seat2"}]"#,
            r#"[{"vendor":"1532","product":"0226","seat":"seat1"},{"vendor":"28DE","product":"1304","seat":"seat1"}]"#,
            r#"[{"vendor":"1532","product":"0226","seat":"seat1","name":"Tastatur"}]"#,
            r#"[{"vendor":"1532","product":"0226","seat":"../seat1"}]"#,
        ] {
            give(wrong);
            assert!(plugged(&paths).is_empty(), "{wrong}");
        }
        let _ = fs::remove_dir_all(&dir);
    }
}
