//! What was watched, when: the numbers a recap is made of.
//!
//! The games' Statistics page is built from `local_library/sessions.json`
//! (`crates/data/src/stats`); this is Watch's counterpart, over the sessions
//! `heronite-watch-state` records at the end of each playback. Deliberately not
//! games-shaped: no statuses, no backlog goals, no journal — a film is finished
//! or it is not, and a series is episodes.
//!
//! Pure and blocking-free: the app hands it the sessions and a date, and gets
//! buckets and totals back to draw. Reuse over invention: a *span* is a period
//! ending today, a *bucket* is a day, and a *title row* is one title's share.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use chrono::{DateTime, Datelike, Duration, NaiveDate, Timelike, Utc};
use heronite_watch_state::sessions::WatchSession;

pub use heronite_watch_state::sessions::WatchSession as Session;

/// The kind of a web video (YouTube): its time counts, and it is no film.
pub const VIDEO: &str = "video";

/// The window the person is looking at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Span {
    Week,
    Month,
    Year,
    All,
}

impl Span {
    pub const ALL: [Span; 4] = [Span::Week, Span::Month, Span::Year, Span::All];
}

/// A window, `[start, end)`, in the viewer's own timezone: a session's clock
/// date, so a Friday-night film stays on Friday for the person who watched it.
/// The stored timestamps are UTC; `compute` takes each session's date on
/// `chrono::Local`, the same clock the hour-of-day split uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Period {
    pub span: Span,
    pub start: NaiveDate,
    pub end: NaiveDate,
}

/// The window `span` covers, ending tomorrow (so today is inside it).
pub fn period(span: Span, today: NaiveDate) -> Period {
    let end = today + Duration::days(1);
    let start = match span {
        Span::Week => today - Duration::days(i64::from(today.weekday().num_days_from_monday())),
        Span::Month => NaiveDate::from_ymd_opt(today.year(), today.month(), 1).unwrap_or(today),
        Span::Year => NaiveDate::from_ymd_opt(today.year(), 1, 1).unwrap_or(today),
        Span::All => NaiveDate::MIN,
    };
    Period { span, start, end }
}

/// The window just before `period`, for the "against last week" line; `None`
/// for all time, which has nothing before it.
pub fn previous(period: Period) -> Option<Period> {
    match period.span {
        Span::All => None,
        Span::Week => Some(Period { span: Span::Week, start: period.start - Duration::days(7), end: period.start }),
        Span::Month => Some(Period { span: Span::Month, start: previous_month(period.start), end: period.start }),
        Span::Year => {
            let start = NaiveDate::from_ymd_opt(period.start.year() - 1, 1, 1)?;
            Some(Period { span: Span::Year, start, end: period.start })
        }
    }
}

fn previous_month(first: NaiveDate) -> NaiveDate {
    let (year, month) = if first.month() == 1 { (first.year() - 1, 12) } else { (first.year(), first.month() - 1) };
    NaiveDate::from_ymd_opt(year, month, 1).unwrap_or(first)
}

/// The same number of days into the window before `period`: week-to-date
/// against the same days of last week, and so on, so a month still running is
/// compared with the same part of the month before it.
pub fn previous_to_date(period: Period, today: NaiveDate) -> Option<Period> {
    let previous = previous(period)?;
    let elapsed = (today - period.start).num_days().max(0) + 1;
    let end = (previous.start + Duration::days(elapsed)).min(previous.end);
    Some(Period { span: previous.span, start: previous.start, end })
}

/// How much of a window was watched, and how it splits.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Totals {
    pub sessions: usize,
    /// Distinct titles (a series counts once, whatever its episodes).
    pub titles: usize,
    pub films: usize,
    pub series: usize,
    pub seconds: f64,
    /// Sessions that reached the finished threshold.
    pub finished: usize,
    /// Sessions that stopped short of it.
    pub unfinished: usize,
}

impl Totals {
    pub fn hours(&self) -> f64 {
        self.seconds / 3600.
    }
}

/// One day of the window, for the bars.
#[derive(Clone, Debug, PartialEq)]
pub struct Day {
    pub date: NaiveDate,
    pub seconds: f64,
    pub sessions: usize,
}

/// One title's share of the window.
#[derive(Clone, Debug, PartialEq)]
pub struct TitleRow {
    /// Provider and id: what tells two remakes apart.
    pub provider: String,
    pub id: String,
    pub kind: String,
    pub title: String,
    /// The newest episode watched, when it is a series.
    pub video_id: Option<String>,
    pub seconds: f64,
    pub sessions: usize,
    /// Some session of this title reached the end.
    pub finished: bool,
}

impl TitleRow {
    pub fn hours(&self) -> f64 {
        self.seconds / 3600.
    }
}

/// One session as a record worth naming (the longest one).
#[derive(Clone, Debug, PartialEq)]
pub struct SessionRecord {
    pub provider: String,
    pub kind: String,
    pub id: String,
    pub title: String,
    pub video_id: Option<String>,
    pub started_at: DateTime<Utc>,
    pub seconds: f64,
}

impl SessionRecord {
    pub fn hours(&self) -> f64 {
        self.seconds / 3600.
    }
}

/// The longest run of days with nothing watched, inside a window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Break {
    /// Days without a session, between two watched days.
    pub days: usize,
    /// The last watched day before the break.
    pub last: NaiveDate,
    /// The first watched day after it.
    pub back: NaiveDate,
}

/// A title's share of one chart bucket (day, month or year).
#[derive(Clone, Debug, PartialEq)]
pub struct TitleShare {
    pub provider: String,
    pub id: String,
    pub seconds: f64,
}

