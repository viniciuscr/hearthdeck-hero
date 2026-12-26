//! Keeping the person's watch history in step with the trackers they enabled.
//!
//! **The local record is the truth.** Playback and manual marks write
//! `movies.json` / `watch-sessions.json` first, then queue what happened in the
//! outbox ([`heronite_watch_state::tracking`]). This module drains that outbox —
//! on a background thread, never on the way of a playback or a page — and turns
//! what it cannot deliver into a pending count a screen can show.
//!
//! A tracker nobody signed in to is not queued for: the outbox only grows while
//! a destination exists, and [`backfill_for`] is there for the history from before.

use std::collections::HashMap;

use anyhow::Result;
use chrono::{DateTime, Utc};
use heronite_data::paths::AppPaths;
use heronite_watch_animeids::list::AnimeSet;
use heronite_watch_core::http::UreqTransport;
use heronite_watch_core::progress::{finished, WatchedState};
use heronite_watch_core::tracker::{Delivery, ListChange, TrackEvent, TrackedTitle, TrackedView, TrackedWatch, WatchTracker};
use heronite_watch_core::types::MovieProgress;
use heronite_watch_player::player::PlaybackOutcome;
use heronite_watch_state::sessions::WatchSession;
use heronite_watch_state::tracking;

use crate::identity::{anime_only, as_anime, canon, slot, Slot};
use crate::playback::PlaybackRequest;

/// What the facade needs to know about one tracker: how to tell it is usable, and
/// how to build the deliverer for a drain. A second tracker is another module
/// implementing this and one line in [`adapters`] — no branch anywhere else.
pub trait TrackerAdapter: Sync {
    fn id(&self) -> &'static str;
    /// How a screen or a log calls it.
    fn name(&self) -> &'static str;
    /// Whether this machine can use it right now (signed in, credentials there).
    fn ready(&self, app: &AppPaths) -> bool;
    /// The deliverer for one drain; `Err` when it cannot be built (a dead session).
    fn build<'a>(&self, app: &AppPaths, http: &'a UreqTransport) -> Result<Box<dyn WatchTracker + 'a>>;
}

/// Every tracker this build ships, in registry order.
pub fn adapters() -> &'static [&'static dyn TrackerAdapter] {
    static ALL: [&'static dyn TrackerAdapter; 3] =
        [&crate::simkl_adapter::SIMKL, &crate::anime_adapters::ANILIST, &crate::anime_adapters::MAL];
    &ALL
}

/// How a tracker is called on a screen.
pub fn name(id: &str) -> &'static str {
    adapters().iter().find(|adapter| adapter.id() == id).map(|adapter| adapter.name()).unwrap_or("Tracker")
}

/// What a drain did, and how much is left.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// Events at least one tracker took.
    pub delivered: usize,
    /// Events a tracker refused (the title is not in its catalogue).
    pub unmatched: usize,
    /// Still owed to at least one enabled tracker.
    pub pending: usize,
    /// The last failure a screen should show, when one happened.
    pub failed: Option<String>,
}

/// What is waiting, for the settings card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pending {
    pub count: usize,
    /// The last **temporary** fault: it goes away once a drain succeeds.
    pub last_error: Option<String>,
    /// Titles a tracker refused for good, newest first: not a sync fault.
    pub unmatched: Vec<String>,
}

/// Events one drain delivers to each tracker. Each may be two requests (a paused playback is
/// one), so the run stays bounded and a hand full of marks does not turn into
/// minutes of background work.
pub const MAX_PER_RUN: usize = 40;

/// The trackers this build can use **now**: signed in, with the app's credential.
pub fn available(app: &AppPaths) -> Vec<String> {
    adapters().iter().filter(|adapter| adapter.ready(app)).map(|adapter| adapter.id().to_owned()).collect()
}

/// The trackers the person turned on, among the ones this build can use.
pub fn enabled(app: &AppPaths) -> Vec<String> {
    let chosen = heronite_watch_state::settings::read(app).trackers;
    let ready = available(app);
    chosen.into_iter().filter(|id| ready.contains(id)).collect()
}

/// Queues what one playback did, after the local files were written. Local only:
/// nothing here touches the network.
pub fn record_playback(app: &AppPaths, request: &PlaybackRequest, previous: Option<&MovieProgress>, outcome: &PlaybackOutcome) {
    if outcome.position_ms == 0 && outcome.duration_ms == 0 {
        return;
    }
    let Some(view) = view_of(request) else {
        log::debug!("not queueing {}: the episode's season and number are unknown", request.id);
        return;
    };
    let state = WatchedState::of(outcome.position_ms, outcome.duration_ms, finished(outcome.position_ms, outcome.duration_ms));
    let watch = match state {
        WatchedState::Unwatched => return,
        WatchedState::Watched => TrackedWatch::Watched,
        // Leaving a title part-way is a paused position — but not for something
        // that was already watched: a rewatch stopped early is not a new watch.
        WatchedState::InProgress { .. } if was_watched(request, previous) => {
            log::debug!("not queueing a rewatch of {} that stopped part-way", request.id);
            return;
        }
        WatchedState::InProgress { position_ms, duration_ms } => TrackedWatch::InProgress { position_ms, duration_ms },
    };
    queue(app, TrackEvent { seq: 0, at: Utc::now(), title: title_of(request), view, watch });
}

/// Queues a mark the person made by hand (a tick, or taking the tick away).
pub fn record_manual(app: &AppPaths, title: TrackedTitle, view: TrackedView, watch: TrackedWatch) {
    // A series marked before its episode list is known has nothing a tracker can
    // understand: a film's mark on a show would be posted as a movie entry.
    if view == TrackedView::Movie && title.kind == "series" {
        log::info!("not sending {}: a series mark needs its episode, and its list is not here yet", title.title);
        return;
    }
    queue(app, TrackEvent { seq: 0, at: Utc::now(), title, view, watch });
}

/// Queues that the person took a title off Continue watching; `view` is where it
/// was left, by which an anime tracker tells the season.
pub(crate) fn record_set_aside(app: &AppPaths, title: TrackedTitle, view: TrackedView, at: DateTime<Utc>) {
    queue(app, TrackEvent { seq: 0, at, title, view, watch: TrackedWatch::SetAside });
}

/// What is waiting, for a screen to show.
pub fn pending(app: &AppPaths) -> Pending {
    let enabled = enabled(app);
    let file = tracking::read(app);
    Pending {
        count: tracking::pending(&file, &enabled),
        last_error: tracking::last_error(&file, &enabled),
        unmatched: tracking::notices(&file).to_vec(),
    }
}

/// Forgets the titles a tracker refused: they belong to the account that was
/// signed in, so signing out or forgetting it clears them.
pub fn clear_notices(app: &AppPaths) -> Result<()> {
    tracking::clear_notices(app)
}

/// How long a tracker that refuses the sign-in is left alone by the timer.
const REFUSED: chrono::Duration = chrono::Duration::minutes(30);

/// Sends what is due because the person did something, and reports what is left.
/// Blocking: call it off the UI thread.
pub fn drain(app: &AppPaths) -> Result<Report> {
    crate::continuing::tell_accounts(app);
    drain_with(app, true)
}

