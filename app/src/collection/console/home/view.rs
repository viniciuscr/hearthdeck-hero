//! Home's picture: the clock, and a mosaic of the last thing done, what to go on with,
//! what is new and to come, the week, the weather and the ways in.

use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{Local, NaiveDate};
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::paths::AppPaths;
use heronite_data::{CollectionGame, DataPaths, Library};
use heronite_home::settings::{self, Part, Settings};
use heronite_home::tiles::{plan, Contents, Placed, Tile, BOTTOM as NEW, COLS, ROWS};
use heronite_home::weather::{self, degrees, Place, Report, Sky};
use heronite_i18n::tr;
use heronite_watch::next_up::Coming;
use heronite_watch::types::Title;
use heronite_watch::youtube::{self, Video};

use super::super::layouts::body_width;
use super::super::tile::{focus_frame, seen_bar};
use super::data::{self, Card, Shown, Week, What};
use super::options::Options;
use crate::collection::Space;
use crate::console::kit::{self, u};
use crate::console::pointer;
use crate::console::spatial::{nearest, Dir, Rect};
use crate::console::{look, Pad};
use crate::icons::Icon;
use crate::services::widgets::Covers;
use crate::theme;
use crate::ui::icon;

/// The bar with the clock, the margins, and the room the hints float in, design px.
pub(super) const TOP: f32 = 92.;
pub(super) const SIDE: f32 = 46.;
const BOTTOM: f32 = 66.;
const GAP: f32 = 14.;
/// The most games beside the big tile, when there is something else to go on with.
const GAMES_BESIDE: usize = 2;
/// How often the clock is drawn, and what is due looked at.
const TICK: Duration = Duration::from_secs(15);
/// How long until the sources are asked about the followed series again, and the
/// weather after an answer or a failure.
const FOLLOW_AGAIN: Duration = Duration::from_secs(10 * 60);

/// What a press on Home asks the console for.
pub(super) enum HomeEvent {
    /// A game's key, and the button: the theme says which of the two plays.
    Game(SharedString, Pad),
    /// A title's Watch id.
    Title(String),
    /// To play at once: a video has no page.
    Video(Box<Video>),
    /// Off Continue watching.
    Remove(Box<Title>),
    Space(Space),
    Youtube,
    Statistics,
    /// The city to start the keyboard with.
    AskPlace(String),
}

/// What the tiles were read from: another one reads them again.
type Stamp = (usize, heronite_watch::stats::Version, youtube::Version, NaiveDate);

pub(super) struct HomeView {
    app: AppPaths,
    pub(super) settings: Settings,
    lib: Option<Arc<Library>>,
    games: Vec<Arc<CollectionGame>>,
    shown: Option<Shown>,
    /// The cards of each kind, by place in `shown`.
    going: Vec<usize>,
    new: Vec<usize>,
    stamp: Option<Stamp>,
    loading: bool,
    followed_at: Option<Instant>,
    weather: Option<Report>,
    weather_fresh: bool,
    weather_at: Option<Instant>,
    covers: Covers,
    /// The last art behind the tiles: it stays while the next one loads.
    behind: Option<ImageSource>,
    focus: Tile,
    /// How many of the day's picks were passed over.
    passed: usize,
    pub(super) options: Option<Options>,
}

impl EventEmitter<HomeEvent> for HomeView {}

