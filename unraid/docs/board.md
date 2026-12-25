# The board: a phone dashboard and remote for Polyseat on Unraid

Status 2026-12-24: in use on the owner's server since that day. The last section says what has been seen there and what
has not.

The phone is an **info board and a remote control**. Nobody plays on it: the picture goes to the Surface, the tablet or
the Shield, and the board sends it there. It works **in the home network only**.

## What it can do

- **From nothing to the picture in one go.** Choose a game and hold the button of a device for a moment: the board starts
  the play session, the seat, the game and Moonlight on that device, and shows each step while it happens. A tap starts
  nothing, here or anywhere else on the board. Whoever changes their mind is told that Polyseat comes up all the same,
  and can send it off again at once, or choose another device without waiting.
- **Move the picture, or show it twice.** While somebody plays, another device takes over and the game goes on. The board
  asks first what becomes of the picture where it is: it ends there, or it stays on both. Another game asks, too.
- **Go on where it ended.** Hold *Weiter mit …*, and the game that was played last opens on the device it was played on
  last. *Weiterspielen* behind the app's icon and the address `/?p=go` lead to that game and its devices, and
  `/?p=go&d=DEVICE` puts one device first, for a link or an NFC sticker beside the television. They start nothing by
  themselves. It needs a phone that is signed in.
- **See how a game runs:** its frame rate, every single picture as a line that runs along, what stutters, and a report
  when it is over, with pictures of where in the game that was. A minute can be measured by itself, and reports can be put
  beside each other. In the *Cockpit* the phone stands next to the screen and shows nothing but that.
- **Games come first.** When all cores have work while somebody plays, the game gets what it needs and containers and
  builds wait. Whoever disturbs a game all the same can be slowed down with one tap, for as long as somebody plays.
- **A limit that suits the game.** If it runs unevenly, the board names a limit of the frame rate that would keep it
  even, and one tap sets it for this game.
- **End the picture on a device** from the phone, without ending the game.
- **Pair.** A device that wants to pair is announced on the phone, and the PIN is typed there.
- **Warn before memory ends the session**, at a limit the owner chooses (7 GB at first; the controller ends a session at
  4 GB). The same for the seats' own storage, which has a quota: below 12 GB, the controller wants 8 GB.
- **Sleep timer and more time** for the running session.
- **Touchpad and keyboard** for a seat, and a live picture of it.
- **End a game that hangs**, without ending Steam or the seat.
- **Controllers come and go.** One that is switched on after the game, or again after a break, is there for it. Without
  the board most Windows games do not see it until they are started anew.
- **Devices:** everything that Moonlight is paired on, once each, with its seats, and the keyboards, mice and controllers
  that are plugged into the server for a seat.
- Bring a window of the seat to the front, close one, start another entry, fit the picture to the device, refresh Steam.
- Start, stop, restart and update seats; start, stop and recover the play session.
- Hand the GPU to the owner's virtual machine and take it back.
- **Values:** every CPU thread, its temperature, power and clock; the GPU with what holds it; memory by owner, the
  containers that use most, the seats' storage and the pools, and the last hours as curves.

The app is in German. It is a web app that Chrome puts on the home screen; there is nothing to install from a store.

## What it is

One static x86_64 binary, `polyseat-board`, source in `unraid/board/`. It runs all the time while it is turned on, as root
next to the controller, and `polyseatctl` starts and stops it. The web app is embedded in it.

- **One port, on the LAN address only.** It answers with TLS on this server's own LAN address, port 8443, with the
  certificate Unraid already has for its pages. No other address is opened, and a client whose address is not a private
  one gets no answer. No cloud, no VPN, no forwarded port.
- **The network is no login.** A device is connected once, with a code that is good for ten minutes and for one device.
  For that it gets a key of its own: 256 random bits, of which the server keeps only the hash. Without a key there is
  nothing but the empty page. A key can be taken back at any time: whatever that device has open ends, and codes that
  nobody has used yet are no longer good.
- **No cookies.** A browser sends the cookies of a host to every port of it, and Unraid's own page is on the same host.
  The key goes into the `Authorization` header instead, or into the list of protocols of a WebSocket. A foreign page can
  neither read it nor make a browser send it.
- **A second way in is for root on the server:** the Unix socket `/var/run/polyseat-unraid/board.sock` (0600, in a 0700
  directory). `polyseatctl` asks there for the board's state and for codes.
- **It runs a fixed set of actions** (`crates/board/src/act.rs`). Nothing a client sends becomes a path, a command or an
  address without being looked up in a list the board made itself, or checked.
- **It is small.** The release binary has 4.3 MB. In the test against a real sway it needed 0.3 to 0.4 MB of its own next
  to the 3.6 MB of the program itself, with 12 or 13 threads, and its supervisor 0.1 MB. On the owner's server
  `board-status` reports 4 to 5 MB in all. A live picture of a 4K seat needs a buffer of up to 33 MB, which goes away 10 s
  after the last look.
- **It has an end.** All it reads from a seat has a limit: files, answers of sway, pictures, the numbers of games,
  windows and devices. Should one of them fail, the service itself may take 512 MB at most. Then it ends, and its
  supervisor starts a clean one. The same goes for a service in which nothing has moved for a minute, because its threads
  wait for each other. What it starts, the controller above all, has no such limit.

[security-analysis.md](security-analysis.md) says what this adds to the host.

## Setting it up

1. Unraid needs a certificate that browsers accept: *Settings → Management Access*, *Provision* (it is one from Let's
   Encrypt for `*.<hash>.myunraid.net`, and Unraid renews it). With only a self-signed one the board works, but every
   browser warns, and a phone gets neither notifications nor an app on its home screen.
2. In Unraid, turn the board on in the *Phone board* card (or `polyseatctl board-on`).
3. *Connect a device* in that card shows a QR code. Scan it with the phone's camera, in the WLAN at home. Where there is
   no camera, open the short address that stands next to it and type the code.
4. In Chrome on the phone, choose *Add to Home screen*. In the app, *System* has the switch for notifications under
   *Meldungen*, and further devices are connected there under *Wer das Board benutzen darf*.
5. Tell the board how to reach each device that Moonlight is paired on, under *Geräte*. See the next section.

The address is `https://<LAN address with dashes>.<hash>.myunraid.net:8443/`. Two things to know about it:

- **The name has to lead to the server.** It is looked up in the public DNS and leads to a private address, which some
  routers do not let through (DNS rebind protection). A FRITZ!Box needs `myunraid.net` as an exception under *Heimnetz →
  Netzwerk → Netzwerkeinstellungen → DNS-Rebind-Schutz*. If Unraid's own page opens under its `myunraid.net` address,
  the board does, too.
