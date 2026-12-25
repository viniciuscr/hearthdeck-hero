//! The film page in console mode: our own page for Watch titles.
//!
//! Fork-owned (F-012). It is composed from the house pieces — `console::kit`,
//! the console list, the Collection cover loader, the focus card surface and
//! the games' own facts table — so it looks and behaves like the rest of the
//! console. The games' page in `console/game/` stays upstream's: it gains one
//! dispatch line and nothing else, so its improvements keep coming.
//!
//! What it shows is what a film is, never what a game is: no installed state,
//! playtime, status, folders, screenshots or HowLongToBeat. The description
//! and the details come from the metadata sources (`heronite_watch::metadata`:
//! Cinemeta today), while Play and its rows are the provider's streams.
//!
//! A series gets a picker in the same list: a season row moved with ◀ ▶, one row
//! per episode of that season, and the picked episode's streams under them. A
//! on an episode plays its best stream at once; the card previews what the
//! picker is on.
//!
//! The title, its marks (watched, watch later, favourite) and the list keep the
//! left column; the details panel takes the right one **from the page's top edge
//! to its bottom**, so the facts fit with almost no scrolling — it is taller
//! than a panel set under the title ever was, and nothing else about the page
//! moved. The marks are icons, not rows: ◀ ▶ move along them, A presses one, and
//! R3 (the right stick's click) adds the title to the watchlist from anywhere on
//! the page.

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::console_theme::TileTitles;
use heronite_data::text::DateLocale;
use heronite_data::CollectionGame;
use heronite_i18n::tr;
use heronite_images::{ImageRef, Variant};
use heronite_watch::continuing::season_after;
use heronite_watch::metadata::{Rail, Related, TitleDetails};
use heronite_watch::progress::WatchedState;

mod engine;
use engine::{focused_episode, mark_at, marks_len, rail_press};

mod gallery;

mod sections;
use sections::details::{detail_lines, facts_line, title_status, watched_line};
use sections::episode::{episode_card, episode_code, episode_label, episode_row, season_label};
use sections::extensions::Slot;

mod style;

use super::super::watch_personal::Flag;
use super::super::watch_playback::{picked_episode, DetailTab, Pane, Selection};
use super::super::CollectionView;
use super::game::facts_table;
use super::hero::{card_surface, fitted_title, pill_button, PillSize};
use crate::collection::focus_left::STAR;
use crate::console::kit::{self, u};
use crate::console::list::{Outcome, Row, Value};
use crate::console::motion;
use crate::console::{hint, Btn, Hint, Pad};
use crate::fork::watch::page_config::PageStyle;
use crate::icons::Icon;
use crate::theme;

/// The page's own margins, design px: the console screens' 46 at the sides, 20
/// under everything, and 40 between the title's column and the panel.
const PAGE_PAD: f32 = 46.;
const BOTTOM_PAD: f32 = 20.;
const COLUMN_GAP: f32 = 40.;
/// The column the title, its marks and its list take. The details panel takes
/// the rest of the page, from its top edge to its bottom.
const LEFT_W: f32 = 420.;
/// The list card's width in Cinema, design px.
const WIDE_LIST_W: f32 = 460.;
/// The details panel's corners and its own padding, design px.
const PANEL_RADIUS: f32 = 20.;
const PANEL_PAD: f32 = 26.;
/// The panel's room from which the facts take two columns, design px.
const FACTS_WIDE: f32 = 708.;
/// The gaps between two of a rail's tiles, side by side and row under row. The
/// tile's shape is the theme's own (`console_tile_size`), and its size too, but
/// for what fills the row ([`grid_in`]).
const RAIL_GAP: f32 = 16.;
const RAIL_ROW_GAP: f32 = 18.;
/// The room around a grid of cards inside its scroll area, design px: the
/// focused card grows (or wears a ring), and the area cuts what leaves it.
const GRID_EDGE: f32 = 12.;
/// How much wider than the theme's a card may get to fill its row.
const GRID_GROW: f32 = 1.25;
/// The room a card's name takes under it, design px (the tiles' own).
const NAME_ROOM: f32 = 26.;

/// One label / value line of the page's card.
#[derive(Clone, Debug, PartialEq, Eq)]
struct DetailLine {
    label: SharedString,
    value: String,
}

/// One of the page's three marks: the person's two shelf flags and the watched
/// mark of the film (or of the episode the card shows).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mark {
    Watched,
    Watchlist,
    Favourite,
}

impl Mark {
    /// The icon it wears: the shelf flags fill theirs while the mark is on and
    /// outline it while off; the watched mark is a tick either way, and its
    /// tint (green while on, muted while off) is what says where it stands.
    fn icon(self, on: bool) -> Icon {
        match self {
            Self::Watched => Icon::Check,
            Self::Watchlist => Flag::Watchlist.icon(on),
            Self::Favourite => Flag::Favourite.icon(on),
        }
    }

    /// The colour of a mark that is on: a tick is the good green, a favourite
    /// the games' star, the watchlist the console's accent.
    fn tint(self, on: bool) -> Option<Rgba> {
        match (self, on) {
            (Self::Watched, true) => Some(theme::success()),
            (Self::Favourite, true) => Some(rgb(STAR)),
            (Self::Watchlist, true) => Some(theme::accent()),
            _ => None,
        }
    }

    /// Which mark it is: its place in the row, and its element id.
    fn rank(self) -> usize {
        match self {
            Self::Watched => 0,
            Self::Watchlist => 1,
            Self::Favourite => 2,
        }
    }

    /// The flag the mark writes, for the two that are shelf flags.
    fn flag(self) -> Option<Flag> {
        match self {
            Self::Watchlist => Some(Flag::Watchlist),
            Self::Favourite => Some(Flag::Favourite),
            Self::Watched => None,
        }
    }
}

/// The episode the card shows, named the way a mark and a tracker need it
/// (never by parsing the provider's id).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Picked<'a> {
    id: &'a str,
    season: u32,
    number: u32,
}

/// A mark as the page draws it: where it stands and what a press does (the
/// label is the state itself, §7).
#[derive(Clone, Debug, PartialEq, Eq)]
struct MarkState {
    mark: Mark,
    on: bool,
    label: SharedString,
}

/// Where the watched mark stands, and `None` when the row does not draw it.
///
/// The **only** place the row's shape is decided: the render draws from this and
/// the pad predicts from it, so the icon a press lands on is the icon that was
/// drawn — a row that closed over a missing mark would otherwise toggle its
/// neighbour.
///
/// A title no source here has (an imported placeholder) has no local record to
/// mark: its row is the two shelf flags, which work anywhere (`docs/WATCH.md`).
/// A series draws it once the page knows which episode it is about — a film's
/// mark on a show is not something a tracker can record.
fn watched_mark(
    imported: bool,
    progress: Option<&heronite_watch::progress::MovieProgress>,
    picked: Option<Picked<'_>>,
    kind: &str,
) -> Option<bool> {
    if imported {
        return None;
    }
    watched_state(progress, picked, kind)
}

/// Where the watched mark stands: the film's own record, or the picked
/// episode's. `None` when the page has nothing to mark at all (a series whose
/// episodes it does not know). **No record is a mark that is off**, not a mark
/// that is missing: that is what a press writes.
fn watched_state(progress: Option<&heronite_watch::progress::MovieProgress>, picked: Option<Picked<'_>>, kind: &str) -> Option<bool> {
    match picked {
        Some(picked) => Some(
            progress.and_then(|progress| progress.episode(picked.id, picked.season, picked.number)).is_some_and(|record| record.finished),
        ),
        None if kind != "series" => Some(progress.is_some_and(|progress| progress.finished)),
        None => None,
    }
}

/// Why a title cannot be played: it is in no source's catalogue here, so the
/// page has no stream to start (the row's one line; the two shelf flags still
/// work, and are drawn above it).
fn not_present() -> &'static str {
    tr!("Not currently present in any available stream source.")
}

/// The watched mark's label: the state itself, and which episode it is about
/// when the card shows one — the card follows the list, and "Mark as watched"
/// alone would not say which episode.
fn watched_mark_label(on: bool, episode: Option<&str>) -> SharedString {
    match (episode, on) {
        (Some(episode), true) => tr!("Mark {episode} as not watched", episode = episode).into(),
        (Some(episode), false) => tr!("Mark {episode} as watched", episode = episode).into(),
        (None, true) => tr!("Mark as not watched").into(),
        (None, false) => tr!("Mark as watched").into(),
    }
}

/// One far side of the page's two rails, as the tab that shows it.
fn rail_of(tab: DetailTab) -> Rail {
    match tab {
        DetailTab::Community => Rail::Community,
        _ => Rail::Similar,
    }
}

/// The room the details panel really has inside it, design px: the page's width
/// after its own margins, the panel's padding and what stands beside the panel
/// in this arrangement — the title's column, the list's card, or nothing (Tabs).
/// That width is the body's, never the window's: a theme whose menu is a Rail
/// keeps it on screen and insets the page by it (`layouts::body_width`), so a
/// panel measured from the window would claim room it does not have.
fn panel_room(style: PageStyle, window: &Window) -> f32 {
    super::layouts::body_width(window) - 2. * PAGE_PAD - beside_panel(style) - 2. * PANEL_PAD
}

/// What an arrangement keeps beside the details panel, with the gap between
/// them, design px. Hero and Sheet draw no panel; their Full page is Stage's.
fn beside_panel(style: PageStyle) -> f32 {
    match style {
        PageStyle::Tabs => 0.,
        PageStyle::StageWide => WIDE_LIST_W + COLUMN_GAP,
        PageStyle::Stage | PageStyle::Hero | PageStyle::Sheet => LEFT_W + COLUMN_GAP,
    }
}

/// How a grid of cards fills the panel: so many to a row, each so wide.
#[derive(Clone, Copy, Debug, PartialEq)]
struct GridShape {
    columns: usize,
    /// A card's width, design px.
    tile: f32,
}

impl GridShape {
    /// The width a full row takes, design px. A shorter last row keeps it too,
    /// so its cards stay in their columns.
    fn line_w(self) -> f32 {
        self.columns as f32 * self.tile + (self.columns - 1) as f32 * RAIL_GAP
    }
}

/// The grid of cards about `want` wide in `room` design px. The row takes the
/// number of cards nearest to that width and the cards take the row, a little
/// narrower or wider than asked for: whole cards that end where the panel ends,
/// never one cut at its edge or a gap where another almost fits.
fn grid_in(room: f32, want: f32) -> GridShape {
    let room = (room - 2. * GRID_EDGE).max(1.);
    let columns = (((room + RAIL_GAP) / (want + RAIL_GAP)).round() as usize).max(1);
    let fit = (room - (columns - 1) as f32 * RAIL_GAP) / columns as f32;
    GridShape { columns, tile: fit.min(want * GRID_GROW) }
}

/// Whether the page writes a rail card's name itself. The theme says where its
/// tiles carry their name, and one that hides it (or shows only the focused
/// one's) is fine for a shelf a person knows; these are titles they may not.
fn names_card(titles: TileTitles, focused: bool) -> bool {
    match titles {
        TileTitles::Never => true,
        TileTitles::Focused => !focused,
        TileTitles::Always | TileTitles::Bar => false,
    }
}

/// The pane that holds the page when nothing more particular does: the list,
/// or the card itself in Tabs, which has no list beside it.
fn home_pane(style: PageStyle) -> Pane {
    if style == PageStyle::Tabs {
        Pane::Card
    } else {
        Pane::List
    }
}