/// [`drain`] for a timer: costs a file read when nothing waits, and leaves alone a
/// tracker that refused the sign-in a moment ago.
pub fn drain_due(app: &AppPaths) -> Result<Report> {
    crate::continuing::tell_accounts(app);
    let file = tracking::read(app);
    if file.events.is_empty() && file.backfills.is_empty() {
        return Ok(Report::default());
    }
    drain_with(app, false)
}

fn drain_with(app: &AppPaths, pressed: bool) -> Result<Report> {
    let enabled = enabled(app);
    let left = || Report { pending: tracking::pending(&tracking::read(app), &enabled), ..Report::default() };
    if enabled.is_empty() {
        return Ok(left());
    }
    // One send at a time, and none beside an import. Another send already waiting
    // reads the outbox after this moment: it takes what this one came for.
    let Some(_turn) = crate::turn::take(app, crate::turn::Kind::Send) else { return Ok(left()) };

    let http = UreqTransport::new();
    // What the anime trackers call a title. Without it they are sent only what
    // names itself, and the rest stays owed.
    let set = enabled.iter().any(|id| anime_only(id)).then(|| crate::catalog::anime_set(&http, app)).flatten();
    let waiting = tracking::read(app);
    if !waiting.backfills.is_empty() || (set.is_some() && !waiting.events.is_empty()) {
        let history = history(&crate::watched::sessions(app), set.as_deref());
        tracking::update(app, |file| {
            feed(file, &history, &enabled, set.as_deref());
            if let Some(set) = &set {
                drop_strangers(file, set, &enabled);
            }
            Ok(())
        })?;
    }
    // What to send, from a snapshot: the file is not held open while the network
    // answers, so a mark queued meanwhile is applied to the same file afterwards.
    let now = Utc::now();
    let snapshot = tracking::read(app);
    let asked: Vec<String> = enabled.iter().filter(|id| !tracking::paused(&snapshot, id, pressed, now)).cloned().collect();
    let deliverers = deliverers(app, &http, &asked);
    if deliverers.is_empty() {
        return Ok(left());
    }
    // Every id of the entry goes along: the tracker need not ask anybody for its own.
    let ids = set.as_ref().map(|set| set.by_anilist()).unwrap_or_default();
    let told = |id: &str, event: &TrackEvent| {
        let mut event = told_as(set.as_deref(), id, event)?;
        if let Some(anime) = event.title.anime.as_mut().filter(|_| anime_only(id)) {
            if let Some(all) = anime.anilist.and_then(|anilist| ids.get(&anilist)) {
                anime.fill(all);
            }
        }
        Some(event)
    };
    let live = Live {
        // The person may have changed their mind since the snapshot: what is no
        // longer in the outbox was replaced by something newer.
        owed: &|seq| tracking::read(app).events.iter().any(|queued| queued.event.seq == seq),
        planned: &|event| on_watchlist(app, &event.title),
        told_as: &told,
    };
    let sent: Vec<(&'static str, Sent)> =
        deliverers.iter().map(|(id, tracker)| (*id, send_due(id, tracker.as_ref(), &snapshot, now, &live))).collect();

    let mut report = Report::default();
    for (id, sent) in &sent {
        report.delivered += sent.results.iter().filter(|(_, delivery)| matches!(delivery, Delivery::Delivered)).count();
        report.unmatched += sent.results.iter().filter(|(_, delivery)| matches!(delivery, Delivery::Unmatched(_))).count();
        report.failed = sent.failed.clone().or(report.failed);
        for (seq, _) in sent.results.iter().filter(|(_, delivery)| matches!(delivery, Delivery::Delivered)) {
            let event = snapshot.events.iter().map(|queued| &queued.event).find(|event| event.seq == *seq);
            if let Some(event) = event.filter(|event| event.watch == TrackedWatch::Unwatched && event.view == TrackedView::Movie) {
                // It no longer counts as watched there, so a later "plan to watch"
                // for it may be sent again.
                crate::import::no_longer_elsewhere(app, id, &event.title);
            }
        }
    }
    if report.delivered + report.unmatched > 0 {
        log::info!("trackers: {} delivered, {} unmatched", report.delivered, report.unmatched);
    }

    let now = Utc::now();
    tracking::update(app, |file| {
        let mut delivered: Vec<TrackEvent> = Vec::new();
        for (id, sent) in sent {
            note_pause(file, id, sent.pause, sent.results.iter().any(|(_, delivery)| !matches!(delivery, Delivery::Retry { .. })));
            for (seq, delivery) in sent.results {
                match delivery {
                    Delivery::Delivered => {
                        if let Some(queued) = queued_mut(file, seq) {
                            tracking::delivered(queued, id);
                            // As it was told: that is how it will come back.
                            delivered.extend(told(id, &queued.event));
                        }
                    }
                    Delivery::Unmatched(reason) => tracking::unmatched(file, seq, id, &reason, now),
                    Delivery::Retry { reason, after } => {
                        if let Some(queued) = queued_mut(file, seq) {
                            tracking::retry(queued, id, &reason, after, now);
                        }
                    }
                }
            }
        }
        // Our own write, remembered so a pull ignores it coming back — and noted
        // before `prune`, which would otherwise erase the evidence.
        for event in delivered {
            tracking::record_pushed(file, &event, now);
        }
        tracking::prune(file, &enabled);
        report.pending = tracking::pending(file, &enabled);
        Ok(())
    })?;
    Ok(report)
}

/// Keeps a new pause; an answer that settled something lifts the old one.
fn note_pause(file: &mut tracking::TrackingFile, id: &str, pause: Option<tracking::Pause>, answered: bool) {
    match pause {
        Some(pause) => {
            file.paused.insert(id.to_owned(), pause);
        }
        None if answered => {
            file.paused.remove(id);
        }
        None => {}
    }
}

/// Whether the person means to watch this title: it is on the shelf's watchlist.
fn on_watchlist(app: &AppPaths, title: &TrackedTitle) -> bool {
    heronite_watch_state::personal::read(app).watchlist.iter().any(|item| {
        title.imdb.as_deref() == Some(item.id.as_str())
            || title.anime.as_ref().is_some_and(|ids| anime_of(&item.id).is_some_and(|own| own.shares(ids)))
    })
}

/// What a send asks of the files while it runs.
struct Live<'a> {
    /// Whether the event is still in the outbox.
    owed: &'a dyn Fn(u64) -> bool,
    /// Whether its title is on the watchlist here.
    planned: &'a dyn Fn(&TrackEvent) -> bool,
    /// The event as one tracker knows it; `None` when that cannot be said now.
    told_as: &'a dyn Fn(&str, &TrackEvent) -> Option<TrackEvent>,
}

/// `event` in `tracker`'s own terms: an anime tracker knows neither IMDb ids nor a
/// show's later seasons. `None` when it is no anime, or no list is here to say.
fn told_as(set: Option<&AnimeSet>, tracker: &str, event: &TrackEvent) -> Option<TrackEvent> {
    if !anime_only(tracker) {
        return Some(event.clone());
    }
    match set {
        Some(set) => as_anime(set, event),
        None => event.title.anime.as_ref().is_some_and(|ids| !ids.is_empty()).then(|| event.clone()),
    }
}

