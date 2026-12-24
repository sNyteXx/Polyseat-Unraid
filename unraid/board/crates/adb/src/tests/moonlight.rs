//! Moonlight on a device whose tools are small programs. A real shell calls them, so what counts
//! here is what `am` is given in the end and not what the command looked like.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;
use std::time::{Duration, Instant};

use super::device::{Device, Nature};
use super::{Folder, enter, folder};
use crate::moonlight::{Patience, dialog_text, leave, open, quote};
use crate::{Error, PACKAGES, Stream, describe};

const UUID: &str = "2B6A1C0E-11f5-4d3a-9b0c-7D8E9FA0B1C2";
const GAME: &str = "com.limelight/.Game\n";
const LOOKING: &str = "com.limelight/.ShortcutTrampoline\n";
const NOTHING: &str = "\n";

/// Enough for a device that answers at once.
const QUICK: Patience = Patience {
    wake: Duration::from_millis(400),
    stop: Duration::from_millis(800),
    kill: Duration::from_millis(400),
    settle: Duration::from_millis(60),
    open: Duration::from_millis(2500),
    look: Duration::from_millis(300),
    gone: Duration::from_millis(400),
    poll: Duration::from_millis(20),
};

/// Takes notes, and goes on to the plan that follows from what it was asked for.
const AM: &str = r#"#!/bin/sh
note() { { printf '%s\037' "$@"; echo; } >>"$STATE/journal"; }
note am "$@"
case "$*" in
*force-stop*) next=killed ;;
*.HOME) next=home; echo "Starting: Intent { act=android.intent.action.MAIN flg=0x10040000 }" ;;
*)
    next=started
    grep -q Game "$STATE/plan" && note "too early for the last stream"
    # Android goes home a moment after the key. Whatever opens before that is covered by it.
    [ "$(date +%s%N)" -lt "$(cat "$STATE/home-comes" 2>/dev/null || echo 0)" ] &&
        note "too early for the home screen"
    cat "$STATE/answer" ;;
esac
[ -e "$STATE/$next" ] && cp "$STATE/$next" "$STATE/plan"
exit 0
"#;

/// Prints what there is at this moment, which is the first line of the plan, and goes on to the
/// next line. The last one stays.
const DUMPSYS: &str = r#"#!/bin/sh
case "$*" in
power)
    echo "Power Manager State:"
    echo "  mWakefulness=$(cat "$STATE/power")"
    echo "  mWakefulnessChanging=false" ;;
"activity activities")
    [ -e "$STATE/dumb" ] && exit
    echo "ACTIVITY MANAGER ACTIVITIES (dumpsys activity activities)"
    for name in $(head -n 1 "$STATE/plan"); do
        case "$name" in
        *!) echo "      * Hist #0: ActivityRecord{e41b0c9 u0 ${name%!} t45 f}}" ;;
        *) echo "      * Hist #0: ActivityRecord{e41b0c9 u0 $name t45}" ;;
        esac
    done
    echo "      * Hist #0: ActivityRecord{1f2e3d4 u0 com.google.android.tvlauncher/.MainActivity t2}"
    # Long gone, and still talked about.
    echo "    mLastPausedActivity: ActivityRecord{e41b0c9 u0 com.limelight/.Game t45 f}}"
    [ "$(wc -l <"$STATE/plan")" -gt 1 ] && sed -i 1d "$STATE/plan" ;;
"package "*)
    echo "Packages:"
    echo "  Package [$2] (ab12cd):"
    while read -r name version; do
        [ "$name" = "$2" ] && echo "    versionName=$version"
    done <"$STATE/packages" ;;
esac
exit 0
"#;

const INPUT: &str = r#"#!/bin/sh
{ printf '%s\037' input "$@"; echo; } >>"$STATE/journal"
[ "$2" = KEYCODE_WAKEUP ] && [ ! -e "$STATE/stuck" ] && echo Awake >"$STATE/power"
[ "$2" = KEYCODE_HOME ] && echo $(($(date +%s%N) + 50000000)) >"$STATE/home-comes"
exit 0
"#;

const GETPROP: &str = r#"#!/bin/sh
case "$1" in
ro.product.model) echo "SHIELD Android TV" ;;
ro.build.version.release) echo 11 ;;
esac
"#;

