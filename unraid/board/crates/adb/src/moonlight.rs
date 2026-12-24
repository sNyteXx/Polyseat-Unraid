//! Opening and leaving Moonlight. Everything goes through the shell of the device, so what is known
//! about its state is what Android's own tools print. Their wording is the same from Android 9 to 14.
//!
//! What Moonlight does was read in its sources (12.2) and in those of its variant Artemis (20.2.6),
//! which differ only where it says so below.

use std::fmt::Write;
use std::io::ErrorKind;
use std::thread;
use std::time::{Duration, Instant};

use crate::{Adb, Error};

/// Moonlight, and Artemis, which can be installed next to it.
pub const PACKAGES: [&str; 2] = ["com.limelight", "com.limelight.noir"];

/// What Moonlight made for shortcuts on the home screen, and the only way in from outside.
const TRAMPOLINE: &str = "ShortcutTrampoline";

/// The activity that shows a stream.
const GAME: &str = "Game";

/// For a question to the device. Its tools are Java programs that take a second to start.
const QUERY: Duration = Duration::from_secs(10);

/// What to show, and with which Moonlight.
#[derive(Clone, Copy)]
pub struct Stream<'a> {
    /// The Moonlight to take, unless the device says that another one knows the host. One of
    /// [`PACKAGES`], as a rule.
    pub package: &'a str,
    /// The unique id of the Sunshine host, letter by letter as Sunshine writes it: Moonlight looks
    /// it up with the case it has.
    pub uuid: &'a str,
    /// Send it whenever it is known. Moonlight takes the app from it and does not look any further.
    pub app_id: Option<u32>,
    /// Without an id, Moonlight looks for the name in the list it kept from the last time somebody
    /// opened this host on the device, and says "Provided App is not valid" if there is none. With
    /// an id it is only a label. Without either, whatever runs on the host goes on.
    pub app_name: &'a str,
}

pub struct Device {
    pub model: String,
    pub android: String,
    /// The Moonlights that are installed, each as its package, a space and its version.
    pub moonlight: Vec<String>,
    /// Which of them knows whom, as far as the device tells.
    pub hosts: Vec<Host>,
}

/// A host in the list of a Moonlight.
#[derive(Clone, Debug, PartialEq)]
pub struct Host {
    pub package: String,
    pub uuid: String,
}

/// How long to wait for what.
pub(crate) struct Patience {
    /// Until the device is awake.
    pub wake: Duration,
    /// Until a stream has ended by itself. Android tells an activity that nobody sees it any more
    /// when it gets around to it, and after 10 s in any case.
    pub stop: Duration,
    /// Until a stream is gone that was ended by force.
    pub kill: Duration,
    /// After the home key. The device waits 0.3 s for a second press before it goes home, and what
    /// is opened in the meantime ends up behind the home screen.
    pub settle: Duration,
    /// Until the stream is there. Moonlight looks for the host first.
    pub open: Duration,
    /// Until a Moonlight that hesitates is asked for the reason.
    pub look: Duration,
    /// How long nothing of Moonlight may be there before that counts as the end of it.
    pub gone: Duration,
    /// Between two looks at the same thing.
    pub poll: Duration,
}

const USUAL: Patience = Patience {
    wake: Duration::from_secs(8),
    stop: Duration::from_secs(12),
    kill: Duration::from_secs(5),
    settle: Duration::from_millis(800),
    open: Duration::from_secs(25),
    look: Duration::from_secs(4),
    gone: Duration::from_secs(3),
    poll: Duration::from_millis(400),
};

impl Patience {
    /// Asks until the answer is yes, or until the time is up.
    fn within(
        &self,
        limit: Duration,
        mut ask: impl FnMut() -> Result<bool, Error>,
    ) -> Result<bool, Error> {
        let end = Instant::now() + limit;
        loop {
            if ask()? {
                return Ok(true);
            }
            if Instant::now() >= end {
                return Ok(false);
            }
            thread::sleep(self.poll);
        }
    }
}

/// Shows the stream on the device: wakes it, ends a stream that is already there, and starts this
/// one. That takes a few seconds, or most of a minute if the device or the host do not play along.
///
/// Moonlight and Artemis each have a list of their own of the hosts they are paired with, so the one
/// that knows this host is taken. If none of them seems to and nothing comes of it, that is
/// [`Error::Stranger`].
///
/// It is done when Moonlight has found the host and opened its player. Whether a picture follows is
/// between the two of them, and better asked at the host.
///
/// If another app runs on the host, Moonlight asks on the screen whether to quit that, does nothing
/// until somebody answers, and this returns the question as [`Error::Refused`]. Artemis cannot tell
/// with a Sunshine host: it shows whatever runs there, without a word.
pub fn open_moonlight(adb: &mut Adb, stream: &Stream) -> Result<(), Error> {
    open(adb, stream, &USUAL)
}

