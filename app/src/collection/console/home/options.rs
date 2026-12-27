//! Home's own options: what it shows, and where the weather is asked for.

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_home::weather::Place;
use heronite_home::{Part, Settings};
use heronite_i18n::tr;

use super::view::{HomeEvent, HomeView};
use crate::console::kit;
use crate::console::list::{ListNav, Outcome, Row, Value};
use crate::console::{hint, Btn, Hint, Pad};

const START: &str = "start";
const PLACE: &str = "place";
const UNITS: &str = "units";
const FOUND: &str = "found.";

/// The panel over Home.
#[derive(Default)]
pub(super) struct Options {
    list: ListNav,
    /// The places a name was looked up for, in place of the options.
    search: Option<Search>,
}

enum Search {
    Asking,
    Found(Vec<Place>),
    Failed,
}

fn part_label(part: Part) -> &'static str {
    match part {
        Part::Continue => tr!("Continue playing and watching"),
        Part::NewEpisodes => tr!("New episodes"),
        Part::Videos => tr!("YouTube"),
        Part::Pick => tr!("From your watchlist"),
        Part::Soon => tr!("Coming up"),
        Part::Week => tr!("Played this week"),
        Part::Watched => tr!("Watched this week"),
        Part::Weather => tr!("Weather"),
    }
}

fn rows(settings: &Settings, search: Option<&Search>) -> Vec<Row> {
    match search {
        Some(Search::Asking) => return vec![Row::header(tr!("Looking for it\u{2026}"))],
        Some(Search::Failed) => return vec![Row::header(tr!("The weather service did not answer. Try again later."))],
        Some(Search::Found(places)) if places.is_empty() => {
            return vec![Row::header(tr!("No place has that name. Try the city alone, in English."))];
        }
        Some(Search::Found(places)) => {
            let row = |(i, place): (usize, &Place)| Row::action(format!("{FOUND}{i}"), place.name.clone()).desc(place.region.clone());
            return places.iter().enumerate().map(row).collect();
        }
        None => {}
    }
    let mut rows = vec![Row::toggle(START, tr!("Start on Home"), settings.start), Row::header(tr!("Show"))];
    rows.extend(Part::ALL.map(|part| Row::toggle(part.id(), part_label(part), settings.on(part))));
    if settings.on(Part::Weather) {
        let city = settings.place.as_ref().map_or_else(|| tr!("Not set").to_owned(), |place| place.name.clone());
        rows.push(Row::text(PLACE, tr!("City"), city).desc(tr!("Weather by Open-Meteo.com, CC BY 4.0. Only this place is sent to it.")));
        let units = vec![tr!("Celsius").into(), tr!("Fahrenheit").into()];
        rows.push(Row::choice(UNITS, tr!("Temperature"), units, usize::from(settings.fahrenheit)));
    }
    rows
}

impl HomeView {
    pub(super) fn open_options(&mut self, cx: &mut Context<Self>) {
        self.options = Some(Options::default());
        cx.notify();
    }

    pub(super) fn options_open(&self) -> bool {
        self.options.is_some()
    }

    pub(super) fn options_hints(&self) -> Option<Vec<Hint>> {
        let options = self.options.as_ref()?;
        let mut hints = options.list.hints(&rows(&self.settings, options.search.as_ref()));
        hints.retain(|hint| hint.btn != Btn::B);
        hints.push(hint(Btn::B, if options.search.is_some() { tr!("Back") } else { tr!("Close") }));
        Some(hints)
    }

    pub(super) fn options_pad(&mut self, pad: Pad, cx: &mut Context<Self>) {
        let Some(options) = &mut self.options else { return };
        if matches!(pad, Pad::B | Pad::Y | Pad::Start) {
            if options.search.take().is_none() || pad != Pad::B {
                self.options = None;
            }
            return;
        }
        let rows = rows(&self.settings, options.search.as_ref());
        match options.list.on_pad(pad, &rows) {
            Outcome::Changed(id, Value::Toggle(on)) => {
                if let Some(part) = Part::by_id(&id) {
                    self.settings.turn(part, on);
                } else {
                    self.settings.start = on;
                }
                self.keep_settings();
            }
            Outcome::Changed(_, Value::Choice { index, .. }) => {
                self.settings.fahrenheit = index == 1;
                self.keep_settings();
            }
            Outcome::Activate(id) if id.as_ref() == PLACE => self.ask_place(cx),
            Outcome::Activate(id) => {
                let at = id.strip_prefix(FOUND).and_then(|at| at.parse::<usize>().ok());
                if let (Some(Search::Found(places)), Some(at)) = (&mut options.search, at) {
                    if at < places.len() {
                        let place = places.swap_remove(at);
                        options.search = None;
                        options.list.reset();
                        self.go_to(place);
                    }
                }
            }
            _ => {}
        }
    }

    pub(super) fn ask_place(&mut self, cx: &mut Context<Self>) {
        cx.emit(HomeEvent::AskPlace(self.settings.place.as_ref().map(|place| place.name.clone()).unwrap_or_default()));
    }

    /// Looks `name` up; the person picks which one is theirs.
    pub(super) fn find_place(&mut self, name: String, cx: &mut Context<Self>) {
        if name.is_empty() {
            return;
        }
        let options = self.options.get_or_insert_default();
        options.search = Some(Search::Asking);
        options.list.reset();
        cx.spawn(async move |this, cx| {
            let found = cx.background_spawn(async move { heronite_home::weather::places(&name) }).await;
            this.update(cx, |this, cx| {
                // Closed, or gone back from, while it was asked.
                let asked = this.options.as_mut().and_then(|options| options.search.as_mut());
                let Some(search) = asked.filter(|search| matches!(search, Search::Asking)) else { return };
                *search = match found {
                    Ok(places) => Search::Found(places),
                    Err(error) => {
                        log::warn!("home: looking a place up: {error:#}");
                        Search::Failed
                    }
                };
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub(super) fn render_options(&mut self, window: &Window) -> Option<AnyElement> {
        let options = self.options.as_mut()?;
        let rows = rows(&self.settings, options.search.as_ref());
        let heading = if options.search.is_some() { tr!("Your city") } else { tr!("Home") };
        let list = options.list.render("home-options", &rows, true).flex_1().min_h_0();
        Some(kit::window_layer(window, kit::modal(heading, 640., list)))
    }
}

#[cfg(test)]
mod tests {
    use super::{rows, Search, PLACE};
    use heronite_home::weather::Place;
    use heronite_home::{Part, Settings};

    #[test]
    fn the_city_is_asked_for_only_with_the_weather_on() {
        let mut settings = Settings::default();
        let has_city = |settings: &Settings| rows(settings, None).iter().any(|row| row.id.as_ref() == PLACE);
        assert!(has_city(&settings));
        settings.turn(Part::Weather, false);
        assert!(!has_city(&settings));
        assert!(Part::ALL.iter().all(|part| rows(&settings, None).iter().any(|row| row.id.as_ref() == part.id())));
    }

    #[test]
    fn two_places_of_one_name_are_told_apart() {
        let place = |region: &str| Place { name: "Exampleton".into(), region: region.into(), ..Place::default() };
        let found = Search::Found(vec![place("North"), place("South")]);
        let rows = rows(&Settings::default(), Some(&found));
        assert_eq!(rows.len(), 2);
        assert_ne!(rows[0].desc, rows[1].desc);
        assert_ne!(rows[0].id, rows[1].id);
    }
}
