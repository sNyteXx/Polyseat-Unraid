//! Pictures of a game that has just stuttered, so that whoever reads the report knows where it was.
//!
//! One is taken when a look finds a hitch, so it shows the game up to three seconds later. The seat's card has to hand over
//! a whole screen for it, and therefore there are few of them.
//!
//! They are kept with the seats and not with the reports. Those are on the flash drive, and Unraid can keep a copy of that
//! with its makers.

use std::fs;
use std::io;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::daemon::DATA;
use crate::host::Paths;
use crate::util::{self, read};

/// At first there are so many seconds between two of them.
const APART: f64 = 15.0;
/// One play never has as many as that.
const MOST: usize = 12;
/// So many plays keep theirs, the newest ones.
const PLAYS: usize = 20;
/// Enough for the whole width of a phone.
pub const WIDTH: u32 = 640;

#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Debug)]
#[serde(default)]
pub struct Shot {
    /// After so many seconds of the play. That is the time for which there were pictures, as in the line of the report.
    pub at: u32,
    /// How long the picture took that came late, in milliseconds.
    pub ms: u32,
    /// Who else worked most at that moment.
    pub by: Option<String>,
    /// A JPEG file in base64.
    pub jpeg: String,
}

/// Those of one play.
#[derive(Default)]
pub struct Film {
    shots: Vec<Shot>,
    /// How often the time between two of them has doubled.
    thinned: u32,
    /// There was a hitch, and there is to be one of it: when, and how long it took.
    pub due: Option<(u32, u32)>,
}

impl Film {
    /// It has just stuttered.
    pub fn stuttered(&mut self, at: f64, ms: f32) {
        let next = self.shots.last().map_or(0.0, |s| {
            f64::from(s.at) + APART * f64::from(2_u32.pow(self.thinned))
        });
        if at >= next {
            self.due = Some((at as u32, ms.round() as u32));
        }
    }

    /// However long somebody plays, they are spread over all of it: once there are too many, the worse one of two that
    /// follow each other stays, and from then on they are twice as far apart.
    pub fn add(&mut self, shot: Shot) {
        self.due = None;
        self.shots.push(shot);
        if self.shots.len() == MOST {
            let mut all = std::mem::take(&mut self.shots).into_iter();
            while let (Some(a), Some(b)) = (all.next(), all.next()) {
                self.shots.push(if b.ms > a.ms { b } else { a });
            }
            self.thinned = (self.thinned + 1).min(20);
        }
    }
}

/// Those of the last plays, one file for each.
pub struct Album {
    dir: PathBuf,
}

impl Album {
    pub fn new(paths: &Paths) -> Album {
        Album {
            dir: paths.at(DATA).join("board/hitches"),
        }
    }

    fn file(&self, id: i64) -> PathBuf {
        self.dir.join(format!("{id}.json"))
    }

    /// Without the pool there is nothing at its place, and nothing must be put there: it would fill the server's memory and
    /// be in the way when the pool comes back.
    fn room(&self) -> io::Result<()> {
        for dir in self.dir.parent().into_iter().chain([self.dir.as_path()]) {
            match fs::create_dir(dir) {
                Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
                _ => {}
            }
        }
        Ok(())
    }

    pub fn keep(&self, id: i64, film: &Film) {
        if film.shots.is_empty() {
            return;
        }
        let text = serde_json::to_vec(&film.shots).unwrap_or_default();
        let saved = self
            .room()
            .and_then(|()| util::write_atomic(&self.file(id), &text, 0o600));
        if let Err(e) = saved {
            crate::log!("the pictures of a game cannot be kept: {e}");
        }
        let mut ids: Vec<i64> = fs::read_dir(&self.dir)
            .into_iter()
            .flatten()
            .filter_map(|f| {
                let name = f.ok()?.file_name().into_string().ok()?;
                name.strip_suffix(".json")?.parse().ok()
            })
            .collect();
        ids.sort_unstable();
        let old = ids.len().saturating_sub(PLAYS);
        ids.drain(..old).for_each(|id| self.forget(id));
    }

    /// None of them, if there never were any or they are too old.
    pub fn get(&self, id: i64) -> Vec<Shot> {
        read(&self.file(id), 8 << 20)
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    pub fn forget(&self, id: i64) {
        let _ = fs::remove_file(self.file(id));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shot(at: u32, ms: u32) -> Shot {
        Shot {
            at,
            ms,
            by: (ms > 100).then(|| "»medien«".into()),
            jpeg: "AAAA".into(),
        }
    }

    /// A game that stutters every two seconds, the longer the later. Which moments there are pictures of.
    fn of(seconds: u32) -> Vec<u32> {
        let mut f = Film::default();
        for at in (0..seconds).step_by(2) {
            f.stuttered(f64::from(at) + 0.5, at as f32);
            if let Some((at, ms)) = f.due {
                f.add(shot(at, ms));
            }
        }
        f.shots.iter().map(|s| s.at).collect()
    }

    #[test]
    fn they_are_spread_over_the_whole_play() {
        assert_eq!(of(0), [0; 0]);
        assert_eq!(of(60), [0, 16, 32, 48]);
        assert_eq!(of(176).len(), 11);
        // The worse one of two.
        assert_eq!(of(178), [16, 48, 80, 112, 144, 176]);
        for seconds in [600, 3600, 6 * 3600] {
            let all = of(seconds);
            assert!((MOST / 2..MOST).contains(&all.len()), "{all:?}");
            let gaps: Vec<u32> = all.windows(2).map(|w| w[1] - w[0]).collect();
            let (least, most) = (*gaps.iter().min().unwrap(), *gaps.iter().max().unwrap());
            assert!(most <= least * 3, "{all:?}");
            assert!(seconds - all.last().unwrap() <= seconds / 4, "{all:?}");
        }
    }

    #[test]
    fn a_moment_without_a_picture() {
        let mut f = Film::default();
        f.stuttered(10.0, 80.4);
        assert_eq!(f.due, Some((10, 80)));
        // The seat gave none. The next hitch gets another chance.
        f.due = None;
        f.stuttered(12.0, 60.0);
        assert_eq!(f.due, Some((12, 60)));
        f.add(shot(12, 60));
        assert_eq!(f.due, None);
        f.stuttered(20.0, 500.0);
        assert_eq!(f.due, None);
    }

    #[test]
    fn those_of_the_last_plays() {
        let root = std::env::temp_dir().join(format!("board-film-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let album = Album::new(&Paths {
            run: root.join("run"),
            state: root.join("state"),
            root: root.clone(),
        });
        let mut film = Film::default();
        film.add(shot(3, 90));
        film.add(shot(70, 140));
        // The pool is not there.
        album.keep(5, &film);
        assert!(!root.exists() && album.get(5).is_empty());
        fs::create_dir_all(root.join("mnt/cache/polyseat")).unwrap();
        album.keep(5, &Film::default());
        assert!(!album.dir.exists());
        for id in 100..100 + PLAYS as i64 + 3 {
            album.keep(id, &film);
        }
        assert_eq!(album.get(103), [shot(3, 90), shot(70, 140)]);
        assert!(album.get(102).is_empty());
        assert_eq!(fs::read_dir(&album.dir).unwrap().count(), PLAYS);
        album.forget(103);
        album.forget(103);
        assert!(album.get(103).is_empty());
        fs::write(album.file(104), "{broken").unwrap();
        assert!(album.get(104).is_empty());
        fs::remove_dir_all(&root).unwrap();
    }
}
