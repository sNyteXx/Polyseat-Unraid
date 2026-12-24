//! What the controller and polyseatd say, in the owner's words: they write English, the phone speaks German.
//! Whatever is not in these lists is shown as it is.

/// Why a session ended. The controller has one word for each reason; Unraid's own page explains the same ones.
pub fn ending(word: &str) -> String {
    match word {
        "" => "",
        "stop-requested" => "Von Hand beendet.",
        "expired" => "Die Zeit der Session war um.",
        "memory-floor" => "Der RAM wurde knapp.",
        "memory-floor-hard" => "Der RAM war fast leer, deshalb ging alles sofort aus.",
        "memory-floor-timeout" => "Der RAM wurde knapp, und das Beenden dauerte zu lange.",
        "gpu-ownership-changed" => "Eine virtuelle Maschine hat die GPU übernommen.",
        "resource-policy-or-budget" => "Eine Grenze für RAM, CPU oder Platz war überschritten.",
        "host-not-restored" => "Der Server steht noch auf Spielen.",
        "session-process-gone" => "Polyseat ist mitten in der Session abgestürzt.",
        "no-clean-stop" => "Sie kam nicht zu Ende, zum Beispiel weil der Server neu startete.",
        other => return format!("Der Grund heißt „{other}“."),
    }
    .into()
}

pub const DIRTY: &str = "Die letzte Session endete unsauber. Bitte erst aufräumen.";

/// A piece of what the controller writes, and what that means. The first that fits a line counts.
const SAYS: &[(&str, &str)] = &[
    // the card
    ("gpu-preflight: vm", "Eine virtuelle Maschine hat die GPU"),
    (
        "gpu-preflight: driver\tbound to vfio",
        "Eine virtuelle Maschine hat die GPU",
    ),
    (
        "gpu-preflight: driver\tno driver",
        "Die GPU wird gerade übergeben",
    ),
    ("gpu-preflight: transition", "Die GPU wird gerade übergeben"),
    ("gpu-preflight: memory", "Es ist zu wenig RAM frei"),
    ("GPU is not available", "Die GPU ist gerade nicht frei"),
    (
        "GPU ownership changed",
        "Eine virtuelle Maschine hat die GPU übernommen",
    ),
    (
        "a container that yields the GPU",
        "Ein Container gibt die GPU nicht her",
    ),
    (
        "taken over from the containers",
        "Ein Container gibt die GPU nicht her",
    ),
    // the server
    (
        "memory/load outside",
        "Der Server ist zu stark ausgelastet oder hat zu wenig RAM frei",
    ),
    ("not enough available memory", "Es ist zu wenig RAM frei"),
    (
        "persist: only",
        "Auf dem Laufwerk der Seats ist zu wenig Platz",
    ),
    (
        "another polyseatctl operation",
        "In Unraid läuft noch eine andere Aktion von Polyseat",
    ),
    (
        "unfinished transaction",
        "In Unraid wurde eine Aktion von Polyseat unterbrochen. Bring sie dort erst zu Ende.",
    ),
    // what has to be set up
    (
        "no password set",
        "Polyseat hat noch kein Passwort. Das setzt du in Unraid.",
    ),
    (
        "usable password record",
        "Polyseat hat noch kein Passwort. Das setzt du in Unraid.",
    ),
    (
        "needs exactly one IPv4",
        "Der Server hat im Heimnetz keine eindeutige Adresse",
    ),
    (
        "is already in use",
        "Der Port von Polyseat ist schon belegt",
    ),
    (
        "another Incus version",
        "Auf dem USB-Stick liegt eine andere Incus-Version als die der Seats. Das löst du in Unraid.",
    ),
    (
        "and the workloads daemon runs from",
        "Für die neue Incus-Version muss der Workloads-Dienst einmal neu starten. Das geht in Unraid.",
    ),
    (
        "missing on the flash",
        "Auf dem USB-Stick fehlt ein Paket von Polyseat",
    ),
    (
        "no complete runtime bundle",
        "Auf dem USB-Stick fehlt ein Paket von Polyseat",
    ),
    (
        "no staged daemon bundle",
        "Auf dem USB-Stick fehlt ein Paket von Polyseat",
    ),
    (
        "failed verification",
        "Ein Paket von Polyseat ist beschädigt",
    ),
    (
        "differs from its MANIFEST",
        "Ein Paket von Polyseat ist beschädigt",
    ),
    (
        "neither the pinned nor",
        "Ein Paket von Polyseat ist nicht das erwartete",
    ),
    (
        "PLAY_",
        "Eine Einstellung von Polyseat passt nicht zu diesem Server. Das änderst du in Unraid.",
    ),
    // what runs
    ("incusd process exists", "Es läuft schon ein anderes Incus"),
    (
        "Incus is already running",
        "Es läuft schon ein anderes Incus",
    ),
    ("did not become healthy", "Incus kam nicht hoch"),
    ("'incus info' failed", "Incus kam nicht hoch"),
    (
        "outside the seat policy",
        "Ein Seat hat eine Einstellung, die hier nicht erlaubt ist",
    ),
    (
        "polyseatd: exited",
        "Der Dienst von Polyseat ist abgestürzt",
    ),
    // more time
    (
        "a session may last",
        "Länger darf eine Session nicht laufen",
    ),
    (
        "session is about to end",
        "Dafür ist es zu spät, die Session endet gleich",
    ),
    (
        "has not taken the new end",
        "Diese Session lässt sich nicht verlängern. Vermutlich lief sie schon vor dem letzten Update.",
    ),
    ("no play session is running", "Polyseat läuft nicht"),
    ("session is already ending", "Die Session endet schon"),
    ("still starting", "Polyseat startet noch"),
    (
        "session is not healthy",
        "Die Session ist gestört und endet gleich",
    ),
    // tidying up
    (
        "is still running (pid",
        "Von der letzten Session läuft noch etwas. Versuch es in einer Minute noch mal.",
    ),
    (
        "'s cgroup (",
        "Von der letzten Session läuft noch etwas. Versuch es in einer Minute noch mal.",
    ),
    (
        "data directory is not usable",
        "Das Laufwerk der Seats ist nicht benutzbar",
    ),
    ("recorded no clean stop", DIRTY),
    ("ended the previous session", DIRTY),
    ("an earlier session", DIRTY),
    // the end
    ("did not stop", "Ein Seat ließ sich nicht beenden"),
    ("a seat still runs", "Ein Seat ließ sich nicht beenden"),
];