/// One column of the chart: a day (week and month), a month (year) or a year
/// (all time), with the titles that took it.
#[derive(Clone, Debug, PartialEq)]
pub struct Bucket {
    pub start: NaiveDate,
    /// Exclusive.
    pub end: NaiveDate,
    pub seconds: f64,
    pub sessions: usize,
    /// The bucket's titles, most watched first (at most [`TOP_TITLES`]).
    pub top: Vec<TitleShare>,
    /// A month or year that has not begun yet.
    pub future: bool,
}

impl Bucket {
    pub fn hours(&self) -> f64 {
        self.seconds / 3600.
    }

    /// The day, month or year a short chart label names.
    pub fn label(&self) -> String {
        match (self.end - self.start).num_days() {
            1 => self.start.day().to_string(),
            n if n > 31 => self.start.year().to_string(),
            _ => self.start.month().to_string(),
        }
    }
}

/// One provider's share of a window.
#[derive(Clone, Debug, PartialEq)]
pub struct ProviderShare {
    pub provider: String,
    pub seconds: f64,
    pub sessions: usize,
}

impl ProviderShare {
    pub fn hours(&self) -> f64 {
        self.seconds / 3600.
    }
}

/// How many titles a bucket keeps for its stacked bar and legend.
pub const TOP_TITLES: usize = 5;

/// The whole picture for one window.
#[derive(Clone, Debug, PartialEq)]
pub struct Recap {
    pub period: Period,
    pub totals: Totals,
    /// Every day of the window, in order, empty days included: a bar chart with
    /// holes in it is a lie.
    pub days: Vec<Day>,
    /// The window's titles, most watched first.
    pub titles: Vec<TitleRow>,
    /// The chart's columns: one per day (week and month), month (year) or year
    /// (all time), gaps included.
    pub buckets: Vec<Bucket>,
    /// Seconds watched, by weekday (Monday = 0) and hour of the day on the
    /// viewer's own clock.
    pub heat: [[f64; 24]; 7],
    /// Seconds by part of the day: night 0–6, morning 6–12, afternoon 12–18,
    /// evening 18–24.
    pub day_parts: [f64; 4],
    /// Seconds watched on Saturday and Sunday.
    pub weekend_seconds: f64,
    /// Watches on no bar of the chart: the service gave no date, or one date for a
    /// whole show. Only all time has them.
    pub undated: usize,
    /// The providers that played the window, most watched first.
    pub providers: Vec<ProviderShare>,
    /// Seconds spent on films and on series.
    pub film_seconds: f64,
    pub series_seconds: f64,
    /// The window's longest session.
    pub longest: Option<SessionRecord>,
    /// The longest run of days with nothing watched, between two watched days.
    pub longest_break: Option<Break>,
    /// Days with at least one session, and days the window has lived so far.
    pub days_played: usize,
    pub days_elapsed: usize,
    /// The total of the same elapsed days in the window before this one, when
    /// there is one: week-to-date against the same days of last week.
    pub previous_seconds: Option<f64>,
    /// The longest run of consecutive days with something watched, inside the
    /// window, and the day it ended on.
    pub longest_streak: (usize, Option<NaiveDate>),
    /// The current run, ending today or yesterday (a day not over yet is not a
    /// broken streak).
    pub current_streak: usize,
    /// Days with three or more sessions.
    pub binge_days: usize,
    /// Sessions that started before 06:00, and after 18:00, as the person's
    /// clock reads them.
    pub early: usize,
    pub evening: usize,
}

impl Recap {
    pub fn busiest_day(&self) -> Option<&Day> {
        self.days.iter().filter(|day| day.sessions > 0).max_by(|a, b| a.seconds.total_cmp(&b.seconds))
    }

    /// Seconds watched on `date`; a day outside the window (a future month of
    /// the calendar) is zero.
    pub fn day_seconds(&self, date: NaiveDate) -> f64 {
        self.days.binary_search_by_key(&date, |day| day.date).map_or(0., |at| self.days[at].seconds)
    }

    /// The busiest bucket (day, month or year), useful for the chart's hint.
    pub fn busiest_bucket(&self) -> Option<&Bucket> {
        self.buckets.iter().filter(|bucket| bucket.sessions > 0).max_by(|a, b| a.seconds.total_cmp(&b.seconds))
    }

    /// The slot a title takes in the chart colours: its rank among the
    /// window's top [`TOP_TITLES`], or `None` for "other".
    pub fn slot_of(&self, provider: &str, id: &str) -> Option<usize> {
        self.titles.iter().position(|row| row.provider == provider && row.id == id).filter(|slot| *slot < TOP_TITLES)
    }
}