/// Ends the stream on the device, whichever Moonlight shows it, and leaves the game running on the
/// host, where another device can go on with it. Nothing happens if there is no stream. `package` is
/// only needed if it is none of [`PACKAGES`].
pub fn leave_moonlight(adb: &mut Adb, package: &str) -> Result<(), Error> {
    leave(adb, package, &USUAL)
}

pub fn describe(adb: &mut Adb) -> Result<Device, Error> {
    let mut property = |name: &str| {
        let value = adb.shell(&format!("getprop {name}"), QUERY)?;
        Ok::<_, Error>(value.trim().to_owned())
    };
    let model = property("ro.product.model")?;
    let android = property("ro.build.version.release")?;
    let mut moonlight = Vec::new();
    for package in PACKAGES {
        let dump = adb.shell(
            &format!("dumpsys package {package} | grep versionName="),
            QUERY,
        )?;
        // The first one counts. A second would be the version the device came with.
        if let Some((_, version)) = dump
            .lines()
            .find_map(|line| line.split_once("versionName="))
        {
            moonlight.push(format!("{package} {}", version.trim()));
        }
    }
    let hosts = hosts(adb)?;
    Ok(Device {
        model,
        android,
        moonlight,
        hosts,
    })
}

pub(crate) fn open(adb: &mut Adb, stream: &Stream, patience: &Patience) -> Result<(), Error> {
    // Before anything happens on the device.
    start(stream)?;
    let hosts = hosts(adb)?;
    let knows = |package: &&str| {
        let ours = |host: &Host| host.package == *package && host.uuid == stream.uuid;
        hosts.iter().any(ours)
    };
    let friend = moonlights(stream.package).into_iter().find(knows);
    let package = friend.unwrap_or(stream.package);
    let stream = &Stream { package, ..*stream };
    let start = start(stream)?;

    if !awake(adb)? {
        adb.shell("input keyevent KEYCODE_WAKEUP", QUERY)?;
        if !patience.within(patience.wake, || awake(adb))? {
            return Err(refused("the device does not wake up"));
        }
    }
    // The stream that is there may be that of another seat. It cannot be asked, and it would ignore
    // the new request: the player is opened once and does not look at what comes later. And the
    // other Moonlight would go on behind this one, where nobody sees it.
    leave(adb, package, patience)?;
    // The key does more than going home. It also makes the device tell the TV to switch itself on
    // and to show this input.
    adb.shell("input keyevent KEYCODE_HOME", QUERY)?;
    thread::sleep(patience.settle);

    let said = adb.shell(&start, QUERY)?;
    started(&said, package)?;
    follow(adb, stream, patience).map_err(|e| match e {
        // It may have more hosts than shortcuts, so this is no more than likely.
        Error::Refused(why) if friend.is_none() => Error::Stranger(why),
        e => e,
    })
}

/// The Moonlights that may be on a device, `package` before all others.
fn moonlights(package: &str) -> Vec<&str> {
    let others = PACKAGES.into_iter().filter(|other| *other != package);
    [package].into_iter().chain(others).collect()
}

/// Which app knows which host.
///
/// Nobody but Moonlight can read its list. But it makes a shortcut for every host it is paired with
/// as soon as it sees it, until there is no room for more, and of shortcuts the device tells:
/// `intents=[Intent { act=android.intent.action.VIEW cmp=com.limelight/.ShortcutTrampoline }/PersistableBundle[{Name=tower, UUID=2B6A1C0E-…}]]`
fn hosts(adb: &mut Adb) -> Result<Vec<Host>, Error> {
    let dump = glance(adb, "dumpsys shortcut | grep UUID=")?.unwrap_or_default();
    let mut hosts = Vec::new();
    for intent in dump.split("cmp=").skip(1) {
        let package = intent.split('/').next().unwrap_or_default();
        // The other thing in there is the name of the host, which can be anything.
        let ids = intent.split("UUID=").skip(1).filter_map(|id| id.get(..36));
        hosts.extend(ids.filter(|id| is_uuid(id)).map(|id| Host {
            package: package.to_owned(),
            uuid: id.to_owned(),
        }));
    }
    Ok(hosts)
}