/// The season row's place in the list, right under the primary action.
const SEASON_ROW: usize = 1;

/// The row that opens the show's next season, once this one is watched.
const NEXT_SEASON: &str = "next-season";

/// The switch that starts the next episode by itself, the one Settings has.
const AUTOPLAY: &str = "autoplay-next";

/// The wheel and the right stick over a list: they move it a row, as ↑ ↓ do.
fn as_row_step(pad: Pad) -> Pad {
    match pad {
        Pad::ScrollUp => Pad::Up,
        Pad::ScrollDown => Pad::Down,
        other => other,
    }
}

impl CollectionView {
    /// The console page of a film or a series. The title, its marks and its list
    /// keep the left column; the details panel beside them runs from the page's
    /// top edge to its bottom — the room the header band used to sit in.
    /// The page in the space's arrangement. Stage, Stage Wide, Tabs, Hero and
    /// Sheet today; a new style adds an arm here, and the engine and the
    /// sections do not change (`style.rs`, `docs/WATCH-PAGE.md` §6).
    pub(super) fn render_watch_game_page(&mut self, key: &SharedString, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        // Before the style is read: a new page starts on its own saved style,
        // not on the last page's "Full page".
        if self.watch_open_page(key) {
            self.console.game.list.focus = SEASON_ROW;
        }
        let layout = self.watch_style();
        self.render_watch_page(layout, key, window, cx)
    }

    /// The arrangement on screen: the space's own, or Stage's for "Full page".
    fn watch_style(&self) -> PageStyle {
        if self.watch_full() {
            PageStyle::Stage
        } else {
            style::current(&self.app_paths)
        }
    }

