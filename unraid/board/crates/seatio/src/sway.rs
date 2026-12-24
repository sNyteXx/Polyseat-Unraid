//! What sway says and does over its IPC socket: windows, the output, commands.

use std::io::{self, Error, ErrorKind, Read, Write};
use std::os::unix::net::UnixStream;
use std::time::Instant;

use serde_json::Value;

use crate::seat::{PATIENCE, Seat, wait};

const MAGIC: &[u8; 6] = b"i3-ipc";
const COMMAND: u32 = 0;
const OUTPUTS: u32 = 3;
const TREE: u32 = 4;
const INPUTS: u32 = 100;

/// A full tree is some tens of kilobytes. As values, text can take a hundred times the room it had,
/// so what only calls itself sway must not get to send much of it.
const LIMIT: usize = 1 << 20;

/// More windows than this nobody can choose from.
const WINDOWS: usize = 100;

/// The most bytes a command may have. Linux takes 128 KiB for one argument, and as numbers they can
/// be four times as many. sway would not say that it was too much.
const LONGEST: usize = 30_000;

/// Longer titles are cut. They are made to be shown, and their windows choose them.
const TITLE: usize = 200;

/// One window of the seat, X11 or Wayland.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Window {
    /// Stays the same for as long as the window is there.
    pub id: i64,
    pub title: String,
    /// The app_id, or the class of an X11 window. Empty if it has neither.
    pub app: String,
    /// The process behind it, numbered as in the seat. No number of the host.
    pub pid: i32,
    /// Its number. -1 for a workspace without one, and for windows put aside.
    pub workspace: i32,
    pub focused: bool,
    /// Whether any of it is on the screen right now.
    pub visible: bool,
    /// On a workspace where windows share the width of the screen. See [`Seat::tabs`].
    pub beside: bool,
}

/// The seat's only screen, as large as the client that streams it asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Output {
    pub width: u32,
    pub height: u32,
    pub millihertz: u32,
}

impl Seat {
    /// All windows, in the order of sway's own tree. No more than a hundred.
    pub fn windows(&self) -> io::Result<Vec<Window>> {
        let mut windows = Vec::new();
        collect(&self.ask(TREE, "")?, -1, false, &mut windows);
        Ok(windows)
    }

    /// Brings a window to the front, with its workspace.
    pub fn focus(&self, id: i64) -> io::Result<()> {
        self.command(&format!("[con_id={id}] focus"))
    }

    /// Asks a window to close, as a click on its close button would. It may ask back or refuse.
    ///
    /// Steam lives in the window of gamescope: closing that one ends Steam and every game in it.
    pub fn close(&self, id: i64) -> io::Result<()> {
        self.command(&format!("[con_id={id}] kill"))
    }

    /// Puts the windows of a workspace behind each other, every one as wide as the screen, with a tab
    /// to get to it. What is opened later becomes a tab as well. `id` is any window that is `beside`.
    ///
    /// sway puts them side by side, and what needs more room than its share is cut off at the right.
    /// The tabs get the height that a finger needs.
    pub fn tabs(&self, id: i64) -> io::Result<()> {
        self.command(&format!(
            "titlebar_padding 14 11; [con_id={id}] layout tabbed"
        ))
    }

    /// Runs a shell command as the player, in the session: `sh -c`, with every character as it is
    /// here. Whether it worked is not known.
    ///
    /// The shell reads all of it, so words from outside have to be quoted for a shell first.
    pub fn exec(&self, command: &str) -> io::Result<()> {
        self.command(&exec(command)?)
    }

    /// None while the seat has no screen that is switched on.
    pub fn output(&self) -> io::Result<Option<Output>> {
        Ok(output(&self.ask(OUTPUTS, "")?))
    }

    fn command(&self, command: &str) -> io::Result<()> {
        done(&self.ask(COMMAND, command)?)
    }

    /// Lets the pointer into the window under it, without moving it.
    pub(crate) fn wake_pointer(&self) -> io::Result<()> {
        self.command("seat * cursor move 0 0")
    }

    fn ask(&self, kind: u32, payload: &str) -> io::Result<Value> {
        Ipc::connect(self)?.ask(kind, payload)
    }