/// The way out is the home screen. Once Moonlight's player is out of sight it closes the connection
/// and itself (`Game.onStop`), and never asks the host to quit the app.
///
/// The other ways are worse. Back reaches the game when a controller is connected, because Moonlight
/// takes it for a button of that. The home key would switch the TV on. And a Moonlight that is
/// stopped by force cannot say goodbye, so that the host goes on sending until it notices. The game
/// survives that as well, which is why it is what remains if nothing else helps.
pub(crate) fn leave(adb: &mut Adb, package: &str, patience: &Patience) -> Result<(), Error> {
    if !is_package(package) {
        return Err(refused(format!("{package:?} is not the name of an app")));
    }
    let all = moonlights(package);
    // Somebody may be watching something else by now, and is not to be disturbed.
    if streaming(adb, &all)?.is_empty() {
        return Ok(());
    }
    // Android would tell Moonlight that its user is leaving, and it might shrink the stream to a
    // small window instead of ending it. Whether this worked shows in the next step.
    let home = "am start --activity-no-user-action -a android.intent.action.MAIN \
                -c android.intent.category.HOME";
    adb.shell(home, QUERY)?;
    if patience.within(patience.stop, || Ok(streaming(adb, &all)?.is_empty()))? {
        return Ok(());
    }
    for package in streaming(adb, &all)? {
        adb.shell(&format!("am force-stop {package}"), QUERY)?;
    }
    if patience.within(patience.kill, || Ok(streaming(adb, &all)?.is_empty()))? {
        return Ok(());
    }
    Err(refused("Moonlight goes on, although it was told to stop"))
}

/// The command that starts the stream. All of it is checked here, before anything happens on the
/// screen.
fn start(stream: &Stream) -> Result<String, Error> {
    let Stream {
        package,
        uuid,
        app_id,
        app_name,
    } = stream;
    if !is_package(package) {
        return Err(refused(format!("{package:?} is not the name of an app")));
    }
    if !is_uuid(uuid) {
        return Err(refused(format!(
            "{uuid:?} is not the unique id of a Sunshine host"
        )));
    }
    if app_name.chars().any(char::is_control) {
        return Err(refused("the name of the app contains control characters"));
    }
    // If a Moonlight is still there, it would only be brought to the front, with what it was asked
    // the last time. Clearing its task is what makes it listen.
    let mut command = format!(
        "am start --activity-clear-task -n {package}/com.limelight.{TRAMPOLINE} --es UUID {uuid}"
    );
    if let Some(id) = app_id {
        // Moonlight reads a text and makes a signed number of it.
        if i32::try_from(*id).is_err() {
            return Err(refused(format!("{id} is not the id of an app")));
        }
        let _ = write!(command, " --es AppId {id}");
    }
    if !app_name.is_empty() {
        let _ = write!(command, " --es AppName {}", quote(app_name));
    }
    Ok(command)
}

/// Reads the answer of `am start`, which has no other way to report an error than to print it.
fn started(said: &str, package: &str) -> Result<(), Error> {
    let error = |line: &&str| line.starts_with("Error") || line.contains("Exception");
    let mut lines = said.lines().map(str::trim).filter(|line| !line.is_empty());
    let problem = match lines.clone().find(error) {
        None if said.contains("Starting: ") => return Ok(()),
        // Something else than `am` answered.
        None => lines.next().unwrap_or("no answer"),
        Some(line) => line,
    };
    Err(refused(if said.contains("does not exist") {
        format!("{package} is not installed on this device, or too old to be opened from here")
    } else if said.contains("permission") || said.contains("Permission Denial") {
        format!("the device does not allow this server to open {package}")
    } else {
        format!("the device cannot open {package}: {problem}")
    }))
}

/// Watches Moonlight on its way from the request to the stream.
fn follow(adb: &mut Adb, stream: &Stream, patience: &Patience) -> Result<(), Error> {
    let end = Instant::now() + patience.open;
    let mut look = Instant::now() + patience.look;
    let mut seen = Instant::now();
    loop {
        let open = activities(adb)?;
        let shows = |class: &str| {
            let ours = |(owner, name): &(String, String)| owner == stream.package && name == class;
            open.iter().any(ours)
        };
        if shows(GAME) {
            return Ok(());
        }
        let now = Instant::now();
        if shows(TRAMPOLINE) {
            seen = now;
            if now >= look {
                if let Some(text) = dialog(adb, stream.package)? {
                    return Err(refused(format!("Moonlight says on the screen: {text}")));
                }
                look = Instant::now() + patience.look;
            }
        } else if shows("AppView") && stream.app_id.is_none() && stream.app_name.is_empty() {
            return Err(refused("nothing runs on this host that could go on"));
        } else if now >= seen + patience.gone {
            return Err(refused("Moonlight closed again before the stream began"));
        }
        if now >= end {
            return Err(refused(
                "Moonlight has not got to the stream. It says why on the screen, or it does not \
                 reach the host",
            ));
        }
        thread::sleep(patience.poll);
    }
}