- **It contains the LAN address.** If the server gets another one, the board moves there by itself within seconds, but
  for a browser that is another page: every device has to be connected again. A fixed address avoids that. The same
  happens when Unraid gets its proper certificate later, so step 1 comes first.

## Covers

The board shows what Moonlight shows: the pictures Polyseat makes for a seat's Sunshine. Games from Steam and Lutris have
their real cover there, but an entry for a launcher, a tool or an emulator has only an icon or its name.

A cover of your own goes into `covers/` next to the board's settings, as a JPEG or PNG in portrait format (600 × 900 is
what Steam uses). The file is named like the entry, or like the beginning of its name, small and capital letters aside:
`Phantom Blade Zero.jpg` is for "Phantom Blade Zero" and for "Phantom Blade Zero (Steam Input)" alike, and where two files
fit, the longer name wins. The board shows it within seconds, on every seat. Moonlight keeps its own picture, and so does
the seat. No cover is in this repository: they belong to the publishers of the games.

## By hand

In `board.json` only (stop the board first with `polyseatctl board-stop`, or it writes over the change; then
`board-start`):

- `"vm_script"`: the owner's script that hands the card to a virtual machine, called as `SCRIPT start|stop
  --no-alexa-announce`. It must be a regular file that belongs to root and that nobody else can write to. Without it the
  app has no switch for the virtual machine. A program to run is nothing a web page may choose.

## How a device gets the picture

| Way | For | What it needs once |
|---|---|---|
| ADB | Android TV, for instance a Shield | network debugging on, the board's key confirmed on its screen, once more if it gets another address |
| Helper | Windows | one line in PowerShell, which the app shows ([helper/README.md](../board/helper/README.md)) |
| Helper | an Android tablet | a small app that comes from the board itself: the app shows a code, the tablet scans it ([helper/android/README.md](../board/helper/android/README.md)) |
| Home Assistant | an Android tablet with the Home Assistant app | address and token under *System*; for the Home Assistant app the Android permission to display over other apps |
| By hand | anything | nothing: the board prepares everything, says what to tap, and waits |

Moonlight has to be paired with the seat on that device before. Leaving ends the stream and never the game: the board
closes Moonlight's window and does not send its "quit".

A television can have Moonlight and its variant Artemis next to each other, each paired with hosts of its own. Over ADB
the board takes the one that knows the seat, and *Testen* in the sheet of the device says which that is. Nobody can read
the list of a Moonlight, but each makes a shortcut for every host it is paired with, and the device tells those
(`dumpsys shortcut`). If none has one for the seat, the board tries the one that is in `board.json` (`package`, set by the
test) and says that the seat may not be paired there yet. Home Assistant always opens Moonlight, because nothing tells
the board what is on that tablet: for Artemis write `com.limelight.noir` there by hand.

A helper asks the board for work, so it needs no open port and no address, and it is there again when its device is. A
laptop or a tablet that sleeps is no error: the job says so on the phone and waits for a quarter of an hour until somebody
wakes it up. Until then nothing ends anywhere else. If Moonlight is opened there by hand meanwhile, that is as good, and
the board does what is left to do: it starts the game and ends the other picture. A tablet whose screen is locked gets
the order all the same, and the phone says that it has to be unlocked for the picture. For a device that is to have a
helper and never got one, the board does what it does by hand.

By hand on an Android tablet, a shortcut on the home screen is the short way: hold a game in Moonlight and choose *Create
shortcut*. One tap on it, as soon as the board says that the seat is ready, opens the seat with that game.

Whoever opens the desktop there instead of the game gets the game all the same: the board starts it as soon as the
picture has arrived, and it does not say that it is done before the game runs. The desktop has Steam start anew, which
takes half a minute, and a game that asks for Steam in between would be lost. So every start waits until Polyseat's
script is through with that (`polyseat-steam.lock` in the seat). If another game is open there, it is left alone, and the
board says which one that is.

On a PC Moonlight can be behind other windows. Whoever taps the device that has the picture already gets it to the front
there (helper for Windows from version 2 on). Android needs nothing like that: Moonlight ends its stream as soon as
nobody sees it.

### When the seat is on another device already

The phone asks: *Dort beenden* or, where that is possible, *Auf beiden zeigen*. How the picture ends over there depends on
who can do it, in this order:

1. Something else is to start: Sunshine closes the entry that is open, and every stream ends with it.
2. The board opens Moonlight on that device: then it also ends the stream there.
3. Nothing runs that could be lost, only a desktop: as 1.
4. The board cuts the device off (below), and nobody has to do anything there. This takes about six seconds.
5. If not even that works, somebody has to end the stream there by hand. The board says so, waits for three minutes and
   gives up after that, and nothing has changed.

The new device gets the picture when the old one has lost it. What works for a move also works for *Bild beenden* alone,
and the game goes on without anybody watching.

**Cut off** is a device by a route in the seat's own network that leads everything meant for it back into the seat
(`ip route … dev lo proto 213`, `Seat::cut` in `crates/seatio/src/stream.rs`). Sunshine gets no answer from it any more
and lets go of its stream after five seconds, as it does when a device loses its Wi-Fi. The board sees that nothing goes
there any more and makes the route a dead end (`blackhole`), and from an address without a way to it the seat takes
nothing. That matters: the old Moonlight calls for four more seconds, Sunshine would take this for a part of the next
stream, not be able to read it and end that one. Moonlight says after ten seconds that the connection is gone, and three
seconds later the route goes, and the device may come back. Everybody else who watches notices nothing.

The seat hears the old device all the same if it uses IPv6, or if somebody has set `rp_filter` to 0 in the seat (systemd
sets it to 2). There the next one has to wait until the old one has given up, thirteen seconds instead of six. If the
board itself ends in the middle of all this, it removes the routes when it starts again. Sunshine's own way would be to
take away the permission of the device for a moment (`/api/clients/update`), but if that was the last stream the game ends
with it.

**Two devices at once** need a Sunshine that loads CUDA's functions only once. The one in the seats, 2026.914.233613-1.2,
does it anew for every stream while the streams that are there use them, and about one time in three that is the end of
all of them (upstream #6014, corrected on 2026-11-08). The board looks at the version that pacman has written down in the
seat, and offers both only from the build 1.3 of that release or from Sunshine 2026.1109 on (`games::shares`).

There is one picture, so both see the same, in the size and at the rate of the one that came first: Sunshine runs its
commands for that only when a device comes while no other one is there. The board does what is missing, no matter whether
it has sent the picture there or somebody has opened Moonlight by hand. While several devices watch, no game draws more
pictures a second than the slowest of them can show. When only one of them is left, the picture takes its size and its
rate, ten seconds later, because Sunshine may need so long to let go of a device that just vanished. *Bild anpassen* does
it at any time, except while several devices watch and the older Sunshine might crash over it. The board needs to have met
a device alone once to know its size.

Who has the picture is not in Sunshine's interface, and nothing keeps a connection open during a stream. But every
Moonlight says twice a second where its video is to go. While Sunshine streams, the board listens for that in the seat's
own network, to nothing but the port for the video, and takes the addresses it comes from (`crates/seatio/src/stream.rs`).
An address belongs to a device if the board opens Moonlight there over ADB, if its helper asks from there, if it was alone
when Sunshine wrote its name down, or if the board had just sent the picture to it. A device that is none of these is
*ein unbekanntes Gerät*.

Sunshine keeps the entry open for whoever left like that, and Moonlight starts no other one before it is closed: it asks
on that screen whether to end what runs. So the board takes the picture over through the entry that is open, even if the
game was started from another one, and closes it in Sunshine before something else starts. Polyseat's own note about the
stream is gone a minute after it ends, and a Sunshine that has crashed leaves the note, but has nothing open any more. So
when nobody watches, Sunshine itself is asked which entry it has open, the way every Moonlight asks it, when something is
about to be sent to a screen and at no other time: polyseatd takes a connection to that port for somebody who watches, and
would let the seat run for longer. An entry whose game is over, because it was left or because it crashed, counts for
nothing: its game starts anew.

A seat nobody watches is switched off by polyseatd if the owner set a standby, and a game from outside of Steam's
libraries ends with it ([plugin-owner-mode.md](plugin-owner-mode.md), *Seats that nobody uses*). The board says until when
the seat runs (`off` in the state), as far as it saw the time begin, and warns five minutes before if a game still runs
there.

A device appears by itself under the name it was paired with. Moonlight calls itself "roth" everywhere, so one that was
paired without typing a name is *Unbenannt* and asks for one. The name of another device makes one out of the two: that
is for a device that was paired with each seat under a different name.

A game that is started while a seat is already on a screen is started inside the seat, the way Sunshine would do it: with
the variables of `apps.json` (the frame rate cap is in them), in the entry's folder, one preparation after the other, and
no shell takes its command apart.

## What the board does in a seat by itself

Six things, in every seat that runs. The fifth is the size and the rate of the picture when several devices watch, or
one of them stays behind (see above), and the sixth is how a game runs, which has a chapter of its own below. Only that
one can be turned off.

**A program somebody added to Steam themselves gets an entry.** Polyseat asks Steam for the games it has installed, and
such a program is not among them: Steam keeps it in a file of its own (`shortcuts.vdf`) and tells nobody. It was in no
menu but Steam's. `helper/shortcuts.py` runs in the seat as the player, when the seat starts and when that file or
Moonlight's list has changed, and writes a desktop entry for each (`steam-shortcut-<number>.desktop` in
`~/.local/share/applications`). The seat's menu has it at once. Polyseat takes it from there into Moonlight's list, and so
onto the board, as soon as nobody streams. When the program is taken out of Steam or hidden there, its entry goes.

- What has an entry by another way gets none: a script for the menu that names the program's number, or an entry of the
  same name, whatever stands in brackets behind it.
- Such an entry starts `~/.local/share/polyseat-board/steam-game NUMBER`, which puts Steam onto the screen and has it start
  the program, with Steam's controller settings. If Steam came up for another screen, at 60 Hz for instance, it starts
  anew at the rate of this one, but never while a game runs.
- The cover is the one chosen for it in Steam, or its icon there, and only the name without either. The board shows the
  owner's own one as it does for every entry.

**Windows stand behind each other, each as wide as the screen, with a tab for a finger.** sway puts them side by side:
beside a terminal, a launcher like Lutris gets half of the screen or a third, and what does not fit is cut off at the
right. The board changes that for a workspace whose windows stand side by side as sway put them. It leaves alone what
somebody arranged, a workspace where a program has the whole screen, and Steam's own. *Super+B* and then opening something
puts that beside the window in front.

**A game that runs hears of a controller that comes, or comes back.** Steam and its games are in a sandbox, where they
learn of a device only by what happens to its file. A seat gets a device in steps: Incus makes an empty file that nobody
may open, it mounts the device over it at once, and 10 to 60 ms later the kernel lets the seat open that. Nobody is told
of the last two. Proton looks at the first step, is refused and never looks again. So a controller that was switched on
after the game, or had lost its connection, was missing until the game was started anew. Steam can miss one in the same
way, and then every game does: while a controller is in use it looks for others so often that it nearly always comes too
early.

The board looks once a second which devices a seat has. When Polyseat has handed over a new one, it writes down for the
seat what udev would know about it. The board waits for that, or it would come too early itself. Then the empty file
below the device gets the time of now. That is something programs are told, and they look once more.

- It does so for each device once, and only for new ones. Proton 10 and before take a controller they know for one that
  was unplugged when they hear of it again, and so does the game. One that the seat has lost and got back is new.
- For a device that Incus has given to the seat by itself nobody writes anything down. It gets a second.
- If the board itself starts anew beside a seat that runs, it only takes note of what is there.
- A controller at the other end of a stream becomes three of them, one after the other: Sunshine makes one, Polyseat a
  copy of that for Steam, and Steam one for the game. Polyseat needs up to a second to hand each of them to the seat,
  and two seconds to make its copy. So the board looks ten times a second for ten seconds whenever one has come.
- `board.log` names each: `seat1: new for its programs: event257 (Microsoft X-Box 360 pad 0)`.

**A controller that Polyseat has refused gets into its seat.** Before Polyseat hands Sunshine's controller to a seat, it
has to know whose it is. The part of it that watches them being made needs bpftrace, which Unraid does not have. Without
it Polyseat compares two looks: whoever has opened `/dev/uhid` since the last one has made what is new. When a
controller is made just while Polyseat looks, that look finds the open file and only the next one the controller, which
is then refused for good. On a real server that happened to one in five.

The board gives Polyseat a second. For a controller that is in no seat then, it looks who has `/dev/uhid` open. The
maker has, for as long as the controller is there, once for each. So if only one seat has it open more often than it has
such controllers, this one is from there. The board adds that to Polyseat's own note of who made which. Polyseat looks
there first, about twice a second, and takes the controller in.

- If it can be from two seats, or from any program outside of them, nothing is written, and the board looks again after
  2, 4, 8 seconds and so on.
- What Polyseat has written there stays as it is, and where Polyseat watches by itself the board has nothing to do.
- A look at every open file of a server with 1800 processes takes a tenth of a second. It is only taken for a controller
  that was left over.
- `board.log` says so: `seat1: Polyseat has been told whose this is: event259 (Wireless Controller)`.

## How a game runs

Every game in a seat has MangoHud in it anyway, because Polyseat limits its frame rate with it. MangoHud can also write
down how long each picture took. While somebody watches a seat, the board has it do so and reads along. Nothing of that
is to be seen in the game.

- The switch is MangoHud's own settings file in the seat, `~/.config/MangoHud/MangoHud.conf`, which Polyseat writes
  whenever a device connects. It says `no_display=1` there. The board puts six lines in its place: everything
  transparent, and one log per program in the seat's `/dev/shm`, which is memory. The limit of the frame rate stays as
  it is, unless the owner has chosen another one for the game (see below). If it is not the file that Polyseat writes,
  somebody has settings of their own: the board leaves them alone and says so.
- **It is only written while a device has the picture.** Ten seconds after the last one has gone the programs are told to
  stop, also when the game goes on, and so they are when the board ends.
- It costs the game 1 to 3 µs of processor time for each picture, so 0.02 to 0.04 % at 120 a second. What has been read
  is given back at once, and the log goes when its program ends.
- **Off** is under *System*, *FPS messen*. The programs stop writing within seconds.
- **A game whose start script sets `MANGOHUD_CONFIG`** never reads that file. It has no numbers, no reports and no limit,
  and the board says so after a minute and a half. With `read_cfg` as one of the words in that variable MangoHud reads
  both, but what the variable says wins. So `no_display` must not be in it, or nothing is ever measured. It is in the
  file, for as long as nobody measures:

      export MANGOHUD_CONFIG="read_cfg,fps_limit=0,vulkan_present_mode=mailbox"

  `fps_limit` in it is the game's own limit, here none at all. Those of the board have no effect then, and it offers none.

What the numbers mean:

| | |
|---|---|
| FPS, Schnitt | pictures by time, not the average of many frame rates. Those that frame generation puts in between count like all others |
| 1 % Low, 0,1 % Low | the frame rate that 99 of 100 and 999 of 1000 pictures reach, counted as MangoHud does |
| Ruckler | a picture that took two and a half times as long as those before it, and at least 10 ms longer. Several within a quarter of a second are one |
| Längstes Bild | its time in milliseconds. What takes more than two seconds is a pause and counts nowhere |

A window that nobody can see gets one picture a second and does not count either. If several programs draw, a launcher
and its game for instance, the report is about the one that has drawn the longest.

**A report** is kept for whatever was played for a minute or longer, the newest 60 of them. After five minutes there is
a notification as well, if the board is not open just then. With the picture away or nothing drawn for five minutes, a
play is over even if the game goes on. *60 Sekunden messen* leaves five seconds to take the controller and then makes a
report on that minute alone, which is what makes several versions of a game comparable: the same place, the same time,
the same device. *Vergleichen* puts two to six of them side by side. It names a winner only where the slow moments
differ by more than 5 %, and it says when the reports are not about the same size of picture or the same limit. If another
device took over in the middle, a report has the size and the limit of most of the time.

Temperature, power, load and memory of the card are in a report only if the session runs on the NVIDIA card.

**Who else was busy.** On a server with many containers a game that stutters is not always to blame itself. While
somebody plays, the board sees how much processor time everybody else has used since its last look: each container, the
other seats, the virtual machine, the workloads daemon, and the rest of the server together. Then a report can say *24
von 31 Rucklern kamen, während »name« rechnete*. With sixty containers one of them is always busy at the wrong moment,
so a name is only given if

- it was busy when the game stuttered on at least three occasions. Hitches within ten seconds are one occasion,
- a third of all hitches came then,
- and it is less than 1 % probable that chance alone would bring anybody together with the hitches like that, given how
  much of the time each of them was busy.

Busy begins with two cores. Some are never idle, though, and what such a one does all the time says nothing about a single
moment. So there are steps of 2, 3, 5, 8, 12 and 18 cores, and each is looked at by itself: a server that always needs one
or two cores stands out as soon as it wants seven whenever the game stutters.

The game itself is looked at in the same way (busy is half as much again as usual, and two cores more), and so are the
card's memory (95 % full) and all cores together (90 % in use). If they are in use for half of the time or more, no moment
can stand out, and a report says just that: *Der Prozessor war die meiste Zeit voll*, and who had most of it. If nothing
stands out, a report with three such occasions says that, too. It says nothing at all if somebody was there suspiciously
often, but it can still be chance. That is what usually comes of a single minute. All of this is what came together, and
not what caused what. It is about processor time only: a disk that is busy goes unnoticed.

**Where it stuttered.** When the board finds a hitch, it takes a picture of the seat's screen, 640 pixels wide. The report
shows it with the time, the length of the hitch and whoever else worked most at that moment. It is taken up to three
seconds late, so it says where in the game that was, and not what was to be seen just then.

- Two of them are at least 15 seconds apart. Whenever there are twelve, the worse one of two that follow each other stays,
  and from then on they are twice as far apart. So there are never more than eleven, spread over the whole play.
- The newest 20 plays that have any keep theirs. They are on the pool with the seats and not with the reports: those are
  on the flash drive, and Unraid Connect can keep a copy of that with Unraid's makers.
- **Off** is under *System*, *Ruckler fotografieren*.

**A limit of its own.** A game that jumps between 60 and 110 looks worse than one that stays at 60. If one runs unevenly
(its 1 % Low is less than three quarters of its average) and rarely gets as far as it may, the board names the highest
limit that 97 of 100 pictures come up to already, or almost. It needs 45 seconds of the game on that device for it.

- Only whole parts of the device's rate are on offer, half of it, a third and so on down to 30: 60, 40 and 30 for 120 Hz,
  72, 48 and 36 for 144 Hz, 30 for 60 Hz. With anything in between, one picture is to be seen for longer than the next,
  and the game is uneven for that reason alone.
- The board only suggests it. A tap on a number sets the limit for this game, on every device from then on. Where it is no
  whole part of the rate, the next lower one that is one counts, and where the device gets no more than that anyway, none.
- It takes effect at once, in the game that runs. In MangoHud's settings it is `fps_limit=60 #120`: Polyseat's own stands
  behind the `#`, which MangoHud takes for a comment, and it is back as soon as something else is played.