/// The real one reports success as well when it could not look.
const UIAUTOMATOR: &str = r#"#!/bin/sh
if [ -e "$STATE/screen" ]; then
    cp "$STATE/screen" "$2"
    echo "UI hierchary dumped to: $2"
else
    echo "ERROR: could not get idle state." >&2
fi
exit 0
"#;

struct World {
    device: Device,
    dir: Folder,
}

impl World {
    /// Awake, with Moonlight installed, and with the home screen open.
    fn new() -> World {
        let dir = folder("world");
        fs::create_dir(dir.join("bin")).unwrap();
        for (name, program) in [
            ("am", AM),
            ("dumpsys", DUMPSYS),
            ("input", INPUT),
            ("getprop", GETPROP),
            ("uiautomator", UIAUTOMATOR),
        ] {
            let file = dir.join("bin").join(name);
            fs::write(&file, program).unwrap();
            fs::set_permissions(file, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let nature = Nature {
            world: Some(dir.to_path_buf()),
            ..Nature::default()
        };
        let world = World {
            device: Device::new(nature),
            dir,
        };
        world.set("power", "Awake");
        world.set("plan", NOTHING);
        world.set("packages", "com.limelight 12.2\n");
        world.set("answer", "Starting: Intent { flg=0x10008000 cmp=com.limelight/.ShortcutTrampoline (has extras) }\n");
        world
    }

    fn set(&self, name: &str, content: &str) {
        fs::write(self.dir.join(name), content).unwrap();
    }

    fn open(&self, stream: &Stream) -> Result<(), Error> {
        open(&mut enter(&self.device), stream, &QUICK)
    }

    fn leave(&self, package: &str) -> Result<(), Error> {
        leave(&mut enter(&self.device), package, &QUICK)
    }

    /// What was done to the device, without the looks at it.
    fn journal(&self) -> Vec<Vec<String>> {
        let journal = fs::read_to_string(self.dir.join("journal")).unwrap_or_default();
        let words = |line: &str| {
            let line = line.strip_suffix('\u{1f}').unwrap();
            line.split('\u{1f}').map(str::to_owned).collect()
        };
        journal.lines().map(words).collect()
    }
}

fn stream() -> Stream<'static> {
    Stream {
        package: "com.limelight",
        uuid: UUID,
        app_id: Some(1_094_517_293),
        app_name: "Steam Big Picture",
    }
}

fn wake() -> Vec<&'static str> {
    vec!["input", "keyevent", "KEYCODE_WAKEUP"]
}

fn tv_on() -> Vec<&'static str> {
    vec!["input", "keyevent", "KEYCODE_HOME"]
}

fn go_home() -> Vec<&'static str> {
    "am start --activity-no-user-action -a android.intent.action.MAIN -c \
     android.intent.category.HOME"
        .split(' ')
        .collect()
}

