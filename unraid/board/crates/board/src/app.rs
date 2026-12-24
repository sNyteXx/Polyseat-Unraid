//! Everything the parts share.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Serialize;

use crate::access::{self, Access, KeyView};
use crate::alerts::Alerts;
use crate::calm::{self, Calm};
use crate::config::{Device, Key, Open, Store, guess, slug};
use crate::daemon::Daemon;
use crate::devices::Devices;
use crate::door::Sign;
use crate::film::Album;
use crate::gpu::{Docker, Gpu, GpuView};
use crate::host::Paths;
use crate::hub::Hub;
use crate::jobs::Jobs;
use crate::play::Play;
use crate::plays::Plays;
use crate::remote::Cameras;
use crate::seats::Seats;
use crate::util;

pub struct App {
    pub paths: Paths,
    pub hub: Hub,
    pub store: Store,
    pub access: Access,
    /// What door.rs last found out about the way in.
    pub sign: Mutex<Sign>,
    pub play: Play,
    pub gpu: Gpu,
    pub docker: Docker,
    pub daemon: Daemon,
    pub seats: Seats,
    pub devices: Devices,
    pub jobs: Jobs,
    pub alerts: Alerts,
    pub cameras: Cameras,
    pub plays: Plays,
    pub album: Album,
    pub calm: Calm,
    pub pairs: Mutex<Vec<Pairing>>,
    /// The last look at the card.
    pub card: Mutex<GpuView>,
    /// How many are moving the card: nvidia-smi stays away.
    movers: Arc<AtomicUsize>,
}

/// Whoever holds one is moving the card. It goes with the call that does, not with the job that waits for it: somebody
/// may call the job off, and the controller goes on.
pub struct Mover(Arc<AtomicUsize>);

impl Drop for Mover {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// So many devices the board finds by itself. A seat that says it is paired with ever new ones fills neither the page nor
/// the flash drive.
const DEVICES: usize = 48;

/// A device that waits for its PIN.
#[derive(Serialize, Clone, PartialEq, Debug)]
pub struct Pairing {
    pub seat: String,
    pub id: String,
    pub name: String,
    pub since: i64,
}

#[derive(Serialize)]
struct DeviceView {
    id: String,
    n: String,
    kind: String,
    /// hand, adb, helper or home
    by: &'static str,
    /// The board can open Moonlight there itself.
    ready: bool,
    proven: bool,
    clients: Vec<String>,
    /// Seats it is paired with.
    seats: Vec<String>,
    mode: String,
    addr: String,
    service: String,
    /// The helper there, once one was connected.
    helper: Option<HelperView>,
}

#[derive(Serialize)]
struct HelperView {
    /// What it says it is on. The one for Windows says nothing.
    n: String,
    /// What somebody still has to do there.
    todo: Vec<String>,
}

#[derive(Serialize)]
struct Settings<'a> {
    notify: &'a crate::config::Notify,
    /// The frame rates of games are measured, and there are pictures of those that stutter.
    fps: bool,
    shots: bool,
    /// Games come first when all cores have work.
    first: bool,
    /// Who gets less of the processor while somebody plays, and which games have a limit.
    quiet: Vec<Quiet<'a>>,
    limits: Vec<Limit<'a>>,
    /// What a browser needs to subscribe.
    key: String,
    keys: &'a [KeyView],
    home: HomeView<'a>,
}

#[derive(Serialize)]
struct Quiet<'a> {
    n: &'a str,
    cores: u64,
}

#[derive(Serialize)]
struct Limit<'a> {
    n: &'a str,
    fps: u32,
}

#[derive(Serialize)]
struct HomeView<'a> {
    url: &'a str,
    set: bool,
}

impl App {
    pub fn new(paths: Paths) -> App {
        let store = Store::load(&paths.state);
        App {
            hub: Hub::new(),
            access: Access::default(),
            sign: Mutex::new(Sign {
                why: "the board has only just started".into(),
                ..Sign::default()
            }),
            play: Play::new(&paths),
            gpu: Gpu::new(&paths),
            docker: Docker::new(&paths),
            daemon: Daemon::new(&paths),
            seats: Seats::new(&paths),
            devices: Devices::new(paths.state.join("adb")),
            jobs: Jobs::default(),
            alerts: Alerts::load(&paths),
            cameras: Cameras::default(),
            plays: Plays::load(paths.state.join("plays")),
            album: Album::new(&paths),
            calm: Calm::load(&paths),
            pairs: Mutex::default(),
            card: Mutex::default(),
            movers: Arc::default(),
            store,
            paths,
        }
    }