/// The recap of `sessions` in `period`. Sessions outside it are ignored, and an
/// empty window is a valid, empty recap.
pub fn compute(sessions: &[WatchSession], period: Period) -> Recap {
    let today = period.end - Duration::days(1);
    let mut days: BTreeMap<NaiveDate, Day> = BTreeMap::new();
    if period.span != Span::All {
        let mut date = period.start;
        while date < period.end {
            days.insert(date, Day { date, seconds: 0., sessions: 0 });
            date += Duration::days(1);
        }
    }

    let mut totals = Totals::default();
    let mut by_title: Vec<TitleRow> = Vec::new();
    let mut early = 0;
    let mut evening = 0;
    let mut heat = [[0.; 24]; 7];
    let mut day_parts = [0.; 4];
    let mut weekend_seconds = 0.;
    let mut providers: BTreeMap<String, (f64, usize)> = BTreeMap::new();
    let mut film_seconds = 0.;
    let mut series_seconds = 0.;
    let mut longest: Option<SessionRecord> = None;
    let mut watched: BTreeSet<NaiveDate> = BTreeSet::new();
    // Every day of the log: a streak does not start over with the window.
    let mut ever: BTreeSet<NaiveDate> = BTreeSet::new();
    // Chart columns, keyed by their first day. `All` gets its empty years after
    // the pass, when the first and last watched years are known.
    let mut buckets: BTreeMap<NaiveDate, BucketAcc> = bucket_skeleton(period);
    let marks = Marks::of(sessions);
    let mut undated = 0;
    for (at, session) in sessions.iter().enumerate() {
        let dated = marks.dated(at, session);
        let local = session.started_at.with_timezone(&chrono::Local);
        let date = local.date_naive();
        if dated == Dated::Day {
            ever.insert(date);
        }
        if !(dated == Dated::Day && inside(session, period) || dated != Dated::Day && period.span == Span::All) {
            continue;
        }
        let secs = session.seconds();
        let title = title_of(session);
        totals.sessions += 1;
        totals.seconds += secs;
        if session.finished {
            totals.finished += 1;
        } else {
            totals.unfinished += 1;
        }
        if dated == Dated::Day {
            let day = days.entry(date).or_insert(Day { date, seconds: 0., sessions: 0 });
            day.seconds += secs;
            day.sessions += 1;
            watched.insert(date);
        }
        if dated == Dated::Never {
            undated += 1;
        } else {
            let column = buckets.entry(bucket_start(date, period.span)).or_default();
            column.seconds += secs;
            column.sessions += 1;
            *column.top.entry((session.provider.clone(), session.id.clone())).or_default() += secs;
        }
        // The hour is this machine's to know: a service's stamp is when the watch
        // was written down there.
        if !session.imported() {
            let hour = local.hour() as usize;
            let weekday = local.weekday().num_days_from_monday() as usize;
            heat[weekday][hour] += secs;
            day_parts[hour / 6] += secs;
            if weekday >= 5 {
                weekend_seconds += secs;
            }
            if hour < 6 {
                early += 1;
            } else if hour >= 18 {
                evening += 1;
            }
        }
        let entry = providers.entry(session.provider.clone()).or_insert((0., 0));
        entry.0 += secs;
        entry.1 += 1;
        if session.kind == "series" {
            series_seconds += secs;
        } else if session.kind != VIDEO {
            film_seconds += secs;
        }
        if !session.imported() && longest.as_ref().is_none_or(|row| secs > row.seconds) {
            longest = Some(SessionRecord {
                provider: session.provider.clone(),
                kind: session.kind.clone(),
                id: session.id.clone(),
                title: title.clone(),
                video_id: session.video_id.clone(),
                started_at: session.started_at,
                seconds: secs,
            });
        }
        match by_title.iter_mut().find(|row| row.provider == session.provider && row.id == session.id) {
            Some(row) => {
                row.seconds += secs;
                row.sessions += 1;
                row.finished |= session.finished;
                // The episode of the latest session is the one the row shows.
                if row.video_id.is_none() {
                    row.video_id = session.video_id.clone();
                }
            }
            None => by_title.push(TitleRow {
                provider: session.provider.clone(),
                id: session.id.clone(),
                kind: session.kind.clone(),
                title,
                video_id: session.video_id.clone(),
                seconds: secs,
                sessions: 1,
                finished: session.finished,
            }),
        }
    }

    by_title.sort_by(|a, b| b.seconds.total_cmp(&a.seconds).then_with(|| a.title.cmp(&b.title)));
    totals.titles = by_title.len();
    totals.films = by_title.iter().filter(|row| row.kind != "series" && row.kind != VIDEO).count();
    totals.series = by_title.iter().filter(|row| row.kind == "series").count();
    let (longest_streak, _) = streaks(&watched, today);
    let (_, current_streak) = streaks(&ever, today);
    let binge_days = days.values().filter(|day| day.sessions >= 3).count();
    let mut providers: Vec<ProviderShare> =
        providers.into_iter().map(|(provider, (seconds, sessions))| ProviderShare { provider, seconds, sessions }).collect();
    providers.sort_by(|a, b| b.seconds.total_cmp(&a.seconds).then_with(|| a.provider.cmp(&b.provider)));

    let days_played = watched.len();
    let days_elapsed = match period.span {
        Span::All => watched.first().map_or(0, |first| (today - *first).num_days().max(0) as usize + 1),
        _ => (period.end - period.start).num_days().max(0) as usize,
    };
    let previous_seconds = previous_to_date(period, today).map(|window| {
        sessions
            .iter()
            .enumerate()
            .filter(|(at, session)| marks.dated(*at, session) == Dated::Day && inside(session, window))
            .map(|(_, session)| session.seconds())
            .sum()
    });
    let longest_break = longest_break(&watched);
    let buckets = fold_buckets(buckets, period, today);

    Recap {
        period,
        totals,
        days: days.into_values().collect(),
        titles: by_title,
        buckets,
        heat,
        day_parts,
        weekend_seconds,
        undated,
        providers,
        film_seconds,
        series_seconds,
        longest,
        longest_break,
        days_played,
        days_elapsed,
        previous_seconds,
        longest_streak,
        current_streak,
        binge_days,
        early,
        evening,
    }
}

/// The title a row is drawn by: the played title, or the film/show's name when
/// the record was written before the title was kept.
fn title_of(session: &WatchSession) -> String {
    if session.title.trim().is_empty() {
        session.name.clone()
    } else {
        session.title.clone()
    }
}

/// This much entered on one day faster than it could be watched is a library being
/// typed in: the day says nothing about anything on it.
const TYPED_IN: f64 = 8. * 3600.;
/// Episodes of one title marked together may be tonight's, marked at the end of it,
/// up to this much; more were ticked in one go.
const AN_EVENING: f64 = 3. * 3600.;
/// What an episode counts for there when nobody said how long it is.
const SOME_EPISODE: f64 = 20. * 60.;
/// This many with one picked date are a season being filled in.
const PICKED_TOGETHER: usize = 4;