- A game that was started with an `fps_limit` in `MANGOHUD_CONFIG` keeps to that one alone. The board finds the program
  that writes the log, looks into its environment for this one word, and says so instead of offering limits.

## While somebody plays

For Linux a game is worth no more than a backup. That does not matter while there are cores to spare. When all of them
have work, each control group gets its part: the session is one group, all of Docker is another one, and what the server
does by itself stands beside them, each process with the weight of a whole group. The board changes two things and takes
both back afterwards. Polyseat and Docker are not asked, and nothing of their settings changes.

**Games come first.** From the moment a device has the picture of a seat until nobody watches any more, the session gets a
`cpu.weight` of 2000 instead of 100. It does not wait for a game, because it does not know all of them: what Steam or an
entry in Moonlight starts is a game, but what somebody starts by hand, out of the desktop, is just another program. That
takes nothing from anybody until all cores have work. Then the session gets what it needs first, and the others share the
rest. The figure was tried out on an i7-14700K, on two cores, each with a thread that needs 12 of every 16.7 ms like that of
a game, and with three programs that take all they can get:

| `cpu.weight` of the session | Pictures a second |
|---|---|
| 100, the usual one | 12 to 50, depending on where the others run |
| 1000 | 47 to 60 |
| 2000 | 60 |
| 5000 | 60, but a small service beside a game that takes everything is late one time in five |

