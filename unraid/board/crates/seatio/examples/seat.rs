//! Everything this crate can do, by hand. Run it as root on the host of the seats.
//!
//! seat [--root DIR] [--cgroup DIR] SEAT COMMAND [ARGUMENTS]

use std::error::Error;
use std::thread::sleep;
use std::time::{Duration, Instant};

use seatio::{Button, Camera, Paths, Remote, Seat, key_code};

const USAGE: &str = "\
usage: seat [--root DIR] [--cgroup DIR] SEAT COMMAND [ARGUMENTS]

  find                   the sway of the seat
  windows                all windows
  focus ID | close ID    one of them
  output                 the screen
  streams                who streams from it: addresses, first one first
  game | end-game        the game that runs; ending it cannot be undone
  exec COMMAND           runs a shell command in the session
  type TEXT              types into whatever has the focus
  key NAME               presses and releases a key
  move DX DY | click     the pointer
  scroll NOTCHES         down is positive
  shot FILE [WIDTH]      a picture of the screen as a JPEG file";

fn main() {
    if let Err(e) = run() {
        eprintln!("seat: {e}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1).peekable();
    let mut paths = Paths::default();
    while let Some(option) = args.next_if(|a| a.starts_with("--")) {
        let value = args.next().ok_or(USAGE)?;
        match option.as_str() {
            "--root" => paths.root = value.into(),
            "--cgroup" => paths.cgroup = value.into(),
            _ => return Err(USAGE.into()),
        }
    }
    let (name, command) = (args.next().ok_or(USAGE)?, args.next().ok_or(USAGE)?);
    let mut next = || args.next().ok_or(USAGE);
    let seat = Seat::find(&paths, &name)?.ok_or_else(|| format!("seat {name} does not run"))?;
    let start = Instant::now();
    match command.as_str() {
        "find" => println!(
            "{}: sway is process {}, the player is user {}",
            seat.name, seat.pid, seat.uid
        ),
        "windows" => {
            for w in seat.windows()? {
                let state = [(w.focused, "focused"), (w.visible, "visible")];
                let state: Vec<_> = state.iter().filter(|s| s.0).map(|s| s.1).collect();
                println!(
                    "{:<6} {:<3} {:<20} {} {}",
                    w.id,
                    w.workspace,
                    w.app,
                    w.title,
                    state.join(" ")
                );
            }
        }
        "focus" => seat.focus(next()?.parse()?)?,
        "close" => seat.close(next()?.parse()?)?,
        "exec" => seat.exec(&next()?)?,
        "output" => println!("{:?}", seat.output()?),
        "streams" => println!("{:?}", seat.streams()?),
        "game" => println!("{:#?}", seat.game()?),
        "end-game" => println!("{:?}", seat.end_game()?),
        "type" => {
            let text = next()?;
            let missing = Remote::connect(&seat)?.text(&text)?;
            if !missing.is_empty() {
                println!("no key for {missing:?}");
            }
        }
        "key" => {
            let name = next()?;
            let code = key_code(&name).ok_or_else(|| format!("there is no key {name}"))?;
            let mut remote = Remote::connect(&seat)?;
            remote.key(code, true)?;
            sleep(Duration::from_millis(40));
            remote.key(code, false)?;
        }
        "move" => Remote::connect(&seat)?.motion(next()?.parse()?, next()?.parse()?)?,
        "scroll" => Remote::connect(&seat)?.scroll(0.0, next()?.parse::<f64>()? * 15.0)?,
        "click" => {
            let mut remote = Remote::connect(&seat)?;
            remote.button(Button::Left, true)?;
            sleep(Duration::from_millis(40));
            remote.button(Button::Left, false)?;
        }
        "shot" => {
            let file = next()?;
            let width = args.next().map_or(Ok(960), |w| w.parse())?;
            let mut camera = Camera::connect(&seat)?;
            let first = camera.shot(width, 70)?;
            let took = start.elapsed();
            std::fs::write(&file, &first.jpeg)?;
            let again = Instant::now();
            camera.shot(width, 70)?;
            println!(
                "{file}: {} by {}, {} bytes, {took:.1?}; the next one took {:.1?}",
                first.width,
                first.height,
                first.jpeg.len(),
                again.elapsed()
            );
        }
        _ => return Err(USAGE.into()),
    }
    Ok(())
}
