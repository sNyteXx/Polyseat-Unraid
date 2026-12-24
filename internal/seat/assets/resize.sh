#!/bin/sh
# Polyseat - match the seat's output to the client that is connecting.
#
#   polyseat-resize                    take the size from Sunshine's environment
#   polyseat-resize 1920x1080@60Hz     set an explicit mode
#
# Sunshine exports SUNSHINE_CLIENT_WIDTH, SUNSHINE_CLIENT_HEIGHT and
# SUNSHINE_CLIENT_FPS to the commands in global_prep_cmd, so Sunshine runs this
# with no arguments. The daemon passes the seat's configured mode back in once
# a stream has stayed gone; Sunshine has no undo for it, see sunshine.conf.
#
# Without this the output stays at whatever the session came up with and every
# client gets that, scaled. A phone streaming 1280x720 from a 1920x1080 seat
# pays for pixels it cannot show, and a client with a larger or differently
# shaped screen gets black bars that no setting on its end can remove.
#
# Failure here must never take the stream down with it. A seat at the wrong
# resolution still plays; a seat whose prep command returned non-zero does not
# start at all. Every path below therefore ends in exit 0, and says on the way
# out what it did.
#
# The width is handed on exactly as the client asked for it, and one thing is
# worth writing down about that. A seat whose width is not a multiple of four
# cannot be photographed: it reads a frame back in a 24-bit format, grim rounds
# the stride up to four bytes, wlroots wants a stride that is a whole number of
# three-byte pixels, and the two only agree on a multiple of four.
#
#     2248 wide   stride 6744   2248 pixels exactly        a screenshot
#     2250 wide   stride 6752   2250 pixels and two bytes  "Invalid stride"
#
# A phone asking for 2250x1206 leaves the seat like that, and everything that
# takes a screenshot there fails, xdg-desktop-portal-wlr included, since it
# shells out to grim. Nothing in a seat needs a screenshot today - the one
# thing that did, in 0.22.0, was taken out again - so the client gets the width
# it asked for. If something here ever has to read the screen, this is the
# first thing to check, and rounding the width down by up to three pixels is
# the whole fix.

: "${XDG_RUNTIME_DIR:=/run/user/$(id -u)}"
export XDG_RUNTIME_DIR

say() { echo "polyseat-resize: $*" >&2; }

# ---------------------------------------------------------------------- games
#
# gamescope has two X servers in a seat, Steam's and the games', and it hands a
# new size of its window on to the first one only: "Update only Steam", says
# its steamcompmgr.cpp. What the games see is left to Steam, which sets it when
# it starts one. So a game that was open when the next client connected kept
# the screen of the client before. Seen on 2026-12-24: a tablet asking for
# 2960x1820 took over from a television, sway and Steam were at the new size
# within the second, and the game stayed at 1920x1080 between black bars.
#
# GAMESCOPE_XWAYLAND_MODE_CONTROL on Steam's root window is the way Steam says
# it as well: the number of the server, the width, the height, and a 1 for
# "even where the output is smaller", which it still is for the few frames
# gamescope needs to follow its window. Measured with 3.17.0.
#
# Two things are left alone. A size that is not from here was picked in Steam,
# in the properties of a game. What is from here is in the file below: Steam
# gives a game the size of the output, and the output has it from this script.
# And a game is free not to follow its screen. One that keeps a window larger
# than that has a pointer that stops somewhere in the middle of it, so it gets
# its old screen back, scaled, which is what it had without all this.
#
# gamescope's X servers are found rather than assumed, the way polyseat-steam
# does it.
: "${POLYSEAT_X11_DIR:=/tmp/.X11-unix}"
: "${POLYSEAT_GAME_PATIENCE:=8}"

SIZES=$XDG_RUNTIME_DIR/polyseat-game-sizes

server() {
    for x in "$POLYSEAT_X11_DIR"/X*; do
        d=":${x##*/X}"

        DISPLAY=$d timeout 2 xprop -root GAMESCOPE_XWAYLAND_SERVER_ID 2>/dev/null |
            grep -q "= $1\$" || continue

        echo "$d"

        return 0
    done

    return 1
}

give_games() {
    DISPLAY=$steam timeout 2 xprop -root -f GAMESCOPE_XWAYLAND_MODE_CONTROL 32c \
        -set GAMESCOPE_XWAYLAND_MODE_CONTROL "1,$1,$2,1" >/dev/null 2>&1
}

# Whether a window of the games is larger than $1 by $2. Asked of the X server
# itself: xprop knows no sizes, and a seat has no xwininfo.
too_large() {
    DISPLAY=$games timeout 5 python3 -c '
import ctypes, sys

x, ptr, num, whole = ctypes.CDLL("libX11.so.6"), ctypes.c_void_p, ctypes.c_ulong, ctypes.c_int
x.XOpenDisplay.restype, x.XDefaultRootWindow.restype = ptr, num
display = ptr(x.XOpenDisplay(None))
if not display:
    sys.exit(1)
root, parent, count, kids = num(), num(), ctypes.c_uint(), ctypes.POINTER(num)()
x.XQueryTree(display, num(x.XDefaultRootWindow(display)), ctypes.byref(root), ctypes.byref(parent), ctypes.byref(kids), ctypes.byref(count))


class Attributes(ctypes.Structure):
    _fields_ = [("x", whole), ("y", whole), ("width", whole), ("height", whole), ("border", whole), ("depth", whole),
                ("visual", ptr), ("root", num), ("kind", whole), ("bits", whole), ("gravity", whole), ("store", whole),
                ("planes", num), ("pixel", num), ("under", whole), ("colormap", num), ("installed", whole),
                ("state", whole), ("rest", num * 8)]


x.XSetErrorHandler(ctypes.CFUNCTYPE(whole, ptr, ptr)(lambda display, event: 0))
for one in range(count.value):
    window = Attributes()
    if x.XGetWindowAttributes(display, num(kids[one]), ctypes.byref(window)) and window.state == 2:
        if window.width > int(sys.argv[1]) or window.height > int(sys.argv[2]):
            sys.exit(0)
sys.exit(1)
' "$1" "$2" 2>/dev/null
}

