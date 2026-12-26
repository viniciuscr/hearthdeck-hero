//! The weather of a place the person named, from Open-Meteo (free for non-commercial
//! use, no key; data under CC BY 4.0, which the screen credits).
//!
//! Only the place is sent, to about a kilometre. Nothing is asked while no place is
//! set. The last answer is kept, so the tile draws at once and offline.

use std::path::PathBuf;

use anyhow::{Context, Result};
use chrono::{DateTime, Duration, NaiveDate, Utc};
use heronite_data::json_store;
use heronite_data::paths::AppPaths;
use heronite_watch_core::http::{Transport, UreqTransport};
use serde::{Deserialize, Serialize};
use url::Url;

const PLACES: &str = "https://geocoding-api.open-meteo.com/v1/search";
const FORECAST: &str = "https://api.open-meteo.com/v1/forecast";
/// How long an answer is taken as today's weather, and as worth showing at all.
const FRESH: Duration = Duration::minutes(30);
const USABLE: Duration = Duration::hours(12);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Place {
    pub name: String,
    /// Its state and country, to tell two of one name apart.
    pub region: String,
    pub latitude: f64,
    pub longitude: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Sky {
    Clear,
    Partly,
    #[default]
    Cloudy,
    Fog,
    Rain,
    Snow,
    Storm,
}

impl Sky {
    /// The WMO code the forecast answers with.
    fn of_code(code: u16) -> Self {
        match code {
            0 | 1 => Sky::Clear,
            2 => Sky::Partly,
            45 | 48 => Sky::Fog,
            51..=67 | 80..=82 => Sky::Rain,
            71..=77 | 85 | 86 => Sky::Snow,
            95..=99 => Sky::Storm,
            _ => Sky::Cloudy,
        }
    }
}

/// Temperatures in Celsius.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Day {
    pub date: NaiveDate,
    pub sky: Sky,
    pub high: f32,
    pub low: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Report {
    pub temperature: f32,
    pub sky: Sky,
    pub daylight: bool,
    /// Today first.
    pub days: Vec<Day>,
}

/// What a thermometer in the person's unit shows.
pub fn degrees(celsius: f32, fahrenheit: bool) -> i32 {
    (if fahrenheit { celsius * 1.8 + 32. } else { celsius }).round() as i32
}

#[derive(Serialize, Deserialize)]
struct Kept {
    place: Place,
    at: DateTime<Utc>,
    report: Report,
}

fn path(app: &AppPaths) -> PathBuf {
    app.cache.join("home-weather.json")
}

/// The last answer for `place`, and whether it is recent enough not to ask again.
/// `None` when there is none or it is too old to say anything.
pub fn kept(app: &AppPaths, place: &Place) -> Option<(Report, bool)> {
    let kept: Kept = serde_json::from_value(json_store::read_value(&path(app)).ok()?).ok()?;
    let age = Utc::now() - kept.at;
    // A clock set back makes an answer from the future, which would never age.
    (kept.place == *place && age < USABLE && age > -FRESH).then_some((kept.report, age < FRESH))
}

/// Asks for the weather and keeps it. Network work: never on the UI thread.
pub fn refresh(app: &AppPaths, place: &Place) -> Result<Report> {
    refresh_with(&UreqTransport::new(), app, place)
}

fn refresh_with(http: &dyn Transport, app: &AppPaths, place: &Place) -> Result<Report> {
    let url = Url::parse_with_params(
        FORECAST,
        [
            ("latitude", format!("{:.2}", place.latitude)),
            ("longitude", format!("{:.2}", place.longitude)),
            ("current", "temperature_2m,weather_code,is_day".into()),
            ("daily", "weather_code,temperature_2m_max,temperature_2m_min".into()),
            ("timezone", "auto".into()),
            ("forecast_days", "4".into()),
        ],
    )?;
    let report = read_report(&http.get(&url)?)?;
    json_store::write(&path(app), &Kept { place: place.clone(), at: Utc::now(), report: report.clone() })?;
    Ok(report)
}

fn read_report(body: &[u8]) -> Result<Report> {
    #[derive(Deserialize)]
    struct Current {
        temperature_2m: f32,
        weather_code: u16,
        is_day: u8,
    }
    // A model can lack a day's value: that day is left out, not the whole answer.
    #[derive(Deserialize)]
    struct Daily {
        time: Vec<NaiveDate>,
        weather_code: Vec<Option<u16>>,
        temperature_2m_max: Vec<Option<f32>>,
        temperature_2m_min: Vec<Option<f32>>,
    }
    #[derive(Deserialize)]
    struct Answer {
        current: Current,
        daily: Daily,
    }
    let Answer { current, daily } = serde_json::from_slice(body).context("the forecast")?;
    let days = daily.time.iter().enumerate().filter_map(|(i, date)| {
        Some(Day {
            date: *date,
            sky: Sky::of_code((*daily.weather_code.get(i)?)?),
            high: (*daily.temperature_2m_max.get(i)?)?,
            low: (*daily.temperature_2m_min.get(i)?)?,
        })
    });
    Ok(Report {
        temperature: current.temperature_2m,
        sky: Sky::of_code(current.weather_code),
        daylight: current.is_day == 1,
        days: days.collect(),
    })
}

/// The places called `name`, the likeliest first. Network work.
pub fn places(name: &str) -> Result<Vec<Place>> {
    places_with(&UreqTransport::new(), name)
}

fn places_with(http: &dyn Transport, name: &str) -> Result<Vec<Place>> {
    let url = Url::parse_with_params(PLACES, [("name", name.trim()), ("count", "8"), ("language", "en"), ("format", "json")])?;
    read_places(&http.get(&url)?)
}

fn read_places(body: &[u8]) -> Result<Vec<Place>> {
    #[derive(Deserialize)]
    struct Found {
        name: String,
        latitude: f64,
        longitude: f64,
        admin1: Option<String>,
        country: Option<String>,
    }
    // No match has no `results` at all.
    #[derive(Deserialize)]
    struct Answer {
        #[serde(default)]
        results: Vec<Found>,
    }
    let answer: Answer = serde_json::from_slice(body).context("the places")?;
    let place = |found: Found| Place {
        region: [found.admin1, found.country].into_iter().flatten().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(", "),
        name: found.name,
        latitude: found.latitude,
        longitude: found.longitude,
    };
    Ok(answer.results.into_iter().map(place).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use std::sync::Mutex;

    /// Answers every request with one body, and keeps what was asked.
    struct Fake(&'static str, Mutex<Vec<String>>);

    impl Transport for Fake {
        fn get(&self, url: &Url) -> Result<Vec<u8>> {
            self.1.lock().unwrap().push(url.to_string());
            Ok(self.0.into())
        }
        fn post_json(&self, _: &Url, _: &Value) -> Result<Vec<u8>> {
            anyhow::bail!("nothing is sent")
        }
    }

    const FORECAST_BODY: &str = r#"{"latitude":10.0,"current":{"time":"2026-12-26T21:00","temperature_2m":18.4,"weather_code":61,"is_day":0},
        "daily":{"time":["2026-12-26","2026-12-27","2026-12-28"],"weather_code":[95,2,null],"temperature_2m_max":[24.6,21.0,20.0],"temperature_2m_min":[15.1,13.9,12.0]}}"#;

    #[test]
    fn a_forecast_is_read_kept_and_asked_for_roughly() {
        let dir = tempfile::tempdir().unwrap();
        let app = AppPaths { config: dir.path().into(), cache: dir.path().into() };
        let place = Place { name: "Exampleton".into(), latitude: 10.123456, longitude: -20.987654, ..Place::default() };
        assert_eq!(kept(&app, &place), None);

        let http = Fake(FORECAST_BODY, Mutex::default());
        let report = refresh_with(&http, &app, &place).unwrap();
        assert_eq!((report.temperature, report.sky, report.daylight), (18.4, Sky::Rain, false));
        assert_eq!(report.days.len(), 2, "the day with no weather is left out");
        assert_eq!((report.days[0].sky, report.days[0].high), (Sky::Storm, 24.6));
        let asked = http.1.lock().unwrap()[0].clone();
        assert!(asked.contains("latitude=10.12&longitude=-20.99"), "{asked}");
        assert!(!asked.contains("Exampleton"), "{asked}");

        assert_eq!(kept(&app, &place), Some((report, true)));
        assert_eq!(kept(&app, &Place { latitude: 11., ..place }), None, "another place's weather");
    }

    #[test]
    fn old_weather_is_shown_a_while_and_then_not() {
        let dir = tempfile::tempdir().unwrap();
        let app = AppPaths { config: dir.path().into(), cache: dir.path().into() };
        let place = Place::default();
        let report = read_report(FORECAST_BODY.as_bytes()).unwrap();
        let keep = |age: Duration| {
            json_store::write(&path(&app), &Kept { place: place.clone(), at: Utc::now() - age, report: report.clone() }).unwrap();
            kept(&app, &place).map(|(_, fresh)| fresh)
        };
        assert_eq!(keep(Duration::minutes(5)), Some(true));
        assert_eq!(keep(Duration::hours(2)), Some(false));
        assert_eq!(keep(Duration::hours(13)), None);
        assert_eq!(keep(Duration::hours(-3)), None);
    }

    #[test]
    fn places_are_told_apart_and_none_is_no_fault() {
        let body = r#"{"results":[{"id":1,"name":"Exampleton","latitude":1.5,"longitude":2.5,"admin1":"North","country":"Exampleland"},
            {"id":2,"name":"Exampleton","latitude":3.0,"longitude":4.0}]}"#;
        let http = Fake(body, Mutex::default());
        let found = places_with(&http, " Exampleton ").unwrap();
        assert_eq!(found[0].region, "North, Exampleland");
        assert_eq!(found[1].region, "");
        assert!(http.1.lock().unwrap()[0].contains("name=Exampleton&"));
        assert!(places_with(&Fake(r#"{"generationtime_ms":0.5}"#, Mutex::default()), "zz").unwrap().is_empty());
    }

    #[test]
    fn degrees_in_the_persons_unit() {
        assert_eq!((degrees(18.4, false), degrees(18.4, true), degrees(-0.4, false)), (18, 65, 0));
    }
}