/// How far the date a session carries can be believed.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Dated {
    Day,
    /// That year is all it says: a day picked for a whole season, or one on which a
    /// library was typed in.
    Year,
    Never,
}

/// What tells watching from ticking: the time between the imports. Episodes watched
/// are at least about as far apart as they are long, however many a day holds, so a
/// binge keeps its day; ticked ones share a moment.
struct Marks {
    /// The sessions ticked with others of their title, by their place in the log.
    ticked: BTreeMap<usize, Dated>,
    /// The days a library was typed in.
    crowded: BTreeSet<NaiveDate>,
}

impl Marks {
    fn of(sessions: &[WatchSession]) -> Self {
        let mut order: Vec<usize> = (0..sessions.len()).filter(|at| sessions[*at].imported() && !sessions[*at].undated).collect();
        order.sort_by_key(|at| sessions[*at].started_at);
        let mut titles: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
        for at in &order {
            titles.entry(sessions[*at].id.as_str()).or_default().push(*at);
        }
        let mut ticked = BTreeMap::new();
        for run in titles.values().flat_map(|title| title.chunk_by(|one, next| together(&sessions[*one], &sessions[*next]))) {
            let first = sessions[run[0]].started_at;
            // A service gives a date picked by hand to all of them alike and on the
            // minute; a press is stamped as it happens.
            let alike = first.second() == 0 && run.iter().all(|at| sessions[*at].started_at == first);
            let long = || run.iter().map(|at| sessions[*at].seconds().max(SOME_EPISODE)).sum::<f64>() > AN_EVENING;
            let dated = match alike && run.len() >= PICKED_TOGETHER {
                true => Dated::Year,
                false if run.len() > 1 && long() => Dated::Never,
                false => continue,
            };
            ticked.extend(run.iter().map(|at| (*at, dated)));
        }
        let mut typed: BTreeMap<NaiveDate, f64> = BTreeMap::new();
        let rest: Vec<usize> = order.into_iter().filter(|at| !ticked.contains_key(at)).collect();
        for pair in rest.windows(2) {
            let next = &sessions[pair[1]];
            if together(&sessions[pair[0]], next) {
                *typed.entry(day_of(next)).or_default() += next.seconds();
            }
        }
        let crowded = typed.into_iter().filter(|(_, seconds)| *seconds > TYPED_IN).map(|(day, _)| day).collect();
        Self { ticked, crowded }
    }

    /// `at` is the session's place in the log.
    fn dated(&self, at: usize, session: &WatchSession) -> Dated {
        if !session.imported() {
            Dated::Day
        } else if session.undated {
            Dated::Never
        } else if let Some(dated) = self.ticked.get(&at) {
            *dated
        } else if self.crowded.contains(&day_of(session)) {
            Dated::Year
        } else {
            Dated::Day
        }
    }
}

/// Whether `next` came sooner after `one` than watching it takes. Half its length is
/// enough: credits are skipped, and a service rounds.
fn together(one: &WatchSession, next: &WatchSession) -> bool {
    let apart = (next.started_at - one.started_at).num_seconds() as f64;
    apart < (next.seconds() / 2.).max(60.)
}

fn day_of(session: &WatchSession) -> NaiveDate {
    session.started_at.with_timezone(&chrono::Local).date_naive()
}

fn inside(session: &WatchSession, period: Period) -> bool {
    let date = day_of(session);
    date >= period.start && date < period.end
}

/// The longest run of consecutive watched days, and the run still alive today
/// or yesterday (a day that has not happened yet does not break it).
fn streaks(watched: &BTreeSet<NaiveDate>, today: NaiveDate) -> ((usize, Option<NaiveDate>), usize) {
    let (mut longest, mut longest_end) = (0, None);
    let mut run = 0;
    let mut previous: Option<NaiveDate> = None;
    for &date in watched {
        if previous.is_some_and(|last| date == last + Duration::days(1)) {
            run += 1;
        } else {
            run = 1;
        }
        if run > longest {
            longest = run;
            longest_end = Some(date);
        }
        previous = Some(date);
    }
    let mut current = 0;
    if let Some(&last) = watched.last().filter(|last| **last >= today - Duration::days(1)) {
        current = 1;
        let mut cursor = last;
        for &date in watched.iter().rev().skip(1) {
            if date == cursor - Duration::days(1) {
                current += 1;
                cursor = date;
            } else {
                break;
            }
        }
    }
    ((longest, longest_end), current)
}

/// The longest gap between two watched days, inside the window.
fn longest_break(watched: &BTreeSet<NaiveDate>) -> Option<Break> {
    let mut best: Option<Break> = None;
    let mut previous: Option<NaiveDate> = None;
    for &date in watched {
        if let Some(last) = previous {
            let days = (date - last).num_days() - 1;
            if days > 0 && best.as_ref().is_none_or(|b| days as usize > b.days) {
                best = Some(Break { days: days as usize, last, back: date });
            }
        }
        previous = Some(date);
    }
    best
}

/// One chart column while it is being filled.
#[derive(Clone, Debug, Default)]
struct BucketAcc {
    seconds: f64,
    sessions: usize,
    top: HashMap<(String, String), f64>,
}

/// The chart's columns before any session is read: every day of a week or a
/// month, the twelve months of a year. All time is built from the sessions.
fn bucket_skeleton(period: Period) -> BTreeMap<NaiveDate, BucketAcc> {
    let mut buckets = BTreeMap::new();
    match period.span {
        Span::Week | Span::Month => {
            let mut date = period.start;
            while date < period.end {
                buckets.insert(date, BucketAcc::default());
                date += Duration::days(1);
            }
        }
        Span::Year => {
            let mut date = NaiveDate::from_ymd_opt(period.start.year(), 1, 1).unwrap_or(period.start);
            for _ in 0..12 {
                buckets.insert(date, BucketAcc::default());
                date = next_month(date);
            }
        }
        Span::All => {}
    }
    buckets
}