impl HomeView {
    pub(super) fn new(data: DataPaths, app: AppPaths, cx: &mut Context<Self>) -> Self {
        let covers = Covers::new(&data, &app, cx, |this: &mut Self| &mut this.covers);
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(TICK).await;
            if this.update(cx, |_, cx| cx.notify()).is_err() {
                break;
            }
        })
        .detach();
        let mut this = Self {
            settings: settings::read(&app),
            app,
            lib: None,
            games: Vec::new(),
            shown: None,
            going: Vec::new(),
            new: Vec::new(),
            stamp: None,
            loading: false,
            followed_at: None,
            weather: None,
            weather_fresh: false,
            weather_at: None,
            covers,
            behind: None,
            focus: Tile::Continue(0),
            passed: 0,
            options: None,
        };
        this.read_weather();
        this
    }

    pub(super) fn library(&self) -> Option<&Arc<Library>> {
        self.lib.as_ref()
    }

    /// The games' library was loaded, with the last played of it.
    pub(super) fn give(&mut self, lib: Arc<Library>, games: Vec<Arc<CollectionGame>>, cx: &mut Context<Self>) {
        self.covers.library_changed();
        (self.lib, self.games) = (Some(lib), games);
        cx.notify();
    }

    /// Reads the tiles again though nothing they are read from says so.
    pub(super) fn look_again(&mut self, cx: &mut Context<Self>) {
        self.stamp = None;
        cx.notify();
    }

    /// Starts whatever is due. Cheap when nothing is: two `stat`s and a few clocks.
    fn ensure(&mut self, cx: &mut Context<Self>) {
        let Some(lib) = self.lib.clone() else { return };
        let stamp =
            (Arc::as_ptr(&lib) as usize, heronite_watch::stats::version(&self.app), youtube::version(&self.app), Local::now().date_naive());
        if !self.loading && self.stamp != Some(stamp) {
            self.stamp = Some(stamp);
            self.loading = true;
            let (app, games) = (self.app.clone(), self.games.clone());
            cx.spawn(async move |this, cx| {
                let shown = cx.background_spawn(async move { data::load(&app, &lib, &games, stamp.3) }).await;
                this.update(cx, |this, cx| {
                    this.loading = false;
                    let on = this.focused_card().map(Card::id);
                    this.shown = Some(shown);
                    this.arrange(on);
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
        // The network last, once the tiles of this machine are drawn.
        if self.shown.is_some() && heronite_watch::available() && due(self.followed_at) {
            self.followed_at = Some(Instant::now());
            // Its own file says when it is in: the stamp sees that.
            let app = self.app.clone();
            cx.background_spawn(async move {
                if let Err(error) = youtube::refresh(&app, false) {
                    log::warn!("home: youtube: {error:#}");
                }
            })
            .detach();
            let app = self.app.clone();
            cx.spawn(async move |this, cx| {
                if cx.background_spawn(async move { heronite_watch::next_up::refresh_followed(&app) }).await {
                    this.update(cx, |this, cx| this.look_again(cx)).ok();
                }
            })
            .detach();
        }
        self.ensure_weather(cx);
    }

    fn read_weather(&mut self) {
        let kept = self.settings.place.as_ref().and_then(|place| weather::kept(&self.app, place));
        self.weather_fresh = kept.as_ref().is_some_and(|(_, fresh)| *fresh);
        self.weather = kept.map(|(report, _)| report);
    }

    fn ensure_weather(&mut self, cx: &mut Context<Self>) {
        if !self.settings.on(Part::Weather) || !due(self.weather_at) {
            return;
        }
        let Some(place) = self.settings.place.clone() else { return };
        self.weather_at = Some(Instant::now());
        self.read_weather();
        if self.weather_fresh {
            return;
        }
        let app = self.app.clone();
        cx.spawn(async move |this, cx| {
            let asked = place.clone();
            let report = cx.background_spawn(async move { weather::refresh(&app, &asked) }).await;
            this.update(cx, |this, cx| match report {
                Ok(report) if this.settings.place.as_ref() == Some(&place) => {
                    this.weather = Some(report);
                    cx.notify();
                }
                Ok(_) => {}
                Err(error) => log::warn!("home: the weather: {error:#}"),
            })
            .ok();
        })
        .detach();
    }

    /// The person picked where they live.
    pub(super) fn go_to(&mut self, place: Place) {
        self.settings.place = Some(place);
        (self.weather, self.weather_at) = (None, None);
        self.keep_settings();
    }

    pub(super) fn keep_settings(&mut self) {
        if let Err(error) = settings::write(&self.app, &self.settings) {
            log::warn!("home: saving the options: {error:#}");
        }
        let on = self.focused_card().map(Card::id);
        self.arrange(on);
    }

    /// Sorts the cards into tiles. The focus stays on the card called `on`.
    fn arrange(&mut self, on: Option<String>) {
        let cards = self.shown.as_ref().map_or(&[][..], |shown| shown.cards.as_slice());
        (self.going, self.new) = sorted(cards, &self.settings, self.door(), self.picked().is_some());
        let place = |list: &[usize]| list.iter().position(|at| Some(cards[*at].id()) == on);
        let followed = place(&self.going).map(Tile::Continue).or_else(|| place(&self.new).map(Tile::New));
        if let Some(tile) = followed.filter(|_| on.is_some()) {
            self.focus = tile;
        }
        let tiles = self.tiles();
        if !tiles.iter().any(|placed| placed.tile == self.focus) {
            self.focus = tiles[0].tile;
        }
    }

    /// Whether YouTube has a tile even without a new video.
    fn door(&self) -> bool {
        self.settings.on(Part::Videos) && self.shown.as_ref().is_some_and(|shown| shown.youtube)
    }

    fn picked(&self) -> Option<&Card> {
        let picks = &self.shown.as_ref().filter(|_| self.settings.on(Part::Pick))?.picks;
        picks.get(self.passed % picks.len().max(1))
    }

    fn tiles(&self) -> Vec<Placed> {
        let cards = self.shown.as_ref().map_or(&[][..], |shown| shown.cards.as_slice());
        plan(Contents {
            going: self.going.len(),
            new: self.new.len(),
            week: self.settings.on(Part::Week),
            weather: self.settings.on(Part::Weather),
            soon: self.settings.on(Part::Soon) && self.shown.as_ref().is_some_and(|shown| !shown.soon.is_empty()),
            youtube: self.door() && !self.new.iter().any(|at| matches!(cards[*at].what, What::Video(_))),
            pick: self.picked().is_some(),
            watch: heronite_watch::available(),
        })
    }

    /// The day's pick has the focus: R3 passes it over.
    pub(super) fn on_pick(&self) -> bool {
        self.focus == Tile::Pick
    }

    fn card(&self, tile: Tile) -> Option<&Card> {
        let at = match tile {
            Tile::Continue(i) => self.going.get(i),
            Tile::New(i) => self.new.get(i),
            Tile::Pick => return self.picked(),
            _ => None,
        };
        self.shown.as_ref()?.cards.get(*at?)
    }

    pub(super) fn focused_card(&self) -> Option<&Card> {
        self.card(self.focus)
    }

    /// `false`: the console's to use (B, for the menu).
    pub(super) fn pad(&mut self, pad: Pad, cx: &mut Context<Self>) -> bool {
        cx.notify();
        if self.options.is_some() {
            self.options_pad(pad, cx);
            return true;
        }
        if let Some(dir) = Dir::from_pad(pad) {
            let tiles = self.tiles();
            let rects: Vec<Rect> = tiles.iter().map(|t| Rect::new(t.col as f32, t.row as f32, t.cols as f32, t.rows as f32)).collect();
            let from = tiles.iter().position(|placed| placed.tile == self.focus).unwrap_or(0);
            self.focus = tiles[nearest(&rects, from, dir).unwrap_or(from)].tile;
            return true;
        }
        match pad {
            Pad::A | Pad::X => self.press(pad, cx),
            Pad::Y => self.open_options(cx),
            Pad::R3 if self.on_pick() => self.passed += 1,
            Pad::R3 => match self.focused_card().map(|card| card.what.clone()) {
                Some(What::Title(title)) => cx.emit(HomeEvent::Remove(title)),
                Some(What::Video(video)) => {
                    if let Err(error) = youtube::mark(&self.app, &video, true) {
                        log::warn!("home: {error:#}");
                    }
                }
                _ => {}
            },
            _ => return false,
        }
        true
    }

    fn press(&mut self, pad: Pad, cx: &mut Context<Self>) {
        // Nothing is drawn yet to press.
        if self.shown.is_none() {
            return;
        }
        let event = match (self.focus, self.focused_card()) {
            (_, Some(card)) => match &card.what {
                What::Game => HomeEvent::Game(card.key.clone(), pad),
                _ if pad != Pad::A => return,
                What::Title(title) => HomeEvent::Title(title.key.id.as_str().to_owned()),
                What::Video(video) => HomeEvent::Video(video.clone()),
            },
            _ if pad != Pad::A => return,
            (Tile::Weather, _) if self.settings.place.is_none() => return self.ask_place(cx),
            (Tile::Weather, _) => return self.open_options(cx),
            (Tile::Week, _) => HomeEvent::Statistics,
            (Tile::Soon, _) => match self.shown.as_ref().and_then(|shown| shown.soon.first()) {
                Some(next) => HomeEvent::Title(next.id.clone()),
                None => return,
            },
            (Tile::Youtube, _) => HomeEvent::Youtube,
            (Tile::Watch, _) => HomeEvent::Space(Space::Watch),
            _ => HomeEvent::Space(Space::Games),
        };
        cx.emit(event);
    }

    fn face(&self, placed: Placed, picture: Option<ImageSource>) -> Div {
        let big = placed.rows > 1;
        if let Some(card) = self.card(placed.tile) {
            let word = match placed.tile {
                Tile::New(_) if matches!(card.what, What::Video(_)) => tr!("New video"),
                Tile::New(_) => tr!("New episode"),
                Tile::Pick => tr!("From your watchlist"),
                _ if card.done => tr!("Last watched"),
                _ if card.space == Space::Watch => tr!("Continue watching"),
                _ => tr!("Continue playing"),
            };
            return card_face(card, word, picture, big);
        }
        match placed.tile {
            Tile::Weather => weather_face(self.settings.place.as_ref(), self.weather.as_ref(), self.settings.fahrenheit, big),
            Tile::Week => {
                let week = self.shown.as_ref().map(|shown| shown.week.clone()).unwrap_or_default();
                if placed.cols > 1 {
                    week_wide(&week)
                } else {
                    week_face(&week, big)
                }
            }
            Tile::Soon => soon_face(self.shown.as_ref().map_or(&[][..], |shown| shown.soon.as_slice()), placed.cols > 1, big),
            Tile::Youtube => door(Icon::BrandYouTube, "YouTube"),
            Tile::Games => door(Icon::SportsEsports, tr!("Games")),
            Tile::Watch => door(Icon::Videocam, tr!("Watch")),
            _ => panel().items_center().justify_center().child(kit::empty(
                Icon::Home,
                tr!("Nothing started yet"),
                tr!("What you play and watch shows up here, ready to go on with."),
            )),
        }
    }
}

fn due(last: Option<Instant>) -> bool {
    last.is_none_or(|at| at.elapsed() >= FOLLOW_AGAIN)
}

/// What to go on with and what is new, of `cards`, by place: each card once. The last
/// thing done leads, a new episode of it or not. `youtube` has a tile when it has no new
/// video, and `pick` is there: both take from the room for what is new.
fn sorted(cards: &[Card], settings: &Settings, youtube: bool, pick: bool) -> (Vec<usize>, Vec<usize>) {
    let new_video = |at: usize| cards[at].new.is_some() && matches!(cards[at].what, What::Video(_));
    let leads = |at: usize| at == 0 && cards[at].when.is_some() && settings.on(Part::Continue);
    let newest = |part: Part, videos: bool| {
        let mut new: Vec<usize> = (0..cards.len())
            .filter(|at| settings.on(part) && cards[*at].new.is_some() && new_video(*at) == videos && !leads(*at))
            .collect();
        new.sort_by(|a, b| cards[*b].new.cmp(&cards[*a].new));
        new
    };
    let (mut new, mut videos) = (newest(Part::NewEpisodes, false), newest(Part::Videos, true));
    let room = NEW - usize::from(pick) - usize::from(youtube && videos.is_empty());
    new.truncate(room - videos.len().min(room / 2));
    videos.truncate(room - new.len());
    new.append(&mut videos);
    // A video is gone on with only once it was started.
    let mut going: Vec<usize> = (0..cards.len()).filter(|at| settings.on(Part::Continue) && !new.contains(at) && !new_video(*at)).collect();
    let game = |at: usize| matches!(cards[at].what, What::Game);
    if let Some(lead) = going.first().copied().filter(|_| going.iter().any(|at| !game(*at))) {
        let mut games = 0;
        going.retain(|at| {
            games += usize::from(*at != lead && game(*at));
            *at == lead || !game(*at) || games <= GAMES_BESIDE
        });
    }
    (going, new)
}

fn panel() -> Div {
    div().relative().size_full().p(u(18.)).rounded(u(look::tile_radius())).overflow_hidden().bg(kit::ink(0.08)).flex().flex_col().gap(u(6.))
}

fn muted(text: impl Into<SharedString>, size: f32) -> Div {
    div().truncate().text_size(u(size)).text_color(theme::text_muted()).child(text.into())
}

fn door(ic: Icon, name: &str) -> Div {
    panel()
        .items_center()
        .justify_center()
        .gap(u(12.))
        .child(icon(ic, u(54.), theme::text_primary()))
        .child(kit::title(name.to_owned(), 24.))
}

fn card_face(card: &Card, word: &'static str, picture: Option<ImageSource>, big: bool) -> Div {
    let round = u(look::tile_radius());
    let ic = match card.what {
        What::Game => Icon::SportsEsports,
        What::Title(_) => Icon::Videocam,
        What::Video(_) => Icon::BrandYouTube,
    };
    let (name, line, pad) = if big { (36., 18., 24.) } else { (19., 14., 16.) };
    let shade = linear_gradient(0., linear_color_stop(theme::black_a(0.88), 0.), linear_color_stop(theme::black_a(0.), 0.75));
    let text = div()
        .absolute()
        .left_0()
        .right_0()
        .bottom_0()
        .p(u(pad))
        .when(card.seen.is_some(), |d| d.pb(u(pad + 8.)))
        .flex()
        .flex_col()
        .gap(u(4.))
        .text_color(white())
        .child(
            div()
                .flex()
                .items_center()
                .gap(u(7.))
                .opacity(0.8)
                .child(icon(ic, u(line + 2.), white()))
                .child(div().truncate().text_size(u(line - 1.)).child(word)),
        )
        .child(
            div()
                .text_size(u(name))
                .line_height(relative(1.15))
                .font_weight(theme::W_BOLD)
                .line_clamp(2)
                .text_ellipsis()
                .child(card.name.clone()),
        )
        .when(!card.line.is_empty(), |d| d.child(div().truncate().text_size(u(line)).opacity(0.8).child(card.line.clone())));
    div()
        .relative()
        .size_full()
        .rounded(round)
        .overflow_hidden()
        .bg(kit::ink(0.08))
        .children(picture.map(|picture| img(picture).absolute().inset_0().size_full().object_fit(ObjectFit::Cover).rounded(round)))
        .child(div().absolute().inset_0().rounded(round).bg(shade))
        .child(text)
        .children(card.seen.map(|part| seen_bar(part, 0.)))
}

fn sky_icon(sky: Sky, daylight: bool) -> &'static str {
    match sky {
        Sky::Clear if daylight => "icons/sun.svg",
        Sky::Clear => "icons/moon.svg",
        Sky::Partly => "icons/weather-partly.svg",
        Sky::Cloudy => "icons/weather-cloudy.svg",
        Sky::Fog => "icons/weather-fog.svg",
        Sky::Rain => "icons/weather-rain.svg",
        Sky::Snow => "icons/weather-snow.svg",
        Sky::Storm => "icons/weather-storm.svg",
    }
}

fn sky_name(sky: Sky) -> &'static str {
    match sky {
        Sky::Clear => tr!("Clear sky"),
        Sky::Partly => tr!("Partly cloudy"),
        Sky::Cloudy => tr!("Cloudy"),
        Sky::Fog => tr!("Fog"),
        Sky::Rain => tr!("Rain"),
        Sky::Snow => tr!("Snow"),
        Sky::Storm => tr!("Thunderstorm"),
    }
}

fn sky(sky: Sky, daylight: bool, size: f32) -> Svg {
    svg().path(sky_icon(sky, daylight)).size(u(size)).flex_none().text_color(theme::text_primary())
}

fn weather_face(place: Option<&Place>, report: Option<&Report>, fahrenheit: bool, big: bool) -> Div {
    let Some(place) = place else {
        return panel()
            .child(kit::kicker(tr!("Weather")))
            .child(div().flex_1())
            .child(kit::title(tr!("Where are you?"), 20.))
            .child(muted(tr!("Press A to name your city."), 14.).whitespace_normal());
    };
    let tile = panel().child(kit::kicker(&place.name));
    let Some(report) = report else {
        return tile.child(div().flex_1()).child(muted(tr!("No forecast yet"), 14.));
    };
    let reading = |celsius: f32| format!("{}\u{b0}", degrees(celsius, fahrenheit));
    // A forecast kept from yesterday starts with a day that is over.
    let today = Local::now().date_naive();
    let days: Vec<_> = report.days.iter().filter(|day| day.date >= today).collect();
    let now = div()
        .flex()
        .items_center()
        .gap(u(14.))
        .child(sky(report.sky, report.daylight, 50.))
        .child(kit::title(reading(report.temperature), 46.));
    let span = days.first().map(|day| muted(tr!("High {high}, low {low}", high = reading(day.high), low = reading(day.low)), 14.));
    let next = days.iter().skip(1).take(3).filter(|_| big).map(|day| {
        div()
            .flex()
            .items_center()
            .gap(u(12.))
            .child(sky(day.sky, true, 24.))
            .child(div().flex_1().text_size(u(16.)).child(day.date.format("%A").to_string()))
            .child(muted(format!("{} / {}", reading(day.high), reading(day.low)), 15.))
    });
    tile.child(div().flex_1())
        .child(now)
        .child(muted(sky_name(report.sky), 16.))
        .children(span)
        .when(big, |d| d.child(div().flex_1()))
        .children(next)
        .child(div().text_size(u(10.)).text_color(theme::text_dim()).child("Open-Meteo.com"))
}

fn week_colours() -> (Hsla, Hsla) {
    (theme::console_focus().into(), kit::ink(0.38))
}

fn total(days: &[f64]) -> f64 {
    days.iter().sum()
}

/// A bar for each day, `room` high, the games' part under the titles'.
fn week_bars(week: &Week, room: f32) -> Div {
    let most = week.played.iter().zip(&week.watched).map(|(played, watched)| played + watched).fold(1., f64::max);
    let (games, titles) = week_colours();
    div().flex().items_end().gap(u(6.)).h(u(room)).children((0..7).map(|i| {
        let part = |secs: f64| u((room * (secs / most) as f32).max(0.));
        div()
            .flex_1()
            .flex()
            .flex_col()
            .rounded(u(3.))
            .overflow_hidden()
            .min_h(u(4.))
            .bg(kit::ink(0.12))
            .child(div().h(part(week.watched[i])).bg(titles))
            .child(div().h(part(week.played[i])).bg(games))
    }))
}

fn week_dot(colour: Hsla) -> Div {
    div().size(u(9.)).rounded_full().flex_none().bg(colour)
}

fn week_empty() -> Div {
    muted(tr!("Nothing played or watched yet"), 14.).whitespace_normal()
}

/// The week over two cells: the games and the titles side by side, each with its time
/// and what most of it went to, then the days.
fn week_wide(week: &Week) -> Div {
    let tile = panel().child(kit::kicker(tr!("Your week")));
    if total(&week.played) + total(&week.watched) < 60. {
        return tile.child(div().flex_1()).child(week_empty());
    }
    let (games, titles) = week_colours();
    let of = |colour: Hsla, name: &'static str, days: &[f64], most: &Option<String>| {
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(u(3.))
            .child(div().flex().items_center().gap(u(8.)).child(week_dot(colour)).child(muted(name, 14.)))
            .child(kit::title(heronite_data::stats::fmt_secs(total(days)), 26.))
            .children(most.clone().map(|most| muted(most, 13.)))
    };
    tile.child(div().flex_1()).child(
        div()
            .flex()
            .items_end()
            .gap(u(14.))
            .child(of(games, tr!("Games"), &week.played, &week.game))
            .child(of(titles, tr!("Watch"), &week.watched, &week.title))
            .child(week_bars(week, 74.).flex_1()),
    )
}

/// The next episodes of the series followed.
fn soon_face(soon: &[Coming], wide: bool, big: bool) -> Div {
    let today = Local::now().date_naive();
    let day = |day: NaiveDate| match (day - today).num_days() {
        ..=0 => tr!("Today").to_owned(),
        1 => tr!("Tomorrow").to_owned(),
        2..=6 => day.format("%A").to_string(),
        _ => day.format("%-d %b").to_string(),
    };
    let name = |next: &Coming| div().truncate().text_size(u(15.)).font_weight(theme::W_BOLD).child(next.name.clone());
    let lines = soon
        .iter()
        .take(if big {
            6
        } else if wide {
            3
        } else {
            2
        })
        .map(|next| {
            let when = format!("{} \u{b7} {}", day(next.day), next.episode.code());
            if wide {
                div().flex().items_center().gap(u(12.)).child(name(next).flex_1().min_w_0()).child(muted(when, 14.).flex_none())
            } else {
                div().flex().flex_col().child(name(next)).child(muted(when, 13.))
            }
        });
    panel().child(kit::kicker(tr!("Coming up"))).child(div().flex_1()).children(lines)
}

fn week_face(week: &Week, big: bool) -> Div {
    let (games, titles) = week_colours();
    let of = |colour: Hsla, name: &'static str, days: &[f64]| {
        div()
            .flex()
            .items_center()
            .gap(u(8.))
            .child(week_dot(colour))
            .child(muted(format!("{name} {}", heronite_data::stats::fmt_secs(total(days))), 14.))
    };
    let tile = panel().when(!big, |d| d.gap(u(2.))).child(kit::kicker(tr!("Your week")));
    let all = total(&week.played) + total(&week.watched);
    if all < 60. {
        return tile.child(div().flex_1()).child(week_empty());
    }
    tile.child(kit::title(heronite_data::stats::fmt_secs(all), 28.))
        .child(of(games, tr!("Games"), &week.played))
        .child(of(titles, tr!("Watch"), &week.watched))
        .child(div().flex_1())
        .child(week_bars(week, if big { 230. } else { 40. }))
}