    /// Makes sway hand the keyboard to one of the devices it has, if it lost the one it used.
    /// False if there is none that would do. See `remote.rs` for why this matters.
    pub(crate) fn wake_keyboard(&self) -> io::Result<bool> {
        let mut ipc = Ipc::connect(self)?;
        let Some((id, rate)) = keyboard(&ipc.ask(INPUTS, "")?) else {
            return Ok(false);
        };
        // Any setting makes sway look at the device again. This one stays what it is.
        done(&ipc.ask(COMMAND, &format!("input \"{id}\" repeat_rate {rate}"))?)?;
        Ok(true)
    }
}

struct Ipc {
    stream: UnixStream,
    deadline: Instant,
}

impl Ipc {
    fn connect(seat: &Seat) -> io::Result<Ipc> {
        let deadline = Instant::now() + PATIENCE;
        let stream = seat.connect(&seat.ipc_path(), deadline).map_err(|e| {
            if seat.alive() {
                Error::new(
                    e.kind(),
                    format!("cannot reach the sway of seat {}: {e}", seat.name),
                )
            } else {
                seat.gone()
            }
        })?;
        Ok(Ipc { stream, deadline })
    }

    fn ask(&mut self, kind: u32, payload: &str) -> io::Result<Value> {
        let mut message = Vec::with_capacity(14 + payload.len());
        message.extend(MAGIC);
        message.extend(
            u32::try_from(payload.len())
                .map_err(Error::other)?
                .to_ne_bytes(),
        );
        message.extend(kind.to_ne_bytes());
        message.extend(payload.as_bytes());
        self.send(&message)?;
        // Events would carry other numbers, but nothing here subscribes to any.
        let head = self.receive(14)?;
        let size = u32::from_ne_bytes([head[6], head[7], head[8], head[9]]) as usize;
        if &head[..6] != MAGIC || head[10..14] != kind.to_ne_bytes() {
            return Err(Error::new(
                ErrorKind::InvalidData,
                "sway answered something else than it was asked",
            ));
        }
        if size > LIMIT {
            return Err(Error::new(
                ErrorKind::InvalidData,
                format!("an answer of {size} bytes from sway is too long"),
            ));
        }
        let body = self.receive(size)?;
        serde_json::from_slice(&body).map_err(|e| {
            Error::new(
                ErrorKind::InvalidData,
                format!("sway's answer makes no sense: {e}"),
            )
        })
    }