fn start(extras: &[&'static str]) -> Vec<&'static str> {
    let target = "am start --activity-clear-task -n com.limelight/com.limelight.ShortcutTrampoline";
    let mut start: Vec<&str> = target.split(' ').collect();
    start.extend(["--es", "UUID", UUID]);
    start.extend(extras);
    start
}

fn refusal(result: Result<(), Error>) -> String {
    match result.unwrap_err() {
        Error::Refused(why) => why,
        e => panic!("{e:?}"),
    }
}

#[test]
fn a_sleeping_device_is_woken_and_shows_the_stream() {
    for state in ["Asleep", "Dreaming", "Dozing"] {
        let world = World::new();
        world.set("power", state);
        world.set("started", &[LOOKING, LOOKING, LOOKING, GAME].concat());
        world.open(&stream()).unwrap();
        let extras = [
            "--es",
            "AppId",
            "1094517293",
            "--es",
            "AppName",
            "Steam Big Picture",
        ];
        assert_eq!(world.journal(), [wake(), tv_on(), start(&extras)]);
    }
}

#[test]
fn a_device_that_does_not_wake_up_is_left_alone() {
    let world = World::new();
    world.set("power", "Asleep");
    world.set("stuck", "");
    let why = refusal(world.open(&stream()));
    assert!(why.contains("wake up"), "{why}");
    assert_eq!(world.journal(), [wake()]);
}

#[test]
fn a_stream_that_is_there_ends_before_the_next_one_begins() {
    let world = World::new();
    world.set("plan", GAME);
    let going = "com.limelight/.Game!\n";
    world.set("home", &[GAME, GAME, going, going, NOTHING].concat());
    world.set("started", &[LOOKING, GAME].concat());
    let stream = Stream {
        app_name: "",
        ..stream()
    };
    world.open(&stream).unwrap();
    // The program that starts Moonlight would have noted if it was called too early.
    let start = start(&["--es", "AppId", "1094517293"]);
    assert_eq!(world.journal(), [go_home(), tv_on(), start]);
}

#[test]
fn a_name_arrives_the_way_it_was_written() {
    for name in [
        "Baldur's Gate 3 (DX11)",
        "Müller & Söhne: \"Über $HOME\"",
        "`id`; rm -rf /; $(id) \\' \\\\ *",
        " leading, trailing and  double ",
        "-n --es '' ''' 'quoted'",
        "ウマ娘 🐴 %s \\n #1 ~!",
    ] {
        let world = World::new();
        world.set("started", GAME);
        let stream = Stream {
            app_id: None,
            app_name: name,
            ..stream()
        };
        world.open(&stream).unwrap();
        let journal = world.journal();
        let start = journal.last().unwrap();
        assert_eq!(start[start.len() - 3..], ["--es", "AppName", name]);
        assert_eq!(start.len(), 11, "{start:?}");
    }
}

#[test]
fn the_same_goes_for_every_shell_there_is() {
    let nasty = "a'b\"c$d`e\\f g\t!*?[]{}()<>|&;#~=%^ 'ü' '' \u{1f} \n end\\";
    let mut tried = 0;
    for shell in ["sh", "bash", "dash", "mksh", "ksh", "zsh"] {
        for text in [nasty, "", "'", "''", "\\", "-n"] {
            let command = format!("printf '%s|' {} end", quote(text));
            let Ok(output) = Command::new(shell).arg("-c").arg(command).output() else {
                break;
            };
            assert_eq!(
                String::from_utf8_lossy(&output.stdout),
                format!("{text}|end|"),
                "{shell}"
            );
            tried += 1;
        }
    }
    assert!(tried >= 6);
}

#[test]
fn a_request_that_makes_no_sense_does_not_reach_the_device() {
    let world = World::new();
    world.set("plan", GAME);
    let other = |change: fn(&mut Stream)| {
        let mut stream = stream();
        change(&mut stream);
        refusal(world.open(&stream))
    };
    for why in [
        other(|s| s.package = "com.limelight; reboot"),
        other(|s| s.package = ""),
        other(|s| s.uuid = "2B6A1C0E-11f5-4d3a-9b0c-7D8E9FA0B1C"),
        other(|s| s.uuid = "2B6A1C0E-11f5-4d3a-9b0c-7D8E9FA0B1C;"),
        other(|s| s.uuid = "2B6A1C0E11f54d3a9b0c7D8E9FA0B1C20000"),
        other(|s| s.uuid = ""),
        other(|s| s.app_id = Some(1 << 31)),
        other(|s| s.app_name = "two\nlines"),
        other(|s| s.app_name = "\0"),
        refusal(world.leave("com.limelight$(reboot)")),
    ] {
        assert!(!why.is_empty());
    }
    assert_eq!(world.device.commands(), [""; 0]);
}

#[test]
fn a_start_that_fails_says_why() {
    let start = "Starting: Intent { flg=0x10008000 cmp=com.limelight/.ShortcutTrampoline }\n";
    for (answer, meaning) in [
        (
            "Error type 3\r\nError: Activity class {com.limelight/com.limelight.ShortcutTrampoline} does not exist.\r\n",
            "not installed",
        ),
        (
            "Error: Activity not started, you do not have permission to access it.\n",
            "does not allow",
        ),
        (
            "\nException occurred while executing 'start':\njava.lang.SecurityException: Permission Denial: starting Intent { cmp=com.limelight/.ShortcutTrampoline } from null (pid=1, uid=2000) not exported from uid 10087\n",
            "does not allow",
        ),
        (
            "Error: Activity not started, unknown error code 102\n",
            "unknown error code 102",
        ),
    ] {
        let world = World::new();
        world.set("answer", &format!("{start}{answer}"));
        // Not even a stream that comes from elsewhere makes this a success.
        world.set("started", GAME);
        let why = refusal(world.open(&stream()));
        assert!(why.contains(meaning), "{why}");
        assert!(why.contains("com.limelight"), "{why}");
    }
    let world = World::new();
    world.set("answer", "sh: am: inaccessible or not found\n");
    let why = refusal(world.open(&stream()));
    assert!(why.contains("inaccessible or not found"), "{why}");
}

#[test]
fn a_warning_is_no_failure() {
    let world = World::new();
    world.set("answer", "Starting: Intent { }\nWarning: Activity not started, its current task has been brought to the front\n");
    world.set("started", &[LOOKING, GAME].concat());
    world.open(&stream()).unwrap();
}

/// A dump of the screen as the tool writes it, in one line.
fn screen(nodes: &[(&str, &str, &str)]) -> String {
    let node = |(package, class, text): &(&str, &str, &str)| {
        format!(
            "<node index=\"0\" text=\"{text}\" resource-id=\"android:id/message\" \
             class=\"android.widget.{class}\" package=\"{package}\" content-desc=\"\" \
             checkable=\"false\" enabled=\"true\" bounds=\"[480,332][1440,748]\" />"
        )
    };
    let nodes: String = nodes.iter().map(node).collect();
    format!(
        "<?xml version='1.0' encoding='UTF-8' standalone='yes' ?><hierarchy rotation=\"0\">\
         <node index=\"0\" text=\"\" resource-id=\"\" class=\"android.widget.FrameLayout\" \
         package=\"com.limelight\" bounds=\"[0,0][1920,1080]\">{nodes}</node></hierarchy>"
    )
}

#[test]
fn a_question_on_the_screen_is_passed_on() {
    let world = World::new();
    world.set("started", LOOKING);
    let question = "Are you sure you want to quit the running app? All unsaved data will be lost.";
    world.set(
        "screen",
        &screen(&[
            ("com.limelight", "TextView", question),
            ("com.limelight", "Button", "NO"),
            ("com.limelight", "Button", "YES"),
        ]),
    );
    let start = Instant::now();
    let why = refusal(world.open(&stream()));
    assert_eq!(why, format!("Moonlight says on the screen: {question}"));
    assert!(start.elapsed() < QUICK.open);
    // The question is still there for whoever sits in front of it.
    assert_eq!(world.journal().len(), 2);
    assert!(!world.dir.join("polyseat-board.xml").exists());
}

#[test]
fn only_a_dialog_of_moonlight_counts() {
    let ours = "com.limelight";
    let title = (ours, "TextView", "Verbindungsfehler");
    let text = (
        ours,
        "TextView",
        "Der &quot;PC&quot; &amp;lt;\n ist&#10;offline ",
    );
    let button = (ours, "Button", "OK");
    let empty = (ours, "ImageView", "");
    assert_eq!(
        dialog_text(&screen(&[title, empty, text, button]), ours).as_deref(),
        Some("Verbindungsfehler: Der \"PC\" &lt; ist offline")
    );
    // While it looks for the host, there is a text but nothing to press.
    assert_eq!(dialog_text(&screen(&[title, text]), ours), None);
    assert_eq!(dialog_text(&screen(&[button]), ours), None);
    let foreign = ("com.android.systemui", "Button", "OK");
    assert_eq!(dialog_text(&screen(&[title, foreign]), ours), None);
    for nonsense in [
        "",
        "cat: polyseat-board.xml: No such file",
        "<node text=\"",
        "<node ",
    ] {
        assert_eq!(dialog_text(nonsense, ours), None);
    }
}

#[test]
fn a_host_that_is_not_found_does_not_take_forever() {
    let world = World::new();
    world.set("started", LOOKING);
    let start = Instant::now();
    let why = refusal(world.open(&stream()));
    assert!(why.contains("has not got to the stream"), "{why}");
    assert!(start.elapsed() >= QUICK.open);
}

#[test]
fn a_moonlight_that_closes_again_is_noticed() {
    let world = World::new();
    world.set("started", &[LOOKING, LOOKING, NOTHING].concat());
    let why = refusal(world.open(&stream()));
    assert!(why.contains("closed again"), "{why}");

    // For a moment nothing is there, on the way from one part of Moonlight to the next.
    let world = World::new();
    world.set("started", &[LOOKING, NOTHING, NOTHING, GAME].concat());
    world.open(&stream()).unwrap();
}

#[test]
fn without_an_app_whatever_runs_goes_on() {
    let any = Stream {
        app_id: None,
        app_name: "",
        ..stream()
    };
    let list = "com.limelight/.PcView com.limelight/.AppView";
    let world = World::new();
    world.set("started", &format!("{LOOKING}{list} {GAME}"));
    world.open(&any).unwrap();
    assert_eq!(world.journal(), [tv_on(), start(&[])]);

    let world = World::new();
    world.set("started", &format!("{LOOKING}{list}\n"));
    let why = refusal(world.open(&any));
    assert!(why.contains("nothing runs"), "{why}");
}

#[test]
fn leaving_goes_through_the_home_screen_and_waits() {
    let world = World::new();
    world.set("plan", GAME);
    world.set("home", &[GAME, GAME, GAME, NOTHING].concat());
    world.leave("com.limelight").unwrap();
    assert_eq!(world.journal(), [go_home()]);
    // It came to the end of the plan, so it has seen that the stream is gone.
    assert_eq!(fs::read_to_string(world.dir.join("plan")).unwrap(), NOTHING);
}

#[test]
fn a_moonlight_with_a_question_is_left_as_well() {
    let world = World::new();
    world.set("plan", LOOKING);
    world.set("home", NOTHING);
    world.leave("com.limelight").unwrap();
    assert_eq!(world.journal(), [go_home()]);
}

#[test]
fn whoever_watches_something_else_is_not_disturbed() {
    for plan in [
        NOTHING,
        "com.netflix.ninja/.MainActivity\n",
        "com.limelight/.PcView com.limelight/.AppView\n",
        "com.limelight.noir/com.limelight.Game\n",
    ] {
        let world = World::new();
        world.set("plan", plan);
        world.leave("com.limelight").unwrap();
        assert_eq!(world.journal(), [[""; 0]; 0], "{plan}");
    }
}

#[test]
fn force_is_the_last_resort() {
    let kill = vec!["am", "force-stop", "com.limelight.noir"];
    let artemis = "com.limelight.noir/com.limelight.Game\n";
    let world = World::new();
    world.set("plan", artemis);
    world.set("killed", &[artemis, NOTHING].concat());
    let start = Instant::now();
    world.leave("com.limelight.noir").unwrap();
    assert!(start.elapsed() >= QUICK.stop);
    assert_eq!(world.journal(), [go_home(), kill.clone()]);

    let world = World::new();
    world.set("plan", artemis);
    let why = refusal(world.leave("com.limelight.noir"));
    assert!(why.contains("told to stop"), "{why}");
    assert_eq!(world.journal(), [go_home(), kill]);
}

#[test]
fn a_device_that_does_not_tell_is_not_taken_for_an_idle_one() {
    let world = World::new();
    world.set("plan", GAME);
    world.set("dumb", "");
    let why = refusal(world.leave("com.limelight"));
    assert!(why.contains("does not tell"), "{why}");
    let why = refusal(world.open(&stream()));
    assert!(why.contains("does not tell"), "{why}");
    assert_eq!(world.journal(), [[""; 0]; 0]);
}

#[test]
fn a_device_is_described_with_every_moonlight_it_has() {
    for (packages, expected) in [
        ("com.limelight 12.2\n", vec!["com.limelight 12.2"]),
        (
            "com.limelight.noir 20.2.6\ncom.limelight 12.2\ncom.limelight 9.0\n",
            vec!["com.limelight 12.2", "com.limelight.noir 20.2.6"],
        ),
        ("", vec![]),
    ] {
        let world = World::new();
        world.set("packages", packages);
        let device = describe(&mut enter(&world.device)).unwrap();
        assert_eq!(device.model, "SHIELD Android TV");
        assert_eq!(device.android, "11");
        assert_eq!(device.moonlight, expected);
    }
    assert_eq!(PACKAGES, ["com.limelight", "com.limelight.noir"]);
}