fn clock() -> Div {
    let now = Local::now();
    div()
        .absolute()
        .top_0()
        .left(u(SIDE))
        .h(u(TOP))
        .flex()
        .items_center()
        .gap(u(18.))
        .child(kit::title(now.format(heronite_i18n::time_pattern()).to_string(), 38.))
        .child(muted(now.format("%A, %-d %B").to_string(), 18.))
}

impl Render for HomeView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.covers.drop_evicted(window);
        self.ensure(cx);
        let (vw, vh) = (body_width(window), f32::from(crate::ui::content_size(window).height) / kit::scale());
        let cell_w = (vw - 2. * SIDE - GAP * (COLS - 1) as f32) / COLS as f32;
        let cell_h = ((vh - TOP - BOTTOM - GAP * (ROWS - 1) as f32) / ROWS as f32).max(60.);
        let scale = window.scale_factor();

        if let Some(card) = self.focused_card() {
            let (id, art) = (card.id(), card.art.clone());
            let (w, h) = (vw * kit::scale(), vh * kit::scale());
            if let Some(art) = self.covers.get_blurred(&id, &art, w, h, 30., 1.1) {
                self.behind = Some(art);
            }
        }
        // Until the first reading is in there is nothing to say, not even "nothing".
        let mut tiles = if self.shown.is_some() { self.tiles() } else { Vec::new() };
        // The focused one grows over its neighbours: it is drawn last.
        tiles.sort_by_key(|placed| placed.tile == self.focus);
        let mut mosaic = Vec::with_capacity(tiles.len());
        for placed in tiles {
            let span = |cells: usize, size: f32| cells as f32 * size + (cells - 1) as f32 * GAP;
            let (w, h) = (span(placed.cols, cell_w), span(placed.rows, cell_h));
            let picture = self.card(placed.tile).map(|card| (card.id(), card.art.clone()));
            let picture = picture.and_then(|(id, art)| self.covers.get_art(&id, &art, w * kit::scale(), h * kit::scale(), scale));
            let tile = placed.tile;
            let frame = focus_frame(SharedString::from(format!("home-{tile:?}")), tile == self.focus, w, h, self.face(placed, picture));
            mosaic.push(
                div()
                    .absolute()
                    .left(u(SIDE + placed.col as f32 * (cell_w + GAP)))
                    .top(u(TOP + placed.row as f32 * (cell_h + GAP)))
                    .w(u(w))
                    .h(u(h))
                    .on_mouse_move(cx.listener(move |this, _, window, cx| {
                        if this.focus != tile && pointer::take_hover(window) {
                            this.focus = tile;
                            cx.notify();
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.focus = tile;
                            this.press(Pad::A, cx);
                            cx.notify();
                        }),
                    )
                    .child(frame),
            );
        }
        let options = self.render_options(window);
        div()
            .relative()
            .size_full()
            .children(self.behind.clone().map(|art| img(art).absolute().inset_0().size_full().object_fit(ObjectFit::Cover)))
            .child(div().absolute().inset_0().bg(kit::veil(0.62)))
            .child(clock())
            .children(mosaic)
            .children(options)
    }
}