/// The first day of the chart column `date` belongs to.
fn bucket_start(date: NaiveDate, span: Span) -> NaiveDate {
    match span {
        Span::Week | Span::Month => date,
        Span::Year => NaiveDate::from_ymd_opt(date.year(), date.month(), 1).unwrap_or(date),
        Span::All => NaiveDate::from_ymd_opt(date.year(), 1, 1).unwrap_or(date),
    }
}

fn bucket_end(start: NaiveDate, span: Span) -> NaiveDate {
    match span {
        Span::Week | Span::Month => start + Duration::days(1),
        Span::Year => next_month(start),
        Span::All => NaiveDate::from_ymd_opt(start.year() + 1, 1, 1).unwrap_or(start + Duration::days(365)),
    }
}

fn next_month(first: NaiveDate) -> NaiveDate {
    let (year, month) = if first.month() == 12 { (first.year() + 1, 1) } else { (first.year(), first.month() + 1) };
    NaiveDate::from_ymd_opt(year, month, 1).unwrap_or(first)
}

/// Fills `All`'s empty years and turns the accumulators into chart columns.
fn fold_buckets(mut buckets: BTreeMap<NaiveDate, BucketAcc>, period: Period, today: NaiveDate) -> Vec<Bucket> {
    if period.span == Span::All {
        if let Some(first) = buckets.keys().next().copied() {
            // Through this year, so a gap since the last session still shows.
            let last_year = today.year().max(buckets.keys().next_back().map_or(first.year(), |last| last.year()));
            let mut date = NaiveDate::from_ymd_opt(first.year(), 1, 1).unwrap_or(first);
            while date.year() <= last_year {
                buckets.entry(date).or_default();
                date = NaiveDate::from_ymd_opt(date.year() + 1, 1, 1).unwrap_or(next_month(date));
            }
        }
    }
    buckets
        .into_iter()
        .map(|(start, acc)| {
            let mut top: Vec<TitleShare> =
                acc.top.into_iter().map(|((provider, id), seconds)| TitleShare { provider, id, seconds }).collect();
            top.sort_by(|a, b| b.seconds.total_cmp(&a.seconds).then_with(|| a.id.cmp(&b.id)));
            top.truncate(TOP_TITLES);
            Bucket { start, end: bucket_end(start, period.span), seconds: acc.seconds, sessions: acc.sessions, top, future: start > today }
        })
        .collect()
}

/// The days folded into months, for a year's bars: `(1..=12, seconds)`, in order,
/// including the months that have nothing yet.
pub fn months(days: &[Day]) -> Vec<(u32, f64)> {
    let mut out: Vec<(u32, f64)> = (1..=12).map(|month| (month, 0.)).collect();
    for day in days {
        if let Some(entry) = out.iter_mut().find(|(month, _)| *month == day.date.month()) {
            entry.1 += day.seconds;
        }
    }
    out
}