    /// Before the card changes hands: whoever takes it checks that no process uses it, and nvidia-smi would be one.
    #[must_use]
    pub fn hand_over(&self) -> Mover {
        self.movers.fetch_add(1, Ordering::SeqCst);
        let mover = Mover(self.movers.clone());
        self.gpu.settle();
        mover
    }

    pub fn moving(&self) -> bool {
        self.movers.load(Ordering::SeqCst) > 0
    }

    pub fn card_seen(&self, v: &GpuView) {
        self.hub.put("gpu", v);
        util::lock(&self.card).clone_from(v);
    }

    pub fn device(&self, id: &str) -> Option<Device> {
        self.store
            .get(|c| c.devices.iter().find(|d| d.id == id).cloned())
    }

    /// Every name paired with a seat is a device until the owner says otherwise.
    pub fn adopt_devices(&self) {
        let offers = self.seats.offers();
        let names = offers
            .values()
            .flat_map(|o| &o.clients)
            .filter(|c| !c.n.is_empty())
            .map(|c| &c.n);
        let new: Vec<String> = self.store.get(|c| {
            let known = |n: &str| {
                c.hidden.iter().any(|h| h == n)
                    || c.devices.iter().any(|d| d.clients.iter().any(|x| x == n))
            };
            let mut new: Vec<String> = names.filter(|n| !known(n)).cloned().collect();
            new.sort();
            new.dedup();
            new.truncate(DEVICES.saturating_sub(c.devices.len()));
            new
        });
        if new.is_empty() {
            return;
        }
        let done = self.store.edit(|c| {
            for client in new {
                let (name, kind) = guess(&client);
                // Paired again under another name, or a second machine of the same kind: the owner can merge them.
                let id = slug(&name, |s| c.devices.iter().any(|d| d.id == s));
                let name = if c.devices.iter().any(|d| d.name == name) {
                    client.clone()
                } else {
                    name
                };
                c.devices.push(Device {
                    id,
                    name,
                    kind: kind.into(),
                    clients: vec![client],
                    ..Device::default()
                });
            }
            Ok(())
        });
        if let Err(e) = done {
            crate::log!("{e}");
        }
    }

    pub fn show_devices(&self) {
        let offers = self.seats.offers();
        let (devices, home): (Vec<(Device, bool)>, _) = self.store.get(|c| {
            let all = c.devices.iter().map(|d| (d.clone(), c.helped(d)));
            (all.collect(), c.home.clone())
        });
        let view = |(d, helped): (Device, bool)| DeviceView {
            by: match d.open {
                Open::Hand => "hand",
                Open::Adb { .. } => "adb",
                Open::Helper => "helper",
                Open::Home { .. } => "home",
            },
            ready: self.devices.ready(&d, &home),
            proven: d.proven,
            seats: offers
                .iter()
                .filter(|(_, o)| o.clients.iter().any(|x| x.on && d.clients.contains(&x.n)))
                .map(|(n, _)| n.clone())
                .collect(),
            helper: helped.then(|| {
                let about = self.devices.helpers().about(&d.id);
                HelperView {
                    n: about.who(),
                    todo: about.todo(),
                }
            }),
            id: d.id,
            n: d.name,
            kind: d.kind,
            clients: d.clients,
            mode: d.mode,
            addr: if let Open::Adb { addr, .. } = &d.open {
                addr.clone()
            } else {
                String::new()
            },
            service: if let Open::Home { service, .. } = &d.open {
                service.clone()
            } else {
                String::new()
            },
        };
        let list: Vec<DeviceView> = devices.into_iter().map(view).collect();
        self.hub.put("devices", &list);
    }

    /// Whether the locks are to be had that nearly everything here needs. Nobody keeps one of them for longer than it takes
    /// to write the settings.
    pub fn moves(&self) -> bool {
        self.store.free() && self.hub.free() && self.seats.free() && self.devices.helpers().free()
    }