fn awake(adb: &mut Adb) -> Result<bool, Error> {
    let power = adb.shell("dumpsys power | grep mWakefulness=", QUERY)?;
    Ok(power.contains("mWakefulness=Awake"))
}

/// Which of these have a stream, or are on their way to one.
fn streaming<'a>(adb: &mut Adb, packages: &[&'a str]) -> Result<Vec<&'a str>, Error> {
    let open = activities(adb)?;
    let streams = |package: &str| {
        open.iter()
            .any(|(owner, name)| owner == package && (name == GAME || name == TRAMPOLINE))
    };
    Ok(packages.iter().copied().filter(|p| streams(p)).collect())
}

/// The activities that exist, each as the package it belongs to and the last part of its name. One
/// that is about to finish still counts, because it may not have been told to stop yet.
///
/// The lines look like this, with the class in full if it is not in the package it belongs to:
/// `* Hist #0: ActivityRecord{e41b0c9 u0 com.limelight/.Game t45}`
fn activities(adb: &mut Adb) -> Result<Vec<(String, String)>, Error> {
    let dump = adb.shell("dumpsys activity activities | grep 'Hist '", QUERY)?;
    let records = dump
        .lines()
        .filter_map(|line| line.split_once("ActivityRecord{"))
        .filter_map(|(_, record)| record.split_whitespace().find_map(|w| w.split_once('/')));
    // There is always something open, at least the home screen.
    if records.clone().next().is_none() {
        return Err(refused("the device does not tell what is on its screen"));
    }
    let name = |class: &str| class.rsplit('.').next().unwrap_or(class).to_owned();
    Ok(records
        .map(|(owner, class)| (owner.to_owned(), name(class)))
        .collect())
}

/// What a dialog of `package` says, if there is one. The tool waits for the screen to come to rest
/// and may find that it does not.
fn dialog(adb: &mut Adb, package: &str) -> Result<Option<String>, Error> {
    let file = "/data/local/tmp/polyseat-board.xml";
    let look = format!("uiautomator dump {file} >/dev/null 2>&1 && cat {file}; rm -f {file}");
    Ok(glance(adb, &look)?.and_then(|screen| dialog_text(&screen, package)))
}

/// Something that is worth a look, but no error if there is nothing to see.
fn glance(adb: &mut Adb, look: &str) -> Result<Option<String>, Error> {
    match adb.shell(look, QUERY) {
        Ok(answer) => Ok(Some(answer)),
        Err(Error::Io(e)) if matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::InvalidData) => {
            Ok(None)
        }
        Err(e) => Err(e),
    }
}

/// The texts of the dialog in a dump of the screen. What makes it a dialog are its buttons. While
/// Moonlight looks for the host, it shows one without.
pub(crate) fn dialog_text(screen: &str, package: &str) -> Option<String> {
    let mut button = false;
    let mut texts = Vec::new();
    for node in screen.split("<node ").skip(1) {
        if attribute(node, "package").as_deref() != Some(package) {
            continue;
        }
        if attribute(node, "class").is_some_and(|class| class.ends_with("Button")) {
            button = true;
        } else if let Some(text) = attribute(node, "text")
            && !text.trim().is_empty()
        {
            texts.push(text.split_whitespace().collect::<Vec<_>>().join(" "));
        }
    }
    (button && !texts.is_empty()).then(|| texts.join(": "))
}

fn attribute(node: &str, name: &str) -> Option<String> {
    let (_, rest) = node.split_once(&format!(" {name}=\""))?;
    let value = rest.split('"').next()?;
    // The ampersand comes last, so that it cannot make a new entity.
    let entities = [
        ("&#10;", "\n"),
        ("&quot;", "\""),
        ("&apos;", "'"),
        ("&lt;", "<"),
        ("&gt;", ">"),
        ("&amp;", "&"),
    ];
    let decode = |text: String, (entity, meant): (&str, &str)| text.replace(entity, meant);
    Some(entities.into_iter().fold(value.to_owned(), decode))
}

/// Puts a text into a command so that the shell of the device hands it on as it is. Between single
/// quotes nothing has a meaning, except the quote that ends them.
pub(crate) fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

fn is_package(name: &str) -> bool {
    let allowed = |c: char| c.is_ascii_alphanumeric() || c == '.' || c == '_';
    !name.is_empty() && name.chars().all(allowed)
}

fn is_uuid(text: &str) -> bool {
    let groups = text.split('-').map(str::len);
    groups.eq([8, 4, 4, 4, 12]) && text.chars().all(|c| c == '-' || c.is_ascii_hexdigit())
}

fn refused(why: impl Into<String>) -> Error {
    Error::Refused(why.into())
}
