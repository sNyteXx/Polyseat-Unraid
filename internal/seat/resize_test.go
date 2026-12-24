package seat

import (
	"errors"
	"net"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
)

// runResize runs the embedded script the way Sunshine runs it, against a
// runtime directory with a sway socket in it and a swaymsg that records rather
// than does. What comes back is the mode sway was asked for, what the script
// said on the way out, and its exit code.
//
// The script itself rather than a Go transcription, because the number that
// matters is the one sway is handed.
func runResize(t *testing.T, env []string, args ...string) (string, string, int) {
	t.Helper()

	home := t.TempDir()

	script := filepath.Join(home, "polyseat-resize")
	if err := os.WriteFile(script, asset("assets/resize.sh"), 0o755); err != nil {
		t.Fatal(err)
	}

	// A socket rather than a file, because the script asks whether it is one
	// and a seat with no session is a case of its own.
	runtime := filepath.Join(home, "run")
	if err := os.MkdirAll(runtime, 0o700); err != nil {
		t.Fatal(err)
	}

	listener, err := net.Listen("unix", filepath.Join(runtime, "sway-ipc.1000.1.sock"))
	if err != nil {
		t.Skipf("SKIPPED: no unix socket here, so the script cannot be run: %v", err)
	}

	defer listener.Close()

	bin := filepath.Join(home, "bin")
	if err := os.MkdirAll(bin, 0o755); err != nil {
		t.Fatal(err)
	}

	asked := filepath.Join(home, "asked")
	recorder := "#!/bin/sh\necho \"$*\" >> " + asked + "\n"

	if err := os.WriteFile(filepath.Join(bin, "swaymsg"), []byte(recorder), 0o755); err != nil {
		t.Fatal(err)
	}

	cmd := exec.Command("/bin/sh", append([]string{script}, args...)...)
	cmd.Env = append([]string{
		"PATH=" + bin + ":/usr/bin:/bin",
		"HOME=" + home,
		"XDG_RUNTIME_DIR=" + runtime,
	}, env...)

	var said strings.Builder
	cmd.Stderr = &said

	code := 0

	if err := cmd.Run(); err != nil {
		var exit *exec.ExitError
		if !errors.As(err, &exit) {
			t.Fatalf("running the script failed: %v", err)
		}

		code = exit.ExitCode()
	}

	recorded, err := os.ReadFile(asked)
	if err != nil && !os.IsNotExist(err) {
		t.Fatal(err)
	}

	return strings.TrimSpace(string(recorded)), said.String(), code
}

// The width is handed on exactly as the client asked for it, including the
// ones a seat cannot be photographed at - 2250 is one, and the phone on the
// couch asks for it. That cost nothing until 0.22.0 tried to read the screen
// in such a seat and found it could not; nothing does any more, and the note
// in the script says what to change if something ever has to again.
func TestTheClientGetsTheSizeItAskedFor(t *testing.T) {
	sunshine := func(w, h, fps string) []string {
		return []string{
			"SUNSHINE_CLIENT_WIDTH=" + w,
			"SUNSHINE_CLIENT_HEIGHT=" + h,
			"SUNSHINE_CLIENT_FPS=" + fps,
		}
	}

	asked, said, code := runResize(t, sunshine("2250", "1206", "120"))

	// Twice the 120 the client asked for, see the script for why.
	if want := "-- output HEADLESS-1 mode 2250x1206@240Hz"; asked != want {
		t.Errorf("sway was asked for %q, want %q", asked, want)
	}

	if !strings.Contains(said, "2250x1206@240Hz") {
		t.Errorf("the journal says %q, want the mode it set in it", said)
	}

	if code != 0 {
		t.Errorf("the script returned %d, and a non-zero prep command stops the stream", code)
	}

	// The daemon's side, which hands the seat's own configured mode back in
	// once a stream has stayed gone. See sessionEnded.
	if asked, _, _ := runResize(t, nil, "1920x1080@60Hz"); !strings.HasSuffix(asked, "1920x1080@60Hz") {
		t.Errorf("sway was asked for %q, want the explicit mode as it came", asked)
	}
}

