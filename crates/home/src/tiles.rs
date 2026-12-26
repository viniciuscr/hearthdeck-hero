//! Where the tiles go: a mosaic of 6 by 3 cells with no hole in it, whatever there is
//! to show.
//!
//! The big tile and those beside it are what to go on with; the last column has the
//! weather over the week; the bottom row has the new episodes, then the way into Games
//! and Watch. What is missing leaves its cells to its neighbours.

pub const COLS: usize = 6;
pub const ROWS: usize = 3;
/// The most new episodes shown under something to go on with.
const NEW_ROW: usize = 4;
/// The width of the big tile.
const BIG: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tile {
    /// The nth of what to go on with.
    Continue(usize),
    /// The nth new episode.
    New(usize),
    /// Nothing to go on with yet: says how the screen fills.
    Welcome,
    Weather,
    Week,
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
    pub weather: bool,
    pub week: bool,
    /// The Watch space is there.
    pub watch: bool,
}

/// The tiles, the big one first.
pub fn plan(has: Contents) -> Vec<Placed> {
    let mut out = Vec::new();
    let side: Vec<Tile> =
        [(has.weather, Tile::Weather), (has.week, Tile::Week)].into_iter().filter_map(|(on, tile)| on.then_some(tile)).collect();
    let width = COLS - usize::from(!side.is_empty());

    // With nothing to go on with, the new episodes move up.
    let mut top: Vec<Tile> = (0..has.going).map(Tile::Continue).collect();
    let mut new: Vec<Tile> = (0..has.new).map(Tile::New).collect();
    if top.is_empty() {
        std::mem::swap(&mut top, &mut new);
    }
    let rest = top.split_off(top.len().min(1 + 2 * (width - BIG)));
    match top.len() {
        0 => out.push(Placed { tile: Tile::Welcome, col: 0, row: 0, cols: width, rows: 2 }),
        1 => out.push(Placed { tile: top[0], col: 0, row: 0, cols: width, rows: 2 }),
        n => {
            out.push(Placed { tile: top[0], col: 0, row: 0, cols: BIG, rows: 2 });
            if n == 2 {
                out.push(Placed { tile: top[1], col: BIG, row: 0, cols: width - BIG, rows: 2 });
            } else {
                let (upper, lower) = top[1..].split_at((n - 1) / 2);
                line(&mut out, upper, 0, BIG, width - BIG);
                line(&mut out, lower, 1, BIG, width - BIG);
            }
        }
    }
    let each = 2 / side.len().max(1);
    out.extend(side.iter().enumerate().map(|(i, tile)| Placed { tile: *tile, col: COLS - 1, row: i * each, cols: 1, rows: each }));

    let doors: &[Tile] = if has.watch { &[Tile::Games, Tile::Watch] } else { &[Tile::Games] };
    let bottom: Vec<Tile> = new.into_iter().chain(rest).take(NEW_ROW.min(COLS - doors.len())).collect();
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
                (0..8usize).map(move |on| Contents { going, new, weather: on & 1 > 0, week: on & 2 > 0, watch: on & 4 > 0 })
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
        let has = Contents { going: 12, new: 4, weather: true, week: true, watch: true };
        let shown = |has| plan(has).iter().filter(|placed| matches!(placed.tile, Tile::Continue(_))).count();
        assert_eq!(shown(has), 5);
        assert_eq!(shown(Contents { weather: false, ..has }), 5, "the week takes the whole column");
        assert_eq!(shown(Contents { weather: false, week: false, ..has }), 7);
        assert_eq!(shown(Contents { new: 0, ..has }), 9);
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
