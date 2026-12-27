//! Where the tiles go: a mosaic of 6 by 3 cells with no hole in it, whatever there is
//! to show.
//!
//! The big tile and those beside it are what to go on with; on the right are the week in
//! games and in titles, the weather and what comes out next; the bottom row has what is
//! new, the day's pick and the ways in. What is missing leaves its cells to its neighbours.

pub const COLS: usize = 6;
pub const ROWS: usize = 3;
/// The cells of the bottom row beside the ways into Games and Watch.
pub const BOTTOM: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tile {
    /// The nth of what to go on with.
    Continue(usize),
    /// The nth new episode or video.
    New(usize),
    /// Nothing to go on with yet: says how the screen fills.
    Welcome,
    /// The time played this week, and the time watched.
    Played,
    Watched,
    Weather,
    /// The next episodes to come out.
    Soon,
    /// The way into YouTube, while it has no new video to show.
    Youtube,
    /// One title of the watchlist.
    Pick,
    Games,
    Watch,
}

/// A tile and the cells it takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placed {
    pub tile: Tile,
    pub col: usize,
    pub row: usize,
    pub cols: usize,
    pub rows: usize,
}

/// What there is to show.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Contents {
    pub going: usize,
    pub new: usize,
    pub played: bool,
    pub watched: bool,
    pub weather: bool,
    pub soon: bool,
    pub youtube: bool,
    pub pick: bool,
    /// The Watch space is there.
    pub watch: bool,
}

/// The tiles, the big one first.
pub fn plan(has: Contents) -> Vec<Placed> {
    let mut out = Vec::new();
    let on = |all: &[(bool, Tile)]| -> Vec<Tile> { all.iter().filter(|(on, _)| *on).map(|(_, tile)| *tile).collect() };
    let week = on(&[(has.played, Tile::Played), (has.watched, Tile::Watched)]);
    let ahead = on(&[(has.weather, Tile::Weather), (has.soon, Tile::Soon)]);
    let width = COLS - (week.len() + ahead.len()).min(2);
    let big = if width > 4 { 3 } else { 2 };

    // With nothing to go on with, the new episodes move up.
    let mut top: Vec<Tile> = (0..has.going).map(Tile::Continue).collect();
    let mut new: Vec<Tile> = (0..has.new).map(Tile::New).collect();
    if top.is_empty() {
        std::mem::swap(&mut top, &mut new);
    }
    let rest = top.split_off(top.len().min(1 + 2 * (width - big)));
    match top.len() {
        0 => out.push(Placed { tile: Tile::Welcome, col: 0, row: 0, cols: width, rows: 2 }),
        1 => out.push(Placed { tile: top[0], col: 0, row: 0, cols: width, rows: 2 }),
        n => {
            out.push(Placed { tile: top[0], col: 0, row: 0, cols: big, rows: 2 });
            if n == 2 {
                out.push(Placed { tile: top[1], col: big, row: 0, cols: width - big, rows: 2 });
            } else {
                let (upper, lower) = top[1..].split_at((n - 1) / 2);
                line(&mut out, upper, 0, big, width - big);
                line(&mut out, lower, 1, big, width - big);
            }
        }
    }
    match (&week[..], &ahead[..]) {
        ([], []) => {}
        (&[only], []) | ([], &[only]) => out.push(Placed { tile: only, col: width, row: 0, cols: 1, rows: 2 }),
        (&[upper, lower], []) | ([], &[upper, lower]) => {
            line(&mut out, &[upper], 0, width, 2);
            line(&mut out, &[lower], 1, width, 2);
        }
        (week, ahead) => {
            line(&mut out, week, 0, width, 2);
            line(&mut out, ahead, 1, width, 2);
        }
    }

    let doors: &[Tile] = if has.watch { &[Tile::Games, Tile::Watch] } else { &[Tile::Games] };
    let last = on(&[(has.youtube, Tile::Youtube), (has.pick, Tile::Pick)]);
    let bottom: Vec<Tile> = new.into_iter().chain(rest).take(BOTTOM - last.len()).chain(last).collect();
    if bottom.is_empty() {
        line(&mut out, doors, 2, 0, COLS);
    } else {
        line(&mut out, &bottom, 2, 0, COLS - doors.len());
        line(&mut out, doors, 2, COLS - doors.len(), doors.len());
    }
    out
}