/// Settles, for the anime trackers, every event about something that is no anime:
/// it will never be there, so it is neither owed nor a failure.
fn drop_strangers(file: &mut tracking::TrackingFile, set: &AnimeSet, on: &[String]) {
    for queued in &mut file.events {
        if as_anime(set, &queued.event).is_none() {
            on.iter().filter(|id| anime_only(id)).for_each(|id| tracking::done_for(queued, id));
        }
    }
    tracking::prune(file, on);
}

/// What one tracker made of its events.
#[derive(Default)]
struct Sent {
    results: Vec<(u64, Delivery)>,
    /// The last failure.
    failed: Option<String>,
    /// How long to leave it alone.
    pause: Option<tracking::Pause>,
}

/// Sends one tracker what it is owed, up to [`MAX_PER_RUN`], at the pace it takes.
/// One tracker at a time, with a limit of its own: a sign-in one of them refuses,
/// or a long backlog, is no reason for the others to hear nothing.
///
/// The first event it does not take now ends its run: a dead sign-in, a rate limit
/// and a network that is down all say the same to the next event.
fn send_due(id: &str, tracker: &dyn WatchTracker, snapshot: &tracking::TrackingFile, now: DateTime<Utc>, live: &Live<'_>) -> Sent {
    let mut sent = Sent::default();
    let due = snapshot.events.iter().filter(|queued| tracking::due(queued, id, now));
    for (seq, event) in due.filter_map(|queued| Some((queued.event.seq, (live.told_as)(id, &queued.event)?))).take(MAX_PER_RUN) {
        let event = &event;
        if !sent.results.is_empty() {
            std::thread::sleep(tracker.pace());
        }
        if !(live.owed)(seq) {
            continue;
        }
        let unwatched_film = event.watch == TrackedWatch::Unwatched && event.view == TrackedView::Movie;
        let answer = if unwatched_film && (live.planned)(event) { tracker.unwatch_planned(event) } else { tracker.deliver(event) };
        let (delivery, pause) = settle(answer);
        // One line per attempt: the only place a person can see that the remote
        // tracker took the mark, or why it did not.
        match &delivery {
            Delivery::Delivered => log::info!("{id} took {}", describe(event)),
            Delivery::Unmatched(reason) => log::info!("{id} could not match {}: {reason}", describe(event)),
            Delivery::Retry { reason, after } => {
                let wait = after.map(|wait| format!(", again in {} s", wait.num_seconds())).unwrap_or_default();
                log::warn!("{id} did not take {}: {reason}{wait}", describe(event));
                sent.failed = Some(reason.clone());
            }
        }
        sent.pause = pause;
        let stop = matches!(delivery, Delivery::Retry { .. });
        sent.results.push((seq, delivery));
        if stop {
            break;
        }
    }
    sent
}

/// One answer as a delivery, and how long it asks us to stay away. An `Err` is an
/// account that cannot be used (a dead token): owed, and not asked every minute.
fn settle(answer: Result<Delivery>) -> (Delivery, Option<tracking::Pause>) {
    let now = Utc::now();
    match answer {
        Ok(Delivery::Retry { reason, after: Some(wait) }) => {
            let until = now.checked_add_signed(wait).unwrap_or(now + REFUSED);
            (Delivery::Retry { reason, after: Some(wait) }, Some(tracking::Pause { until, theirs: true }))
        }
        Ok(delivery) => (delivery, None),
        Err(error) => {
            let delivery = Delivery::Retry { reason: format!("{error:#}"), after: None };
            (delivery, Some(tracking::Pause { until: now + REFUSED, theirs: false }))
        }
    }
}

/// Queues the finished history already on this machine for **one** tracker: the
/// one just switched on. It goes over in batches ([`feed`]), so a long one does
/// not push its own oldest part out of the outbox. Returns how many titles and
/// episodes that is.
pub fn backfill_for(app: &AppPaths, tracker: &str) -> Result<usize> {
    let on = enabled(app);
    if !on.iter().any(|id| id == tracker) {
        return Ok(0);
    }
    let set = anime_only(tracker).then(|| crate::catalog::anime_set(&UreqTransport::new(), app)).flatten();
    let history = history(&crate::watched::sessions(app), set.as_deref());
    tracking::update(app, |file| {
        // One still on its way goes on from where it was.
        let after = file.backfills.get(tracker).and_then(|known| known.after.clone());
        file.backfills.insert(tracker.to_owned(), tracking::Backfill { until: Utc::now(), after, played_until: None });
        let total = remaining(file, tracker, &history, set.as_deref()).len();
        feed(file, &history, &on, set.as_deref());
        Ok(total)
    })
}

/// Owes what an import from `from` brought to the other trackers that are on, so
/// the services agree with this machine and so with each other. Local only: the
/// next send takes it. None of them lowers what it has, and one known to have a
/// watch already is not told it again.
pub(crate) fn share(app: &AppPaths, from: &str) {
    let others: Vec<String> = enabled(app).into_iter().filter(|id| id != from).collect();
    if others.is_empty() {
        return;
    }
    let owed = tracking::update(app, |file| {
        others.iter().for_each(|id| owe_learned(file, id, Utc::now()));
        Ok(())
    });
    if let Err(error) = owed {
        log::warn!("{from}: passing on what it knew: {error:#}");
    }
}

/// Arms `tracker`'s history for what was learned since its last one. What played
/// here meanwhile reached it as it happened.
fn owe_learned(file: &mut tracking::TrackingFile, tracker: &str, now: DateTime<Utc>) {
    let last = file.backfilled.get(tracker).copied();
    let state = file.backfills.entry(tracker.to_owned()).or_insert(tracking::Backfill { until: now, after: None, played_until: last });
    if state.until < now {
        state.played_until = state.played_until.or(Some(state.until));
        state.until = now;
    }
}

/// How much of a history waits in the outbox at a time, per tracker.
const BATCH: usize = 120;

/// Room the histories leave for what happens now ([`tracking::MAX_EVENTS`]).
const HISTORY_SHARE: usize = tracking::MAX_EVENTS * 3 / 4;

/// One finished thing of the history.
#[derive(Clone)]
struct Past {
    /// Where it stands in it: when this machine learned it, its title and episode.
    /// Not when it was watched: an import brings years at once, all of it news.
    place: (DateTime<Utc>, String, String),
    event: TrackEvent,
    /// It happened elsewhere.
    imported: bool,
    /// The trackers that have it.
    known_by: Vec<String>,
}

/// The finished sessions as events, in the order they were learned, each title and
/// episode once (its latest): a tracker receives each once, rewatch counts are its own.
fn history(sessions: &[WatchSession], set: Option<&AnimeSet>) -> Vec<Past> {
    let mut latest: HashMap<(String, Slot), &WatchSession> = HashMap::new();
    // A web video is nobody's film: no tracker hears of it.
    for session in sessions.iter().filter(|session| session.finished && session.kind != heronite_watch_stats::VIDEO) {
        let known = latest.entry(canon(set, &session.id, session.season.zip(session.number))).or_insert(session);
        if session.ended_at >= known.ended_at {
            *known = session;
        }
    }
    let mut past: Vec<Past> = latest
        .into_values()
        .filter_map(|session| {
            let learned = session.imported_at.unwrap_or(session.ended_at);
            Some(Past {
                place: (learned, session.id.clone(), session.video_id.clone().unwrap_or_default()),
                event: event_of_session(session)?,
                imported: session.imported(),
                known_by: session.known_by.clone(),
            })
        })
        .collect();
    past.sort_by(|a, b| a.place.cmp(&b.place));
    past
}