A weight that is neither 100 nor 2000 is somebody else's and stays. **Off** is under *System*, *Vorfahrt für Spiele*.

**Whoever is on the owner's list makes do with less:** a container with one core at the most, the workloads daemon and
everything in it with four. That is for those that disturb a game in other ways, too: the memory, the cache and the power
of the processor are shared by all of its cores. *Bremsen* stands beside the name of whoever works most while a game runs,
*Beim Spielen bremsen* in a report that names somebody, and *Freigeben* under *System*, *Beim Spielen*. Up to 16 can be on
the list. The server itself, the virtual machine and other seats cannot. Nobody is slowed down for a desktop: this begins
with a game that Steam or an entry in Moonlight has started, or with one whose pictures MangoHud measures.

- It is `cpu.max` of the container's control group. Whoever has less than that already keeps it.
- What it was before is written down first and put back afterwards, unless somebody has changed it meanwhile. If the
  service was killed, the next one does that.
- A container that starts again has its own settings back, and is slowed down again at the next look, a few seconds later.

## Where it gets things

| What | From |
|---|---|
| CPU per thread, clock, temperature, power | `/proc/stat`, cpufreq, hwmon `coretemp`, RAPL |
| GPU | `nvidia-smi`: every 2 s while somebody looks, otherwise once a minute for the curves, never while the card changes hands |
| Memory | `/proc/meminfo`, ZFS's own figure, and the cgroups of seats, workloads, Docker and VMs |
| Play session | the files in `/var/run/polyseat-unraid/` that `polyseatctl play-status` reads |
| Start, stop, recover, extend | `polyseatctl` with a fixed argument list |
| Seats, pairing | polyseatd's own HTTPS API on the LAN address, certificate pinned |
| The entry that is open | Polyseat's note in the seat: for whom, which size. When nobody watches, Sunshine's own `/serverinfo` on port 47989, which needs no login, but only to send something to a screen |
| Games, artwork, paired devices | the seat's Sunshine files, read inside the seat's root and nowhere else, and the owner's own covers |
| Keyboards, mice and controllers at the server | the owner's `assign.json` for which seat has which one ([plugin-owner-mode.md](plugin-owner-mode.md)), `/sys/bus/usb/devices` for what is plugged in, its name and its kind. Not from polyseatd: it lists every input the kernel makes of a device, which was eight for one controller, and those that Sunshine and Polyseat make by software |
| Which inputs a seat has, and what is new among them | the device files in its `/dev/input` and `/dev`, and what the kernel has behind each of them (`/sys/dev/char`), only while it runs. For new ones also its `/run/udev/data` |
| Who has made a controller | `/sys/devices/virtual/misc/uhid`, while a seat runs, and the open files of all processes, but only if one is in no seat, see above |
| Who has the picture | the packets that every Moonlight sends to the seat's video port, only while a stream runs |
| How long each picture of a game takes | MangoHud's log in the seat, see above: once a second while somebody looks, every 3 s while somebody plays |
| Whether a game has a limit of its own | `MANGOHUD_CONFIG` in `/proc/PID/environ` of the program that writes the log, once for each log |
| Who else is busy | `cpu.stat` of the control groups, only while a game is measured |
| Who comes first, and who is slowed down | written, not read: `cpu.weight` and `cpu.max` of the control groups, only while somebody watches a seat, see above |
| What was played last, and where | the seats, once a game has been seen for a minute |
| Windows, pointer, keyboard, live picture | the seat's compositor, through `/proc/<pid of sway>/root/run/user/<uid>/` |

