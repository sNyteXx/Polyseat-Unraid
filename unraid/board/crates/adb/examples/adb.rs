//! The crate by hand, for trying out a device without the board.

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use adb::{Adb, Error, Key, PACKAGES, Stream};

const USAGE: &str = "\
usage: adb [options] key                     show the key, and make it if there is none
       adb [options] describe ADDR           show what the device is and which Moonlight it has
       adb [options] open ADDR UUID [APP]    show the stream of APP, or of whatever runs there
       adb [options] leave ADDR              end the stream and leave the game running

  --key FILE         the key (default: adbkey.pem in the current directory)
  --id NUMBER        the id of APP at the Sunshine host, better than its name alone
  --package NAME     which Moonlight (default: com.limelight)";

fn main() -> ExitCode {
    let mut key = PathBuf::from("adbkey.pem");
    let mut id = None;
    let mut package = PACKAGES[0].to_owned();
    let mut words = Vec::new();

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || args.next().unwrap_or_default();
        match arg.as_str() {
            "--key" => key = value().into(),
            "--package" => package = value(),
            "--id" => match value().parse() {
                Ok(number) => id = Some(number),
                Err(_) => return usage(),
            },
            option if option.starts_with("--") => return usage(),
            _ => words.push(arg),
        }
    }
    let words: Vec<&str> = words.iter().map(String::as_str).collect();

    let done = match words[..] {
        ["key"] => show_key(&key),
        ["describe", addr] => connect(&key, addr).and_then(|mut adb| {
            let device = adb::describe(&mut adb)?;
            println!("{}, Android {}", device.model, device.android);
            for moonlight in device.moonlight {
                println!("{moonlight}");
            }
            for host in device.hosts {
                println!("{} knows {}", host.package, host.uuid);
            }
            Ok(())
        }),
        ["open", addr, uuid] | ["open", addr, uuid, _] => {
            connect(&key, addr).and_then(|mut adb| {
                let stream = Stream {
                    package: &package,
                    uuid,
                    app_id: id,
                    app_name: words.get(3).copied().unwrap_or_default(),
                };
                adb::open_moonlight(&mut adb, &stream)
            })
        }
        ["leave", addr] => {
            connect(&key, addr).and_then(|mut adb| adb::leave_moonlight(&mut adb, &package))
        }
        _ => return usage(),
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

fn usage() -> ExitCode {
    eprintln!("{USAGE}");
    ExitCode::from(2)
}

fn show_key(file: &std::path::Path) -> Result<(), Error> {
    let key = Key::open(file)?;
    println!("{}\n{}", key.public(), key.fingerprint()?);
    Ok(())
}

/// Tries without a question first, so that whoever is here knows when to look at the screen.
fn connect(file: &std::path::Path, addr: &str) -> Result<Adb, Error> {
    let key = Key::open(file)?;
    match Adb::connect(addr, &key, Duration::ZERO) {
        Err(Error::Unconfirmed) => {
            eprintln!("The device asks on its screen now. This server is");
            eprintln!("{}", key.fingerprint()?);
            eprintln!("Tick \"always allow\" and say yes within a minute.");
            Adb::connect(addr, &key, Duration::from_secs(60))
        }
        result => result,
    }
}