    fn send(&mut self, mut bytes: &[u8]) -> io::Result<()> {
        while !bytes.is_empty() {
            match self.stream.write(bytes) {
                Ok(n) => bytes = &bytes[n..],
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    wait(&self.stream, libc::POLLOUT, self.deadline)?
                }
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    fn receive(&mut self, size: usize) -> io::Result<Vec<u8>> {
        // Grows with what really arrives, not with what was announced.
        let mut bytes = Vec::with_capacity(size.min(64 << 10));
        while bytes.len() < size {
            match (&self.stream)
                .take((size - bytes.len()) as u64)
                .read_to_end(&mut bytes)
            {
                Ok(0) => {
                    return Err(Error::new(
                        ErrorKind::UnexpectedEof,
                        "sway hung up in the middle of an answer",
                    ));
                }
                Ok(_) => {}
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    wait(&self.stream, libc::POLLIN, self.deadline)?
                }
                Err(e) => return Err(e),
            }
        }
        Ok(bytes)
    }
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or_default()
}

fn list<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value
        .get(key)
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

fn small(value: Option<&Value>) -> Option<i32> {
    i32::try_from(value?.as_i64()?).ok()
}

/// A name somebody in the seat chose, made fit to be shown: one line, not endless.
pub(crate) fn tidy(name: &str) -> String {
    let mut out = String::new();
    for word in name
        .split(|c: char| c.is_control() || c.is_whitespace())
        .filter(|w| !w.is_empty())
    {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
        if let Some((end, _)) = out.char_indices().nth(TITLE) {
            out.truncate(end);
            break;
        }
    }
    out
}

/// Whether the windows of a workspace stand side by side, or the next one would. Not if anything there
/// is arranged already, by whoever plays or by [`Seat::tabs`]: then there is a node between it and its
/// windows. Nor while something has the whole screen, nor where Steam lives.
fn side_by_side(workspace: &Value) -> bool {
    let plain = |node: &Value| {
        small(node.get("pid")).is_some()
            && small(node.get("fullscreen_mode")).unwrap_or(0) == 0
            && text(node, "app_id") != "gamescope"
    };
    let windows = list(workspace, "nodes");
    matches!(text(workspace, "layout"), "splith" | "splitv")
        && !windows.is_empty()
        && windows.iter().all(plain)
}

/// Every node with a process of its own is a window; the others only arrange them.
fn collect(node: &Value, workspace: i32, beside: bool, windows: &mut Vec<Window>) {
    if windows.len() >= WINDOWS {
        return;
    }
    let (workspace, tiled) = if text(node, "type") == "workspace" {
        (small(node.get("num")).unwrap_or(-1), side_by_side(node))
    } else {
        (workspace, false)
    };
    if let (Some(pid), Some(id)) = (
        small(node.get("pid")),
        node.get("id").and_then(Value::as_i64),
    ) {
        let class = node
            .get("window_properties")
            .map_or("", |p| text(p, "class"));
        let app = text(node, "app_id");
        windows.push(Window {
            id,
            title: tidy(text(node, "name")),
            app: tidy(if app.is_empty() { class } else { app }),
            pid,
            workspace,
            focused: node
                .get("focused")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            visible: node
                .get("visible")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            beside,
        });
    }
    // The depth is bounded: the parser refuses more than 128 levels.
    for child in list(node, "nodes") {
        collect(child, workspace, tiled, windows);
    }
    for child in list(node, "floating_nodes") {
        collect(child, workspace, false, windows);
    }
}

fn output(outputs: &Value) -> Option<Output> {
    outputs.as_array()?.iter().find_map(|output| {
        if !output
            .get("active")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            return None;
        }
        let mode = output.get("current_mode")?;
        let number = |key| u32::try_from(mode.get(key)?.as_i64()?).ok();
        let (width, height) = (number("width")?, number("height")?);
        (width > 0 && height > 0).then_some(Output {
            width,
            height,
            millihertz: number("refresh").unwrap_or(0),
        })
    })
}

/// Every command of a line has its own result. The first failure is the answer.
fn done(results: &Value) -> io::Result<()> {
    let results = results.as_array().filter(|r| !r.is_empty());
    let results = results
        .ok_or_else(|| Error::new(ErrorKind::InvalidData, "sway did not say whether it did it"))?;
    for result in results {
        if !result
            .get("success")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            return Err(match text(result, "error") {
                "No matching node." => Error::new(ErrorKind::NotFound, "this window is gone"),
                "" => Error::other("sway refused without a reason"),
                error => Error::other(format!("sway refused: {}", tidy(error))),
            });
        }
    }
    Ok(())
}

/// The line that makes sway run a shell command exactly as given.
///
/// sway splits a line at semicolons and commas, puts in its own variables, drops some quotes, and
/// has no way to write down a character without its meaning. So everything that is not plain goes
/// as a number. The shell that sway starts turns the numbers back, and the one that runs the
/// command takes its place.
fn exec(command: &str) -> io::Result<String> {
    let bad = |why| {
        Err(Error::new(
            ErrorKind::InvalidInput,
            format!("cannot run this in the seat: {why}"),
        ))
    };
    if command.trim().is_empty() {
        return bad("it is empty");
    }
    if command.contains('\0') {
        return bad("it has a zero byte in it");
    }
    if command.len() > LONGEST {
        return bad("it is too long");
    }
    let mut line = String::from("exec exec sh -c -- \"$(printf '");
    for byte in command.bytes() {
        // No minus: at the beginning it would be an option.
        if byte.is_ascii_alphanumeric() || b" /_=.:".contains(&byte) {
            line.push(byte.into());
        } else {
            line.push_str(&format!("\\{byte:03o}"));
        }
    }
    line.push_str("')\"");
    Ok(line)
}