polyseatd runs only during a play session. The board does not, so it shows the machine at any time and can start one. It
signs its own short-lived polyseatd session with the key in `<state_dir>/credentials.json`. That is the same trust as
before: root on this host can already read that key.

With nobody looking, it reads the state of the session every 5 s, CPU, seats and pairing every 10 s, and the rest once a
minute. While a seat runs, it also looks for new inputs there once a second. For 28 devices that takes 33 µs.

## polyseatctl

`play-extend`, `board-on`, `board-off`, `board-start`, `board-stop`, `board-status`, `board-invite`, `board-disconnect`
and `logs board` are described in [plugin-owner-mode.md](plugin-owner-mode.md). None of them waits for the controller
lock: a play session holds it for its whole life.

The program itself:

| Verb | Does |
|---|---|
| `supervise --socket PATH --state DIR [--port PORT] [--log FILE] [--root DIR]` | runs `serve` with the same arguments and starts it again when it ends; SIGTERM ends both within two seconds. `--root` is for tests: every path is then looked up below that directory |
| `status --socket PATH` | `{"url", "address", "trusted", "why", "devices"}` of the service that runs. `url` is null while the door is closed, and `why` says what keeps it closed or what is not as it should be |
| `invite --socket PATH` | a new code: `{"url", "code", "short", "until", "qr"}`. The QR code is one SVG path in a square of `size` modules |
| `disconnect --socket PATH --id ID` | takes a device its key |
| `probe [--state DIR] [--root DIR]` | reads everything once and prints it, changes nothing |
| `version` | |