/// Puts `tiles` side by side in `row` over `width` cells from `col`; the first ones are
/// the wider when they do not share evenly.
fn line(out: &mut Vec<Placed>, tiles: &[Tile], row: usize, mut col: usize, width: usize) {
    for (i, tile) in tiles.iter().enumerate() {
        let cols = width / tiles.len() + usize::from(i < width % tiles.len());
        out.push(Placed { tile: *tile, col, row, cols, rows: 1 });
        col += cols;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all() -> impl Iterator<Item = Contents> {
        (0..14usize).flat_map(|going| {
            (0..8usize).flat_map(move |new| {
                (0..128usize).map(move |bits| {
                    let on = |bit: usize| (bits >> bit) & 1 == 1;
                    Contents {
                        going,
                        new,
                        played: on(0),
                        watched: on(6),
                        weather: on(1),
                        soon: on(2),
                        youtube: on(3),
                        pick: on(4),
                        watch: on(5),
                    }
                })
            })
        })
    }

    #[test]
    fn whatever_there_is_fills_the_screen_once() {
        for has in all() {
            let mut cells = [[0; COLS]; ROWS];
            let tiles = plan(has);
            for tile in &tiles {
                assert!(tile.cols > 0 && tile.rows > 0, "{has:?}: {tile:?}");
                for row in &mut cells[tile.row..tile.row + tile.rows] {
                    row[tile.col..tile.col + tile.cols].iter_mut().for_each(|cell| *cell += 1);
                }
            }
            assert!(cells.iter().flatten().all(|cell| *cell == 1), "{has:?}: {cells:?}");
            let mut seen = std::collections::HashSet::new();
            assert!(tiles.iter().all(|placed| seen.insert(placed.tile)), "{has:?}: a tile twice");
        }
    }

    #[test]
    fn a_tile_turned_off_gives_its_room_to_what_to_go_on_with() {
        let has =
            Contents { going: 12, new: 4, played: true, watched: true, weather: true, soon: true, youtube: false, pick: true, watch: true };
        let shown = |has| plan(has).iter().filter(|placed| matches!(placed.tile, Tile::Continue(_))).count();
        assert_eq!(shown(has), 5);
        assert_eq!(shown(Contents { played: false, watched: false, weather: false, soon: false, ..has }), 7);
        assert_eq!(shown(Contents { watched: false, ..has }), 5, "the other half of the week is the wider");
        assert_eq!(shown(Contents { new: 0, ..has }), 8, "and so does an empty row");
    }

    #[test]
    fn what_is_on_is_shown_whatever_else_there_is() {
        for has in all() {
            let tiles = plan(has);
            let shown = |tile| tiles.iter().any(|placed| placed.tile == tile);
            let wanted = [
                (has.played, Tile::Played),
                (has.watched, Tile::Watched),
                (has.weather, Tile::Weather),
                (has.soon, Tile::Soon),
                (has.youtube, Tile::Youtube),
                (has.pick, Tile::Pick),
            ];
            assert!(wanted.into_iter().all(|(on, tile)| shown(tile) == on), "{has:?}");
        }
    }

    #[test]
    fn the_first_tile_is_the_big_one() {
        for has in all() {
            let first = plan(has)[0];
            let expected = match (has.going, has.new) {
                (0, 0) => Tile::Welcome,
                (0, _) => Tile::New(0),
                _ => Tile::Continue(0),
            };
            assert_eq!((first.tile, first.rows), (expected, 2), "{has:?}");
        }
    }
}