/// What `tracker`'s backfill has not queued yet. Only what was learned since its
/// last one: a switch off and on again must not re-send the whole history.
fn remaining(file: &tracking::TrackingFile, tracker: &str, history: &[Past], set: Option<&AnimeSet>) -> Vec<Past> {
    let Some(state) = file.backfills.get(tracker) else { return Vec::new() };
    let since = file.backfilled.get(tracker).copied();
    let mut part: Vec<Past> = history
        .iter()
        .filter(|past| {
            let at = past.place.0;
            at <= state.until
                && since.is_none_or(|since| at > since)
                && (past.imported || state.played_until.is_none_or(|until| at <= until))
        })
        .cloned()
        .collect();
    if anime_only(tracker) {
        part = furthest(part, set);
    }
    part.retain(|past| !past.known_by.iter().any(|id| id == tracker) && state.after.as_ref().is_none_or(|after| past.place > *after));
    part
}

/// A history as an anime tracker keeps it: how far each entry got, and nothing that
/// is no anime. One write says what a hundred episodes would.
fn furthest(part: Vec<Past>, set: Option<&AnimeSet>) -> Vec<Past> {
    let mut entries: HashMap<String, Past> = HashMap::new();
    for past in part {
        let Some(event) = told_as(set, heronite_watch_anilist::PROVIDER, &past.event) else { continue };
        let (entry, _) = canon(set, &past.place.1, slot(&past.event.view));
        match entries.entry(entry) {
            std::collections::hash_map::Entry::Vacant(free) => {
                free.insert(Past { event, ..past });
            }
            std::collections::hash_map::Entry::Occupied(mut known) => {
                let known = known.get_mut();
                // Placed after the last of its episodes, so none of them is left to
                // be found when the next batch looks past it.
                let place = known.place.clone().max(past.place.clone());
                if slot(&event.view) > slot(&known.event.view) {
                    *known = Past { event, ..past };
                }
                known.place = place;
            }
        }
    }
    let mut part: Vec<Past> = entries.into_values().collect();
    part.sort_by(|a, b| a.place.cmp(&b.place));
    part
}

/// Tops the outbox up with the next part of each history on its way.
fn feed(file: &mut tracking::TrackingFile, history: &[Past], on: &[String], set: Option<&AnimeSet>) {
    // Without the id list an anime tracker's history cannot be told: it waits.
    let trackers: Vec<String> = file.backfills.keys().filter(|id| on.contains(id) && (set.is_some() || !anime_only(id))).cloned().collect();
    for tracker in trackers {
        let owes = |queued: &tracking::QueuedEvent| queued.trackers.get(&tracker).is_none_or(|state| !state.done);
        let waiting = file.events.iter().filter(|queued| owes(queued)).count();
        let room = BATCH.saturating_sub(waiting).min(HISTORY_SHARE.saturating_sub(file.events.len()));
        let mut next = remaining(file, &tracker, history, set);
        let done = next.len() <= room;
        next.truncate(room);
        for Past { place, event, .. } in next {
            // Not when it is owed already, nor over something said since. One of the
            // same moment that this tracker does not owe is another's history.
            let newer = |queued: &tracking::QueuedEvent| queued.event.at > event.at || queued.event.watch != TrackedWatch::Watched;
            let known = file.events.iter().any(|queued| {
                queued.event.watch != TrackedWatch::SetAside && queued.event.same_target(&event) && (owes(queued) || newer(queued))
            });
            if !known {
                let seq = tracking::queue(file, event).seq;
                // The others were told when it happened, or have a history of their
                // own on its way.
                if let Some(entry) = queued_mut(file, seq) {
                    on.iter().filter(|id| **id != tracker).for_each(|id| tracking::done_for(entry, id));
                }
            }
            if let Some(state) = file.backfills.get_mut(&tracker) {
                state.after = Some(place);
            }
        }
        if done {
            if let Some(state) = file.backfills.remove(&tracker) {
                file.backfilled.insert(tracker, state.until);
            }
        }
    }
}

/// Delivers the list changes found against one service, when that service is a
/// tracker the person turned on, and says what it made of each; those it was not
/// asked about are not in the answer. The caller holds the sync's turn.
///
/// Never to the others. A change is the difference between the shelf and **this
/// provider's** list, which says nothing about where the title stands elsewhere:
/// "no longer planned on MyAnimeList" sent to Simkl deletes the title's history
/// there. Each service's own pull finds what that service is owed.
///
/// There is no list outbox: a change a tracker did not take stays owed (the ledger
/// still says `in`/`out`, the provider's list still says otherwise) and the next
/// import derives it again. That is why a failure here is a log line, not state.
pub(crate) fn deliver_lists(app: &AppPaths, provider: &str, changes: Vec<ListChange>, pressed: bool) -> Vec<(ListChange, Delivery)> {
    let Some(to) = list_receiver(&enabled(app), provider).filter(|_| !changes.is_empty()) else { return Vec::new() };
    if tracking::paused(&tracking::read(app), provider, pressed, Utc::now()) {
        return Vec::new();
    }
    let http = UreqTransport::new();
    let Some((_, tracker)) = deliverers(app, &http, &[to]).pop() else { return Vec::new() };
    let mut told = Vec::new();
    let mut stay_away = None;
    for change in changes {
        if !told.is_empty() {
            std::thread::sleep(tracker.pace());
        }
        let (delivery, pause) = settle(tracker.sync_list(&change));
        let stop = matches!(delivery, Delivery::Retry { .. });
        told.push((change, delivery));
        stay_away = pause;
        if stop {
            break;
        }
    }
    if stay_away.is_some() {
        let kept = tracking::update(app, |file| {
            note_pause(file, provider, stay_away, false);
            Ok(())
        });
        if let Err(error) = kept {
            log::warn!("{provider}: keeping how long to wait: {error:#}");
        }
    }
    told
}

/// Who hears about a list change found against `provider`: that service alone.
fn list_receiver(enabled: &[String], provider: &str) -> Option<String> {
    enabled.iter().find(|id| id.as_str() == provider).cloned()
}

/// The trackers that can deliver right now, and the ids the outbox knows them by.
fn deliverers<'a>(app: &AppPaths, http: &'a UreqTransport, enabled: &[String]) -> Vec<(&'static str, Box<dyn WatchTracker + 'a>)> {
    let mut out: Vec<(&'static str, Box<dyn WatchTracker + 'a>)> = Vec::new();
    for adapter in adapters().iter().filter(|adapter| enabled.iter().any(|id| id == adapter.id())) {
        match adapter.build(app, http) {
            Ok(tracker) => out.push((adapter.id(), tracker)),
            // A tracker that cannot be built now (a dead session) is said once and
            // skipped; the outbox keeps its events.
            Err(error) => log::warn!("{}: {error:#}; not delivering to it", adapter.name()),
        }
    }
    out
}

fn queued_mut(file: &mut tracking::TrackingFile, seq: u64) -> Option<&mut tracking::QueuedEvent> {
    file.events.iter_mut().find(|queued| queued.event.seq == seq)
}