/// A keyboard with a keymap, and the repeat rate it has. One that is a device, if there is one.
fn keyboard(inputs: &Value) -> Option<(String, i64)> {
    let inputs = inputs.as_array()?;
    let good = |input: &Value| !list(input, "xkb_layout_names").is_empty();
    let mut keyboards: Vec<&Value> = inputs
        .iter()
        .filter(|input| text(input, "type") == "keyboard" && good(input))
        // Written between quotes into a command, so nothing that could end them.
        .filter(|input| {
            let id = text(input, "identifier");
            !id.is_empty()
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b":_.()+/-".contains(&b))
        })
        // The command goes to every device of this name, and it must not find one without a keymap
        // first.
        .filter(|input| {
            inputs
                .iter()
                .all(|other| text(other, "identifier") != text(input, "identifier") || good(other))
        })
        .collect();
    keyboards.sort_by_key(|input| text(input, "identifier").contains("wlr_virtual_keyboard"));
    let input = keyboards.first()?;
    let rate = input
        .get("repeat_rate")
        .and_then(Value::as_i64)
        .filter(|rate| (0..=1000).contains(rate))
        .unwrap_or(25);
    Some((text(input, "identifier").to_string(), rate))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn windows_of_a_tree() {
        // Shortened from a real answer: a fullscreen gamescope, two tiled windows, one put aside,
        // one floating.
        let tree = json!({
            "id": 1, "type": "root", "name": "root", "nodes": [
                {"id": 2147483647, "type": "output", "name": "__i3", "nodes": [
                    {"id": 2147483646, "type": "workspace", "name": "__i3_scratch", "num": -1, "nodes": [], "floating_nodes": [
                        {"id": 9, "type": "floating_con", "name": "aside", "pid": 77, "app_id": "note", "focused": false, "visible": false}
                    ]}
                ]},
                {"id": 3, "type": "output", "name": "HEADLESS-1", "nodes": [
                    {"id": 4, "type": "workspace", "name": "1", "num": 1, "focused": false, "nodes": [
                        {"id": 5, "type": "con", "name": null, "layout": "splith", "nodes": [
                            {"id": 6, "type": "con", "name": "player@seat1:~", "pid": 40, "app_id": "foot", "focused": false, "visible": false, "nodes": []},
                            {"id": 7, "type": "con", "name": null, "pid": 41, "app_id": null, "window_properties": {"class": "XTerm", "instance": "xterm"}, "nodes": []}
                        ]}
                    ], "floating_nodes": []},
                    {"id": 8, "type": "workspace", "name": "2: games", "num": 2, "nodes": [
                        {"id": 10, "type": "con", "name": "Steam Big Picture", "pid": 300, "app_id": "gamescope", "focused": true, "visible": true}
                    ]}
                ]}
            ]
        });
        let mut windows = Vec::new();
        collect(&tree, -1, false, &mut windows);
        let short: Vec<_> = windows
            .iter()
            .map(|w| {
                (
                    w.id,
                    w.title.as_str(),
                    w.app.as_str(),
                    w.pid,
                    w.workspace,
                    w.focused,
                    w.visible,
                )
            })
            .collect();
        assert_eq!(
            short,
            [
                (9, "aside", "note", 77, -1, false, false),
                (6, "player@seat1:~", "foot", 40, 1, false, false),
                (7, "", "XTerm", 41, 1, false, false),
                (10, "Steam Big Picture", "gamescope", 300, 2, true, true),
            ]
        );
    }

    #[test]
    fn windows_that_share_the_width() {
        let window = |id: i64, app: &str, full: i64| json!({"id": id, "type": "con", "pid": 40 + id, "app_id": app, "fullscreen_mode": full});
        let beside = |layout: &str, nodes: &[Value]| {
            let floating = json!([window(9, "float", 0)]);
            let tree = json!({"type": "root", "nodes": [{"id": 1, "type": "workspace", "num": 1, "layout": layout, "nodes": nodes, "floating_nodes": floating}]});
            let mut windows = Vec::new();
            collect(&tree, -1, false, &mut windows);
            let found = windows.iter().filter(|w| w.beside).map(|w| w.id);
            found.collect::<Vec<_>>()
        };
        let (foot, lutris) = (window(5, "foot", 0), window(7, "net.lutris.Lutris", 0));
        assert_eq!(beside("splith", &[foot.clone(), lutris.clone()]), [5, 7]);
        assert_eq!(beside("splitv", std::slice::from_ref(&foot)), [5]);
        // Behind each other already, by the layout of the workspace or, as sway does it, by a node in between.
        assert!(beside("tabbed", &[foot.clone(), lutris.clone()]).is_empty());
        let tabs = json!({"id": 8, "type": "con", "layout": "tabbed", "nodes": [foot, lutris]});
        assert!(beside("splith", std::slice::from_ref(&tabs)).is_empty());
        // Somebody has arranged this.
        assert!(beside("splith", &[tabs, window(6, "firefox", 0)]).is_empty());
        // A game that has the screen, and Steam's own workspace.
        assert!(beside("splith", &[window(5, "foot", 0), window(6, "game", 1)]).is_empty());
        assert!(beside("splith", &[window(3, "gamescope", 0)]).is_empty());
        assert!(beside("splith", &[]).is_empty());
    }

    #[test]
    fn a_tree_that_makes_no_sense() {
        for tree in [
            json!(null),
            json!([1, 2]),
            json!({"nodes": 5, "floating_nodes": {"a": 1}}),
            json!({"id": "x", "pid": 1}),
            json!({"id": 1, "pid": 99999999999i64}),
            json!({"nodes": [null, 1, "x", {"pid": null, "id": 3}]}),
        ] {
            let mut windows = Vec::new();
            collect(&tree, -1, false, &mut windows);
            assert!(windows.is_empty(), "{tree}");
        }
        let deep = format!("{}{}", "[".repeat(100_000), "]".repeat(100_000));
        assert!(serde_json::from_str::<Value>(&deep).is_err());
    }

    #[test]
    fn nobody_has_thousands_of_windows() {
        let one = json!({"id": 1, "pid": 7, "name": "x"});
        for tree in [
            json!({"nodes": vec![one.clone(); 5000]}),
            json!({"nodes": vec![json!({"floating_nodes": vec![one; 60]}); 60]}),
        ] {
            let mut windows = Vec::new();
            collect(&tree, -1, false, &mut windows);
            assert_eq!(windows.len(), WINDOWS);
        }
    }

    #[test]
    fn titles_are_made_to_be_shown() {
        assert_eq!(tidy("  a\tb\n\nc\u{1b}[31m \u{7f}d  "), "a b c [31m d");
        assert_eq!(tidy("\u{9b}\u{0}"), "");
        assert_eq!(tidy(&"\u{e4}".repeat(5000)).chars().count(), TITLE);
        assert_eq!(tidy(&"\u{e4} ".repeat(5000)).chars().count(), TITLE);
        assert_eq!(tidy("Z\u{fc}rich \u{1f3ae}"), "Z\u{fc}rich \u{1f3ae}");
    }

    #[test]
    fn the_output_that_is_on() {
        let mode = json!({"width": 3840, "height": 2160, "refresh": 59940});
        assert_eq!(
            output(
                &json!([{"active": false, "current_mode": {"width": 1, "height": 1}}, {"active": true, "current_mode": mode}])
            ),
            Some(Output {
                width: 3840,
                height: 2160,
                millihertz: 59940
            })
        );
        for none in [
            json!([]),
            json!(null),
            json!([{"active": true}]),
            json!([{"active": true, "current_mode": {"width": 0, "height": -4}}]),
        ] {
            assert_eq!(output(&none), None, "{none}");
        }
    }

    #[test]
    fn results_of_commands() {
        assert!(done(&json!([{"success": true}, {"success": true}])).is_ok());
        assert_eq!(
            done(&json!([{"success": false, "error": "No matching node."}]))
                .unwrap_err()
                .kind(),
            ErrorKind::NotFound
        );
        assert!(
            done(&json!([{"success": true}, {"success": false, "error": "Unknown\ncommand"}]))
                .unwrap_err()
                .to_string()
                .contains("Unknown command")
        );
        for odd in [json!([]), json!({}), json!([{}]), json!([5])] {
            assert!(done(&odd).is_err(), "{odd}");
        }
    }

    /// What the shell that sway starts makes of a command, with the shell of this machine.
    fn through_a_shell(command: &str) -> String {
        let line = exec(command).unwrap();
        let shell = line.strip_prefix("exec ").unwrap();
        let output = std::process::Command::new("sh")
            .args(["-c", shell])
            .output()
            .unwrap();
        String::from_utf8(output.stdout).unwrap()
    }

    #[test]
    fn a_command_arrives_as_it_is() {
        assert_eq!(
            exec("a='b;c' d").unwrap(),
            r#"exec exec sh -c -- "$(printf 'a=\047b\073c\047 d')""#
        );
        for (command, output) in [
            ("echo one; echo two, three", "one\ntwo, three\n"),
            (r#"echo "a  b" 'c  "d"' e\'f"#, "a  b c  \"d\" e'f\n"),
            (r"A='It'\''s (a) game' sh -c 'echo $A'", "It's (a) game\n"),
            (
                r#"x=1; printf '%s|' $x \$x \\$x "$x%" $((x + 1))"#,
                "1|$x|\\1|1%|2|",
            ),
            ("-n 2>/dev/null; echo %s %d 100%\\n", "%s %d 100%n\n"),
            (
                "echo a\necho \u{e4}\u{20ac}\u{1f3ae}\n",
                "a\n\u{e4}\u{20ac}\u{1f3ae}\n",
            ),
        ] {
            assert_eq!(through_a_shell(command), output, "{command}");
        }
        // Every character there is, except the zero that no argument can have.
        let all: String = (1..0x300).filter_map(char::from_u32).collect();
        let quoted = all.replace('\'', "'\\''");
        assert_eq!(through_a_shell(&format!("printf %s '{quoted}'")), all);
    }

    #[test]
    fn what_no_shell_can_run_is_refused() {
        for bad in ["", "  \n", "a\0b", &"a".repeat(LONGEST + 1)] {
            assert_eq!(exec(bad).unwrap_err().kind(), ErrorKind::InvalidInput);
        }
        // The longest is still short enough for Linux, whatever is in it.
        let long = format!("printf %s '{}' | wc -c", ";".repeat(LONGEST - 20));
        assert_eq!(through_a_shell(&long).trim(), (LONGEST - 20).to_string());
    }

    /// The service gives its threads little room, and running out of it would end all of it.
    #[test]
    fn a_deep_tree_fits_on_a_small_stack() {
        let tree = |depth| {
            let open = r#"{"pid":7,"id":1,"nodes":["#.repeat(depth);
            open + &"]}".repeat(depth)
        };
        let read = move |depth| {
            let small = std::thread::Builder::new().stack_size(256 << 10);
            let thread = small.spawn(move || {
                let tree: Value = serde_json::from_str(&tree(depth)).ok()?;
                let mut windows = Vec::new();
                collect(&tree, -1, false, &mut windows);
                Some(windows.len())
            });
            thread.unwrap().join().unwrap()
        };
        assert_eq!(read(60), Some(60));
        // As deep as the parser goes, and far beyond.
        assert_eq!(read(63), Some(63));
        assert_eq!(read(100_000), None);
    }

    #[test]
    fn a_keyboard_to_go_back_to() {
        let board = |id: &str, names: &[&str]| json!({"type": "keyboard", "identifier": id, "xkb_layout_names": names, "repeat_rate": 30});
        let pointer = json!({"type": "pointer", "identifier": "1:1:Mouse"});
        let virtual_one = board("0:0:wlr_virtual_keyboard_v1", &["German"]);
        let real = board("1133:49948:Keyboard_passthrough_(seat1)", &["German"]);
        assert_eq!(
            keyboard(&json!([pointer, virtual_one, real])).unwrap(),
            ("1133:49948:Keyboard_passthrough_(seat1)".to_string(), 30)
        );
        assert_eq!(
            keyboard(&json!([pointer, virtual_one])).unwrap().0,
            "0:0:wlr_virtual_keyboard_v1"
        );
        // The command would reach the one without a keymap as well.
        assert_eq!(
            keyboard(&json!([
                virtual_one,
                board("0:0:wlr_virtual_keyboard_v1", &[])
            ])),
            None
        );
        assert_eq!(keyboard(&json!([pointer])), None);
        assert_eq!(
            keyboard(&json!([board(
                "1:1:a\" exec touch /tmp/x; input \"b",
                &["German"]
            )])),
            None
        );
        assert_eq!(keyboard(&json!([board("", &["German"])])), None);
        assert_eq!(keyboard(&json!({})), None);
    }
}
