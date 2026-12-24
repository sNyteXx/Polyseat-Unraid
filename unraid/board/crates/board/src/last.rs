//! What was played last, and where, so that one tap brings it back.

use serde::Serialize;

use crate::app::App;
use crate::config::Last;
use crate::games::{Game, Shelf};
use crate::seats::{DESKTOPS, SeatView};
use crate::util;

/// Something somebody only looks into is nothing to come back to, in seconds.
const STAYS: i64 = 60;

#[derive(Serialize)]
struct LastView {
    dev: String,
    seat: String,
    app: u32,
    n: String,
    at: i64,
}

/// The game somebody sees on a device, as an entry the seat can open again. None for a desktop. Of several devices it is
/// the one that was there `before`.
fn shown(v: &SeatView, shelf: &Shelf, before: &str) -> Option<Last> {
    let known = || v.streams.iter().filter(|id| !id.is_empty());
    let device = known()
        .find(|id| *id == before)
        .or_else(|| known().next())?;
    let named = |id: u32| shelf.games.iter().find(|g| g.id == id);
    let game = v.game.as_ref().and_then(|g| Some((named(g.g?)?, g.since)));
    let open = || {
        let a = v.app.as_ref()?;
        Some((named(a.id?)?, a.since))
    };
    let (entry, at) = game.or_else(open)?;
    (!DESKTOPS.contains(&entry.n.as_str())).then(|| Last {
        device: device.clone(),
        seat: v.n.clone(),
        app: entry.id,
        name: entry.n.clone(),
        at,
    })
}

/// The entry as it is now. With another cover Sunshine gives it another number.
fn entry<'a>(last: &Last, shelf: &'a Shelf) -> Option<&'a Game> {
    let same = |g: &&Game| g.n == last.name;
    let all = || shelf.games.iter();
    all()
        .find(|g| g.id == last.app && same(g))
        .or_else(|| all().find(same))
}

/// Called after every look at the seats. What it finds is written down once for each game, and not every time.
pub fn tend(app: &App) {
    let now = util::now();
    let old = app.store.get(|c| c.last.clone());
    let before = old.as_ref().map_or("", |l| l.device.as_str());
    let new = app
        .seats
        .views()
        .iter()
        .filter_map(|v| shown(v, &*app.seats.shelf(&v.n)?, before))
        .filter(|l| now - l.at >= STAYS)
        // Two seats: the game that began last.
        .max_by_key(|l| l.at);
    if new.is_some()
        && new != old
        && let Err(e) = app.store.edit(|c| {
            c.last = new;
            Ok(())
        })
    {
        crate::log!("{e}");
    }
    let view = find(app).map(|(l, id)| LastView {
        dev: l.device,
        seat: l.seat,
        app: id,
        n: l.name,
        at: l.at,
    });
    app.hub.put("last", &view);
}

/// The last one with the number its entry has now, if the seat still has it and the board still knows the device.
pub fn find(app: &App) -> Option<(Last, u32)> {
    let last = app.store.get(|c| c.last.clone())?;
    app.device(&last.device)?;
    let shelf = app.seats.shelf(&last.seat)?;
    let id = entry(&last, &shelf)?.id;
    Some((last, id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::seats::{AppView, GameView};

    #[test]
    fn what_counts_as_played() {
        let shelf = Shelf {
            games: vec![
                Game::plain(1, "Desktop"),
                Game::plain(2, "GTA VI"),
                Game::plain(3, "Hades"),
            ],
            ..Shelf::default()
        };
        let open = |id, since| {
            Some(AppView {
                id: Some(id),
                since,
                ..AppView::default()
            })
        };
        let v = SeatView {
            n: "seat1".into(),
            streams: vec![String::new(), "tablet".into()],
            app: open(2, 100),
            ..SeatView::default()
        };
        let last = Last {
            device: "tablet".into(),
            seat: "seat1".into(),
            app: 2,
            name: "GTA VI".into(),
            at: 100,
        };
        assert_eq!(shown(&v, &shelf, ""), Some(last.clone()));
        // On two devices it is the one it was on before, whoever comes first.
        let two = SeatView {
            streams: vec!["shield".into(), "tablet".into()],
            ..v.clone()
        };
        let on = |before| shown(&two, &shelf, before).unwrap().device;
        assert_eq!(
            (on(""), on("tablet"), on("pc")),
            ("shield".into(), "tablet".into(), "shield".into())
        );
        // Started from the desktop of the seat: the game counts, not what Sunshine has opened.
        let from = SeatView {
            app: open(1, 100),
            game: Some(GameView {
                g: Some(3),
                since: 150,
                ..GameView::default()
            }),
            ..v.clone()
        };
        let hades = shown(&from, &shelf, "").unwrap();
        assert_eq!((hades.app, hades.at), (3, 150));
        for (none, why) in [
            (
                SeatView {
                    streams: vec![],
                    ..v.clone()
                },
                "nobody watches",
            ),
            (
                SeatView {
                    streams: vec![String::new()],
                    ..v.clone()
                },
                "nobody knows where",
            ),
            (
                SeatView {
                    app: open(1, 100),
                    ..v.clone()
                },
                "a desktop",
            ),
            (
                SeatView {
                    app: open(9, 100),
                    ..v.clone()
                },
                "an entry that is gone",
            ),
            (SeatView { app: None, ..v }, "nothing"),
        ] {
            assert_eq!(shown(&none, &shelf, ""), None, "{why}");
        }
        // The entry got another cover, then another name.
        let at = |games| {
            let shelf = Shelf {
                games,
                ..Shelf::default()
            };
            entry(&last, &shelf).map(|g| g.id)
        };
        let gta = |id| Game::plain(id, "GTA VI");
        assert_eq!(at(vec![gta(5), gta(2)]), Some(2));
        assert_eq!(at(vec![Game::plain(2, "Hades"), gta(5)]), Some(5));
        assert_eq!(at(vec![Game::plain(2, "GTA 6")]), None);
    }
}