// Nothing here may end the stream, and nothing here may guess a size.
func TestResizeSaysWhatItDidAndSurvivesEveryPathOutOfItself(t *testing.T) {
	asked, said, code := runResize(t, []string{"SUNSHINE_CLIENT_WIDTH=2250"})

	if asked != "" {
		t.Errorf("sway was asked for %q on a client that reported no height", asked)
	}

	if !strings.Contains(said, "no client size") || code != 0 {
		t.Errorf("a client with no size reported gave %q and code %d", said, code)
	}

	asked, said, code = runResize(t, []string{
		"SUNSHINE_CLIENT_WIDTH=wide", "SUNSHINE_CLIENT_HEIGHT=1206",
	})

	if asked != "" || code != 0 {
		t.Errorf("a client size that is not a size gave %q and code %d", asked, code)
	}

	if !strings.Contains(said, "is not a size") {
		t.Errorf("the journal says %q, want it to name what it would not use", said)
	}

	// Sunshine has been seen to leave the framerate out, and a headless output
	// still needs one.
	if asked, _, _ := runResize(t, []string{
		"SUNSHINE_CLIENT_WIDTH=1920", "SUNSHINE_CLIENT_HEIGHT=1080",
	}); !strings.HasSuffix(asked, "1920x1080@120Hz") {
		t.Errorf("sway was asked for %q, want twice the 60 it assumes", asked)
	}
}

// games stands in for a gamescope with its two X servers. xprop and xrandr
// answer the way the real ones did in a seat on 2026-12-24, :1 being Steam's
// server and :2 the one of the games, and what the games' screen is set to is
// written down and is what xrandr says from then on.
type games struct {
	t       *testing.T
	home    string
	runtime string
	bin     string
}

func withGames(t *testing.T, size string) *games {
	t.Helper()

	home := t.TempDir()
	g := &games{t: t, home: home, runtime: filepath.Join(home, "run"), bin: filepath.Join(home, "bin")}

	for _, dir := range []string{g.runtime, g.bin, filepath.Join(home, "x11")} {
		if err := os.MkdirAll(dir, 0o700); err != nil {
			t.Fatal(err)
		}
	}

	listener, err := net.Listen("unix", filepath.Join(g.runtime, "sway-ipc.1000.1.sock"))
	if err != nil {
		t.Skipf("SKIPPED: no unix socket here, so the script cannot be run: %v", err)
	}

	t.Cleanup(func() { listener.Close() })

	// X0 is the session's own server, which knows nothing of gamescope.
	for _, x := range []string{"X0", "X1", "X2"} {
		g.write("x11/"+x, "")
	}

	g.write("size", size)
	g.write("window", size)
	g.tool("swaymsg", `[ ! -e "$HOME/refuse" ]`)
	g.tool("xprop", `case "$DISPLAY $*" in
    ":1 -root GAMESCOPE_XWAYLAND_SERVER_ID") echo "GAMESCOPE_XWAYLAND_SERVER_ID(CARDINAL) = 0" ;;
    ":2 -root GAMESCOPE_XWAYLAND_SERVER_ID") echo "GAMESCOPE_XWAYLAND_SERVER_ID(CARDINAL) = 1" ;;
    ":1 -root -f GAMESCOPE_XWAYLAND_MODE_CONTROL 32c -set GAMESCOPE_XWAYLAND_MODE_CONTROL 1,"*)
        echo "$7" >>"$HOME/given"
        echo "$7" | sed 's/^1,\([0-9]*\),\([0-9]*\),1$/\1x\2/' >"$HOME/size" ;;
    *) echo "GAMESCOPE_XWAYLAND_SERVER_ID:  not found." ;;
esac`)
	g.tool("xrandr", `[ "$DISPLAY" = :2 ] || exit 1
sed 's/^\([0-9]*\)x\([0-9]*\)$/Screen 0: minimum 16 x 16, current \1 x \2, maximum 32767 x 32767/' "$HOME/size"`)

	// The question about the windows, answered from the file of the same name.
	g.tool("python3", `w=$(cat "$HOME/window")
[ "${w%x*}" -gt "$3" ] || [ "${w#*x}" -gt "$4" ]`)

	return g
}

func (g *games) write(name, content string) {
	g.t.Helper()

	if err := os.WriteFile(filepath.Join(g.home, name), []byte(content), 0o600); err != nil {
		g.t.Fatal(err)
	}
}

func (g *games) tool(name, body string) {
	g.t.Helper()

	if err := os.WriteFile(filepath.Join(g.bin, name), []byte("#!/bin/sh\n"+body+"\n"), 0o755); err != nil {
		g.t.Fatal(err)
	}
}