    fn render_watch_page(
        &mut self,
        layout: crate::fork::watch::page_config::PageStyle,
        key: &SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(g) = self.lib.as_ref().and_then(|lib| lib.get(key)).cloned() else {
            return kit::empty(Icon::Warning, tr!("This title is gone"), tr!("Press B to go back.")).into_any_element();
        };
        self.console_focus_game(Some(key.clone()), cx);
        self.watch_ensure_details(&g, cx);
        // A page can open on a rail (the card survives a page change), so the
        // titles a rail draws are asked for here and not only when the card is
        // switched to. The ask is latched: a render that arrives while it is in
        // flight does nothing.
        if self.watch_tab().is_rail() {
            self.watch_ensure_rails(cx);
        }

        // Everything the page draws is taken before the view is borrowed mutably
        // (the list, the cover and the scroll driver all need `&mut self`).
        let details = self.watch_details(key);
        let failed = self.watch_details_failed(key);
        // A series opens on the episode the stored progress points at.
        let selection =
            details.as_deref().filter(|details| !details.episodes.is_empty()).map(|details| self.watch_ensure_selection(key, details));
        let locale = DateLocale::current();
        let origins = crate::fork::watch::sources::origins_with(&g, self.watch_streams_known(&g));
        let facts = facts_line(&origins, details.as_deref(), crate::fork::watch::sources::year(&g));
        let progress = heronite_watch::progress::local(&self.app_paths, &g.runner, crate::fork::watch::sources::id(&g));
        let status = title_status(progress.as_ref(), crate::fork::watch::sources::kind(&g), details.as_deref());
        let watched = watched_line(g.playtime_minutes, g.last_played.as_deref(), status, locale);
        let genres: Vec<String> = g.genres().into_iter().map(str::to_owned).collect();
        let lines = detail_lines(details.as_deref(), &genres, locale);
        let overview = details
            .as_deref()
            .and_then(|details| details.description_or(g.metadata.as_ref().and_then(|metadata| metadata.description.as_deref())))
            .map(str::to_owned)
            .filter(|text| !text.trim().is_empty());

        let images = details.as_ref().map_or(&[][..], |details| details.images.as_slice());
        let cards = DetailTab::tabs(images.len());
        let tab = self.watch_tab_for(images.len());
        let active = cards.iter().position(|known| *known == tab).unwrap_or(0);
        let tabs: Vec<SharedString> = cards
            .into_iter()
            .map(|tab| {
                SharedString::from(match tab {
                    DetailTab::Details => tr!("Details"),
                    DetailTab::Streams => tr!("Streams"),
                    DetailTab::Images => tr!("Images"),
                    DetailTab::Community => tr!("Community"),
                    DetailTab::Similar => tr!("Similar"),
                })
            })
            .collect();

        let pane = self.watch_pane();
        // Tabs puts the page's actions and its streams in the Streams tab, so
        // that tab's list is the one the pad drives.
        let rows = if layout == PageStyle::Tabs && tab == DetailTab::Streams {
            let video = self.watch_picked_video(&g);
            self.watch_ensure_streams(&g, video.as_deref(), cx);
            let mut rows = self.watch_rows(&g, details.as_deref(), locale);
            rows.extend(self.watch_stream_rows(&g, video.as_deref()));
            rows
        } else {
            self.watch_rows(&g, details.as_deref(), locale)
        };
        let list = self.console.game.list.render("console-game-actions", &rows, pane == Pane::List);
        // After `render`, which clamps the focus to a focusable row: the row the
        // pad is on is the one the card follows.
        let list_focus = self.console.game.list.focus;
        // The card follows the list: the row the pad is on decides the episode.
        if let Some(selection) = selection {
            if let Some(episode) = focused_episode(&rows, list_focus) {
                self.watch_pick_episode(&g.key, Selection { season: selection.season, episode });
            }
        }
        let selection = details.as_deref().filter(|details| !details.episodes.is_empty()).map(|d| self.watch_ensure_selection(key, d));
        let picked = match (details.as_deref(), selection) {
            (Some(details), Some(selection)) => picked_episode(details, selection).cloned(),
            _ => None,
        };
        let header = self.watch_header(key, &g, &facts, watched.as_deref(), &*window);

        // The row's shape, decided here for the render and by the same function
        // for the pad: the icon a press lands on is the icon that was drawn.
        let watched_on = watched_mark(
            crate::fork::watch::sources::imported(&g),
            progress.as_ref(),
            picked.as_ref().map(|episode| Picked { id: episode.id.as_str(), season: episode.season, number: episode.number }),
            crate::fork::watch::sources::kind(&g),
        );
        // The pad reads this back instead of asking again: one answer, drawn and
        // pressed alike.
        self.watch_set_drawn(watched_on);
        let marks = self.watch_marks(&g, watched_on, picked.as_ref());
        let mark_focus = self.watch_mark_focus(marks.len());
        // What the focused mark is, beside the icons: the label the tooltip shows,
        // drawn while the pad is on the row so a person does not have to press to
        // find out. It disappears with the focus and the icons stay put.
        let marks_label =
            (pane == Pane::Marks).then(|| marks.get(mark_focus)).flatten().map(|state| (state.mark.rank(), state.label.clone()));

        let s = kit::scale();
        let still = picked.as_ref().and_then(|episode| episode.thumbnail.as_deref()).and_then(|url| self.episode_still(url, 420., 236., s));
        let room = panel_room(layout, window);
        let columns = if room > FACTS_WIDE { 2 } else { 1 };

        // The marks: icons, not rows. ◀ ▶ move along them, A presses one; ↑ from
        // the first row of the list arrives here, ↓ (or B) goes back.
        let marks_row = div()
            .flex()
            .items_center()
            .gap(u(10.))
            .children(marks.into_iter().enumerate().map(|(index, state)| {
                let focused = pane == Pane::Marks && index == mark_focus;
                let (mark, key) = (state.mark, key.clone());
                pill_button(focused, state.mark.icon(state.on), None, state.mark.tint(state.on), PillSize::MARK)
                    .id(SharedString::from(format!("watch-mark-{}", state.mark.rank())))
                    .tooltip(crate::ui::tooltip(state.label))
                    // The mark itself, not the presses that lead to it: what they
                    // would cross on the way differs with the arrangement.
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            let Some(game) = this.lib.as_ref().and_then(|lib| lib.get(&key)).cloned() else { return };
                            this.watch_focus_mark(index);
                            this.watch_press_mark(&game, mark, cx);
                            cx.notify();
                        }),
                    )
            }))
            .children(marks_label.map(|(rank, label)| {
                motion::fade_in(
                    SharedString::from(format!("watch-mark-label-{rank}")),
                    div().min_w_0().truncate().text_size(u(14.)).text_color(theme::text_muted()).child(label),
                    160,
                )
            }));

        // The card's two sides: what the title or the picked episode is, and the
        // streams it can be played from. The trailer is not a card: it is a press
        // of L3 (the left stick's click), offered in the hint bar while there is
        // one. The stills are a card of their own when there are any.
        let body = match tab {
            DetailTab::Details => {
                let mut extensions = self.watch_ext_sections(&g.key, cx);
                let mut about = div()
                    .id("console-watch-about")
                    .flex()
                    .flex_col()
                    .gap(u(20.))
                    .overflow_y_scroll()
                    .track_scroll(self.console.game.about.handle());
                about = about.children(extensions.take(Slot::Before));
                if let Some(episode) = picked.as_ref() {
                    let apart = details.as_ref().is_some_and(|details| !details.entries.is_empty());
                    about = about.child(episode_card(episode, apart, still, locale));
                }
                if let Some(overview) = overview {
                    about = about.child(
                        kit::body_text(overview).max_w(u(980.)).text_size(u(16.)).line_height(u(25.)).text_color(theme::text_primary()),
                    );
                }
                about = about.children(extensions.take(Slot::AfterOverview));
                about = about.children(extensions.take(Slot::AfterImages));
                if !lines.is_empty() {
                    let table: Vec<(SharedString, String)> = lines.iter().map(|line| (line.label.clone(), line.value.clone())).collect();
                    about = about.child(div().h(px(1.)).flex_none().bg(kit::ink(0.08))).child(facts_table(&table, columns));
                }
                about = about.children(extensions.take(Slot::AfterFacts));
                if failed {
                    about = about.child(div().text_size(u(14.)).text_color(theme::text_dim()).child(tr!("Details unavailable right now.")));
                }
                // The extensions' Focus widgets and data (F-025), by the
                // person's placement or each widget's `default_anchor`.
                about = about.children(extensions.take(Slot::End));
                about.into_any_element()
            }
            DetailTab::Streams => {
                let video = picked.as_ref().map(|episode| episode.id.clone());
                self.watch_ensure_streams(&g, video.as_deref(), cx);
                let rows = self.watch_stream_rows(&g, video.as_deref());
                let focused = pane == Pane::Card;
                let list = self.watch_streams_nav().render("console-watch-streams", &rows, focused);
                list.flex_1().min_h_0().into_any_element()
            }
            DetailTab::Images => self.watch_gallery(images, room),
            DetailTab::Community => self.watch_rail(Rail::Community, details.as_deref(), room, window),
            DetailTab::Similar => self.watch_rail(Rail::Similar, details.as_deref(), room, window),
        };

        // Each arrangement assembles the same pieces its own way: the title and
        // its marks, the list, and the details. Only one arm runs, so the pieces
        // are moved there and nowhere else.
        let page = match layout {
            // Stage: the title, its marks and its list lead; the details read
            // beside them.
            crate::fork::watch::page_config::PageStyle::Stage => div()
                .relative()
                .size_full()
                .flex()
                .gap(u(COLUMN_GAP))
                .px(u(PAGE_PAD))
                .pb(u(BOTTOM_PAD))
                .child(
                    div()
                        .flex_none()
                        .w(u(LEFT_W))
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .gap(u(14.))
                        .child(header)
                        .child(marks_row)
                        // The list is the scrolling element itself: `flex_1` +
                        // `min_h_0` on the row that owns the scroll, never on a
                        // wrapper, or the scroll area is sized by its content.
                        .child(list.flex_1().min_h_0()),
                )
                .child(self.watch_details_card(pane, Some((&tabs, active)), body)),
            // Stage Wide: a title band across the top, then two full-width cards —
            // the details and the list side by side under it.
            crate::fork::watch::page_config::PageStyle::StageWide => div()
                .relative()
                .size_full()
                .flex()
                .flex_col()
                .gap(u(18.))
                .px(u(PAGE_PAD))
                .pb(u(BOTTOM_PAD))
                .child(div().flex().items_end().gap(u(28.)).child(header).child(marks_row))
                .child(
                    div().flex().flex_1().min_h_0().gap(u(COLUMN_GAP)).child(self.watch_list_card(list)).child(self.watch_details_card(
                        pane,
                        Some((&tabs, active)),
                        body,
                    )),
                ),
            // Tabs: a compact bar, then the selected card. The actions and the
            // streams are one list inside the Streams tab; there is no list
            // beside the content.
            PageStyle::Tabs => {
                let s = kit::scale();
                let small = self.cover(key, 30. * s, 30. * self.cover_aspect * s, window.scale_factor(), 300);
                let bar = div()
                    .flex()
                    .items_center()
                    .gap(u(20.))
                    .px(u(PAGE_PAD))
                    .pt(u(24.))
                    .pb(u(10.))
                    .child(
                        div()
                            .flex_none()
                            .w(u(30.))
                            .h(u(30. * self.cover_aspect))
                            .rounded(u(6.))
                            .overflow_hidden()
                            .bg(kit::ink(0.08))
                            .children(small.map(|cover| img(cover).size_full().object_fit(ObjectFit::Cover))),
                    )
                    .child(kit::title(g.title.clone(), fitted_title(22., g.title.chars().count())).max_w(u(340.)).truncate())
                    .child(kit::tabs(&tabs, active))
                    .child(div().flex_1())
                    .child(marks_row);
                let content = if tab == DetailTab::Streams {
                    card_surface()
                        .flex_1()
                        .min_h_0()
                        .mx(u(PAGE_PAD))
                        .mb(u(BOTTOM_PAD))
                        .p(u(18.))
                        .rounded(u(PANEL_RADIUS))
                        .shadow(kit::shadow(0.5, 12., 44.))
                        .flex()
                        .flex_col()
                        .child(list.flex_1().min_h_0())
                        .into_any_element()
                } else {
                    // A flex row: the card is as tall as the page leaves it. In a
                    // plain block it grew to its content, and had nothing to scroll.
                    div()
                        .flex()
                        .flex_1()
                        .min_h_0()
                        .px(u(PAGE_PAD))
                        .pb(u(BOTTOM_PAD))
                        .child(self.watch_details_card(pane, None, body))
                        .into_any_element()
                };
                div().relative().size_full().flex().flex_col().child(bar).child(content)
            }
            // Hero: the art, the title, Play, the marks and More. The list and
            // the details wait behind More (and its Full page).
            PageStyle::Hero => {
                let primary = self.watch_play_label(&g);
                let play_key = g.key.clone();
                let play = pill_button(false, Icon::PlayArrow, Some(primary), Some(theme::accent()), PillSize::LARGE)
                    .id(SharedString::from("watch-hero-play"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let Some(game) = this.lib.as_ref().and_then(|lib| lib.get(&play_key)).cloned() else { return };
                        this.watch_primary(&game, cx);
                    }));
                let more = pill_button(false, Icon::Menu, Some(SharedString::from(tr!("More"))), None, PillSize::LARGE)
                    .id(SharedString::from("watch-hero-more"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.watch_set_more(true);
                        cx.notify();
                    }));
                let sheet = self.watch_more().then(|| {
                    let panel = self.watch_sheet(&g, details.as_deref());
                    div()
                        .absolute()
                        .inset_0()
                        .occlude()
                        .child(div().absolute().inset_0().bg(kit::ink(0.55)))
                        .child(div().absolute().right(u(PAGE_PAD)).top(u(90.)).bottom(u(40.)).flex().flex_col().child(panel))
                });
                div()
                    .relative()
                    .size_full()
                    .overflow_hidden()
                    .child(self.watch_backdrop(key, window))
                    .child(
                        div()
                            .absolute()
                            .left(u(PAGE_PAD))
                            .right(u(PAGE_PAD))
                            .top(u(120.))
                            .flex()
                            .flex_col()
                            .gap(u(16.))
                            .child(kit::title(g.title.clone(), fitted_title(56., g.title.chars().count())).line_clamp(2))
                            .child(div().text_size(u(16.)).text_color(theme::text_muted()).child(facts))
                            .children(
                                watched.as_deref().map(|line| div().text_size(u(13.)).text_color(theme::text_dim()).child(line.to_owned())),
                            )
                            .child(marks_row)
                            .child(div().flex().items_center().gap(u(14.)).child(play).child(more)),
                    )
                    .children(sheet)
            }
            // Sheet: the art behind a side sheet. The sheet holds Play, the
            // marks and Full page; the list and details wait behind it.
            PageStyle::Sheet => {
                let sheet = self.watch_sheet(&g, details.as_deref());
                div()
                    .relative()
                    .size_full()
                    .overflow_hidden()
                    .child(self.watch_backdrop(key, window))
                    .child(
                        div()
                            .absolute()
                            .left(u(PAGE_PAD))
                            .right(u(PAGE_PAD))
                            .top(u(24.))
                            .flex()
                            .items_end()
                            .gap(u(28.))
                            .child(header)
                            .child(marks_row),
                    )
                    .child(div().absolute().right(u(PAGE_PAD)).top(u(230.)).bottom(u(40.)).flex().flex_col().child(sheet))
            }
        };
        let viewer = self.watch_viewer_layer(images, window);
        page.child(self.console.game.about.driver()).children(viewer).into_any_element()
    }

    /// One of the page's two rails: the cards a source's list holds, with the pad
    /// on one of them. An empty list says so instead of drawing nothing.
    fn watch_rail(&mut self, rail: Rail, details: Option<&TitleDetails>, room: f32, window: &Window) -> AnyElement {
        let items = details.map_or(&[][..], |details| details.rail(rail));
        if items.is_empty() {
            let (title, hint) = match rail {
                Rail::Similar => (tr!("Nothing similar yet"), tr!("No source knows anything similar for this title.")),
                Rail::Community => (tr!("No recommendations yet"), tr!("Nobody has recommended a title beside this one.")),
            };
            return kit::empty(Icon::GridView, title, hint).into_any_element();
        }
        // A rail's cards are library tiles: until the reload brings their titles
        // in there is no tile to draw, and an empty box is not a card.
        let missing = items.iter().filter(|related| self.rail_key(related).is_none()).count();
        let settled = self.watch_rails_settled();
        if self.watch_rails_failed() || (settled && missing == items.len()) {
            return kit::empty(Icon::Warning, tr!("The related lists could not be loaded."), tr!("The app's log says why."))
                .into_any_element();
        }
        // Once nothing more is coming, the cards that are here are drawn.
        if missing > 0 && !settled {
            // Said once per keep, not once per frame: the reload is fast, and a
            // debug log does not need forty copies of the same line.
            if !self.watch_rails_spoke() {
                log::debug!(target: "heronite_app", "watch rails: {missing} of {} titles have no library key yet", items.len());
                self.watch_rails_say();
            }
            return kit::empty(Icon::GridView, tr!("Loading titles…"), tr!("Asking the metadata sources for related titles."))
                .into_any_element();
        }
        let (theme_w, theme_h) = self.console_tile_size();
        let shape = grid_in(room, theme_w);
        let (tile_w, tile_h) = (shape.tile, theme_h * shape.tile / theme_w);
        let titles = crate::console::look::theme().tiles.titles;
        // A tile with a bar carries the name inside it; every other card has it
        // underneath, whatever the theme does on its shelves.
        let name_room = if titles == TileTitles::Bar { 0. } else { NAME_ROOM };
        // One list for the render and for the pad: the focus count and the cards
        // drawn both read it, so they cannot disagree.
        let keyed = self.rail_cards(rail, details);
        let focus = self.watch_rail_focus(keyed.len());
        let pane = self.watch_pane();
        // A browser page, not a shelf: the theme's tiles fill the panel row
        // under row, and the panel scrolls (the right stick, or the pad moving
        // between rows). Each card is `console_tile`, so it wears the theme's
        // shape, corners, focus effect, title placement and badges like every
        // other cover on the console.
        let id = match rail {
            Rail::Similar => "console-watch-similar",
            Rail::Community => "console-watch-community",
        };
        // The rows are the width of a full one and centred in the panel (a
        // shorter last row keeps its columns), so the covers sit in the middle
        // with room on both sides for the focus's growth — a row wider than the
        // panel would push the last column's card past its right edge.
        let mut grid = div()
            .id(SharedString::from(id))
            .flex()
            .flex_col()
            .items_center()
            .gap(u(RAIL_ROW_GAP))
            .p(u(GRID_EDGE))
            .overflow_y_scroll()
            .track_scroll(self.console.game.about.handle());
        for (row, chunk) in keyed.chunks(shape.columns).enumerate() {
            let mut tiles: Vec<AnyElement> = Vec::with_capacity(chunk.len());
            for (in_row, (key, related)) in chunk.iter().enumerate() {
                let index = row * shape.columns + in_row;
                let on = pane == Pane::Card && index == focus;
                let face = self.console_tile(key, tile_w, tile_h, on, true, window);
                let name = names_card(titles, on).then(|| {
                    let name =
                        self.lib.as_ref().and_then(|lib| lib.get(key)).map_or_else(|| related.name.clone(), |game| game.title.clone());
                    // Where and how the theme's own tiles write it.
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .top(u(tile_h + if on { 12. } else { 8. }))
                        .truncate()
                        .text_size(u(14.))
                        .when(on, |d| d.font_weight(theme::W_BOLD).text_color(theme::text_primary()))
                        .when(!on, |d| d.text_color(theme::text_muted()))
                        .child(name)
                });
                tiles.push(
                    div()
                        .id(SharedString::from(format!("watch-rail-{}", related.id)))
                        .relative()
                        .flex_none()
                        .w(u(tile_w))
                        .h(u(tile_h + name_room))
                        .cursor_pointer()
                        .on_mouse_down(MouseButton::Left, self.watch_card_click(index))
                        .child(face)
                        .children(name)
                        .into_any_element(),
                );
            }
            grid = grid.child(div().flex_none().w(u(shape.line_w())).flex().gap(u(RAIL_GAP)).children(tiles));
        }
        grid.flex_1().min_h_0().into_any_element()
    }

    /// The cards of a rail the library already holds, in display order. The
    /// render, the focus count and the pad routes all read this list, so they
    /// cannot disagree about how many cards there are.
    fn rail_cards<'a>(&self, rail: Rail, details: Option<&'a TitleDetails>) -> Vec<(SharedString, &'a Related)> {
        let items = details.map_or(&[][..], |details| details.rail(rail));
        items.iter().filter_map(|related| self.rail_key(related).map(|key| (key, related))).collect()
    }

    /// The library key of a rail's card, once the reload has brought it in: a
    /// tile is drawn (and opened) by the key the library knows.
    fn rail_key(&self, related: &Related) -> Option<SharedString> {
        self.lib
            .as_ref()?
            .games
            .iter()
            .find(|game| crate::fork::watch::sources::id(game) == related.id)
            .map(|game| SharedString::from(game.key.clone()))
    }

    /// A rail's card was pressed: the title becomes a library title of its own
    /// (`{source}/opened`) and the page turns to it.
    ///
    /// The adoption is what keeps the title alive: until it happens the title is
    /// the **page's** scratch feed, and the next page's rails would take it away —
    /// which is exactly how a title opened from a rail used to vanish under the
    /// page ("This title is gone"). A press that beats the keep still works: the
    /// title is written (adopted) and the page turns when the load lands.
    fn watch_open_related(&mut self, related: &Related, cx: &mut Context<Self>) {
        if let Some(key) = self.rail_key(related) {
            log::info!(target: "heronite_app", "watch rails: opening {} ({}) at {key}", related.name, related.id);
            self.watch_adopt_related(related.clone(), false, cx);
            self.open_game_page(key, cx);
            return;
        }
        log::info!(
            target: "heronite_app",
            "watch rails: {} ({}) is not in the library yet; keeping it and opening when the load lands",
            related.name,
            related.id
        );
        self.watch_open_soon(&related.id);
        self.watch_adopt_related(related.clone(), true, cx);
    }

    /// Writes `related` as a title the person opened (`{source}/opened`), and
    /// reloads when the page is waiting for it to exist before it can turn to it.
    fn watch_adopt_related(&mut self, related: Related, reload: bool, cx: &mut Context<Self>) {
        let app = self.app_paths.clone();
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move { heronite_watch::catalog::adopt_related(&app, &related) }).await;
            this.update(cx, |this, cx| match result {
                Ok(_) => {
                    if reload {
                        this.reload(cx);
                    }
                }
                Err(error) => {
                    this.watch_take_opening();
                    log::warn!(target: "heronite_app", "watch rails: adopting the opened title failed: {error:#}");
                    this.watch_notify(tr!("Could not open that title: {error}", error = format!("{error:#}")), true, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// The title's band at the top of the left column: the cover, the title, who
    /// owns it and what the source knows, and the line about what was watched.
    /// It is the page's own header, unchanged by the panel beside it.
    fn watch_header(&mut self, key: &SharedString, g: &CollectionGame, facts: &str, watched: Option<&str>, window: &Window) -> Div {
        let s = kit::scale();
        let (cw, ch) = (136., 136. * self.cover_aspect);
        let cover = self.cover(key, cw * s, ch * s, window.scale_factor(), 300);
        let title = fitted_title(42., g.title.chars().count());
        div()
            .flex()
            .items_end()
            .gap(u(28.))
            .pt(u(64.))
            .child(
                div()
                    .flex_none()
                    .w(u(cw))
                    .h(u(ch))
                    .rounded(u(crate::console::look::tile_radius() + 2.))
                    .overflow_hidden()
                    .bg(kit::ink(0.08))
                    .border_1()
                    .border_color(kit::ink(0.12))
                    .shadow(kit::shadow(0.6, 12., 34.))
                    .children(cover.map(|cover| img(cover).size_full().object_fit(ObjectFit::Cover))),
            )
            .child(motion::enter(
                SharedString::from(format!("watch-head-{key}")),
                div()
                    .flex()
                    .flex_col()
                    .gap(u(8.))
                    .min_w_0()
                    .child(kit::title(g.title.clone(), title).line_clamp(2))
                    .child(div().text_size(u(15.)).text_color(theme::text_muted()).child(facts.to_owned()))
                    .children(watched.map(|line| div().text_size(u(13.)).text_color(theme::text_dim()).child(line.to_owned()))),
                320,
                0.,
                10.,
            ))
    }

    /// The list card beside the details in the styles that keep it as a card.
    fn watch_list_card(&self, list: Stateful<Div>) -> Div {
        card_surface()
            .w(u(WIDE_LIST_W))
            .min_h_0()
            .p(u(18.))
            .rounded(u(PANEL_RADIUS))
            .shadow(kit::shadow(0.5, 12., 44.))
            .flex()
            .flex_col()
            .child(list.flex_1().min_h_0())
    }

    /// The details card: the tab bar when it belongs inside the card, then the
    /// selected body. Tabs draws the tab bar itself, outside it.
    fn watch_details_card(&self, pane: Pane, tabs: Option<(&[SharedString], usize)>, body: AnyElement) -> Div {
        let card = card_surface()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .p(u(PANEL_PAD))
            .rounded(u(PANEL_RADIUS))
            .shadow(kit::shadow(0.5, 12., 44.))
            .flex()
            .flex_col()
            .gap(u(16.))
            .when(pane == Pane::Card, |card| card.border_color(theme::console_focus()));
        match tabs {
            Some((tabs, active)) => card.child(kit::tabs(tabs, active)).child(div().flex_1().min_h_0().flex().flex_col().child(body)),
            None => card.child(div().flex_1().min_h_0().flex().flex_col().child(body)),
        }
    }

    /// The full-page art behind Hero and Sheet, with a scrim that keeps the
    /// title and the sheet readable.
    fn watch_backdrop(&mut self, key: &SharedString, window: &Window) -> Div {
        let (w, h) = ((kit::vw() - PAGE_PAD * 2.).max(320.), 900.);
        let art = self.console_wide_art(key, w, h, 200, window);
        div().absolute().inset_0().bg(kit::ink(0.05)).children(art.map(|art| img(art).size_full().object_fit(ObjectFit::Cover))).child(
            div().absolute().inset_0().bg(linear_gradient(
                180.,
                linear_color_stop(kit::ink(0.12), 0.),
                linear_color_stop(kit::ink(0.82), 1.),
            )),
        )
    }

    /// A press on one of the marks, or the R3 shortcut: the watchlist's own, and
    /// A's for whichever mark has the focus.
    fn watch_press_mark(&mut self, game: &CollectionGame, mark: Mark, cx: &mut Context<Self>) {
        match mark.flag() {
            Some(flag) => self.watch_toggle_personal(game, flag, cx),
            None => self.watch_toggle_watched(game, cx),
        }
    }
}

impl CollectionView {
    /// The main button's word: for a series, with the episode it starts.
    fn watch_play_label(&self, game: &CollectionGame) -> SharedString {
        let (label, icon) = self.primary_state(game);
        if icon != Icon::PlayArrow {
            return label.into();
        }
        let Some((episode, goes_on)) = self.watch_up_next(&game.key) else { return label.into() };
        let apart = self.watch_details(&game.key).is_some_and(|details| !details.entries.is_empty());
        play_label(&episode_code(&episode, apart), goes_on)
    }

    /// The page's rows: Play, then for a series the season row and that
    /// season's episodes. The marks and the streams are not rows: the marks are
    /// the icons above the list, and the streams are the card's second tab.
    /// The page's rows: the title's own (Play, the season and episode picker),
    /// then one row per console widget an extension offers for it, which opens
    /// the widget's surface over the page.
    fn watch_rows(&mut self, game: &CollectionGame, details: Option<&TitleDetails>, locale: DateLocale) -> Vec<Row> {
        let mut rows = self.watch_title_rows(game, details, locale);
        rows.extend(self.console_widget_rows());
        rows
    }

    /// The title's own rows, without the extensions'.
    fn watch_title_rows(&mut self, game: &CollectionGame, details: Option<&TitleDetails>, locale: DateLocale) -> Vec<Row> {
        // A title no source here has: one line, and nothing that pretends it can
        // play or be marked (there is no local record to mark).
        if crate::fork::watch::sources::imported(game) {
            return vec![Row::info("watch-unavailable", tr!("Playback"), not_present())];
        }
        let (label, icon) = (self.watch_play_label(game), self.primary_state(game).1);
        let mut rows = vec![Row::action("primary", label).icon(icon)];
        // The local record: a series' per-episode states. A film's streams are
        // the card's second tab, and its mark is the tick of the icon row.
        let progress = heronite_watch::progress::local(&self.app_paths, &game.runner, crate::fork::watch::sources::id(game));
        // A show whose seasons are titles of their own (anime): the switch turns
        // the page, so it stays while the next season's episodes load, and on a
        // season that has none yet.
        let entries = self.watch_show_entries(crate::fork::watch::sources::id(game), details);
        let apart = !entries.is_empty();
        if apart {
            let options = entries.iter().map(|entry| season_label(entry.season, entry.part).into()).collect();
            let here = entries.iter().position(|entry| entry.card.id == crate::fork::watch::sources::id(game)).unwrap_or(0);
            rows.push(Row::choice("season", tr!("Season"), options, here));
        }
        let Some(details) = details.filter(|details| !details.episodes.is_empty()) else {
            return rows;
        };
        // Everything out was watched: the way on is the show's next season.
        if progress.as_ref().is_some_and(|progress| heronite_watch::continuing::caught_up(progress, details)) {
            if let Some(next) = season_after(&entries, crate::fork::watch::sources::id(game)) {
                let label = tr!("Next: {title}", title = season_label(next.season, next.part));
                rows.push(Row::action(NEXT_SEASON, label).icon(Icon::PlayArrow));
            }
        }
        let selection = self.watch_ensure_selection(&game.key, details);
        let seasons = details.seasons();
        let season = seasons.get(selection.season).copied().unwrap_or(1);
        if !apart {
            let options = seasons.iter().map(|number| season_label(*number, None).into()).collect();
            rows.push(Row::choice("season", tr!("Season"), options, selection.season));
        }
        if details.episodes.len() > 1 {
            rows.push(Row::toggle(AUTOPLAY, tr!("Autoplay the next episode"), self.watch_autoplay()));
        }
        // A tick means this episode was finished, taken from the per-episode
        // records: the resume pointer only says where playback starts, so it
        // cannot stand for "watched" (it moves to the next episode the moment
        // that one is opened).
        let episodes = progress.map(|progress| progress.episodes).unwrap_or_default();
        let resuming = self.watch_resume().map(str::to_owned);
        for (index, episode) in details.episodes_of(season).enumerate() {
            // By the video id, then by season and number: an imported episode is
            // keyed the second way, a played one the first.
            let state = episodes
                .get(episode.id.as_str())
                .or_else(|| episodes.values().find(|record| record.season == Some(season) && record.number == Some(episode.number)))
                .map_or(WatchedState::Unwatched, |record| record.state());
            let resuming = resuming.as_deref() == Some(episode.id.as_str());
            rows.push(episode_row(episode, index, state, resuming, apart, locale));
        }
        rows
    }

    /// Puts the pad on the list's Play.
    pub(in crate::collection) fn watch_focus_play(&mut self) {
        self.console.game.list.focus = 0;
        self.console.game.list.reveal_focus();
    }

    /// An episode of `key` played to its end: the page goes on to the next one,
    /// with the pad on Play, or to the row of the show's next season. With
    /// autoplay on the next episode counts down to its start, unless the play was
    /// stopped (`may_start`); a season never starts by itself.
    pub(in crate::collection) fn watch_after_the_end(&mut self, key: &str, may_start: bool, cx: &mut Context<Self>) {
        let Some(game) = self.lib.as_ref().and_then(|lib| lib.get(key)).cloned() else { return };
        let Some(details) = self.watch_details(key).filter(|details| !details.episodes.is_empty()) else { return };
        let id = crate::fork::watch::sources::id(&game);
        let Some(progress) = heronite_watch::progress::local(&self.app_paths, &game.runner, id) else { return };
        if heronite_watch::continuing::caught_up(&progress, &details) {
            let entries = self.watch_show_entries(id, Some(&details));
            if let Some(next) = season_after(&entries, id) {
                self.console.game.list.focus = SEASON_ROW + 1;
                self.console.game.list.reveal_focus();
                let season = season_label(next.season, next.part);
                self.watch_notify(tr!("Season finished. Next: {season}", season = season), false, cx);
            }
            return;
        }
        let next = heronite_watch::continuing::opens_on(&progress, &details);
        let Some(episode) = next.as_deref().and_then(|video| details.episode_with_id(video)) else { return };
        // The record still points at what just played when nothing follows it.
        if progress.video_id.as_deref() == Some(episode.id.as_str()) {
            return;
        }
        let label = episode_label(episode);
        self.watch_go_on_to(key, &details, episode.id.clone());
        self.watch_focus_play();
        if may_start && self.watch_count_down_to(&game, &episode.id, &label, cx) {
            return;
        }
        self.watch_notify(tr!("Next: {title}", title = label), false, cx);
    }

    /// ◀ ▶ on the season row. A show's season that is a title of its own opens
    /// that title, with the pad left where it is; the others are this title's.
    fn watch_change_season(&mut self, game: &CollectionGame, index: usize, cx: &mut Context<Self>) {
        let id = crate::fork::watch::sources::id(game);
        let details = self.watch_details(&game.key);
        let entries = self.watch_show_entries(id, details.as_deref());
        if !entries.is_empty() {
            if let Some(entry) = entries.get(index).filter(|entry| entry.card.id != id) {
                self.watch_turn_in_place(&entry.card.id);
                self.watch_open_related(&entry.card, cx);
            }
        } else if let Some(details) = details {
            self.watch_pick_season(&game.key, &details, index);
            self.watch_forget_streams();
        }
        cx.notify();
    }

    /// The sheet's rows: the primary action, the three marks, a series' autoplay and
    /// Full page.
    fn watch_sheet_rows(&mut self, game: &CollectionGame, details: Option<&TitleDetails>) -> Vec<Row> {
        let mut rows = if crate::fork::watch::sources::imported(game) {
            vec![Row::info("watch-unavailable", tr!("Playback"), not_present())]
        } else {
            let (label, icon) = (self.watch_play_label(game), self.primary_state(game).1);
            let mut rows = vec![Row::action("primary", label).icon(icon)];
            let progress = heronite_watch::progress::local(&self.app_paths, &game.runner, crate::fork::watch::sources::id(game));
            let picked = details.and_then(|details| {
                let selection = self.watch_ensure_selection(&game.key, details);
                picked_episode(details, selection)
            });
            let watched_on = watched_mark(
                crate::fork::watch::sources::imported(game),
                progress.as_ref(),
                picked.map(|episode| Picked { id: episode.id.as_str(), season: episode.season, number: episode.number }),
                crate::fork::watch::sources::kind(game),
            );
            for state in self.watch_marks(game, watched_on, picked) {
                let id = match state.mark {
                    Mark::Watched => "sheet:watched",
                    Mark::Watchlist => "sheet:watchlist",
                    Mark::Favourite => "sheet:favourite",
                };
                rows.push(Row::action(id, state.label.clone()).icon(state.mark.icon(state.on)));
            }
            rows
        };
        if details.is_some_and(|details| details.episodes.len() > 1) {
            rows.push(Row::toggle(AUTOPLAY, tr!("Autoplay the next episode"), self.watch_autoplay()));
        }
        // An extension's console widget for this title, above "Full page".
        rows.extend(self.console_widget_rows());
        rows.push(Row::action("full", tr!("Full page")).icon(Icon::OpenInNew));
        rows
    }

    /// The sheet's panel: its rows in a card, focused whenever it is on screen.
    fn watch_sheet(&mut self, game: &CollectionGame, details: Option<&TitleDetails>) -> Div {
        let rows = self.watch_sheet_rows(game, details);
        let list = self.watch_sheet_nav().render("console-watch-sheet", &rows, true);
        card_surface()
            .w(u(460.))
            .min_h_0()
            .p(u(18.))
            .rounded(u(PANEL_RADIUS))
            .shadow(kit::shadow(0.6, 12., 44.))
            .flex()
            .flex_col()
            .child(list.flex_1().min_h_0())
    }

    /// A on one of the sheet's rows.
    fn watch_press_sheet(&mut self, game: &CollectionGame, id: &str, cx: &mut Context<Self>) {
        match id {
            "primary" => {
                self.watch_primary(game, cx);
            }
            "sheet:watched" => self.watch_toggle_watched(game, cx),
            "sheet:watchlist" => self.watch_toggle_personal(game, Flag::Watchlist, cx),
            "sheet:favourite" => self.watch_toggle_personal(game, Flag::Favourite, cx),
            "full" => {
                self.watch_set_full(true);
                cx.notify();
            }
            _ => {
                // An extension's widget row from the sheet.
                self.run_ext_game_row(game, id, cx);
            }
        }
    }

    /// A on a row of the list: Play starts the best of the picked title or
    /// episode, an episode row starts that episode's, and anything else is an
    /// extension's (a console widget opens, a game-menu item runs).
    fn watch_press_row(&mut self, game: &CollectionGame, id: &str, cx: &mut Context<Self>) {
        if id == "primary" {
            self.watch_primary(game, cx);
            return;
        }
        if id == NEXT_SEASON {
            let entries = self.watch_show_entries(crate::fork::watch::sources::id(game), None);
            if let Some(next) = season_after(&entries, crate::fork::watch::sources::id(game)) {
                self.watch_open_related(&next.card, cx);
            }
            return;
        }
        if let Some(index) = id.strip_prefix("episode:").and_then(|index| index.parse::<usize>().ok()) {
            self.watch_press_episode(game, index, cx);
            return;
        }
        // The extensions' rows: `run_ext_game_row` runs the one whose id it is,
        // and does nothing for an id it does not know.
        self.run_ext_game_row(game, id, cx);
    }

    /// A on an episode: it becomes the pick and its best stream starts at once.
    fn watch_press_episode(&mut self, game: &CollectionGame, index: usize, cx: &mut Context<Self>) {
        let Some(details) = self.watch_details(&game.key) else { return };
        let selection = self.watch_ensure_selection(&game.key, &details);
        let picked = Selection { season: selection.season, episode: index };
        let Some(episode) = picked_episode(&details, picked) else { return };
        let video = episode.id.clone();
        self.watch_pick_episode(&game.key, picked);
        self.watch_play_episode(game, &video, cx);
    }

    /// A 16:9 still from its URL, once loaded (the loader caches it by size).
    fn episode_still(&mut self, url: &str, w: f32, h: f32, scale: f32) -> Option<ImageSource> {
        let (pw, ph) = ((w * scale).round() as u32, (h * scale).round() as u32);
        let id: SharedString = format!("still:{url}:{pw}x{ph}").into();
        let chain = ImageRef::Url(url.to_owned());
        self.images.get_or_request(&id, || vec![chain], pw, ph, Variant::Cover, 200).map(ImageSource::Render)
    }

    pub(super) fn watch_page_pad(&mut self, key: &SharedString, pad: Pad, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(game) = self.lib.as_ref().and_then(|lib| lib.get(key)).cloned() else { return false };
        let details = self.watch_details(key);
        let images = details.as_ref().map_or(0, |details| details.images.len());
        let tab = self.watch_tab_for(images);
        // An open still has every press until it closes.
        if self.watch_viewer_pad(images, pad, cx) {
            return true;
        }
        // L3 (the left stick's click) is the trailer's: the hint bar says
        // "Play trailer" while the title has one, and this is the press it
        // promises. X keeps what it does on the list — it starts the title —
        // and Y keeps the list's search, so no two presses trade places. A
        // title with no trailer answers the press itself (`watch_play_trailer`).
        if trailer_press(pad) {
            self.watch_play_trailer(&game, cx);
            return true;
        }
        // R3 (the right stick's click) is the watchlist's, from anywhere on the
        // page: the hint bar names it (`watch_later_hint`), and this is the
        // press that promise takes. The shelf flags are local snapshots, not a
        // record of something played, so a title only a provider knows is marked
        // like any other — and a title that can be played here keeps its page
        // beside the flag (`docs/WATCH.md`).
        if watch_later_press(pad) {
            self.watch_toggle_personal(&game, Flag::Watchlist, cx);
            return true;
        }
        let page_style = self.watch_style();
        let home = home_pane(page_style);
        if matches!(page_style, PageStyle::Hero | PageStyle::Sheet) {
            return self.watch_compact_pad(&game, page_style, pad, cx);
        }
        if page_style == PageStyle::Tabs {
            if matches!(pad, Pad::LB | Pad::RB) {
                let next = self.watch_switch_tab(pad == Pad::RB, images, cx);
                self.watch_focus_pane(if next == DetailTab::Streams { Pane::List } else { Pane::Card });
                self.console.game.about.reset();
                if next == DetailTab::Streams {
                    let video = self.watch_picked_video(&game);
                    self.watch_ensure_streams(&game, video.as_deref(), cx);
                }
                cx.notify();
                return true;
            }
            if tab == DetailTab::Streams {
                return self.watch_tabs_streams_pad(&game, pad, cx);
            }
            if self.watch_pane() == Pane::List {
                self.watch_focus_pane(Pane::Card);
            }
            if self.watch_pane() == Pane::Card && pad == Pad::Left && !tab.is_grid() {
                self.watch_show_streams(&game, cx);
                return true;
            }
        }
        // LB / RB: the card beside this one, with the pad where that card
        // expects it.
        if matches!(pad, Pad::LB | Pad::RB) {
            let tab = self.watch_switch_tab(pad == Pad::RB, images, cx);
            // The panel is one scroller shared by the cards: each one opens at
            // its top.
            self.console.game.about.reset();
            if tab == DetailTab::Streams {
                let video = self.watch_picked_video(&game);
                self.watch_ensure_streams(&game, video.as_deref(), cx);
            }
            cx.notify();
            return true;
        }
        let locale = DateLocale::current();
        let picked_video = self.watch_picked_video(&game);
        // Every card but the streams scrolls with the right stick (and the wheel)
        // whichever side has the focus, and the details with ↑ ↓ too while the
        // card holds it: a grid's ↑ ↓ move along its cards.
        if tab != DetailTab::Streams {
            let step = f32::from(u(120.));
            let on_card = tab == DetailTab::Details && self.watch_pane() == Pane::Card;
            // Tabs has no list to leave for: ↑ from the top reaches the marks.
            if on_card && home == Pane::Card && pad == Pad::Up && self.console.game.about.handle().offset().y >= px(-1.) {
                self.watch_focus_pane(Pane::Marks);
                cx.notify();
                return true;
            }
            if matches!(pad, Pad::ScrollUp | Pad::ScrollDown) || (on_card && matches!(pad, Pad::Up | Pad::Down)) {
                let down = matches!(pad, Pad::Down | Pad::ScrollDown);
                self.console.game.about.by(if down { step } else { -step });
                return true;
            }
        }
        // The marks row: ◀ ▶ move along it, A presses the mark, ↓ (or B) leaves
        // it for the list. Nothing under it runs while it has the pad.
        if self.watch_pane() == Pane::Marks {
            // The row's shape, not its contents: a press moves along the marks
            // the page drew, and `drawn` is what the render last put there — the
            // same predicate, so a press cannot land on a neighbour of the icon
            // it shows. No record is read here: a press costs no disk.
            let drawn = self.watch_drawn().is_some();
            let len = marks_len(drawn);
            let focus = self.watch_mark_focus(len);
            return match pad {
                Pad::Left => {
                    self.watch_move_mark(false, len);
                    cx.notify();
                    true
                }
                Pad::Right => {
                    self.watch_move_mark(true, len);
                    cx.notify();
                    true
                }
                Pad::A => {
                    if let Some(mark) = mark_at(focus, drawn) {
                        self.watch_press_mark(&game, mark, cx);
                    }
                    cx.notify();
                    true
                }
                // X starts the title from this row too: the hint bar promises it.
                Pad::X => {
                    self.watch_primary(&game, cx);
                    true
                }
                Pad::Down | Pad::B => {
                    self.watch_focus_pane(home);
                    cx.notify();
                    true
                }
                _ => true,
            };
        }
        if self.watch_pane() == Pane::Card {
            // A grid (the stills, or a rail): ◀ ▶ ↑ ↓ walk its cards and A opens
            // the one the pad is on.
            if tab.is_grid() {
                let keyed = if tab.is_rail() { self.rail_cards(rail_of(tab), details.as_deref()) } else { Vec::new() };
                let (len, want) = if tab.is_rail() { (keyed.len(), self.console_tile_size().0) } else { (images, gallery::PICTURE_W) };
                let focus = self.watch_rail_focus(len);
                let columns = grid_in(panel_room(page_style, window), want).columns;
                return match pad {
                    Pad::A => {
                        if let Some(index) = rail_press(len, focus) {
                            match keyed.get(index) {
                                Some((_, related)) => self.watch_open_related(related, cx),
                                None => self.watch_view_image(Some(index)),
                            }
                        }
                        cx.notify();
                        true
                    }
                    Pad::X => {
                        self.watch_primary(&game, cx);
                        true
                    }
                    // In Tabs the card is the page: B leaves it.
                    Pad::B if home == Pane::Card => false,
                    Pad::B => {
                        self.watch_focus_pane(home);
                        cx.notify();
                        true
                    }
                    Pad::Left | Pad::Right | Pad::Up | Pad::Down => {
                        match crate::collection::watch_playback::rail_step(focus, columns, len, pad) {
                            Some(next) => {
                                self.watch_set_rail(next);
                                // The row the pad is on stays in view.
                                self.console.game.about.go(motion::Goal::Reveal { ix: next / columns, margin: 2. * GRID_EDGE });
                            }
                            // The grid's edge goes back to the title's list; Tabs
                            // has none, and its marks are above.
                            None if home == Pane::List => self.watch_focus_pane(Pane::List),
                            None if pad == Pad::Up => self.watch_focus_pane(Pane::Marks),
                            None => {}
                        }
                        cx.notify();
                        true
                    }
                    _ => false,
                };
            }
            return match tab {
                DetailTab::Details => match pad {
                    Pad::Left => {
                        self.watch_focus_pane(Pane::List);
                        cx.notify();
                        true
                    }
                    Pad::X => {
                        self.watch_primary(&game, cx);
                        true
                    }
                    Pad::B => self.watch_leave_full(cx),
                    _ => false,
                },
                DetailTab::Images | DetailTab::Community | DetailTab::Similar => false,
                DetailTab::Streams => {
                    self.watch_ensure_streams(&game, picked_video.as_deref(), cx);
                    let rows = self.watch_stream_rows(&game, picked_video.as_deref());
                    match self.watch_streams_nav().on_pad(as_row_step(pad), &rows) {
                        Outcome::Activate(id) => {
                            if let Some(index) = id.strip_prefix("stream:").and_then(|index| index.parse::<usize>().ok()) {
                                self.watch_play_stream(&game, index, cx);
                            }
                            cx.notify();
                            true
                        }
                        // ◀ leaves the streams for the episode list.
                        Outcome::Edge(Pad::Left) => {
                            self.watch_focus_pane(Pane::List);
                            cx.notify();
                            true
                        }
                        Outcome::Moved | Outcome::Edge(_) | Outcome::Changed(..) => {
                            cx.notify();
                            true
                        }
                        Outcome::Ignored => match pad {
                            Pad::X => {
                                self.watch_primary(&game, cx);
                                true
                            }
                            Pad::B => self.watch_leave_full(cx),
                            _ => false,
                        },
                    }
                }
            };
        }
        // The list has the focus: it navigates, and ▶ reaches the card when the
        // row has no value of its own (the season row keeps it for ◀ ▶).
        let rows = self.watch_rows(&game, details.as_deref(), locale);
        // The wheel moves the list only here, beside the streams: over the other
        // cards it has scrolled them already.
        let wheel = matches!(pad, Pad::ScrollUp | Pad::ScrollDown);
        match self.console.game.list.on_pad(as_row_step(pad), &rows) {
            // It stops at the ends instead of leaving the list.
            Outcome::Edge(_) if wheel => true,
            Outcome::Activate(id) => {
                self.watch_press_row(&game, &id, cx);
                cx.notify();
                true
            }
            Outcome::Changed(id, Value::Toggle(on)) if id.as_ref() == AUTOPLAY => {
                self.watch_set_autoplay(on, cx);
                true
            }
            Outcome::Changed(id, Value::Choice { index, .. }) if id.as_ref() == "season" => {
                self.watch_change_season(&game, index, cx);
                true
            }
            // ↑ on the first row: the marks above it. Every title has the two
            // shelf flags, so the row is always there to reach.
            Outcome::Edge(Pad::Up) => {
                self.watch_focus_pane(Pane::Marks);
                cx.notify();
                true
            }
            Outcome::Edge(Pad::Right) => {
                self.watch_focus_pane(Pane::Card);
                cx.notify();
                true
            }
            Outcome::Moved | Outcome::Edge(_) | Outcome::Changed(..) => {
                cx.notify();
                true
            }
            Outcome::Ignored => match pad {
                Pad::X => {
                    self.watch_primary(&game, cx);
                    true
                }
                Pad::B => self.watch_leave_full(cx),
                _ => false,
            },
        }
    }

    /// Tabs, Streams tab: the actions and the streams are one list.
    fn watch_tabs_streams_pad(&mut self, game: &CollectionGame, pad: Pad, cx: &mut Context<Self>) -> bool {
        if self.watch_pane() == Pane::Marks {
            let drawn = self.watch_drawn().is_some();
            let len = marks_len(drawn);
            let focus = self.watch_mark_focus(len);
            return match pad {
                Pad::Left => {
                    self.watch_move_mark(false, len);
                    cx.notify();
                    true
                }
                Pad::Right => {
                    self.watch_move_mark(true, len);
                    cx.notify();
                    true
                }
                Pad::A => {
                    if let Some(mark) = mark_at(focus, drawn) {
                        self.watch_press_mark(game, mark, cx);
                    }
                    cx.notify();
                    true
                }
                Pad::X => {
                    self.watch_primary(game, cx);
                    true
                }
                Pad::Down | Pad::B => {
                    self.watch_focus_pane(Pane::List);
                    cx.notify();
                    true
                }
                _ => true,
            };
        }
        let details = self.watch_details(&game.key);
        let video = self.watch_picked_video(game);
        self.watch_ensure_streams(game, video.as_deref(), cx);
        let locale = DateLocale::current();
        let mut rows = self.watch_rows(game, details.as_deref(), locale);
        rows.extend(self.watch_stream_rows(game, video.as_deref()));
        let wheel = matches!(pad, Pad::ScrollUp | Pad::ScrollDown);
        match self.console.game.list.on_pad(as_row_step(pad), &rows) {
            Outcome::Edge(_) if wheel => true,
            Outcome::Activate(id) => {
                if let Some(index) = id.strip_prefix("stream:").and_then(|index| index.parse::<usize>().ok()) {
                    self.watch_play_stream(game, index, cx);
                } else {
                    self.watch_press_row(game, &id, cx);
                }
                cx.notify();
                true
            }
            Outcome::Changed(id, Value::Toggle(on)) if id.as_ref() == AUTOPLAY => {
                self.watch_set_autoplay(on, cx);
                true
            }
            Outcome::Changed(id, Value::Choice { index, .. }) if id.as_ref() == "season" => {
                self.watch_change_season(game, index, cx);
                true
            }
            Outcome::Edge(Pad::Up) => {
                self.watch_focus_pane(Pane::Marks);
                cx.notify();
                true
            }
            Outcome::Edge(Pad::Right) => true,
            Outcome::Moved | Outcome::Edge(_) | Outcome::Changed(..) => {
                cx.notify();
                true
            }
            Outcome::Ignored => match pad {
                Pad::X => {
                    self.watch_primary(game, cx);
                    true
                }
                _ => false,
            },
        }
    }

    /// Hero and Sheet: the compact page has no list or details; the sheet's
    /// rows are the whole navigation.
    fn watch_compact_pad(&mut self, game: &CollectionGame, style: PageStyle, pad: Pad, cx: &mut Context<Self>) -> bool {
        let details = self.watch_details(&game.key);
        let sheet_open = style == PageStyle::Sheet || (style == PageStyle::Hero && self.watch_more());
        if sheet_open {
            let rows = self.watch_sheet_rows(game, details.as_deref());
            return match self.watch_sheet_nav().on_pad(as_row_step(pad), &rows) {
                // Scrolling past the sheet's end reaches what is under it.
                Outcome::Edge(Pad::Down) if pad == Pad::ScrollDown => {
                    self.watch_set_full(true);
                    cx.notify();
                    true
                }
                Outcome::Activate(id) => {
                    self.watch_press_sheet(game, &id, cx);
                    cx.notify();
                    true
                }
                Outcome::Changed(id, Value::Toggle(on)) if id.as_ref() == AUTOPLAY => {
                    self.watch_set_autoplay(on, cx);
                    true
                }
                Outcome::Edge(Pad::B) => self.sheet_back(style, cx),
                Outcome::Ignored if pad == Pad::B => self.sheet_back(style, cx),
                Outcome::Ignored if pad == Pad::Y && style == PageStyle::Hero => {
                    self.watch_set_more(false);
                    cx.notify();
                    true
                }
                Outcome::Moved | Outcome::Edge(_) | Outcome::Changed(..) | Outcome::Ignored => {
                    cx.notify();
                    true
                }
            };
        }
        // Hero, More closed: the marks, Play and More.
        if self.watch_pane() != Pane::Marks {
            self.watch_focus_pane(Pane::Marks);
        }
        let drawn = self.watch_drawn().is_some();
        let len = marks_len(drawn);
        let focus = self.watch_mark_focus(len);
        match pad {
            Pad::Left => {
                self.watch_move_mark(false, len);
                cx.notify();
                true
            }
            Pad::Right => {
                self.watch_move_mark(true, len);
                cx.notify();
                true
            }
            Pad::A => {
                if let Some(mark) = mark_at(focus, drawn) {
                    self.watch_press_mark(game, mark, cx);
                }
                cx.notify();
                true
            }
            Pad::X => {
                self.watch_primary(game, cx);
                true
            }
            // The title's art has nothing to scroll: the page under it does.
            Pad::ScrollDown => {
                self.watch_set_full(true);
                cx.notify();
                true
            }
            Pad::Y | Pad::Down => {
                self.watch_set_more(true);
                cx.notify();
                true
            }
            Pad::B => false,
            _ => true,
        }
    }

    /// B on the "Full page" of Hero or Sheet goes back to that arrangement; on
    /// any other page it is the shell's (`false`), which leaves the title.
    fn watch_leave_full(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.watch_full() {
            return false;
        }
        self.watch_set_full(false);
        cx.notify();
        true
    }

    /// B in Hero's More or on Sheet: close the overlay, or leave the page.
    fn sheet_back(&mut self, style: PageStyle, cx: &mut Context<Self>) -> bool {
        if style == PageStyle::Hero && self.watch_more() {
            self.watch_set_more(false);
            cx.notify();
            true
        } else {
            false
        }
    }

    /// The page's hint bar: what A, the bumpers, X, L3 and R3 do on the card
    /// shown. X starts the title, as it does on the list; L3 is the trailer while
    /// the title has one, and R3 adds the title to the watchlist. Each press and
    /// its label come from one function, so they cannot disagree.
    pub(super) fn watch_page_hints(&self, key: &SharedString) -> Vec<Hint> {
        let primary = self.lib.as_ref().and_then(|lib| lib.get(key)).map_or_else(|| tr!("Play").into(), |game| self.watch_play_label(game));
        let has_trailer = self.watch_details(key).is_some_and(|details| !details.trailers.is_empty());
        // On a grid, A opens the card the pad is on rather than selecting a row.
        let primary_hint = if self.watch_tab().is_grid() { tr!("Open") } else { tr!("Select") };
        let style = self.watch_style();
        let mut hints = match style {
            PageStyle::Hero | PageStyle::Sheet => vec![hint(Btn::A, primary_hint), hint(Btn::X, primary)],
            PageStyle::Tabs => vec![hint(Btn::A, primary_hint), hint(Btn::Bumpers, tr!("Tabs")), hint(Btn::X, primary)],
            _ => vec![
                hint(Btn::A, primary_hint),
                hint(Btn::LeftRight, tr!("Panels")),
                hint(Btn::Bumpers, tr!("Tabs")),
                hint(Btn::X, primary),
            ],
        };
        if style == PageStyle::Hero && !self.watch_more() {
            hints.push(hint(Btn::Y, tr!("More")));
        }
        hints.extend(trailer_hint(has_trailer));
        hints.extend(watch_later_hint());
        hints.push(hint(Btn::B, tr!("Back")));
        if !matches!(style, PageStyle::Hero | PageStyle::Sheet) {
            hints.push(hint(Btn::Start, tr!("Menu")));
        }
        hints
    }
}

/// "Continue S2E5", or "Play S1E1" for an episode that is not a continuation.
fn play_label(episode: &str, goes_on: bool) -> SharedString {
    if goes_on {
        tr!("Continue {episode}", episode = episode).into()
    } else {
        tr!("Play {episode}", episode = episode).into()
    }
}

/// The hint bar's L3: the press it names is the one `trailer_press` takes, so
/// the label and what it does cannot drift apart.
const TRAILER_BTN: Btn = Btn::L3;

/// The hint bar's L3, when the title has a trailer to watch: the press plays it
/// in mpv instead of the stream. No trailer, no hint — the press itself is what
/// says there is none (`watch_play_trailer`).
fn trailer_hint(has_trailer: bool) -> Option<Hint> {
    has_trailer.then(|| hint(TRAILER_BTN, tr!("Play trailer")))
}

/// Whether `pad` is the trailer's press: the click of the left stick, never the
/// primary's X (that one starts the title, as it does on the list) and never Y
/// (the list keeps it for the search). The title's own state says what the press
/// does — play the trailer, or answer that there is none — so the press is the
/// same on the page and on the covers, even before the details are in hand.
fn trailer_press(pad: Pad) -> bool {
    pad == Pad::L3
}

/// The hint bar's R3: the watch-later press, named as `watch_later_press` takes
/// it, so the label and what it does cannot drift apart.
const WATCH_LATER_BTN: Btn = Btn::R3;

/// The hint bar's R3: the press adds the title to (or takes it from) the
/// watchlist. Every title has the flag — a title only a provider knows is kept
/// as the snapshot its card shows — so the hint is always offered.
fn watch_later_hint() -> Option<Hint> {
    Some(hint(WATCH_LATER_BTN, tr!("Watch later")))
}

/// Whether `pad` is the watch-later press: the click of the right stick, never
/// the left one (that is the trailer's).
fn watch_later_press(pad: Pad) -> bool {
    pad == kit::btn_pad(WATCH_LATER_BTN)
}

#[cfg(test)]
mod tests {
    use super::sections::episode::{episode_code, episode_desc, episode_name};
    use super::*;
    use heronite_i18n::trn;
    use heronite_watch::metadata::Episode;
    // `gpui_kit::*` brings gpui's `test` macro into scope.
    use core::prelude::v1::test;

    fn matrix() -> TitleDetails {
        TitleDetails {
            name: "The Matrix".into(),
            year: Some("1999".into()),
            runtime: Some("136 min".into()),
            rating: Some("8.7".into()),
            released: Some("1999-03-31".into()),
            genres: vec!["Action".into(), "Sci-Fi".into()],
            directors: vec!["Lana Wachowski".into(), "Lilly Wachowski".into()],
            writers: vec!["Lilly Wachowski".into()],
            cast: vec!["Keanu Reeves".into(), "Carrie-Anne Moss".into()],
            countries: vec!["United States".into()],
            awards: Some("Won 4 Oscars.".into()),
            ..TitleDetails::default()
        }
    }

    #[test]
    fn the_header_names_where_the_title_comes_from_and_what_the_source_knows() {
        assert_eq!(facts_line(&["Cinemeta"], Some(&matrix()), None), "Cinemeta · 1999 · 136 min · IMDb 8.7");
        assert_eq!(
            facts_line(&["Cinemeta", "Stremio"], Some(&matrix()), None),
            "Cinemeta · Stremio · 1999 · 136 min · IMDb 8.7",
            "the stream source follows the catalogue once a stream is known"
        );
        assert_eq!(facts_line(&["Stremio"], None, Some("1999")), "Stremio · 1999");
        let scored = TitleDetails { rating_source: Some("AniList".into()), ..matrix() };
        assert!(facts_line(&["AniList"], Some(&scored), None).ends_with("AniList 8.7"), "a score says whose it is");
        assert_eq!(facts_line(&["Cinemeta"], None, None), "Cinemeta");
    }

    #[test]
    fn the_card_lists_the_films_people_and_no_game_row() {
        let lines = detail_lines(Some(&matrix()), &[], DateLocale::MonthFirst);
        let labels: Vec<&str> = lines.iter().map(|line| line.label.as_ref()).collect();
        assert_eq!(labels, ["Directed by", "Written by", "Starring", "Released", "Runtime", "Rating", "Genres", "Country", "Awards"]);
        assert_eq!(lines[0].value, "Lana Wachowski, Lilly Wachowski");
        assert_eq!(lines[3].value, "3/31/1999", "the released date follows the library's locale");
        for game in ["Playtime", "Last Played", "Installed", "Folders", "Steam tags", "Series"] {
            assert!(!labels.contains(&game), "{game} is not a film fact");
        }
    }

    fn episode(season: u32, number: u32, name: &str) -> Episode {
        Episode {
            id: format!("tt0944947:{season}:{number}"),
            season,
            number,
            name: name.into(),
            thumbnail: Some(format!("https://episodes.metahub.space/tt0944947/{season}/{number}/w780.jpg")),
            released: Some(format!("2011-0{season}-1{number}")),
            ..Episode::default()
        }
    }

    fn series() -> TitleDetails {
        TitleDetails {
            kind: "series".into(),
            series_status: Some("Ended".into()),
            episodes: vec![episode(1, 1, "Winter Is Coming"), episode(1, 2, "The Kingsroad"), episode(2, 1, "The North Remembers")],
            ..matrix()
        }
    }

    #[test]
    fn a_series_adds_its_status_and_counts() {
        let details = series();
        let lines = detail_lines(Some(&details), &[], DateLocale::MonthFirst);
        let value = |label: &str| lines.iter().find(|line| line.label == label).map(|line| line.value.as_str());
        assert_eq!(value("Status"), Some("Ended"));
        assert_eq!(value("Seasons"), Some("2"));
        assert_eq!(value("Episodes"), Some("3"));
        assert_eq!(value("Episode runtime"), Some("136 min"), "a show's length is one episode's");
        assert_eq!(value("Time to binge"), Some("6h 48m"), "three episodes at 136 min");
        assert_eq!(value("Runtime"), None, "a show never says a whole runtime");
    }

    #[test]
    fn the_picker_names_each_episode_of_the_chosen_season() {
        let details = series();
        let selection = Selection { season: 0, episode: 1 };
        let picked = picked_episode(&details, selection).expect("the season has two episodes");
        assert_eq!(picked.code(), "S1E2");
        assert_eq!(episode_label(picked), "2 \u{b7} The Kingsroad");
        assert_eq!(episode_desc(picked, false, DateLocale::MonthFirst), "S1E2 \u{b7} 1/12/2011");
        // The row's id says which episode of the season the list means.
        assert_eq!(episode_row(picked, 1, WatchedState::Unwatched, false, false, DateLocale::MonthFirst).id.as_ref(), "episode:1");
        assert!(
            episode_row(picked, 1, WatchedState::Watched, false, false, DateLocale::MonthFirst).icon.is_some(),
            "a watched episode wears a tick"
        );
        let started = episode_row(
            picked,
            1,
            WatchedState::InProgress { position_ms: 1_200_000, duration_ms: 2_400_000 },
            true,
            false,
            DateLocale::MonthFirst,
        );
        assert!(started.icon.is_some(), "a half-watched episode wears the other mark");
        let desc = started.desc.clone().unwrap_or_default();
        assert!(desc.contains("50%") && desc.contains("Resume"), "{desc}");

        let other = Selection { season: 1, episode: 0 };
        assert_eq!(picked_episode(&details, other).map(|episode| episode.name.as_str()), Some("The North Remembers"));
        assert_eq!(picked_episode(&details, Selection { season: 9, episode: 0 }), None, "no such season");
    }

    #[test]
    fn play_names_the_episode_it_starts() {
        assert_eq!(play_label("S2E5", true).as_ref(), "Continue S2E5");
        assert_eq!(play_label("S1E1", false).as_ref(), "Play S1E1");
    }

    #[test]
    fn the_card_follows_the_episode_the_list_is_on() {
        let rows = vec![
            Row::action("primary", "Play"),
            Row::choice("season", "Season", vec!["Season 1".into()], 0),
            episode_row(&episode(1, 1, "A"), 0, WatchedState::Unwatched, false, false, DateLocale::MonthFirst),
            episode_row(&episode(1, 2, "B"), 1, WatchedState::Unwatched, false, false, DateLocale::MonthFirst),
        ];
        assert_eq!(focused_episode(&rows, 0), None, "Play is not an episode");
        assert_eq!(focused_episode(&rows, 1), None, "a season is not an episode");
        assert_eq!(focused_episode(&rows, 2), Some(0));
        assert_eq!(focused_episode(&rows, 3), Some(1));
        assert_eq!(focused_episode(&rows, 9), None);
    }

    #[test]
    fn a_season_that_is_its_own_title_never_says_season_one() {
        let first = episode(1, 1, "A");
        assert_eq!(episode_code(&first, false), "S1E1");
        assert_eq!(episode_code(&first, true), "Episode 1", "the page's own Season row says which season");
        assert_eq!(season_label(3, None), "Season 3");
        assert_eq!(season_label(3, Some(2)), "Season 3 \u{b7} Part 2");
    }

    #[test]
    fn an_unnamed_episode_is_its_number() {
        let unnamed = Episode { season: 1, number: 7, ..Episode::default() };
        assert_eq!(episode_name(&unnamed), "Episode 7");
        assert_eq!(episode_label(&unnamed), "7 \u{b7} Episode 7");
    }

    #[test]
    fn without_a_source_the_library_genres_stand_in() {
        let lines = detail_lines(None, &["Drama".into()], DateLocale::MonthFirst);
        assert_eq!(lines, [DetailLine { label: "Genres".into(), value: "Drama".into() }]);
        assert!(detail_lines(None, &[], DateLocale::MonthFirst).is_empty());
    }

    #[test]
    fn a_watched_film_says_how_much_and_when() {
        assert_eq!(watched_line(23, None, None, DateLocale::MonthFirst).as_deref(), Some("23m watched"));
        assert_eq!(watched_line(0, None, None, DateLocale::MonthFirst), None);
        assert_eq!(
            watched_line(0, None, Some(tr!("Watched").to_string()), DateLocale::MonthFirst).as_deref(),
            Some("Watched"),
            "finished is the mark"
        );
        let line = watched_line(0, Some("2026-11-12"), None, DateLocale::MonthFirst).expect("a date is a fact");
        assert!(line.starts_with("Last watched "), "{line}");
    }

    #[test]
    fn the_hint_bar_offers_the_trailer_only_when_there_is_one() {
        assert!(trailer_hint(false).is_none(), "no trailer, nothing to offer");
        let offered = trailer_hint(true).expect("a trailer is offered on the stick's click");
        assert_eq!(offered.btn, Btn::L3, "the stick's click, never the primary's X");
        assert_eq!(offered.label, "Play trailer");
    }

    #[test]
    fn only_the_sticks_click_presses_the_trailer() {
        assert!(trailer_press(Pad::L3), "the click plays it");
        for pad in [Pad::X, Pad::A, Pad::B, Pad::Y, Pad::Up, Pad::Down, Pad::Left, Pad::LB, Pad::Start] {
            assert!(!trailer_press(pad), "{pad:?} keeps its own job");
        }
    }

    #[test]
    fn a_title_left_part_way_says_how_far_and_a_series_counts_its_episodes() {
        use chrono::Utc;
        let mut progress = heronite_watch::progress::MovieProgress {
            provider: "stremio".into(),
            id: "tt1".into(),
            position_ms: 2_400_000,
            duration_ms: 6_000_000,
            updated_at: Utc::now(),
            finished: false,
            video_id: None,
            imdb: Some("tt1".into()),
            episodes: Default::default(),
            ..Default::default()
        };
        assert_eq!(title_status(Some(&progress), "movie", None).as_deref(), Some("In progress · 40%"));

        let mut details = TitleDetails { id: "tt1".into(), kind: "series".into(), name: "A Show".into(), ..Default::default() };
        details.episodes =
            (1..=8).map(|number| Episode { id: format!("tt1:1:{number}"), season: 1, number, ..Default::default() }).collect();
        for number in 1..=3 {
            progress.episodes.insert(
                format!("tt1:1:{number}"),
                heronite_watch::progress::EpisodeProgress {
                    position_ms: 2_400_000,
                    duration_ms: 2_400_000,
                    updated_at: Utc::now(),
                    finished: true,
                    season: Some(1),
                    number: Some(number),
                    ..Default::default()
                },
            );
        }
        assert_eq!(title_status(Some(&progress), "series", Some(&details)).as_deref(), Some("3 of 8 episodes watched"));
        assert_eq!(title_status(Some(&progress), "series", None), Some(trn!(3, "{n} episode watched", "{n} episodes watched")));
        assert_eq!(title_status(None, "movie", None), None, "no record, no line");
    }

    #[test]
    fn a_mark_is_filled_and_coloured_only_while_it_is_on() {
        for mark in [Mark::Watched, Mark::Watchlist, Mark::Favourite] {
            assert_eq!(mark.tint(false), None, "{mark:?} is untinted while it is off");
            assert!(mark.tint(true).is_some(), "{mark:?} is coloured while it is on");
        }
        // The two shelf flags swap their outline for the full icon; the watched
        // mark stays a tick, and its colour is what says where it stands.
        for mark in [Mark::Watchlist, Mark::Favourite] {
            assert_ne!(mark.icon(false), mark.icon(true), "{mark:?} fills its icon with its state");
        }
        assert_eq!(Mark::Watched.icon(false), Icon::Check, "a tick either way: the tint says which");
        assert_ne!(Mark::Watchlist.icon(true), Mark::Favourite.icon(true), "the two shelf flags never look alike");
        assert_eq!([Mark::Watched.rank(), Mark::Watchlist.rank(), Mark::Favourite.rank()], [0, 1, 2], "the row's order");
    }

    #[test]
    fn a_title_nobody_has_played_still_has_a_watched_mark() {
        assert_eq!(watched_state(None, None, "movie"), Some(false), "a film never played can be marked");
        let episode = Picked { id: "tt1:1:2", season: 1, number: 2 };
        assert_eq!(watched_state(None, Some(episode), "series"), Some(false), "an episode watched elsewhere can be marked");
        assert_eq!(watched_state(None, None, "series"), None, "a show without its episodes has nothing to mark");

        let played = heronite_watch::progress::MovieProgress { finished: true, ..Default::default() };
        assert_eq!(watched_state(Some(&played), None, "movie"), Some(true), "a finished film is the tick");

        let mut episodes = played;
        episodes.episodes.insert(
            "tt1:1:2".into(),
            heronite_watch::progress::EpisodeProgress {
                finished: true,
                season: Some(1),
                number: Some(2),
                updated_at: chrono::Utc::now(),
                ..Default::default()
            },
        );
        assert_eq!(watched_state(Some(&episodes), Some(episode), "series"), Some(true), "its own record is the tick");
        let other = Picked { id: "tt1:1:3", season: 1, number: 3 };
        assert_eq!(watched_state(Some(&episodes), Some(other), "series"), Some(false), "another episode is its own mark");
    }

    #[test]
    fn a_press_on_a_mark_writes_the_flag_it_draws() {
        assert_eq!(Mark::Watchlist.flag(), Some(Flag::Watchlist));
        assert_eq!(Mark::Favourite.flag(), Some(Flag::Favourite));
        assert_eq!(Mark::Watched.flag(), None, "the watched mark writes the record, not a shelf");
    }

    #[test]
    fn the_watched_mark_names_the_episode_it_is_about() {
        assert_eq!(watched_mark_label(false, None).as_ref(), "Mark as watched");
        assert_eq!(watched_mark_label(true, None).as_ref(), "Mark as not watched");
        assert_eq!(watched_mark_label(false, Some("S1E2")).as_ref(), "Mark S1E2 as watched");
        assert_eq!(watched_mark_label(true, Some("S1E2")).as_ref(), "Mark S1E2 as not watched");
    }

    #[test]
    fn the_row_lists_the_watched_mark_then_the_two_flags() {
        assert_eq!(watched_mark(false, None, None, "movie"), Some(false), "a film always has a mark, played or not");
        assert_eq!(watched_mark(false, None, None, "series"), None, "a show whose episodes are not here has nothing to mark");
        let episode = Picked { id: "tt1:1:2", season: 1, number: 2 };
        assert_eq!(watched_mark(false, None, Some(episode), "series"), Some(false), "an episode watched elsewhere can be marked");
        assert_eq!(watched_mark(true, None, None, "movie"), None, "a placeholder has no local record: its row is the two flags");
        assert_eq!(watched_mark(true, None, Some(episode), "series"), None, "nor does a placeholder show");

        assert_eq!(marks_len(true), 3, "the tick and the two flags");
        assert_eq!(marks_len(false), 2, "a series without its episodes keeps its two flags");

        assert_eq!(mark_at(0, true), Some(Mark::Watched));
        assert_eq!(mark_at(1, true), Some(Mark::Watchlist));
        assert_eq!(mark_at(2, true), Some(Mark::Favourite));
        assert_eq!(mark_at(3, true), None);
        assert_eq!(mark_at(0, false), Some(Mark::Watchlist), "the row closes over a missing watched mark");
        assert_eq!(mark_at(1, false), Some(Mark::Favourite));
        assert_eq!(mark_at(2, false), None);
    }

    #[test]
    fn the_watch_later_hint_names_the_press_that_writes_it() {
        let offered = watch_later_hint().expect("every title can be kept, so the press is always offered");
        assert_eq!(offered.btn, Btn::R3, "the right stick's click");
        assert_eq!(offered.label, "Watch later");
        assert!(watch_later_press(Pad::R3), "the hint's press is the one the page takes");
        for pad in [Pad::L3, Pad::X, Pad::A, Pad::B, Pad::Left, Pad::Right, Pad::Start] {
            assert!(!watch_later_press(pad), "{pad:?} keeps its own job");
        }
        assert!(!trailer_press(Pad::R3), "the two sticks' clicks do different things");
    }

    #[test]
    fn a_grids_row_fills_the_panel_and_never_runs_out_of_it() {
        // Every theme's tile (portrait 120–215, square, wide up to 376) and the
        // stills, at the panels a window can give.
        for room in [200., 316., 462., 604., 900., 1180., 1776.] {
            for want in [120., 150., 180., 215., 262.5, 315., 376.] {
                let shape = grid_in(room, want);
                let inner = room - 2. * GRID_EDGE;
                assert!(shape.columns >= 1, "a grid always has a row");
                assert!(shape.line_w() <= inner + 0.01, "{shape:?} fits {room}");
                assert!(shape.tile <= want * GRID_GROW + 0.01, "{shape:?} is not blown up from {want}");
                if shape.columns > 1 {
                    // Only the cap on a card's growth leaves a few px over.
                    assert!(inner - shape.line_w() < RAIL_GAP, "{shape:?} fills {room}");
                    assert!(shape.tile >= want * 0.7, "{shape:?} stays near {want}");
                }
            }
        }
    }

    #[test]
    fn tabs_gives_its_cards_the_whole_width() {
        assert_eq!(beside_panel(PageStyle::Tabs), 0.);
        assert_eq!(beside_panel(PageStyle::Stage), LEFT_W + COLUMN_GAP);
        assert_eq!(beside_panel(PageStyle::StageWide), WIDE_LIST_W + COLUMN_GAP, "its list is wider than Stage's column");
        assert_eq!(home_pane(PageStyle::Tabs), Pane::Card, "there is no list beside it");
        assert_eq!(home_pane(PageStyle::Stage), Pane::List);
    }

    #[test]
    fn a_related_titles_name_is_always_written_once() {
        assert!(names_card(TileTitles::Never, false) && names_card(TileTitles::Never, true));
        assert!(names_card(TileTitles::Focused, false), "the theme names only the focused tile");
        assert!(!names_card(TileTitles::Focused, true));
        assert!(!names_card(TileTitles::Always, false) && !names_card(TileTitles::Bar, false));
    }

    #[test]
    fn the_wheel_walks_a_list_by_rows() {
        assert_eq!(as_row_step(Pad::ScrollUp), Pad::Up);
        assert_eq!(as_row_step(Pad::ScrollDown), Pad::Down);
        assert_eq!(as_row_step(Pad::A), Pad::A);
    }
}