    pub fn show_settings(&self) {
        let keys = access::list(self);
        self.store.get(|c| {
            let key = push::Vapid::load(&c.vapid)
                .map(|v| v.public())
                .unwrap_or_default();
            let home = HomeView {
                url: &c.home.url,
                set: !c.home.token.is_empty(),
            };
            let quiet = c.quiet.iter().map(|n| Quiet {
                n,
                cores: calm::cores(n),
            });
            let limits = c.limits.iter().map(|(n, fps)| Limit { n, fps: *fps });
            self.hub.put(
                "set",
                &Settings {
                    notify: &c.notify,
                    fps: !c.unmeasured,
                    shots: !c.unseen,
                    first: !c.equal,
                    quiet: quiet.collect(),
                    limits: limits.collect(),
                    key,
                    keys: &keys,
                    home,
                },
            );
        });
    }

    /// Notifications need a key of this board's own. It is made once: with a new one every device has to be asked again.
    pub fn ensure_push_key(&self) {
        if self.store.get(|c| push::Vapid::load(&c.vapid).is_ok()) {
            return;
        }
        let made = push::Vapid::generate()
            .map_err(|e| e.to_string())
            .and_then(|(_, text)| {
                self.store.edit(|c| {
                    c.vapid = text;
                    c.keys.iter_mut().for_each(|k| k.push = None);
                    Ok(())
                })
            });
        if let Err(e) = made {
            crate::log!("no key for notifications: {e}");
        }
    }

    /// Tells everybody who wants to be told.
    pub fn page(self: &Arc<Self>, note: Note) {
        self.page_some(note, |_| true);
    }

    /// Tells one device. False if it takes no notifications.
    pub fn page_one(self: &Arc<Self>, id: &str, note: Note) -> bool {
        self.page_some(note, |k| k.id == id)
    }

    fn page_some(self: &Arc<Self>, note: Note, who: impl Fn(&Key) -> bool) -> bool {
        let (to, key) = self.store.get(|c| {
            let to: Vec<Key> = c
                .keys
                .iter()
                .filter(|k| k.push.is_some() && who(k))
                .cloned()
                .collect();
            (to, c.vapid.clone())
        });
        if to.is_empty() {
            return false;
        }
        let app = self.clone();
        util::spawn("page", move || app.send(&note, &to, &key))
    }

    fn send(&self, note: &Note, to: &[Key], key: &str) {
        let Ok(key) = push::Vapid::load(key) else {
            return;
        };
        let payload = serde_json::to_vec(note).unwrap_or_default();
        for (k, p) in to.iter().filter_map(|k| Some((k, k.push.as_ref()?))) {
            for wait in [0, 4, 20] {
                std::thread::sleep(Duration::from_secs(wait));
                // The contact is for the push service's own staff. It names nobody.
                match push::send(
                    &key,
                    "mailto:nobody@example.com",
                    &p.address(),
                    &payload,
                    note.ttl,
                    note.urgent,
                    Some(note.k),
                ) {
                    push::Outcome::Sent => break,
                    push::Outcome::Gone => {
                        crate::log!("\"{}\" no longer takes notifications", k.name);
                        let _ = self.store.edit(|c| {
                            for x in &mut c.keys {
                                x.push.take_if(|x| x == p);
                            }
                            Ok(())
                        });
                        self.show_settings();
                        break;
                    }
                    push::Outcome::Retry(why) => {
                        crate::log!("notification \"{}\" to \"{}\": {why}", note.k, k.name)
                    }
                }
            }
        }
    }
}

/// A notification. The names are short because the whole thing travels encrypted in one small record.
#[derive(Serialize, Clone)]
pub struct Note {
    /// A new one of the same kind replaces the old one.
    pub k: &'static str,
    pub t: String,
    pub b: String,
    /// The part of the board a tap opens.
    pub u: &'static str,
    /// Buttons: what the service worker does, and what stands on them.
    pub a: Vec<(&'static str, &'static str)>,
    #[serde(skip)]
    pub ttl: u32,
    #[serde(skip)]
    pub urgent: bool,
}