The door is looked after every five seconds: a renewed certificate is used from then on, another LAN address or a port
that has become free is opened. While Unraid writes its files anew, what works stays.

## Files

| Path | What |
|---|---|
| `/boot/config/plugins/polyseat-unraid/board/enabled` | JSON `{"schema":1,"port":8443}`; its existence means "on" |
| `/boot/config/plugins/polyseat-unraid/board/board.json` | who may use the board (hashes of their keys), devices, notification settings and subscriptions, the push key, the Home Assistant token, the limits of games, who is to be slowed down, `vm_script` (0600). One that cannot be read is kept as `board.json.bad` |
| `/boot/config/plugins/polyseat-unraid/board/adb/<address>.pem` | the board's own ADB keys, one for each device it opens that way (0600) |
| `/boot/config/plugins/polyseat-unraid/board/covers/` | the owner's own covers, see above |
| `/boot/config/plugins/polyseat-unraid/board/plays/<id>.json` | the reports, 2 to 4 KB each (0600) |
| `/mnt/cache/polyseat/board/hitches/<id>.json` | the pictures that belong to one of them (0600) |
| `/boot/config/plugins/polyseat-unraid/assign.json` | read only: which seat has which keyboard, mouse or controller |
| `/var/run/polyseat-unraid/board.sock`, `board.pid`, `board.lock` | the running service |
| `/var/run/polyseat-unraid/board-sleep` | when the sleep timer ends the session |
| `/var/run/polyseat-unraid/board-calm.json` | who is slowed down just now, and what their limit was before |
| `/run/polyseat/uhid-owners.json` | Polyseat's note of who made which controller, there while it runs. The board adds those that Polyseat cannot tell |
| `/var/log/polyseat-unraid/board.log` | at most 256 KB, one older copy |
| `/var/local/emhttp/nginx.ini`, `/boot/config/ssl/certs/` | read only: Unraid's LAN address and name, its certificate and the key to it |

## The interface

For the app, and for anything else in the home network that has a key, Home Assistant for instance. One request per
connection, HTTP/1.1 over TLS, `Authorization: Bearer KEY`.

| Request | Answer |
|---|---|
| `POST /api/join`, body `{"code", "name"}`, without a key | `{"id", "key"}`. The key is said this once |
| `GET /api/state` | everything, one JSON object |
| `GET /api/events` | server-sent events: `hello` with `now`, `version` and `me` (the id of the key that asks), then the sections that changed, and `beat` after 4 s without news |
| `POST /api/do`, body `{"do": …}` | 200, or 409 with `error` (why not), or with a question: `ask` is its text and `ways` the answers, each with a label `t` and with what to add to the same request in `with` |
| `GET /api/shot?seat=&w=` | a JPEG of the seat's screen |
| `GET /api/art?seat=&id=&v=` | the cover of an entry. It needs no key but the entry's `art` from the state as `v`, because a page loads its pictures without a header |
| `GET /api/play?id=` | one report with its line: `s` seconds from point to point, `avg` the frame rate, `low` that of the slowest picture. Also `shots`, the pictures of it (`at` so many seconds, `ms` the hitch took, `by` whoever worked most, `jpeg` in base64), `steps`, the limits that suit the device, and `can`: whoever `why` names can be slowed down |
| WebSocket `/api/remote?seat=`, protocols `board` and the key | touchpad and keyboard |

Without a good key the answer is 401. After ten wrong codes in a row, or when a device is taken off the list, no open
code is good any more.

A key for a program: *Connect a device* shows a code, and

```
curl https://<address>:8443/api/join -d '{"code":"K7QF-3MXN","name":"Home Assistant"}'
```

`version` is a hash of the app's files: an open page loads itself again when the server brings another one.

Sections of the state: `host`, `cpu`, `gpu`, `mem`, `top`, `pools`, `hist`, `play`, `seats`, `games`, `pair`, `devices`,
`job`, `alerts`, `set`, `fps`, `calm`, `plays`, `last`. `tests/stage.mjs` has an example of each.

`fps` has the numbers of each seat, or `why` there are none: `off`, `idle` (nobody watches), `own` (somebody else's
MangoHud) or `wait` (nothing is drawn). `t` are the pictures since the last look in tenths of a millisecond, only while
a page is open, and `x` the places of the hitches among them. `k` is another number with every look that found some.
`by` is whoever else has used two cores or more for some seconds now, how many, and whether that one can be slowed down.
`rate` is what the device gets, `cap` the limit just now, `steps` the ones that suit the device, and `fit` the one that
would suit the game, if it needs one. With a `cap` of 0 the game has a limit of its own and there are no `steps`, here as
in a report.

`calm` is what is so at this moment: whether games come `first`, and who is `held` back. What the owner wants is in `set`,
as `first`, `quiet` and `limits`.

A report in `plays` has in `why` what stood out when the game stuttered: `k` is `who` (its name in `n`), `own` (the game
itself), `vram`, `cpu` (all cores had work, and `n` had most of it), or empty if nothing did. `hits` of the hitches came in
the `s` seconds that it was so.

Texts are German and for the owner's eyes. What the controller says in English is matched by pieces of its sentences
(`crates/board/src/words.rs`), and what polyseatd does with a seat by its label; what is not known there is passed on as it
is. Tests in `unraid/tests/test_board.py` fail when one of them no longer has these words. `play.last.reason` stays the
controller's own word for programs, `play.last.t` is the sentence.