/// Today, as the app's clock reads it.
pub fn today() -> NaiveDate {
    Utc::now().with_timezone(&chrono::Local).date_naive()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{DateTime, TimeZone};

    fn at(year: i32, month: u32, day: u32, hour: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(year, month, day, hour, 0, 0).unwrap()
    }

    fn session(id: &str, kind: &str, started: DateTime<Utc>, elapsed: f64, finished: bool) -> WatchSession {
        WatchSession {
            provider: "stremio".into(),
            kind: kind.into(),
            id: id.into(),
            video_id: (kind == "series").then(|| format!("{id}:1:1")),
            season: (kind == "series").then_some(1),
            number: (kind == "series").then_some(1),
            name: format!("Title {id}"),
            year: None,
            title: format!("Title {id}"),
            started_at: started,
            ended_at: started,
            elapsed_seconds: elapsed,
            position_from_ms: 0,
            position_to_ms: 0,
            duration_ms: 0,
            finished,
            imported_at: None,
            undated: false,
            known_by: Vec::new(),
        }
    }

    #[test]
    fn what_was_watched_elsewhere_counts_by_its_length_and_only_on_a_day_it_fits() {
        let now = Utc.with_ymd_and_hms(2026, 12, 23, 12, 0, 7).unwrap();
        let today = now.with_timezone(&chrono::Local).date_naive();
        let import = |id: &str, at: DateTime<Utc>, minutes: u64, undated: bool| WatchSession {
            duration_ms: minutes * 60_000,
            imported_at: Some(now),
            undated,
            ..session(id, "movie", at, 0., true)
        };
        let mut all = vec![session("here", "movie", now, 3600., true), import("film", now, 120, false), import("old", now, 90, true)];
        // A whole show ticked today: it hides nothing else of the day.
        all.extend((0..180).map(|_| WatchSession { kind: "series".into(), ..import("show", now, 22, false) }));
        // Two hundred films entered on one afternoon of last year.
        all.extend((0..200).map(|n| import(&format!("bulk{n}"), now - Duration::days(400), 100, false)));

        let year = compute(&all, period(Span::Year, today));
        assert_eq!((year.totals.sessions, year.totals.seconds, year.undated), (2, 3. * 3600., 0));
        assert_eq!(year.longest.as_ref().map(|record| record.id.as_str()), Some("here"), "nobody timed the other");
        assert_eq!(year.day_parts.iter().sum::<f64>(), 3600., "nor knows its hour");

        let life = compute(&all, period(Span::All, today));
        assert_eq!((life.totals.films, life.undated), (203, 181));
        assert!((life.totals.seconds - (3600. * 3. + 90. * 60. + 200. * 6000. + 180. * 1320.)).abs() < 1e-6);
        assert_eq!(life.days_played, 1, "the afternoon of typing is no day of watching");
        let bars: Vec<_> = life.buckets.iter().map(|bucket| (bucket.start.year(), bucket.sessions)).collect();
        assert_eq!(bars, [(2025, 200), (2026, 2)], "their year is still said");
    }

    #[test]
    fn a_binge_keeps_its_day_and_a_ticked_season_does_not() {
        let start = at(2026, 11, 10, 8);
        let today = NaiveDate::from_ymd_opt(2026, 11, 16).unwrap();
        // `count` episodes of 50 minutes, `apart` seconds from one to the next.
        let season = |count: i64, apart: i64, start: DateTime<Utc>| -> Vec<WatchSession> {
            let one = |n: i64| WatchSession {
                duration_ms: 50 * 60_000,
                imported_at: Some(start),
                ..session("tt1", "series", start + Duration::seconds(n * apart), 0., true)
            };
            (0..count).map(one).collect()
        };
        let on_a_day = |log: &[WatchSession]| compute(log, period(Span::Month, today)).totals.sessions;
        let whole = |log: &[WatchSession]| {
            let life = compute(log, period(Span::All, today));
            (life.totals.sessions, life.undated)
        };
        let binge = season(11, 48 * 60, start);
        assert_eq!((on_a_day(&binge), whole(&binge)), (11, (11, 0)), "nine hours, one after the other");
        let ticked = season(6, 1, start);
        assert_eq!((on_a_day(&ticked), whole(&ticked)), (0, (6, 6)), "five hours in six seconds");
        assert_eq!(on_a_day(&season(3, 1, start)), 3, "tonight's, marked together");
        let picked = season(8, 0, start);
        assert_eq!((on_a_day(&picked), whole(&picked)), (0, (8, 0)), "a date picked for the season: its year is known");
    }

    #[test]
    fn a_month_has_a_bucket_for_every_day_something_or_nothing() {
        let today = NaiveDate::from_ymd_opt(2026, 11, 16).unwrap();
        let period = period(Span::Month, today);
        assert_eq!(period.start, NaiveDate::from_ymd_opt(2026, 11, 1).unwrap());
        let sessions = [session("tt1", "movie", at(2026, 11, 3, 20), 7_200., true)];
        let recap = compute(&sessions, period);
        assert_eq!(recap.days.len(), 16, "the first of the month through today");
        assert_eq!(recap.days[2].date, NaiveDate::from_ymd_opt(2026, 11, 3).unwrap());
        assert!((recap.days[2].seconds - 7_200.).abs() < 1e-9);
        assert_eq!(recap.days[2].sessions, 1);
        assert_eq!(recap.totals.sessions, 1);
        assert!((recap.totals.hours() - 2.).abs() < 1e-9);
        assert_eq!((recap.totals.films, recap.totals.series), (1, 0));
        assert_eq!(recap.totals.finished, 1);
    }

    #[test]
    fn a_week_starts_on_monday_and_a_year_on_january_first() {
        let monday = NaiveDate::from_ymd_opt(2026, 11, 16).unwrap();
        let week = period(Span::Week, monday);
        assert_eq!(week.start, monday);
        let sunday = NaiveDate::from_ymd_opt(2026, 11, 22).unwrap();
        assert_eq!(period(Span::Week, sunday).start, monday, "the same week");
        let year = period(Span::Year, monday);
        assert_eq!(year.start, NaiveDate::from_ymd_opt(2026, 1, 1).unwrap());
        assert_eq!(year.end, NaiveDate::from_ymd_opt(2026, 11, 17).unwrap(), "through today, tomorrow as the end");
    }

    #[test]
    fn sessions_outside_the_window_are_ignored() {
        let today = NaiveDate::from_ymd_opt(2026, 11, 16).unwrap();
        let sessions =
            [session("tt1", "movie", at(2026, 10, 31, 22), 3_600., true), session("tt2", "movie", at(2026, 11, 2, 22), 1_800., false)];
        let recap = compute(&sessions, period(Span::Month, today));
        assert_eq!(recap.totals.sessions, 1, "October is not this month");
        assert_eq!(recap.titles.len(), 1);
        assert_eq!(recap.titles[0].id, "tt2");
    }

    #[test]
    fn all_time_counts_what_it_has_and_keeps_only_days_that_happened() {
        let today = NaiveDate::from_ymd_opt(2026, 11, 16).unwrap();
        let sessions = [
            session("tt1", "movie", at(2024, 1, 5, 21), 3_600., true),
            session("tt1", "movie", at(2026, 11, 15, 21), 3_600., true),
            session("tt2", "series", at(2026, 11, 15, 22), 2_400., false),
        ];
        let recap = compute(&sessions, period(Span::All, today));
        assert_eq!(recap.totals.sessions, 3);
        assert_eq!(recap.totals.titles, 2, "a rewatch is not a second title");
        assert_eq!(recap.days.len(), 2, "only days with something");
        assert_eq!(recap.titles[0].id, "tt1", "most watched first");
        assert!((recap.titles[0].hours() - 2.).abs() < 1e-9);
        assert_eq!(recap.titles[0].sessions, 2);
        assert_eq!(recap.titles[1].kind, "series");
    }

    #[test]
    fn the_streak_going_on_is_not_cut_by_the_window() {
        let today = NaiveDate::from_ymd_opt(2026, 11, 2).unwrap();
        let sessions = [
            session("a", "movie", at(2026, 10, 31, 20), 600., true),
            session("b", "movie", at(2026, 11, 1, 20), 600., true),
            session("c", "movie", at(2026, 11, 2, 20), 600., true),
        ];
        let recap = compute(&sessions, period(Span::Month, today));
        assert_eq!(recap.current_streak, 3, "it began last month");
        assert_eq!(recap.longest_streak.0, 2, "the longest is this window's");
    }

    #[test]
    fn streaks_count_consecutive_days_and_a_binge_is_three_in_one() {
        let today = NaiveDate::from_ymd_opt(2026, 11, 16).unwrap();
        let sessions = [
            session("a", "movie", at(2026, 11, 12, 20), 600., true),
            session("b", "movie", at(2026, 11, 13, 20), 600., true),
            session("c", "movie", at(2026, 11, 14, 20), 600., true),
            session("d", "movie", at(2026, 11, 14, 21), 600., true),
            session("e", "movie", at(2026, 11, 14, 22), 600., true),
            session("f", "movie", at(2026, 11, 16, 20), 600., true),
        ];
        let recap = compute(&sessions, period(Span::Month, today));
        assert_eq!(recap.longest_streak.0, 3, "the 12th, 13th and 14th");
        assert_eq!(recap.longest_streak.1, NaiveDate::from_ymd_opt(2026, 11, 14), "ending on the last of the run");
        assert_eq!(recap.current_streak, 1, "the 16th alone: the 15th had nothing");
        assert_eq!(recap.binge_days, 1, "three sessions on the 14th");
    }

    #[test]
    fn the_hour_of_the_day_is_read_on_the_local_clock() {
        let today = NaiveDate::from_ymd_opt(2026, 11, 16).unwrap();
        let sessions = [session("a", "movie", at(2026, 11, 15, 3), 600., true), session("b", "movie", at(2026, 11, 15, 21), 600., true)];
        let recap = compute(&sessions, period(Span::Month, today));
        assert_eq!((recap.early, recap.evening), (1, 1), "03:00 and 21:00 as the viewer's clock reads them");
    }

    #[test]
    fn a_years_days_fold_into_twelve_months() {
        let today = NaiveDate::from_ymd_opt(2026, 11, 16).unwrap();
        let sessions = [session("a", "movie", at(2026, 2, 3, 20), 3_600., true), session("b", "movie", at(2026, 2, 4, 20), 1_800., true)];
        let recap = compute(&sessions, period(Span::Year, today));
        let months = months(&recap.days);
        assert_eq!(months.len(), 12);
        assert!((months[1].1 - 5_400.).abs() < 1e-9, "February holds both");
        assert!((months[0].1).abs() < 1e-9, "January is empty, not missing");
    }

    #[test]
    fn an_empty_window_is_an_empty_recap() {
        let today = NaiveDate::from_ymd_opt(2026, 11, 16).unwrap();
        let recap = compute(&[], period(Span::Week, today));
        assert_eq!(recap.totals.sessions, 0);
        // 2026-11-16 is a Monday: the week has only started, so it holds today.
        assert_eq!(recap.days.len(), 1);
        assert!(recap.titles.is_empty());
        assert_eq!(recap.longest_streak.0, 0);
        assert!(recap.busiest_day().is_none());
        assert_eq!(recap.buckets.len(), 1, "the chart still shows today");
        assert_eq!(recap.days_elapsed, 1);
        assert_eq!(recap.days_played, 0);
        assert!(recap.longest.is_none());
        assert!(recap.longest_break.is_none());
        assert!(recap.providers.is_empty());
    }

    #[test]
    fn the_chart_columns_follow_the_span_and_keep_the_gaps() {
        let today = NaiveDate::from_ymd_opt(2026, 11, 16).unwrap();
        let sessions = [
            session("a", "movie", at(2026, 2, 3, 20), 3_600., true),
            session("b", "series", at(2026, 2, 4, 20), 1_800., false),
            session("c", "movie", at(2026, 11, 15, 20), 1_200., true),
        ];
        let year = compute(&sessions, period(Span::Year, today));
        assert_eq!(year.buckets.len(), 12, "every month, not only the played ones");
        assert!((year.buckets[1].seconds - 5_400.).abs() < 1e-9, "February holds both");
        assert_eq!(year.buckets[1].sessions, 2);
        assert_eq!(year.buckets[1].top.len(), 2);
        assert!(year.buckets[11].future, "December has not begun");
        assert!(!year.buckets[10].future, "November is running");

        let month = compute(&sessions, period(Span::Month, today));
        assert_eq!(month.buckets.len(), 16);
        assert_eq!(month.buckets[14].start, NaiveDate::from_ymd_opt(2026, 11, 15).unwrap());
        assert!((month.buckets[14].seconds - 1_200.).abs() < 1e-9);

        let all = compute(
            &[session("a", "movie", at(2024, 5, 3, 20), 3_600., true), session("b", "movie", at(2026, 11, 15, 20), 3_600., true)],
            period(Span::All, today),
        );
        let years: Vec<i32> = all.buckets.iter().map(|bucket| bucket.start.year()).collect();
        assert_eq!(years, [2024, 2025, 2026], "a silent year is a column at zero");
    }

    #[test]
    fn the_heat_grid_and_day_parts_read_the_local_clock() {
        let today = NaiveDate::from_ymd_opt(2026, 11, 16).unwrap();
        let start = at(2026, 11, 15, 21);
        let recap = compute(&[session("a", "movie", start, 3_600., true)], period(Span::Month, today));
        let local = start.with_timezone(&chrono::Local);
        let weekday = local.weekday().num_days_from_monday() as usize;
        let hour = local.hour() as usize;
        assert!((recap.heat[weekday][hour] - 3_600.).abs() < 1e-9);
        assert!((recap.heat.iter().flatten().sum::<f64>() - 3_600.).abs() < 1e-9);
        assert!((recap.day_parts[hour / 6] - 3_600.).abs() < 1e-9);
        assert_eq!(recap.weekend_seconds, if weekday >= 5 { 3_600. } else { 0. });
    }

    #[test]
    fn records_name_the_longest_session_break_and_previous_window() {
        let today = NaiveDate::from_ymd_opt(2026, 11, 16).unwrap();
        let sessions = [
            session("tt1", "movie", at(2026, 11, 2, 20), 7_200., true),
            session("tt2", "movie", at(2026, 11, 5, 20), 3_600., true),
            session("tt1", "movie", at(2026, 11, 6, 20), 1_800., true),
            session("tt9", "movie", at(2026, 10, 5, 22), 3_600., true),
        ];
        let recap = compute(&sessions, period(Span::Month, today));
        let longest = recap.longest.as_ref().expect("a longest session");
        assert_eq!((longest.id.as_str(), longest.seconds), ("tt1", 7_200.));
        assert!((recap.previous_seconds.unwrap_or_default() - 3_600.).abs() < 1e-9, "October's first days");
        let gap = recap.longest_break.as_ref().expect("a break between the 2nd and the 5th");
        assert_eq!(
            (gap.days, gap.last, gap.back),
            (2, NaiveDate::from_ymd_opt(2026, 11, 2).unwrap(), NaiveDate::from_ymd_opt(2026, 11, 5).unwrap())
        );
        assert_eq!(recap.days_played, 3);
        assert_eq!(recap.days_elapsed, 16);
    }

    #[test]
    fn all_time_streaks_do_not_bridge_a_missing_day() {
        let today = NaiveDate::from_ymd_opt(2026, 11, 16).unwrap();
        let sessions = [
            session("a", "movie", at(2024, 1, 1, 20), 600., true),
            session("a", "movie", at(2024, 1, 2, 20), 600., true),
            session("a", "movie", at(2024, 1, 4, 20), 600., true),
        ];
        let recap = compute(&sessions, period(Span::All, today));
        assert_eq!(recap.longest_streak.0, 2, "the 3rd is a gap");
        assert_eq!(recap.longest_streak.1, Some(NaiveDate::from_ymd_opt(2024, 1, 2).unwrap()));
        assert_eq!(recap.current_streak, 0, "the log ends long before today");
    }

    #[test]
    fn the_window_before_is_compared_to_the_same_elapsed_days() {
        let today = NaiveDate::from_ymd_opt(2026, 11, 16).unwrap();
        let month = previous_to_date(period(Span::Month, today), today).unwrap();
        assert_eq!(month.start, NaiveDate::from_ymd_opt(2026, 10, 1).unwrap());
        assert_eq!(month.end, NaiveDate::from_ymd_opt(2026, 10, 17).unwrap(), "the first sixteen days of October");
        let week = previous_to_date(period(Span::Week, today), today).unwrap();
        assert_eq!(week.start, NaiveDate::from_ymd_opt(2026, 11, 9).unwrap());
        assert_eq!(week.end, NaiveDate::from_ymd_opt(2026, 11, 10).unwrap(), "the same day of the previous week");
        let sunday = NaiveDate::from_ymd_opt(2026, 11, 22).unwrap();
        let whole = previous_to_date(period(Span::Week, sunday), sunday).unwrap();
        assert_eq!(whole.end, NaiveDate::from_ymd_opt(2026, 11, 16).unwrap(), "a finished week takes the whole one before");
        assert!(previous_to_date(period(Span::All, today), today).is_none());
    }

    #[test]
    fn a_january_month_compares_with_the_december_before_it() {
        let today = NaiveDate::from_ymd_opt(2026, 1, 15).unwrap();
        let previous = previous_to_date(period(Span::Month, today), today).unwrap();
        assert_eq!(previous.start, NaiveDate::from_ymd_opt(2025, 12, 1).unwrap());
        assert_eq!(previous.end, NaiveDate::from_ymd_opt(2025, 12, 16).unwrap());
    }

    #[test]
    fn a_session_without_its_title_uses_the_shows_name() {
        let today = NaiveDate::from_ymd_opt(2026, 11, 16).unwrap();
        let mut show = session("tt1", "series", at(2026, 11, 16, 20), 600., false);
        show.title.clear();
        show.name = "A Show".into();
        let recap = compute(&[show], period(Span::Month, today));
        assert_eq!(recap.titles[0].title, "A Show");
    }

    #[test]
    fn a_web_video_is_time_and_no_film() {
        let now = Utc::now();
        let recap = compute(&[session("clip", VIDEO, now, 600., true)], period(Span::Week, now.with_timezone(&chrono::Local).date_naive()));
        assert!((recap.providers[0].seconds - 600.).abs() < 1e-9);
        assert_eq!((recap.film_seconds, recap.series_seconds, recap.totals.films), (0., 0., 0));
    }

    #[test]
    fn providers_and_the_two_kinds_split_the_time() {
        let today = NaiveDate::from_ymd_opt(2026, 11, 16).unwrap();
        let mut a = session("tt1", "movie", at(2026, 11, 15, 20), 3_600., true);
        a.provider = "stremio".into();
        let mut b = session("tt2", "series", at(2026, 11, 15, 21), 7_200., false);
        b.provider = "simkl".into();
        let recap = compute(&[a, b], period(Span::Month, today));
        assert_eq!(recap.providers[0].provider, "simkl");
        assert_eq!((recap.providers[0].seconds, recap.providers[0].sessions), (7_200., 1));
        assert!((recap.film_seconds - 3_600.).abs() < 1e-9);
        assert!((recap.series_seconds - 7_200.).abs() < 1e-9);
    }
}
