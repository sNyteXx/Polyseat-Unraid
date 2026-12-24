//! How smoothly something runs, told by nothing but the time from each picture to the next.
//!
//! What the numbers mean, so that they can be compared with those of other programs:
//!
//! - The average is pictures by time, and not the average of many frame rates.
//! - The one percent low is the frame rate that 99 of 100 pictures reach. MangoHud counts it the same way.
//! - A hitch is a picture that took two and a half times as long as those before it, which is how CapFrameX tells one, and
//!   at least ten milliseconds longer: with hundreds of them a second nobody sees the first alone.

use serde::{Deserialize, Serialize};

/// What the first place of the list stands for, in milliseconds. Each one after it stands for one percent more.
const FIRST: f64 = 0.5;
const STEP: f64 = 1.01;
/// The last one has everything from two seconds on.
const PLACES: usize = 834;
/// Whatever takes longer is no stutter: the program waited for something, or nobody has seen its window.
const PAUSE: f32 = 2000.0;
/// A window that is not to be seen gets one picture a second.
const HIDDEN: f32 = 900.0;
/// Two hitches that follow each other so closely are one for whoever plays, in milliseconds.
const BURST: f32 = 250.0;
/// At most so many points has the line of a report.
const POINTS: usize = 240;
/// Fewer pictures a second than that are no fun, however evenly they come.
pub const SLOWEST: u32 = 30;

/// The limits that suit a device which gets so many pictures a second, the highest one first. With half or a third of them
/// each is to be seen for equally long. With anything in between a game would run unevenly for that reason alone.
pub fn limits(rate: u32) -> impl Iterator<Item = u32> {
    let even = (2..=rate / SLOWEST).filter(move |n| rate.is_multiple_of(*n));
    even.map(move |n| rate / n)
}

/// The limit that would let a game run evenly. None: it does so already, it mostly gets as far as it may, or it is too
/// slow for all of them.
///
/// All but three of a hundred pictures were fast enough for it, or almost. The others get a little faster with a limit,
/// because then the card has something in reserve.
pub fn fit(rate: u32, cap: u32, s: &Stats) -> Option<u32> {
    let (average, most) = (s.average(), s.low(0.03) * 1.05);
    let uneven = s.low(0.01) < average * 0.75;
    let short = average < f64::from(cap) * 0.9;
    let held = |l: &u32| *l < cap && f64::from(*l) <= most;
    limits(rate).find(held).filter(|_| uneven && short)
}

/// What a limit comes to on a device that gets so many pictures a second. None: there is nothing to hold back.
pub fn held(rate: u32, wanted: u32) -> Option<u32> {
    let next = limits(rate).find(|l| *l <= wanted);
    next.or_else(|| limits(rate).last())
        .filter(|_| wanted < rate)
}

#[derive(Default)]
pub struct Stats {
    frames: u64,
    ms: f64,
    worst: f32,
    hits: u32,
    /// How many pictures took how long.
    places: Vec<u32>,
    /// What a picture takes at the moment.
    usual: f32,
    /// How long the last hitch is over.
    calm: f32,
    /// Took almost a second. The next picture tells what that was.
    held: Option<f32>,
    hidden: bool,
    line: Drawing,
}

/// Frames a second over the time that was played, and the slowest moment of each of its points.
#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Debug)]
#[serde(default)]
pub struct Line {
    /// Seconds from one point to the next.
    pub s: f64,
    pub avg: Vec<u16>,
    pub low: Vec<u16>,
}

impl Line {
    pub fn is_empty(&self) -> bool {
        self.avg.is_empty()
    }
}

struct Drawing {
    /// So many milliseconds make a point.
    span: f64,
    points: Vec<(f64, f64)>,
    frames: u32,
    ms: f64,
    worst: f64,
}

impl Default for Drawing {
    fn default() -> Drawing {
        Drawing {
            span: 1000.0,
            points: Vec::new(),
            frames: 0,
            ms: 0.0,
            worst: 0.0,
        }
    }
}

impl Stats {
    /// One more picture. If whoever plays has seen that it came late: how long it took.
    pub fn add(&mut self, ms: f32) -> Option<f32> {
        if ms > PAUSE {
            self.held = None;
            return None;
        }
        if ms > HIDDEN {
            // One alone may be a game that hung. If the next one takes as long, nobody sees this window.
            self.hidden |= self.held.take().is_some();
            if !self.hidden {
                self.held = Some(ms);
            }
            return None;
        }
        self.hidden = false;
        let late = self.held.take().filter(|held| self.count(*held));
        let now = self.count(ms).then_some(ms);
        late.or(now)
    }