| `do` | With |
|---|---|
| `play_start`, `play_stop`, `play_recover` | |
| `play_extend`, `sleep` | `minutes`. The answer of the first has the new end in `until`, and `last` when the 24 h are used up. `sleep` with 0 ends the timer |
| `mode` | `to`: `polyseat`, `vm` or `frei` |
| `go` | `device`, `seat`, `app`?: the picture goes there, whatever has to be started for it. `force`: what runs may end. `other`: what becomes of the picture where it is now, `leave` or `stay`; with `force` alone it leaves |
| `resume` | `device`?: the game in `last` once more, where it was or there. `force` and `other` as with `go` |
| `leave` | `seat`, `device`?: the picture ends there, the game goes on |
| `cancel`, `dismiss` | the job that runs, or the one that failed |
| `seat_start`, `seat_stop`, `seat_restart`, `seat_update`, `steam_refresh`, `kill_game` | `seat` |
| `fit` | `seat`, `device`?: the picture takes the size of that device |
| `focus`, `close_window` | `seat`, `id` of the window |
| `launch` | `seat`, `app` |
| `measure` | `seat`, `seconds` (10 to 600): a report on these alone, five seconds from now. 0 calls it off |
| `play_forget` | `id` of a report |
| `limit` | `game` by its name, `fps` (30 to 500): so many pictures a second at the most. 0 lifts it |
| `quiet` | `who`, a name as in `by`, and `on`: slowed down while somebody plays, or no longer |
| `pair` | `seat`, `pin`, `name`; `pair_discard` and `unpair` with `seat`, `id` |
| `device_save` | `id`?, `name`, `kind`, `clients`, `by` (`hand`, `adb`, `helper`, `home`), `addr` or `service`; `device_remove` and `device_test` with `id` |
| `subscribe`, `unsubscribe`, `push_test` | notifications of the device that asks: `endpoint`, `p256dh`, `auth` of its browser with the first |
| `invite` | what `polyseat-board invite` prints |
| `key_save`, `key_remove` | `id` of a connected device, and its new `name` with the first |
| `helper_line` | `id` of a device that is saved with `by: helper`: the `line` to type there, and `until` when |
| `helper_page` | the same for an Android device: what `invite` answers, but for the page `/tablet` and good for a helper only |
| `settings`, `home_services` | `fps` (measure or not), `shots` (pictures of hitches), `first` (games come first), `notify`, `home_url`, `home_token` (never read back, so another address needs it again) |

What takes a while is a job: the answer has its number in `job`, the section `job` says how far it is and how it ended,
and the next one can begin only after it. `cancel` ends the waiting and nothing else: what was asked of the controller
or a device by then goes on. If that is the start of Polyseat, the job ends with `stays` and says so in `error`, and
`play_stop` takes the session down again, even before it is up. `seat_update` is a job too. It is refused while somebody
plays on that seat, because a seat gets a new session at the end of an update, and it is over only when polyseatd's own
entry of the seat says so: polyseatd takes the order at once and may refuse it afterwards.

The remote's messages are arrays: `["m",dx,dy]`, `["b","l|r|m",down]`, `["s",dx,dy]`, `["k",key,down]`, `["t",text]`,
`["p"]`. It answers `{"ok":true}`, `{"cannot":"€"}` for what the seat's keyboard has no key for, and `{"keys":false}` once
if the seat takes no keyboard. Everything held is let go when the phone falls silent.

A helper has a key of another kind, which is good for these three and nothing else:

| Request | |
|---|---|
| `GET /api/helper/next?v=1&wait=` | waits up to `wait` seconds (25 without it, 900 at most) for something to do. 204 is nothing, otherwise `{"id", "cmd": "open", "host", "app", "uuid", "app_id"}` with the seat's address, read fresh, and the entry's name, and both once more as the numbers Moonlight knows them by; or `{"id", "cmd": "leave"}`, and from `v=2` on also `"cmd": "front"`: bring the stream to the front. Only the newest question of a helper is told: one from before that is still open ends with 204 |
| `POST /api/helper/done` | `{"id", "ok": true}`, with `"locked": true` if nobody sees it before the screen is unlocked, or `{"id", "ok": false, "error"}` |
| `POST /api/helper/hello` | `{"model", "system", "moonlight", "missing"}`: what it is on, which Moonlights are there, and what is missing there: `moonlight`, `overlay` and `battery`, which the sheet of the device shows for somebody to do, and `notify`, which it can do without. The one for Windows does not say this |

Every answer has the board's time in it (`Date`). A tablet that sleeps may get an order long after it was sent, and the
helper there does not carry it out if it is older than fifteen seconds: nobody waits for it any more.

`GET /helper/windows.ps1?code=` is the Windows helper with the board's address and its key in it, once per code; with the
key itself a helper gets it again. The one for Android is the same file for everybody, `GET /helper/android.apk`, and gets
its key with `POST /api/helper/join`, body `{"code"}`: `{"key", "name"}`, with the name its device has on the board. The
page `/tablet` leads through it. It needs no key and knows nothing: the code comes with its address, behind the `#`, which
no browser sends.

## Parts

```
unraid/board/
  crates/httpc    HTTP/1.1 client over TCP, TLS (rustls) and Unix sockets
  crates/push     Web Push: VAPID, aes128gcm, for the push services of the browsers only
  crates/seatio   one running seat from the host: sway IPC, Wayland input and screenshots, its devices, the game's
                  processes and how long its pictures take
  crates/adb      ADB client over TCP: opens and leaves Moonlight on Android TV
  crates/board    the service: HTTP server, access, values, jobs
  helper/         what runs elsewhere: the helpers for Windows (PowerShell) and Android (Java), and in the seat what gives
                  Steam's own additions their entries (Python)
  web/            the app: plain HTML, CSS and JS, no build step
  tests/          see below
```

Rules for all of them: Rust 2024 edition, the toolchain in `rust-toolchain.toml`, no async runtime, threads with small
stacks, few crates, no `unwrap` on anything that comes from outside. A panic ends the whole service, and the supervisor
starts a clean one (`util::end_on_fault`); only the library that reads the pictures of a seat is kept apart
(`util::contain`). Comments say why, not what.

Whoever holds a lock is quick about it, and takes a second one only in the order that everybody else takes them in: the
settings come after all others, and after them only the hub that has the state for the pages. In a debug build, which is
what the tests run, two locks in both orders are a panic that names the two places, even if nobody had to wait
(`locks.rs`).

What to know about the libraries:

- **httpc**: `Trust::Pinned` is exactly one certificate. `Trust::System` reads `/etc/ssl/certs/ca-certificates.crt` for
  this one connection. No redirects, no compression, no cookies, no proxies.
- **seatio** finds a seat by its cgroup and checks its start time, reads its files with `openat2` inside its root, and
  gets keys and pointer in through the compositor's own protocols. No device is added to a seat. `end_game` sends TERM,
  waits 6 s and then KILL, to the game only, never to Steam or gamescope. `exec` hands its text to a shell, so callers
  quote what is not theirs. `announce` has programs look at a device once more: a thread of its own goes into the seat's
  mount namespace, gives the file below the device a new time and ends. It starts no program there, because that would
  have the rights of the host's root. `holders` says how often each seat has a device open, and how often anybody else
  on the host.
- **adb** makes a key with openssl where there is none in the file it is given. Give each device its own: what one asks to
  have signed can be good at another. `Error::Unconfirmed` means that the device is asking its user, `Error::Stranger`
  that nothing came of a stream and no Moonlight there seems to know the host. `cargo run -p adb --example adb` is the
  same by hand: `describe ADDR` lists the Moonlights of a device and the hosts each of them knows.

## Building and testing