/// The part of a log line behind the mark of an error.
pub fn complaint(line: &str) -> Option<&str> {
    line.split_once("[error] ").map(|(_, t)| t.trim())
}

fn known(line: &str) -> Option<&'static str> {
    SAYS.iter()
        .find(|(part, _)| line.contains(part))
        .map(|(_, t)| *t)
}

/// The cause among all the lines of a log: the first complaint that is known here. What comes later is mostly the
/// summary of it, or what it led to.
pub fn cause<'a>(lines: impl IntoIterator<Item = &'a str>) -> Option<&'static str> {
    lines.into_iter().filter_map(complaint).find_map(known)
}

/// What polyseatd is doing with a seat.
pub fn work(label: &str) -> String {
    match label {
        "starting" => "Fährt hoch",
        "stopping" => "Fährt runter",
        "provisioning" => "Wird eingerichtet",
        "deleting" => "Wird gelöscht",
        "updating the seat's software" => "Programme werden aktualisiert",
        other => {
            return match other.split_once(' ') {
                Some(("installing", what)) => format!("{what} wird installiert"),
                Some(("removing", what)) => format!("{what} wird entfernt"),
                _ => other.to_owned(),
            };
        }
    }
    .into()
}

/// Why polyseatd did not do what it had already taken on.
pub fn refusal(error: &str) -> String {
    // It counts somebody as watching a little longer than the board does.
    if error == "somebody is streaming from this seat" {
        return "Dort wird noch gestreamt. Versuch es gleich noch mal.".into();
    }
    error.chars().take(300).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn causes() {
        // A start that failed after play-start had long returned, as it stands in the log.
        let vm = "\
2026-12-24T00:00:00Z [info] play-start: session launched
2026-12-24T00:00:03Z [error] gpu-preflight: vm\tVM 'Beispiel' passes this GPU through and is running or being started/stopped
2026-12-24T00:00:03Z [error] GPU is not available for seats now; nothing was started
";
        assert_eq!(
            cause(vm.lines()),
            Some("Eine virtuelle Maschine hat die GPU")
        );
        // What it led to does not hide it, and what nobody knows does not either.
        let load = "\
2026-12-24T00:00:00Z [error] something new
2026-12-24T00:00:01Z [error] canary: host memory/load outside approved safety window
2026-12-24T00:00:02Z [error] play: seat seat1 did not stop
";
        assert_eq!(
            cause(load.lines()),
            Some("Der Server ist zu stark ausgelastet oder hat zu wenig RAM frei")
        );
        // Only errors count.
        assert_eq!(
            cause(["2026-12-24T00:00:00Z [info] GPU is not available"]),
            None
        );
        assert_eq!(cause([]), None);
    }

    #[test]
    fn endings() {
        assert_eq!(ending("memory-floor"), "Der RAM wurde knapp.");
        assert_eq!(ending("new-reason"), "Der Grund heißt „new-reason“.");
        assert_eq!(ending(""), "");
    }

    #[test]
    fn what_polyseatd_does() {
        assert_eq!(work("starting"), "Fährt hoch");
        assert_eq!(
            work("updating the seat's software"),
            "Programme werden aktualisiert"
        );
        assert_eq!(
            work("installing org.mozilla.firefox"),
            "org.mozilla.firefox wird installiert"
        );
        assert_eq!(work("removing Foo Bar"), "Foo Bar wird entfernt");
        // A new label is better than none: an empty one means that nothing goes on.
        assert_eq!(work("installing"), "installing");
        assert_eq!(work("painting it blue"), "painting it blue");
        assert_eq!(work(""), "");
    }

    #[test]
    fn why_it_did_not() {
        assert!(refusal("somebody is streaming from this seat").starts_with("Dort wird noch"));
        assert_eq!(
            refusal("packages: exit status 1"),
            "packages: exit status 1"
        );
        assert_eq!(refusal(&"ä".repeat(400)).chars().count(), 300);
    }
}