#[cfg(test)]
mod tests {
    // By name: gpui has a `test` of its own.
    use super::{sorted, Card, Part, Settings, Sky, Space, Video, What, NEW};

    fn card(name: &str, new: Option<&str>) -> Card {
        Card {
            space: Space::Watch,
            key: name.to_owned().into(),
            name: name.to_owned().into(),
            line: "".into(),
            when: None,
            new: new.map(str::to_owned),
            seen: None,
            done: false,
            art: Vec::new(),
            what: What::Game,
        }
    }

    fn video(name: &str, new: Option<&str>) -> Card {
        let video = Video {
            id: name.into(),
            title: name.into(),
            channel: String::new(),
            by: String::new(),
            published: chrono::Utc::now(),
            picture: String::new(),
            seconds: None,
            live: false,
        };
        Card { what: What::Video(Box::new(video)), ..card(name, new) }
    }

    #[test]
    fn videos_share_the_row_with_the_episodes_and_are_gone_on_with_once_started() {
        let day = Some("2026-12-20");
        let mut cards = vec![video("half", None)];
        cards.extend(["a", "b", "c", "d"].map(|name| card(name, day)));
        cards.extend(["v", "w", "x"].map(|name| video(name, day)));
        let mut settings = Settings::default();
        assert_eq!(sorted(&cards, &settings, true, false), (vec![0, 3, 4], vec![1, 2, 5, 6]));
        assert_eq!(sorted(&cards, &settings, true, true).1, [1, 2, 5], "the day's pick takes a place");
        settings.turn(Part::Videos, false);
        assert_eq!(sorted(&cards, &settings, false, false), (vec![0], vec![1, 2, 3, 4]));
        settings.turn(Part::Videos, true);
        settings.turn(Part::NewEpisodes, false);
        assert_eq!(sorted(&cards, &settings, true, false), (vec![0, 1, 2], vec![5, 6, 7]), "two games beside the video");
    }