`sh unraid/scripts/build-board.sh OUT` builds what the plugin package takes ([plugin-owner-mode.md](plugin-owner-mode.md)).
From `unraid/board/`:

| Command | Checks |
|---|---|
| `cargo test --locked` | the parts on their own |
| `bash tests/service.sh` | the whole service on a host that is a directory (`tests/host.mjs`): controller, polyseatd, Sunshine, Docker and Home Assistant are small stand-ins, the seat is `tests/fakeseat`. It is reached as by a phone, through a LAN address of its own network namespace, with TLS, names and an authority that only this run knows |
| `node tests/app.mjs` | the app in a headless Chrome on made-up values (`tests/stage.mjs`) |
| `bash tests/controller.sh` | the real controller with the real program: each test is root in a namespace with the address, the certificate and the files of an Unraid server |
| `bash tests/seatio/run.sh` | `seatio` against a real sway, in Docker |
| `bash tests/real.sh` | the program as the package gets it with a real sway, in Docker, and what it costs there. It has control groups of its own, so the kernel itself shows who comes first and who is slowed down |
| `bash helper/test.sh` | the Windows helper in PowerShell's container |
| `bash helper/android/test.sh` | the Android helper as far as it needs no Android, with a JDK. `device-test.sh` beside it runs the whole app in an emulator |
| `python3 helper/shortcuts-test.py` | the entries for what was added to Steam, in a home that is a directory |

CI runs `cargo test`, `service.sh`, `controller.sh` and the three tests in `helper/` that need no emulator (`phone-board`
in `unraid-preflight-lint.yml`), and builds the app for Android. All but `cargo test` and `real.sh` take a part of a test's
name. `service.sh` tests the page itself too if `CHROME` and `PLAYWRIGHT` say where they are, and what the app for Android
says and understands if there is a JDK.

## What only the real thing can show

Seen on a real server on 24 December 2026:

- The package, `board-on`, the address with Unraid's own certificate, all the figures, the games, covers and paired
  devices of two seats, and the devices plugged into the server.
- On an Android phone in the home network: the board as an installed app, a session started from it with a game that
  Moonlight on a laptop was opened for by hand, the windows and the picture of the seat with real Steam and gamescope on
  the NVIDIA card, a session ended, a test message and a real warning.
- A Shield took the board's key over ADB, named its Android and both its Moonlights, and told which of them knows the
  seats. The board read there what Moonlight had to say about a seat it did not know. Sunshine said which entry it had
  open after somebody had left it.
- A stream opened by hand on a tablet after the board had asked for it, and more time for a running session.
- The helper on a Windows laptop had the picture there fourteen seconds after a tap on the phone.
- An evening with a big game on the NVIDIA card. The board started Polyseat and opened Moonlight on the Shield by itself.
  From there the running game went to a tablet, back to the Shield, to the laptop and to the tablet again, in 7 to 11
  seconds each. The report on the first fourteen minutes had its figures, those of the card, and all three devices.
- Two starts called off within three seconds. Polyseat came up all the same, as the board had said, and was sent off with
  *Wieder ausschalten*. That took a minute and fifty seconds, and other programs had lost the card for it, because a start
  cannot be stopped halfway. Five seconds in which nothing was touched did not help: the next day one went to the wrong
  device all the same. So a start has to be held now.
- A game that the board was to start on a tablet, where the desktop was opened by hand. The board said that all was done,
  and the game never came. An order to start it into the open picture had it there twenty seconds later, and that is what
  the board does by itself now.

And in a session on the processor's graphics, with Sunshine's build 1.3 in the seat, two small clients that speak
Moonlight's language, and a test program that draws a cube:

- Both were paired with the PIN typed on the board, which told them apart by their addresses. Each had the picture alone,
  and both had it at once at 60 a second. The board ended one of them, the other went on at its own 30, and the first
  could come back at once.
- The numbers while the cube turned, a measured minute, and a report half a minute after the end. All of the hitches made
  on purpose were counted, twice six of six, and the report on the whole play said rightly that the rest of the server had
  been busy then. On a server where somebody always has twelve cores, that took a second attempt.
- The board needed 0.8 % of a core for all of it, 1.5 % with a page open, and 4 MB.

In four more sessions of that kind the same night:

- While the cube turned, the session had the weight 2000 beside Docker's 100. A limit of 30 pictures a second gave 30.0,
  and without it the cube was back at 60. The report on a minute with five hitches had pictures of three of them.
- The controller of one of the clients came and went 367 times, as one for an Xbox or for a PlayStation, and eight times
  two came at once. All of them got into the seat, one in five only because the board said whose it was. Steam had its
  own of it after 3 seconds, 6 at the most, and a game with SDL and Proton half a second after that. Before the board
  did anything for them, Steam had one of three and Proton none.
- Of the first 219 Steam missed one, because the board had spoken 30 ms too early. It waits since then, and Steam missed
  none of the 148 that followed.
- What looks after controllers in Proton 11 crashed when one went, and there was none in that Proton from then on. But
  it only did so without `SDL_GAMECONTROLLER_IGNORE_DEVICES`, the list of controllers that Steam keeps for itself and
  gives to every game it starts. So this is for Windows games that somebody starts without Steam.

Two devices at once on an NVIDIA card have only been seen in a copy of a seat, with stand-ins for CUDA and NVENC. They
show the crash of the older build and that 1.3 does not have it.

What the first day showed and no stand-in had, all of it put right since: polyseatd takes an order for an update and may
refuse it afterwards; whoever leaves a game without ending it leaves its entry open in Sunshine; polyseatd takes a look
at Sunshine's port for a viewer; it lists every input of a keyboard; a job that is called off does not take the session
back; a television can have two Moonlights, of which only one is paired; most games never hear of a controller that
comes back to a seat; Polyseat refuses one in five of those that come with a stream; a finger that is lifted after it has
held a button is a tap on whatever lies under it by then; and a browser that is busy takes a tap for a hold if the page
trusts its own clock. The stand-ins behave like that now.

Nothing below was tried on a real server yet. Each has a stand-in in the tests.

- Moonlight opened by the helper on an Android tablet and by the Home Assistant app, and brought to the front on a
  Windows PC.
- Going on with the last game.
- The owner's own controller coming back while a game runs.
- A container of the owner's slowed down for a game. And games that come first, a limit and pictures of hitches with
  anything but a cube.
- An entry that somebody left open, sent on to another device or closed for another game.
- The end of a seat that nobody watches, with its warning.
- An update of a real seat that goes through, and the virtual machine's script.
- The camera of a phone for the code, and a browser other than Chrome.