/// Queues `event`, when there is somewhere to send it. A tracker turned on later
/// gets the history through [`backfill_for`], not by replaying an unbounded log.
fn queue(app: &AppPaths, event: TrackEvent) {
    let on = enabled(app);
    // Named before the event is moved into the outbox.
    let what = describe(&event);
    if event.title.imdb.is_none() && event.title.anime.is_none() {
        // By name alone a tracker guesses, and it can guess another title.
        log::info!("{what} stays here: no id a tracker could know it by");
        return;
    }
    if on.is_empty() {
        log::info!("{what} stays here: no tracker is on");
        return;
    }
    // The list as it is here: a mark never waits for a download, and the next send
    // settles what this could not.
    let set = on.iter().any(|id| anime_only(id)).then(|| crate::catalog::kept_anime_set(app)).flatten();
    let queued = tracking::update(app, |file| {
        tracking::queue(file, event);
        if let Some(set) = &set {
            drop_strangers(file, set, &on);
        }
        Ok(())
    });
    match queued {
        Ok(()) => log::info!("{what} queued for {}", on.join(", ")),
        Err(error) => log::warn!("queueing {what}: {error:#}"),
    }
}

/// A title and the part of it an event is about, for a log line a person reads.
fn describe(event: &TrackEvent) -> String {
    let what = match event.watch {
        TrackedWatch::Watched => "watched",
        TrackedWatch::Unwatched => "not watched",
        TrackedWatch::SetAside => "off Continue watching",
        TrackedWatch::InProgress { .. } => "a position",
    };
    match event.view {
        TrackedView::Movie => format!("{} ({what})", event.title.title),
        TrackedView::Episode { season, number } => format!("{} S{season}E{number} ({what})", event.title.title),
    }
}

fn title_of(request: &PlaybackRequest) -> TrackedTitle {
    let name = if request.name.trim().is_empty() { request.title.clone() } else { request.name.clone() };
    TrackedTitle {
        imdb: request.imdb.clone(),
        kind: request.kind.clone(),
        title: name,
        year: request.year.clone(),
        anime: anime_of(&request.id),
    }
}

/// The anime databases' ids a title's own id names (`kitsu:12`), for the anime
/// trackers; `None` for an IMDb or a provider's own id.
pub(crate) fn anime_of(id: &str) -> Option<heronite_watch_core::tracker::AnimeIds> {
    heronite_watch_core::tracker::AnimeIds::of_id(id)
}

/// Which part of the title the request played. A series without its episode's
/// numbering cannot be told to a tracker, so it is left out rather than guessed
/// from the provider's id shape.
fn view_of(request: &PlaybackRequest) -> Option<TrackedView> {
    if request.kind == "series" {
        return Some(TrackedView::Episode { season: request.season?, number: request.number? });
    }
    Some(TrackedView::Movie)
}

/// Whether this exact thing was already watched before: a film by its own
/// record, an episode by its own entry.
fn was_watched(request: &PlaybackRequest, previous: Option<&MovieProgress>) -> bool {
    let Some(previous) = previous else { return false };
    match request.video_id.as_deref() {
        Some(video) => previous.episodes.get(video).is_some_and(|episode| episode.finished),
        None => previous.finished,
    }
}