fit_games() {
    size=$1x$2

    steam=$(server 0) && games=$(server 1) || return 0

    has=$(DISPLAY=$games timeout 2 xrandr --current 2>/dev/null |
        sed -n 's/^Screen 0:.* current \([0-9]*\) x \([0-9]*\),.*/\1x\2/p')

    if [ -s "$SIZES" ] && ! grep -qx "$has" "$SIZES"; then
        say "the games are at ${has:-an unknown size}, which is not from here, leaving that alone"

        return 0
    fi

    echo "$size" >"$SIZES"

    [ "$has" != "$size" ] && give_games "$1" "$2" || return 0

    say "the games go from ${has:-an unknown size} to $size as well"

    # Watched from outside, because Sunshine waits for this script and the
    # client for Sunshine.
    [ -n "$has" ] && (
        sleep "$POLYSEAT_GAME_PATIENCE"

        # Another client may have come in the meantime, with a watch of its own.
        [ "$(cat "$SIZES" 2>/dev/null)" = "$size" ] && too_large "$1" "$2" || exit 0

        say "a game does not follow to $size, so it gets $has back"
        echo "$has" >>"$SIZES"
        give_games "${has%x*}" "${has#*x}"
    ) </dev/null >/dev/null &
}

# Sunshine inherits its environment from the user manager, which has no
# SWAYSOCK. Found rather than assumed, and the newest one wins so that a
# restarted session does not leave this pointing at a dead socket.
if [ -z "$SWAYSOCK" ] || [ ! -S "$SWAYSOCK" ]; then
    SWAYSOCK=$(ls -t "$XDG_RUNTIME_DIR"/sway-ipc.* 2>/dev/null | head -1)
    export SWAYSOCK
fi

if [ -z "$SWAYSOCK" ] || [ ! -S "$SWAYSOCK" ]; then
    say "no sway socket in $XDG_RUNTIME_DIR, leaving the resolution alone"
    exit 0
fi

mode=$1

if [ -z "$mode" ]; then
    width=$SUNSHINE_CLIENT_WIDTH
    height=$SUNSHINE_CLIENT_HEIGHT
    fps=$SUNSHINE_CLIENT_FPS

    # Sunshine sets these for every stream, so an empty value means the version
    # in this seat does not, and guessing a size would be worse than not
    # touching it.
    if [ -z "$width" ] || [ -z "$height" ]; then
        say "Sunshine reported no client size, leaving the resolution alone"
        exit 0
    fi

    case "$width$height" in
        *[!0-9]* | '') say "client size '${width}x${height}' is not a size"; exit 0 ;;
    esac

    # A headless output still needs a refresh rate, and Sunshine has been seen
    # to leave the framerate out.
    case "$fps" in
        '' | *[!0-9]*) fps=60 ;;
        0) fps=60 ;;
    esac

    # Twice the client's rate, and exactly twice.
    #
    # The output has no display behind it, so its refresh rate is not a clock
    # that anything is held to. It is the shortest gap sway leaves between two
    # frames, and a game does not deliver its frames evenly: measured in a seat
    # on 2026-10-07, one capped at 60 came in after 17 ms, after 18.5, and then
    # one after 5 to catch up. At 60 Hz there is one place per 16.7 ms and the
    # catch-up frame has nowhere to go, so the stream loses it: 54 to 57 frames
    # a second reached a 60 fps client, with four or five gaps of 33 ms in
    # every one of them. At 120 Hz every frame has a place, and the same seat
    # delivered 60.00 with none.
    #
    # Exactly twice, because gamescope takes the output's rate as its own and
    # can only hold a game to a whole fraction of it. 90 Hz for a 60 fps client
    # gave 43 frames a second and 240 Hz gave 57.
    #
    # Sunshine is what keeps the stream at the client's rate. It captures a
    # frame when sway has one, see packaging/sunshine, and holds that to the
    # rate the client asked for; and it only captures that way on an output
    # that is faster than the stream, so this and that belong together.
    mode="${width}x${height}@$((fps * 2))Hz"
fi

if swaymsg -- output HEADLESS-1 mode "$mode" >/dev/null 2>&1; then
    say "output set to $mode"

    # For a client only. The daemon calls with a mode once nobody is left, and a
    # game that is still open then would be resized twice for the same client
    # coming back.
    if [ -n "$1" ]; then
        echo "${mode%@*}" >>"$SIZES"
    else
        fit_games "$width" "$height"
    fi
else
    say "sway refused the mode $mode, leaving the resolution alone"
fi

exit 0
