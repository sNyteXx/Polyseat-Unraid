//! Everything this crate can do, by hand. Run it as root on the host of the seats.
//!
//! seat [--root DIR] [--cgroup DIR] SEAT COMMAND [ARGUMENTS]

use std::error::Error;
use std::thread::sleep;
use std::time::{Duration, Instant};

use seatio::{Button, Camera, Paths, Recorder, Remote, Seat, key_code};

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
  shot FILE [WIDTH]      a picture of the screen as a JPEG file
  frames SECONDS         has every program write down how long its pictures take, for so long
  limit FPS              so many pictures a second at the most, until a device connects; 0 lifts it";

const NOT_OURS: &str = "MangoHud has no settings yet, or not those of Polyseat";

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
        "frames" => frames(&seat, next()?.parse()?)?,
        "limit" => {
            let fps: u32 = next()?.parse()?;
            let on = seat.timing()?.ok_or(NOT_OURS)?.on;
            seat.set_timing(on, (fps > 0).then_some(fps))?;
            sleep(Duration::from_millis(500));
            println!("{:?}", seat.timing()?);
        }
        _ => return Err(USAGE.into()),
    }
    Ok(())
}

fn frames(seat: &Seat, seconds: u32) -> Result<(), Box<dyn Error>> {
    let before = seat.timing()?.ok_or(NOT_OURS)?;
    println!("{before:?}");
    let limit = (before.limit != before.rate).then_some(before.limit);
    if !before.on {
        seat.set_timing(true, limit)?;
    }
    let mut recorder = Recorder::default();
    for _ in 0..seconds {
        sleep(Duration::from_secs(1));
        let look = Instant::now();
        let drawn = recorder.look(seat)?;
        let took = look.elapsed();
        for d in drawn {
            let ms: f32 = d.times.iter().sum();
            println!(
                "{} {}: {} pictures, {:.1} a second, the longest {:.1} ms; read in {took:.1?}",
                d.program,
                d.run,
                d.times.len(),
                d.times.len() as f32 / ms * 1000.0,
                d.times.iter().copied().fold(0.0, f32::max)
            );
        }
    }
    if !before.on {
        seat.set_timing(false, limit)?;
        // Until its programs have closed their files, and those are gone.
        for _ in 0..4 {
            sleep(Duration::from_secs(1));
            recorder.look(seat)?;
        }
    }
    println!("{:?}", seat.timing()?);
    Ok(())
}