// connect is a client, or the daemon where there is an argument. What it
// returns is what the games' screen was set to by it, and what was said.
func (g *games) connect(width, height string, args ...string) (string, string) {
	g.t.Helper()

	script := filepath.Join(g.home, "polyseat-resize")
	if err := os.WriteFile(script, asset("assets/resize.sh"), 0o755); err != nil {
		g.t.Fatal(err)
	}

	given := filepath.Join(g.home, "given")
	if err := os.WriteFile(given, nil, 0o600); err != nil {
		g.t.Fatal(err)
	}

	cmd := exec.Command("/bin/sh", append([]string{script}, args...)...)
	cmd.Env = []string{
		"PATH=" + g.bin + ":/usr/bin:/bin", "HOME=" + g.home, "XDG_RUNTIME_DIR=" + g.runtime,
		"POLYSEAT_X11_DIR=" + filepath.Join(g.home, "x11"), "POLYSEAT_GAME_PATIENCE=0",
		"SUNSHINE_CLIENT_WIDTH=" + width, "SUNSHINE_CLIENT_HEIGHT=" + height, "SUNSHINE_CLIENT_FPS=120",
	}

	// Run returns once nobody holds stderr any more, so the watch in the
	// background is over by then as well.
	var said strings.Builder
	cmd.Stderr = &said

	if err := cmd.Run(); err != nil {
		g.t.Fatalf("the script failed, and a non-zero prep command stops the stream: %v\n%s", err, said.String())
	}

	recorded, err := os.ReadFile(given)
	if err != nil {
		g.t.Fatal(err)
	}

	return strings.Join(strings.Fields(string(recorded)), " "), said.String()
}

// The one that was reported from a tablet: a game somebody had started on the
// television stayed at the television's size.
func TestAnOpenGameGetsTheScreenOfTheNextClient(t *testing.T) {
	g := withGames(t, "1920x1080")

	if given, said := g.connect("2960", "1820"); given != "1,2960,1820,1" || !strings.Contains(said, "to 2960x1820 as well") {
		t.Errorf("the games were given %q and the journal says %q", given, said)
	}

	// The same client after a hiccup.
	if given, _ := g.connect("2960", "1820"); given != "" {
		t.Errorf("the games were at the right size already and were given %q", given)
	}

	// Nobody left. The seat goes back to its own size and the game does not.
	if given, _ := g.connect("", "", "1920x1080@60Hz"); given != "" {
		t.Errorf("the daemon put the seat back and the games were given %q", given)
	}

	if given, _ := g.connect("2960", "1820"); given != "" {
		t.Errorf("the same client came back to its game, which was given %q", given)
	}

	g.write("window", "1920x1080")

	if given, _ := g.connect("1920", "1080"); given != "1,1920,1080,1" {
		t.Errorf("back on the television the games were given %q", given)
	}
}

func TestAResolutionPickedInSteamStays(t *testing.T) {
	g := withGames(t, "1920x1080")
	g.connect("1920", "1080")
	g.write("size", "1280x720")

	if given, said := g.connect("2960", "1820"); given != "" || !strings.Contains(said, "not from here") {
		t.Errorf("a game at a size of its own was given %q, and the journal says %q", given, said)
	}

	// What the seat itself was at is from here, whoever asked for it: a game
	// that starts after the daemon has put the seat back gets that size.
	g.connect("", "", "1600x900@60Hz")
	g.write("size", "1600x900")

	if given, _ := g.connect("2960", "1820"); given != "1,2960,1820,1" {
		t.Errorf("a game at the seat's own size was given %q", given)
	}
}

// A pointer cannot leave its screen, so a window larger than that has a part
// nobody can click on. Worse than bars.
func TestAGameThatDoesNotFollowGetsItsScreenBack(t *testing.T) {
	g := withGames(t, "2960x1820")

	given, said := g.connect("1920", "1080")
	if given != "1,1920,1080,1 1,2960,1820,1" || !strings.Contains(said, "gets 2960x1820 back") {
		t.Errorf("the games were given %q and the journal says %q", given, said)
	}

	// And that size is still one from here, not one picked in Steam.
	g.write("window", "1280x720")

	if given, _ := g.connect("1280", "720"); given != "1,1280,720,1" {
		t.Errorf("the next client's games were given %q", given)
	}
}

func TestTheGamesAreLeftAloneWhereThereIsNothingToFollow(t *testing.T) {
	g := withGames(t, "1920x1080")
	g.write("refuse", "")

	if given, said := g.connect("2960", "1820"); given != "" || !strings.Contains(said, "refused") {
		t.Errorf("sway refused the mode and the games were given %q", given)
	}

	// No gamescope: X servers that know nothing of it, or no xprop at all.
	g = withGames(t, "1920x1080")
	g.tool("xprop", `echo "GAMESCOPE_XWAYLAND_SERVER_ID:  not found."`)

	if given, _ := g.connect("2960", "1820"); given != "" {
		t.Errorf("without a gamescope something was given %q", given)
	}

	g.tool("xprop", "exit 127")
	g.connect("2960", "1820")
}