/// A finished session as an event, for the history backfill.
fn event_of_session(session: &WatchSession) -> Option<TrackEvent> {
    let view = if session.kind == "series" {
        TrackedView::Episode { season: session.season?, number: session.number? }
    } else {
        TrackedView::Movie
    };
    // Dated by when it was learned is not dated: said as that, not as today.
    let at = if session.undated && session.imported_at == Some(session.ended_at) { TrackEvent::no_date() } else { session.ended_at };
    let title = if session.name.trim().is_empty() { session.title.clone() } else { session.name.clone() };
    Some(TrackEvent {
        seq: 0,
        at,
        title: TrackedTitle {
            imdb: Some(session.id.clone()).filter(|id| id.starts_with("tt")),
            kind: session.kind.clone(),
            title,
            year: session.year.clone(),
            anime: anime_of(&session.id),
        },
        view,
        watch: TrackedWatch::Watched,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use heronite_data::paths::DataPaths;
    use heronite_watch_core::provider::Credentials;

    fn app(dir: &std::path::Path) -> AppPaths {
        let app = AppPaths::for_data(&DataPaths::at(dir.to_path_buf()));
        // Nothing is on by default: switching the tracker on is what the person
        // does in Sources, and these tests are all about a switched-on tracker.
        let settings = heronite_watch_state::settings::Settings { trackers: vec!["simkl".to_owned()], ..Default::default() };
        heronite_watch_state::settings::write(&app, &settings).unwrap();
        app
    }

    /// Signing in is what makes the tracker available; the tests write the same
    /// credential the sign-in would.
    fn sign_in(app: &AppPaths) {
        heronite_watch_state::store::write_simkl_client_id(app, "client-1").unwrap();
        let secret = serde_json::json!({
            "clientId": "client-1",
            "accessToken": "simkl_at_x",
            "refreshToken": "simkl_rt_y",
            "scope": "media:read",
            "expiresAt": "2099-01-01T00:00:00Z",
        });
        heronite_watch_state::store::StoreCredentials::new(app).set("simkl", &heronite_watch_core::provider::Secret::new(secret)).unwrap();
    }

    fn request(video: Option<&str>) -> PlaybackRequest {
        PlaybackRequest {
            provider: "stremio".into(),
            imdb: Some("tt1".into()),
            id: "tt1".into(),
            kind: if video.is_some() { "series".into() } else { "movie".into() },
            video_id: video.map(str::to_owned),
            season: video.map(|_| 1),
            number: video.map(|_| 2),
            title: "S1E2 · A Show".into(),
            name: "A Show".into(),
            year: Some("2011".into()),
            stream: Default::default(),
        }
    }

    fn outcome(position_ms: u64, duration_ms: u64) -> PlaybackOutcome {
        PlaybackOutcome { position_ms, duration_ms, played_ms: position_ms }
    }

    #[test]
    fn nothing_is_queued_while_no_tracker_is_signed_in() {
        let dir = tempfile::tempdir().unwrap();
        let app = app(dir.path());
        assert!(enabled(&app).is_empty(), "signed out is not enabled");
        record_playback(&app, &request(None), None, &outcome(600_000, 6_000_000));
        assert_eq!(pending(&app).count, 0);
        assert!(tracking::read(&app).events.is_empty(), "no destination, nothing queued");
    }

    #[test]
    fn a_finished_episode_is_queued_with_its_season_and_number() {
        let dir = tempfile::tempdir().unwrap();
        let app = app(dir.path());
        sign_in(&app);
        record_playback(&app, &request(Some("tt1:1:2")), None, &outcome(5_000_000, 6_000_000));
        let file = tracking::read(&app);
        assert_eq!(file.events.len(), 1);
        let event = &file.events[0].event;
        assert_eq!(event.watch, TrackedWatch::Watched);
        assert_eq!(event.view, TrackedView::Episode { season: 1, number: 2 });
        assert_eq!(event.title.title, "A Show", "the show, not the episode label");
        assert_eq!(event.title.year.as_deref(), Some("2011"));
    }

    #[test]
    fn a_series_without_its_episode_numbering_is_not_guessed() {
        let dir = tempfile::tempdir().unwrap();
        let app = app(dir.path());
        sign_in(&app);
        let request = PlaybackRequest { season: None, number: None, ..request(Some("tt1:1:2")) };
        record_playback(&app, &request, None, &outcome(5_000_000, 6_000_000));
        assert!(tracking::read(&app).events.is_empty(), "no season, no event");
    }

    #[test]
    fn a_mis_click_is_not_queued_and_a_rewatch_is_not_a_new_watch() {
        let dir = tempfile::tempdir().unwrap();
        let app = app(dir.path());
        sign_in(&app);
        record_playback(&app, &request(None), None, &outcome(5_000, 6_000_000));
        assert!(tracking::read(&app).events.is_empty(), "five seconds is not watching");

        let mut previous = MovieProgress {
            provider: "stremio".into(),
            id: "tt1".into(),
            position_ms: 6_000_000,
            duration_ms: 6_000_000,
            updated_at: Utc::now(),
            finished: true,
            video_id: None,
            imdb: Some("tt1".into()),
            episodes: Default::default(),
            ..Default::default()
        };
        record_playback(&app, &request(None), Some(&previous), &outcome(600_000, 6_000_000));
        assert!(tracking::read(&app).events.is_empty(), "a rewatch stopped part-way is not a paused playback");

        previous.finished = false;
        record_playback(&app, &request(None), Some(&previous), &outcome(600_000, 6_000_000));
        let file = tracking::read(&app);
        assert_eq!(file.events[0].event.watch, TrackedWatch::InProgress { position_ms: 600_000, duration_ms: 6_000_000 });
    }

    #[test]
    fn a_manual_mark_is_queued_as_the_person_made_it() {
        let dir = tempfile::tempdir().unwrap();
        let app = app(dir.path());
        sign_in(&app);
        let title = TrackedTitle { imdb: Some("tt1".into()), kind: "movie".into(), title: "A Film".into(), year: None, anime: None };
        record_manual(&app, title.clone(), TrackedView::Movie, TrackedWatch::Watched);
        record_manual(&app, title, TrackedView::Movie, TrackedWatch::Unwatched);
        let file = tracking::read(&app);
        assert_eq!(file.events.len(), 1, "the newest state of the same title");
        assert_eq!(file.events[0].event.watch, TrackedWatch::Unwatched);
    }

    /// Counts what it is asked, and answers with `answer`.
    struct Fake {
        answer: fn() -> Result<Delivery>,
        asked: std::sync::atomic::AtomicUsize,
    }

    impl WatchTracker for Fake {
        fn id(&self) -> &'static str {
            "fake"
        }
        fn name(&self) -> &'static str {
            "Fake"
        }
        fn deliver(&self, _: &TrackEvent) -> Result<Delivery> {
            self.asked.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            (self.answer)()
        }
    }

    #[test]
    fn a_refused_sign_in_stops_that_tracker_and_keeps_what_it_is_owed() {
        let mut file = tracking::TrackingFile::default();
        for number in 0..(MAX_PER_RUN as u32 + 5) {
            let title = TrackedTitle { imdb: Some("tt1".into()), kind: "series".into(), title: "A Show".into(), year: None, anime: None };
            let view = TrackedView::Episode { season: 1, number };
            tracking::queue(&mut file, TrackEvent { seq: 0, at: Utc::now(), title, view, watch: TrackedWatch::Watched });
        }
        let dead = Fake { answer: || Err(anyhow::anyhow!("sign in again")), asked: Default::default() };
        let live = Live { owed: &|_| true, planned: &|_| false, told_as: &|_, event| Some(event.clone()) };
        let Sent { results, failed, pause } = send_due("dead", &dead, &file, Utc::now(), &live);
        assert!(pause.is_some_and(|pause| !pause.theirs), "the timer leaves it alone, a press does not");
        assert_eq!(dead.asked.into_inner(), 1, "one refusal is enough to stop asking");
        assert!(matches!(results.as_slice(), [(_, Delivery::Retry { .. })]), "nothing is settled: {results:?}");
        assert_eq!(failed.as_deref(), Some("sign in again"));

        // The next tracker is asked all the same, with a limit of its own.
        let alive = Fake { answer: || Ok(Delivery::Delivered), asked: Default::default() };
        let Sent { results, failed, .. } = send_due("alive", &alive, &file, Utc::now(), &live);
        assert_eq!((results.len(), failed), (MAX_PER_RUN, None));
    }

    #[test]
    fn a_list_change_goes_only_to_the_service_it_was_found_against() {
        let on = ["simkl".to_owned(), "anilist".to_owned(), "mal".to_owned()];
        assert_eq!(list_receiver(&on, "mal").as_deref(), Some("mal"), "never Simkl, where a removal deletes the history");
        assert_eq!(list_receiver(&on[..1], "mal"), None, "a service the person does not send to hears nothing");
    }

    #[test]
    fn a_series_is_never_queued_as_a_film() {
        let dir = tempfile::tempdir().unwrap();
        let app = app(dir.path());
        sign_in(&app);
        let show = TrackedTitle { imdb: Some("tt1".into()), kind: "series".into(), title: "A Show".into(), year: None, anime: None };
        record_manual(&app, show, TrackedView::Movie, TrackedWatch::Watched);
        assert!(tracking::read(&app).events.is_empty(), "a film's mark on a show would be posted as a movie entry");
    }

    #[test]
    fn a_backfill_only_arms_the_tracker_it_names() {
        let dir = tempfile::tempdir().unwrap();
        let app = app(dir.path());
        sign_in(&app);
        let at = Utc::now();
        heronite_watch_state::sessions::append(
            &app,
            WatchSession {
                provider: "stremio".into(),
                kind: "movie".into(),
                id: "tt1".into(),
                video_id: None,
                season: None,
                number: None,
                name: "A Film".into(),
                year: Some("2010".into()),
                title: "A Film".into(),
                started_at: at,
                ended_at: at,
                elapsed_seconds: 6_000.,
                position_from_ms: 0,
                position_to_ms: 6_000_000,
                duration_ms: 6_000_000,
                finished: true,
                imported_at: None,
                undated: false,
                known_by: Vec::new(),
            },
        )
        .unwrap();

        assert_eq!(backfill_for(&app, "trakt").unwrap(), 0, "a tracker that is off owes nothing");
        assert!(tracking::read(&app).events.is_empty());

        assert_eq!(backfill_for(&app, "simkl").unwrap(), 1);
        let file = tracking::read(&app);
        assert_eq!(file.events.len(), 1);
        assert!(tracking::due(&file.events[0], "simkl", Utc::now()), "it is the one being told");

        // A switch off and on again is not a second history: the marker says what
        // this tracker was already told.
        assert_eq!(backfill_for(&app, "simkl").unwrap(), 0, "nothing new since then");
        assert_eq!(tracking::read(&app).events.len(), 1);
    }

    #[test]
    fn the_backfill_queues_finished_sessions_and_skips_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let app = app(dir.path());
        sign_in(&app);
        let at = Utc::now();
        for (episode, finished) in [(1u32, true), (2, false)] {
            let session = WatchSession {
                provider: "stremio".into(),
                kind: "series".into(),
                id: "tt1".into(),
                video_id: Some(format!("tt1:1:{episode}")),
                season: Some(1),
                number: Some(episode),
                name: "A Show".into(),
                year: Some("2011".into()),
                title: format!("S1E{episode} · A Show"),
                started_at: at,
                ended_at: at,
                elapsed_seconds: 1_800.,
                position_from_ms: 0,
                position_to_ms: 1_800_000,
                duration_ms: 2_400_000,
                finished,
                imported_at: None,
                undated: false,
                known_by: Vec::new(),
            };
            heronite_watch_state::sessions::append(&app, session).unwrap();
        }
        let queued = backfill_for(&app, "simkl").unwrap();
        assert_eq!(queued, 1, "only the finished one is history");
        let file = tracking::read(&app);
        assert_eq!(file.events.len(), 1);
        assert_eq!(file.events[0].event.view, TrackedView::Episode { season: 1, number: 1 });
        assert_eq!(file.events[0].event.title.title, "A Show");
    }

    fn film(id: &str, watch: TrackedWatch) -> TrackEvent {
        let title = TrackedTitle { imdb: Some(id.into()), kind: "movie".into(), title: id.into(), year: None, anime: None };
        TrackEvent { seq: 0, at: Utc::now(), title, view: TrackedView::Movie, watch }
    }

    fn past(count: usize) -> Vec<Past> {
        let start = Utc::now() - chrono::Duration::days(1);
        (0..count)
            .map(|n| {
                let mut event = film(&format!("tt{n}"), TrackedWatch::Watched);
                event.at = start;
                // One time for all of them, as an import writes them.
                Past { place: (start, format!("tt{n:05}"), String::new()), event, imported: false, known_by: Vec::new() }
            })
            .collect()
    }

    /// Everything the outbox owes `tracker`, taken from it as a send would.
    fn take_all(file: &mut tracking::TrackingFile, tracker: &str, on: &[String]) -> Vec<String> {
        let mut taken = Vec::new();
        for queued in file.events.iter_mut().filter(|queued| tracking::due(queued, tracker, Utc::now())) {
            taken.push(queued.event.title.title.clone());
            tracking::done_for(queued, tracker);
        }
        tracking::prune(file, on);
        taken
    }

    #[test]
    fn a_long_history_reaches_each_tracker_whole_even_two_at_once() {
        let history = past(1_300);
        let on = ["simkl".to_owned(), "trakt".to_owned()];
        let mut file = tracking::TrackingFile::default();
        for id in &on {
            file.backfills.insert(id.clone(), tracking::Backfill { until: Utc::now(), after: None, played_until: None });
        }
        let mut got: std::collections::BTreeMap<&str, Vec<String>> = Default::default();
        for _ in 0..40 {
            feed(&mut file, &history, &on, None);
            assert!(file.events.len() < tracking::MAX_EVENTS, "nothing is pushed out");
            got.entry("simkl").or_default().extend(take_all(&mut file, "simkl", &on));
            got.entry("trakt").or_default().extend(take_all(&mut file, "trakt", &on));
        }
        for (id, mut titles) in got {
            assert_eq!(titles.len(), 1_300, "{id}: every one, once");
            titles.sort();
            titles.dedup();
            assert_eq!(titles.len(), 1_300, "{id}");
        }
        assert!(file.backfills.is_empty() && file.backfilled.len() == 2, "both are over");
    }

    #[test]
    fn history_never_replaces_what_the_person_said_since() {
        let history = past(1);
        let on = ["simkl".to_owned()];
        let mut file = tracking::TrackingFile::default();
        tracking::queue(&mut file, film("tt0", TrackedWatch::Unwatched));
        file.backfills.insert("simkl".into(), tracking::Backfill { until: Utc::now(), after: None, played_until: None });
        feed(&mut file, &history, &on, None);
        assert_eq!(file.events.len(), 1);
        assert_eq!(file.events[0].event.watch, TrackedWatch::Unwatched);
    }

    #[test]
    fn an_event_replaced_while_the_send_runs_is_not_sent() {
        let mut file = tracking::TrackingFile::default();
        let old = tracking::queue(&mut file, film("tt1", TrackedWatch::Watched)).seq;
        tracking::queue(&mut file, film("tt2", TrackedWatch::Watched));
        let tracker = Fake { answer: || Ok(Delivery::Delivered), asked: Default::default() };
        let live = Live { owed: &|seq| seq != old, planned: &|_| false, told_as: &|_, event| Some(event.clone()) };
        let sent = send_due("fake", &tracker, &file, Utc::now(), &live);
        assert_eq!(sent.results.len(), 1, "the person changed their mind about the first");
        assert_eq!(tracker.asked.into_inner(), 1);
    }

    #[test]
    fn a_rate_limit_ends_the_run_and_even_a_press_waits_it_out() {
        let mut file = tracking::TrackingFile::default();
        tracking::queue(&mut file, film("tt1", TrackedWatch::Watched));
        tracking::queue(&mut file, film("tt2", TrackedWatch::Watched));
        let limited = Fake {
            answer: || Ok(Delivery::Retry { reason: "slow down".into(), after: Some(chrono::Duration::hours(2)) }),
            asked: Default::default(),
        };
        let sent = send_due(
            "fake",
            &limited,
            &file,
            Utc::now(),
            &Live { owed: &|_| true, planned: &|_| false, told_as: &|_, event| Some(event.clone()) },
        );
        assert_eq!(limited.asked.into_inner(), 1);
        note_pause(&mut file, "fake", sent.pause, false);
        assert!(tracking::paused(&file, "fake", true, Utc::now()), "asking again spends the quota it is short of");
        note_pause(&mut file, "fake", None, true);
        assert!(!tracking::paused(&file, "fake", false, Utc::now()), "an answer lifts it");
    }

    #[test]
    fn a_film_unmarked_while_on_the_watchlist_goes_back_to_planned() {
        /// Refuses the plain way, so only the planned one can deliver.
        struct Planner;
        impl WatchTracker for Planner {
            fn id(&self) -> &'static str {
                "fake"
            }
            fn name(&self) -> &'static str {
                "Fake"
            }
            fn deliver(&self, _: &TrackEvent) -> Result<Delivery> {
                Ok(Delivery::Unmatched("removed".into()))
            }
            fn unwatch_planned(&self, _: &TrackEvent) -> Result<Delivery> {
                Ok(Delivery::Delivered)
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let app = app(dir.path());
        let shelf = heronite_watch_core::personal::ShelfTitle { id: "tt1".into(), kind: "movie".into(), ..Default::default() };
        crate::personal::toggle_watchlist(&app, &shelf).unwrap();
        let mut file = tracking::TrackingFile::default();
        tracking::queue(&mut file, film("tt1", TrackedWatch::Unwatched));
        tracking::queue(&mut file, film("tt2", TrackedWatch::Unwatched));
        tracking::queue(&mut file, film("tt1", TrackedWatch::Unwatched));
        let live = Live { owed: &|_| true, planned: &|event| on_watchlist(&app, &event.title), told_as: &|_, event| Some(event.clone()) };
        let sent = send_due("fake", &Planner, &file, Utc::now(), &live);
        let kinds: Vec<bool> = sent.results.iter().map(|(_, delivery)| *delivery == Delivery::Delivered).collect();
        assert_eq!(kinds, [false, true], "tt2 is removed, tt1 is planned again");
    }

    #[test]
    fn a_title_without_any_id_is_not_sent_by_name() {
        let dir = tempfile::tempdir().unwrap();
        let app = app(dir.path());
        sign_in(&app);
        let mut nameless = film("tt1", TrackedWatch::Watched).title;
        nameless.imdb = None;
        record_manual(&app, nameless.clone(), TrackedView::Movie, TrackedWatch::Watched);
        assert!(tracking::read(&app).events.is_empty());
        nameless.anime = anime_of("kitsu:12");
        record_manual(&app, nameless, TrackedView::Movie, TrackedWatch::Watched);
        assert_eq!(tracking::read(&app).events.len(), 1, "an anime id is an id");
    }

    #[test]
    fn an_anime_marked_by_hand_names_its_anime_id() {
        use crate::progress::{set_watched, Mark, MarkTarget};
        let dir = tempfile::tempdir().unwrap();
        let app = app(dir.path());
        sign_in(&app);
        let target = MarkTarget::Episode { video_id: "kitsu:12:5", season: 1, number: 5 };
        let mark = Mark { provider: "stremio", id: "kitsu:12", imdb: None, kind: "series", name: "One Piece", year: None, target };
        set_watched(&app, &mark, true).unwrap();
        let title = &tracking::read(&app).events[0].event.title;
        assert_eq!(title.anime, anime_of("kitsu:12"), "AniList and MyAnimeList match by nothing else");
    }

    fn anime_list() -> AnimeSet {
        AnimeSet::parse(
            br#"[{"type":"TV","anilist_id":1535,"mal_id":1535,"imdb_id":["tt0877057"],"season":{"tvdb":1}},
                {"type":"TV","anilist_id":16498,"imdb_id":["tt2560140"],"season":{"tvdb":1}},
                {"type":"TV","anilist_id":20958,"imdb_id":["tt2560140"],"season":{"tvdb":2}}]"#,
        )
        .unwrap()
    }

    fn watched(id: &str, season: u32, number: u32, known_by: &str) -> WatchSession {
        let at = Utc::now() - chrono::Duration::days(900);
        WatchSession {
            provider: "stremio".into(),
            kind: "series".into(),
            id: id.into(),
            video_id: Some(format!("{id}:{season}:{number}")),
            season: Some(season),
            number: Some(number),
            name: id.into(),
            year: None,
            title: id.into(),
            started_at: at,
            ended_at: at,
            elapsed_seconds: 0.,
            position_from_ms: 0,
            position_to_ms: 0,
            duration_ms: 1_440_000,
            finished: true,
            imported_at: Some(Utc::now() - chrono::Duration::minutes(1)),
            undated: false,
            known_by: vec![known_by.into()],
        }
    }

    #[test]
    fn no_tracker_hears_of_a_web_video() {
        let film = WatchSession { kind: "movie".into(), season: None, number: None, video_id: None, ..watched("tt1", 1, 1, "x") };
        let clip = WatchSession { kind: heronite_watch_stats::VIDEO.into(), id: "clip".into(), ..film.clone() };
        assert_eq!(history(&[film], None).len(), 1);
        assert!(history(&[clip], None).is_empty());
    }

    /// What `tracker` is owed: the anime entry (or the title's id) and the episode.
    fn owed(file: &tracking::TrackingFile, tracker: &str) -> Vec<(String, Slot)> {
        let due = file.events.iter().filter(|queued| tracking::due(queued, tracker, Utc::now()));
        let mut owed: Vec<_> = due
            .map(|queued| {
                let title = &queued.event.title;
                let anime = title.anime.as_ref().and_then(|ids| ids.anilist).map(|id| format!("anilist:{id}"));
                let id = anime.or_else(|| title.imdb.clone()).unwrap();
                (id, slot(&queued.event.view))
            })
            .collect();
        owed.sort();
        owed
    }

    #[test]
    fn what_one_service_knew_reaches_the_others_by_id_and_only_where_it_belongs() {
        let set = anime_list();
        let on = ["simkl".to_owned(), "anilist".to_owned(), "mal".to_owned()];
        let mut sessions: Vec<WatchSession> = (1..=37).map(|number| watched("tt0877057", 1, number, "simkl")).collect();
        sessions.extend([watched("tt2560140", 1, 25, "simkl"), watched("tt2560140", 2, 3, "simkl")]);
        sessions.push(watched("tt0944947", 1, 1, "simkl"));
        sessions.push(watched("anilist:21", 1, 4, "anilist"));

        let mut file = tracking::TrackingFile::default();
        for id in &on {
            // Each was told its history long ago, and has been on since.
            file.backfilled.insert(id.clone(), Utc::now() - chrono::Duration::days(1));
            owe_learned(&mut file, id, Utc::now());
        }
        // A play of an hour ago, which they all heard as it happened.
        let mut played = watched("tt0877057", 1, 1, "simkl");
        (played.imported_at, played.known_by) = (None, Vec::new());
        (played.id, played.position_to_ms, played.ended_at) = ("tt9".into(), 1, Utc::now() - chrono::Duration::hours(1));
        sessions.push(played);

        feed(&mut file, &history(&sessions, Some(&set)), &on, Some(&set));
        let entry = |id: &str, number| (id.to_owned(), Some((1, number)));
        let anime = [entry("anilist:1535", 37), entry("anilist:16498", 25), entry("anilist:20958", 3)];
        assert_eq!(owed(&file, "anilist"), anime, "one write per entry, its furthest episode, and no Game of Thrones");
        let mut all = anime.to_vec();
        all.push(entry("anilist:21", 4));
        assert_eq!(owed(&file, "mal"), all);
        assert_eq!(owed(&file, "simkl"), [entry("anilist:21", 4)], "the rest came from there");
        assert!(file.backfills.is_empty());
    }

    #[test]
    fn a_history_is_sent_with_its_own_dates_and_never_with_todays() {
        let mut session = watched("tt1", 1, 1, "mal");
        assert_eq!(event_of_session(&session).unwrap().at, session.ended_at);
        session.undated = true;
        assert!(event_of_session(&session).unwrap().day().is_some(), "an entry's one date is still its date");
        session.ended_at = session.imported_at.unwrap();
        assert_eq!(event_of_session(&session).unwrap().day(), None);
    }

    #[test]
    fn a_series_is_not_owed_to_the_anime_trackers() {
        let set = anime_list();
        let on = ["simkl".to_owned(), "anilist".to_owned()];
        let mut file = tracking::TrackingFile::default();
        tracking::queue(&mut file, event_of_session(&watched("tt0944947", 1, 1, "")).unwrap());
        tracking::queue(&mut file, event_of_session(&watched("tt2560140", 2, 3, "")).unwrap());
        drop_strangers(&mut file, &set, &on);
        assert_eq!(owed(&file, "anilist"), [("tt2560140".to_owned(), Some((2, 3)))]);
        assert_eq!(owed(&file, "simkl").len(), 2);

        let told = told_as(Some(&set), "anilist", &file.events[1].event).unwrap();
        assert_eq!((told.title.anime.unwrap().anilist, slot(&told.view)), (Some(20958), Some((1, 3))), "its second season is an entry");
        let simkl = told_as(Some(&set), "simkl", &file.events[1].event).unwrap();
        assert_eq!(slot(&simkl.view), Some((2, 3)));
        assert_eq!(told_as(None, "anilist", &file.events[1].event), None, "without the list it waits");

        drop_strangers(&mut file, &set, &on[1..]);
        assert_eq!(file.events.len(), 1, "with only AniList on, nothing is waiting for Game of Thrones");
    }
}