    fn count(&mut self, ms: f32) -> bool {
        self.frames += 1;
        self.ms += f64::from(ms);
        self.worst = self.worst.max(ms);
        self.places.resize(PLACES, 0);
        self.places[place(ms)] += 1;
        self.line.add(f64::from(ms));
        if self.usual == 0.0 {
            self.usual = ms;
        }
        let late = ms > self.usual * 2.5 && ms > self.usual + 10.0;
        // Those that came late are not what is usual, but a game that has become slower gets used to it soon.
        self.usual += (ms.min(self.usual * 2.5) - self.usual) / 20.0;
        let hit = late && (self.hits == 0 || self.calm > BURST);
        self.hits += u32::from(hit);
        self.calm = if late { 0.0 } else { self.calm + ms };
        hit
    }

    /// The time for which there were pictures.
    pub fn seconds(&self) -> f64 {
        self.ms / 1000.0
    }

    pub fn average(&self) -> f64 {
        if self.ms > 0.0 {
            self.frames as f64 / self.seconds()
        } else {
            0.0
        }
    }

    /// The frame rate that all pictures reach but this share of them.
    pub fn low(&self, share: f64) -> f64 {
        let mut left = ((self.frames as f64 * share).ceil() as u64).max(1);
        let slowest = self.places.iter().enumerate().rev().find(|(_, n)| {
            left = left.saturating_sub(u64::from(**n));
            left == 0
        });
        slowest.map_or(0.0, |(i, _)| {
            1000.0 / (FIRST * STEP.powf(i as f64 + 0.5)).min(f64::from(self.worst))
        })
    }

    pub fn hits(&self) -> u32 {
        self.hits
    }

    /// The longest one, in milliseconds.
    pub fn worst(&self) -> f32 {
        self.worst
    }

    pub fn line(&self) -> Line {
        let whole = |x: f64| x.round().clamp(0.0, f64::from(u16::MAX)) as u16;
        Line {
            s: self.line.span / 1000.0,
            avg: self.line.points.iter().map(|p| whole(p.0)).collect(),
            low: self.line.points.iter().map(|p| whole(p.1)).collect(),
        }
    }
}

fn place(ms: f32) -> usize {
    let i = (f64::from(ms) / FIRST).ln() / STEP.ln();
    // Whatever is shorter than the first one has a negative number, and that becomes zero.
    (i as usize).min(PLACES - 1)
}