    #[test]
    fn a_title_is_on_home_once_and_the_newest_episode_leads() {
        let cards = [card("a", Some("2026-12-20")), card("b", None), card("c", Some("2026-12-24"))];
        let mut settings = Settings::default();
        assert_eq!(sorted(&cards, &settings, false, false), (vec![1], vec![2, 0]));
        settings.turn(Part::NewEpisodes, false);
        assert_eq!(sorted(&cards, &settings, false, false), (vec![0, 1, 2], vec![]), "still something to go on with");
        settings.turn(Part::NewEpisodes, true);
        settings.turn(Part::Continue, false);
        assert_eq!(sorted(&cards, &settings, false, false), (vec![], vec![2, 0]));
    }

    #[test]
    fn the_new_episodes_there_is_no_room_for_are_not_lost() {
        let cards: Vec<Card> = (10..17).map(|day| card(&day.to_string(), Some(&format!("2026-12-{day}")))).collect();
        let (going, new) = sorted(&cards, &Settings::default(), false, false);
        assert_eq!((going.len(), new.len()), (cards.len() - NEW, NEW));
        assert_eq!(sorted(&cards, &Settings::default(), true, true).1.len(), NEW - 2, "YouTube and the day's pick have theirs");
    }

    #[test]
    fn the_last_thing_done_leads_though_its_next_episode_is_new() {
        let mut cards = [card("a", Some("2026-12-24")), card("b", None)];
        cards[0].when = Some(chrono::Utc::now());
        assert_eq!(sorted(&cards, &Settings::default(), false, false), (vec![0, 1], vec![]));
    }

    #[test]
    fn every_sky_has_its_picture() {
        for sky in [Sky::Clear, Sky::Partly, Sky::Cloudy, Sky::Fog, Sky::Rain, Sky::Snow, Sky::Storm] {
            for daylight in [true, false] {
                let path = super::sky_icon(sky, daylight);
                assert!(crate::assets::Assets::get(path).is_some(), "{path}");
            }
        }
    }
}
