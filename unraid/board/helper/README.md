# The Windows helper

`windows.ps1` opens Moonlight on a Windows PC when the board says so, brings it to the front, and ends the stream again
without touching the game. It runs out of sight for one user, without admin rights, and asks the board for orders.
Nothing on the PC listens.

- **Install:** pair Moonlight there with the seat once, by hand. On the board, choose the helper for this device and let
  it show the line. Paste that into PowerShell: `irm 'https://BOARD/helper/windows.ps1?code=CODE' | iex`. The code is good
  once and turns into a key that can fetch orders for this PC and nothing else. Another line later brings a newer version,
  and the key before is worth nothing any more.
- **Remove:** `powershell -ExecutionPolicy RemoteSigned -File "$env:LOCALAPPDATA\Polyseat\helper.ps1" -Remove`
- **Log:** `%LOCALAPPDATA%\Polyseat\helper.log`, with a line for every order and for every change of the connection. It
  begins anew at 100 KB and keeps the one before as `helper.log.old`.
- **What it leaves on the PC:** that folder, and the shortcut "Polyseat Helper" in `shell:startup`.
- **If it does not find Moonlight:** write the path of `Moonlight.exe` into `moonlight.txt`, next to the log.
- **What it cannot do:** wake a PC that sleeps, or show anything while Windows is locked.
- **Test it after a change:** `test.sh`, which runs `test.ps1` in Docker.

# Entries for what was added to Steam

`shortcuts.py` runs in a seat, as the player. It reads Steam's `shortcuts.vdf` and writes a desktop entry for every
program in it that has none yet, and one script that all of them start. What it is good for and when the board runs it is
in [board.md](../../docs/board.md), *What the board does in a seat by itself*.

- **It is part of the program**, like the Windows helper, and nothing of it is installed in a seat. The board hands it to
  the seat's sway, which runs it with `python3 -I -c`. So it needs nothing but Python, and it has to stay below 25,000
  bytes (`crates/board/src/shortcuts.rs`).
- **By hand**, in a seat: `python3 -I -c "$(cat shortcuts.py)"`. Again changes nothing.
- **When it does nothing:** it stops at what it cannot read before it has written anything, and says why in the journal of
  `polyseat-sway.service`.
- **Remove:** hide the program in Steam. All of them: delete `steam-shortcut-*.desktop` with the board turned off.
- **Test it after a change:** `python3 shortcuts-test.py`.