impl Drawing {
    fn add(&mut self, ms: f64) {
        self.frames += 1;
        self.ms += ms;
        self.worst = self.worst.max(ms);
        if self.ms < self.span {
            return;
        }
        let average = f64::from(self.frames) / self.ms * 1000.0;
        self.points.push((average, 1000.0 / self.worst));
        (self.frames, self.ms, self.worst) = (0, 0.0, 0.0);
        if self.points.len() == POINTS {
            // However long somebody plays, the line stays as long as it is, and each point stands for more.
            let one = |[a, b]: &[(f64, f64); 2]| ((a.0 + b.0) / 2.0, a.1.min(b.1));
            self.points = self.points.as_chunks().0.iter().map(one).collect();
            self.span *= 2.0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(times: impl IntoIterator<Item = f32>) -> Stats {
        let mut s = Stats::default();
        for t in times {
            s.add(t);
        }
        s
    }

    fn near(a: f64, b: f64) -> bool {
        (a - b).abs() < b * 0.011
    }

    #[test]
    fn limits_for_a_device() {
        let all = |rate| limits(rate).collect::<Vec<u32>>();
        assert_eq!(all(120), [60, 40, 30]);
        assert_eq!(all(60), [30]);
        assert_eq!(all(144), [72, 48, 36]);
        assert_eq!((all(30), all(0), all(75)), (vec![], vec![], vec![]));
    }

    #[test]
    fn the_limit_a_game_can_hold() {
        // Mostly so many pictures a second, and one in twenty as if there were only so many of them.
        let of = |mostly: f32, slow: f32| {
            let mut s = Stats::default();
            for i in 0..5000 {
                s.add(1000.0 / if i % 20 == 0 { slow } else { mostly });
            }
            s
        };
        let fit = |rate, cap, mostly, slow| fit(rate, cap, &of(mostly, slow));
        assert_eq!(fit(120, 120, 100.0, 61.0), Some(60));
        // Almost is enough.
        assert_eq!(fit(120, 120, 85.0, 58.0), Some(60));
        assert_eq!(fit(120, 120, 85.0, 55.0), Some(40));
        assert_eq!(fit(120, 120, 45.0, 30.0), Some(30));
        assert_eq!(fit(120, 120, 40.0, 25.0), None);
        // It is slower than it may be, but it runs evenly.
        assert_eq!(fit(120, 120, 100.0, 80.0), None);
        // It gets as far as it may, and sometimes something disturbs it.
        assert_eq!(fit(120, 120, 118.0, 70.0), None);
        // There is a limit already: it keeps to it, or it does not.
        assert_eq!(fit(120, 60, 60.0, 58.0), None);
        assert_eq!(fit(120, 60, 55.0, 39.0), Some(40));
        assert_eq!(fit(60, 60, 50.0, 33.0), Some(30));
        assert_eq!(fit(0, 0, 45.0, 30.0), None);
        assert_eq!(super::fit(120, 120, &Stats::default()), None);
    }

    #[test]
    fn a_limit_on_another_device() {
        assert_eq!((held(120, 60), held(240, 60)), (Some(60), Some(60)));
        // It gets no more than that anyway.
        assert_eq!(
            (held(60, 60), held(60, 120), held(0, 60)),
            (None, None, None)
        );
        // Forty would not be even there, and thirty is not possible here.
        assert_eq!((held(60, 40), held(144, 30)), (Some(30), Some(36)));
        assert_eq!(held(75, 60), None);
    }

    #[test]
    fn a_steady_game() {
        let s = of([8.0; 1250]);
        assert_eq!((s.frames, s.hits(), s.worst()), (1250, 0, 8.0));
        assert!(near(s.seconds(), 10.0) && near(s.average(), 125.0));
        assert!(near(s.low(0.01), 125.0) && near(s.low(0.001), 125.0));
        let line = s.line();
        assert_eq!((line.s, line.avg.len()), (1.0, 10));
        assert!(line.avg.iter().chain(&line.low).all(|f| *f == 125));
    }

    #[test]
    fn nothing_at_all() {
        let s = Stats::default();
        assert_eq!((s.average(), s.low(0.01), s.seconds()), (0.0, 0.0, 0.0));
        assert!(s.line().is_empty());
    }

    #[test]
    fn the_lows_are_those_of_the_slowest_pictures() {
        // Of 1000 pictures 15 are slow and 2 are very slow. The order does not matter.
        let times = (0..1000).map(|i| match i {
            500 | 700 => 50.0,
            _ if i % 66 == 0 && i < 990 => 20.0,
            _ => 10.0,
        });
        let s = of(times);
        assert!(near(s.low(0.01), 50.0), "{}", s.low(0.01));
        assert!(near(s.low(0.001), 20.0), "{}", s.low(0.001));
        assert!(near(s.low(0.05), 100.0), "{}", s.low(0.05));
        // Both ends of the list, and beyond.
        assert!(near(of([0.01; 100]).low(0.01), 100_000.0));
        assert!(near(of([1999.0, 8.0]).low(0.01), 0.5));
    }

    #[test]
    fn what_is_a_hitch() {
        let hits = |times: &[f32]| of([8.0; 200].into_iter().chain(times.iter().copied())).hits();
        // Twice as long is one picture that was left out, and nobody sees that at 125 a second.
        assert_eq!(hits(&[16.0, 19.0]), 0);
        assert_eq!(hits(&[21.0]), 1);
        // One after the other is one, a quarter of a second later it is another one.
        assert_eq!(hits(&[60.0, 40.0, 8.0, 50.0]), 1);
        let later: Vec<f32> = [60.0].into_iter().chain([8.0; 40]).chain([60.0]).collect();
        assert_eq!(hits(&later), 2);
        // A game that has become slow for good hangs once, and then it is just slow.
        assert_eq!(hits(&[33.0; 300]), 1);
        // Many times as long as the others and still too short for anybody to see.
        assert_eq!(of([1.0; 100].into_iter().chain([9.0])).hits(), 0);
    }

    #[test]
    fn a_window_that_nobody_sees() {
        let mut s = of([8.0; 100]);
        for _ in 0..50 {
            assert_eq!(s.add(999.8), None);
        }
        s.add(8.0);
        assert_eq!((s.frames, s.hits()), (101, 0));
        // One such picture alone is a game that hung.
        assert_eq!(s.add(950.0), None);
        assert_eq!(s.add(8.0), Some(950.0));
        assert_eq!((s.frames, s.hits(), s.worst()), (103, 1, 950.0));
        // And a pause is neither.
        assert_eq!((s.add(30_000.0), s.add(8.0)), (None, None));
        assert_eq!((s.frames, s.hits()), (104, 1));
    }

    #[test]
    fn a_line_never_has_too_many_points() {
        // Two hours, and in the middle of them one long moment.
        let s = of((0..720_000).map(|i| if i == 360_000 { 500.0 } else { 10.0 }));
        let line = s.line();
        assert!(
            (POINTS / 2..POINTS).contains(&line.avg.len()),
            "{}",
            line.avg.len()
        );
        assert!((7100.0..7300.0).contains(&(line.s * line.avg.len() as f64)));
        assert!(line.avg.iter().all(|f| (98..=100).contains(f)));
        assert_eq!(line.low.iter().filter(|f| **f == 2).count(), 1);
        assert_eq!(line.avg.len(), line.low.len());
    }
}
