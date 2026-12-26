# Watch sync — rules (pseudo-code)

The single source of behaviour. `docs/WATCH-IMPORT.md` is the reasoning; this is what
the code must do. Every `TABLE` below is written to become a unit test, row for row.

---

## One local truth

1. Every source — the Stremio account, the trackers, an import — is merged into the
   local records first. The screens draw that result and nothing else: one card per
   title, one list per purpose, never one per service.
2. A remote is updated from the merged records, after the merge.
3. Where a title came from is provenance. It never decides whether the title can be
   played: a title with an IMDb id can be asked for, and only a stream search that
   came back empty greys it.
4. Of two services' words on where a title was left, the later **watch** wins. An
   import is as old as what it brought, not as the moment it ran
   (`MovieProgress::last_seen`).
5. A series' standing (watching, completed, on hold, dropped) is kept per tracker;
   the latest change of any of them counts (`MovieProgress::standing`), until the
   series is watched again.

---

## Types

```rust
local    ∈ { Unset, In, Out }        // per (list_kind, title)
seen     ∈ { Absent, In }            // what the last applied tick observed remotely
remote   ∈ { Absent, In }            // what this tick observes
action   ∈ { None, AddLocal, RemoveLocal, PushAdd, PushRemove, Conflict }
```

`seen` is `cursor.listIds` (per list kind). It is advanced **only** after a tick
fully applies. "Absent" never means removed by itself.

Two preconditions, both learned the hard way (2026-11-27: a watchlist emptied
itself):

- **`remote` must come from a whole listing.** A provider asked for "what changed
  since" answers with a delta, and a delta's silence about a title says nothing
  about the list. `Pulled::lists` says which kind of answer this is
  (`ListAnswer::Whole` / `Delta`, delta by default); a delta may `AddLocal` but
  may never `RemoveLocal`, and it widens `seen` with what the last tick saw
  instead of narrowing it to its own rows. Simkl asks for the whole listing
  whenever a list's own activity stamp moved (`plantowatch`,
  `removed_from_list`, `favorites`, `custom_lists`), which is the only moment a
  removal can be there to find — and it reports `Whole` only when every bucket
  answered: a listing it refused to send whole is a delta.
- **`local` is the person's intent**, not what a pull wrote:
  `PersonalLibrary::local_membership` — the newest decision when it is theirs
  (`origin: Local`, written by the press), else the list entry. A row an import
  derived from a partial answer cannot make a kept title look removed, and the
  next whole answer brings it back.

A press writes both: the list, and a `ListDecision { state, changedAt, origin:
Local }` under no provider (`decide` with `provider = ""`). The app then asks for
a pull at once (`import::tick_now`), which is the send side: the same
reconciliation derives `PushAdd` / `PushRemove` and `trackers::deliver_lists`
hands it to the service it was found against, never to the others. A tracker that
cannot answer now stays owed — the ledger still says so — and the next tick
derives it again.

- **Nothing moved there** is no reason to stop: the shelf is still compared with
  what the last pull saw. A title a delta does not name is where it was last seen.
- **A removal needs the provider's own row** (the shelf entry is gone and the
  cursor keeps ids only), so one that is owed makes the next pull a whole one.
- **Held under another status there** (watching, watched, on hold, dropped):
  `Pulled::elsewhere`, remembered in the cursor. "Plan to watch" is never sent for
  such a title, because it would move it back.
- **Refused for good**: remembered in the cursor and not asked again.

## One sync at a time

An import, a send and a list push take turns (`crates/watch/src/turn.rs`), so an
older mark is never sent beside or after a newer one, and an event is looked up in
the outbox once more right before it is sent. One of each kind may wait; a second
leaves, because the one waiting reads the files when its turn comes. The shelf has
one lock (`watch_state::personal::update`) for presses and imports alike.

TABLE 2 is **not implemented**: a membership carries no remote stamp here, so
`Conflict` (`Out` here, `In` there, never `seen`) resolves to "the person's
decision stands" — nothing is written or pushed — until a provider reports when
its own list changed.

---

## Lists

```rust
fn reconcile(l: Local, s: Seen, r: Remote) -> Action        // TABLE 1
fn resolve_conflict(t_local: Time, t_remote: Time) -> Side  // TABLE 2
```

```text
TABLE 1 — 3 × 2 × 2 = 12 rows, total
l     s        r        action
Unset Absent   In       AddLocal
Unset Absent   Absent   None              // no local decision, still nothing
Unset In       In       AddLocal
Unset In       Absent   RemoveLocal       // was there, gone now
In    Absent   Absent   PushAdd           // added here, never there  ← the one that matters
In    Absent   In       None              // both agree: in
In    In       In       None
In    In       Absent   RemoveLocal       // removed there
Out   Absent   Absent   None
Out   Absent   In       Conflict          // TABLE 2
Out   In       In       PushRemove        // removed here
Out   In       Absent   None              // both agree: gone
```

```text
TABLE 2 — conflict
t_remote > t_local   -> remote wins  -> AddLocal
t_local  > t_remote  -> local  wins  -> PushRemove
equal                -> local  wins  -> PushRemove
```

Notice for every `RemoveLocal`: `notice("{provider} removed {n} titles")`.

---

## Watched (history)

Monotonic. A provider never un-watches.

```rust
fn on_remote_watched(t, at) {                 // t = movie | episode
    if t.unwatched_local { return }           // local "not watched" marker wins
    t.finished = true;
    t.remote_updated_at = at;
    if t.origin == Local { /* keep origin */ } else { t.origin = Imported(provider) }
}

fn on_local_unwatched(t) { t.finished = false; t.unwatched_local = true }   // blocks import
fn on_local_watched(t)   { t.finished = true;  t.unwatched_local = false }
```

`1970-01-01T00:00:01Z` → `finished = true`, `at = None`, sort last.

### Identity

```rust
canon(id, slot) = own_anilist(id) ?? seat(id, season, number) ?? (id, slot)
// tt0877057 S1E5 == anilist:1535 E5;  tt2560140 S2E3 == anilist:20958 E3
```

`crates/watch/src/identity.rs`, from the published id list: never by name. Two
entries that claim one episode answer nothing. An imported anime is recorded under
its own entry (each season is one); a record is found under every id of its title
(`LocalProgress`), and a mark by hand reaches the same episode's other records.

### The history (`watch-sessions.json`)

```rust
on_remote_watched(t, minutes) {
    if no local record { create it, films too }        // the placeholder stays as well
    match session(canon(t)) {
        None       => add { imported_at: now, duration: minutes, known_by: [provider] },
        bare       => replace,                          // from before lengths were kept
        Some(s)    => s.known_by += provider,           // no second one; the earliest date stays
    }
}
```

One date for a whole entry (AniList, MyAnimeList) is the furthest episode's; the
others are `undated`.

### The recap

An imported watch counts by its length. It is in no figure that needs a clock (hours
of the day, early/evening, longest session). How far its date is believed:

- **over 3 h of a title's episodes closer together than half their length** were
  ticked in one go (less may be an evening marked at its end): no date. They are only in the total and titles of **All**, like an
  `undated` one; `Recap::undated` says how many. When four or more have one same
  time, on the minute, a date was picked for the season: their year's bar of **All** has them;
- **a day with over 8 h entered that fast**, whatever the titles, was a library typed
  in: its watches are on the year's bar of **All** and on no day, so in no streak,
  busiest day or shorter window;
- how much a day holds says nothing: a nine-hour binge has its episodes one after the
  other, and keeps its day;
- anything else is on its day.

- a watch the person **unmarked** counts nowhere and is sent to no other service: the
  history keeps the line, the mark decides (`heronite_watch::watched`). What the
  player played here still counts: that time did pass;
- a series the player has measured counts its other episodes by that length: a
  service's runtime is the broadcast slot, advertisements and all.

### From one service to the others

```rust
after_import(from) if learned > 0 { for t in enabled - from { owe(t, learned since its last backfill) } }
send(t) = history.filter(!known_by(t))
          |> if anime_only(t) { as_anime; drop what is none; furthest episode per entry }
```

---

## Position (resume)

```rust
fn on_remote_position(t, pct, at) {
    if t.finished                 { return }                       // completion dominates
    if t.unwatched_local          { return }
    if pending_for(t.target)      { return }                       // our write is in flight
    if pushed_within(t.target, 5m){ return }                      // our own echo
    if t.origin == Local && t.updated_at > cursor.last_pull_at { return }  // user acted here
    let p = t.duration_ms * pct / 100;                            // pct rounds: a hint, not a bookmark
    t.position_ms = p;
    t.updated_at  = now();                                        // local write clock stays ours
}
```

---

## Echo

```rust
on_delivered(event)  { pushed.push({ target: event.target, at: now(), watched: event.watched }); trim(64, 24h) }
on_position(target)  { if pending(target) || pushed.contains(target, within 5m) { ignore } }
on_watched(target)   { if pending_unwatched(target) || pushed.contains(target, watched, within 5m) { ignore } }
```

A "watched" passes while only a position of ours waits or was just sent: a delta
names it once, so what is skipped then is never heard again.

`pushed` lives on the outbox (`TrackingFile`), not on `TrackerState`; it must survive
`prune`, which erases delivered events.

---

## Schedule

```rust
fn tick(now) {
    if !app.running || !provider.enabled.import { return }
    if now < next                               { return }
    if !single_flight.try_lock()                { return }
    let ch = provider.changed(cursor.snapshot);
    if ch.is_empty() { cursor.last_pull = now; next = now + interval(); return }
    match provider.pull(cursor.snapshot, ch) {
        Ok(p)  => { apply(p);                     // idempotent
                    cursor.snapshot = p.snapshot;
                    cursor.list_ids = p.memberships;   // only now
                    cursor.last_pull = now; next = now + interval(); }
        Err(e) => { attempts += 1; next = now + backoff(attempts) }   // 1m, 5m, 30m, 60m
    }
}

fn interval() {
    base = if now - last_local_action < 5m { 60s }
           else if idle > 30m              { 60m }
           else                            { 15m };
    base * jitter(0.9..1.1)                        // one timer for all providers
}
```

Trigger `tick` on: app start, Watch opened, playback ended, mark/list change, timer.

---

## Errors

```text
401                       -> SignInRequired        stop; keep queued events
412 client_id_failed      -> Stop                 (suspended client id)
403 premium_only          -> CapabilityDenied     disable that list kind only
429 rate_limit            -> Retry 10s            ignore Retry-After; stops the run
429 user_limit_exceeded   -> Wait Retry-After     until reset
400 RATE_LIMIT            -> Retry 5s             write lock, not a quota
400 max_items             -> Split(type → status → original)
5xx / network             -> Backoff
```

---

## Placeholder (imported, not in the library)

```rust
on_import_title_absent(item) { upsert Placeholder { imdb, name, year, poster, available: false } }
rail(continue)               { placeholder rendered greyed  // theme.tiles.grey_uninstalled
                               press -> toast("Not available here") }
on_library_add(title)        { placeholder.available = true; merge into the real item }
on_placeholder { in_no_list && never_watched_locally } { delete }
```

---

## Test cases (TABLE 3)

List rules — one row per TABLE 1 entry, plus conflicts:

```text
l    s       r       t_local  t_remote  ->  expect
U    Absent  In      -        -         ->  local In,  no push
U    Absent  Absent  -        -         ->  no record
U    In      In      -        -         ->  local In,  no push
U    In      Absent  -        -         ->  local Out, notice
I    Absent  Absent  -        -         ->  PushAdd,  local In      // added here
I    Absent  In      -        -         ->  local In,  no push
I    In      In      -        -         ->  nothing
I    In      Absent  -        -         ->  RemoveLocal, notice
O    Absent  Absent  -        -         ->  nothing
O    Absent  In      10m      20m       ->  AddLocal                 // remote newer
O    Absent  In      20m      10m       ->  PushRemove               // local newer
O    Absent  In      10m      10m       ->  PushRemove               // tie -> local
O    In      In      -        -         ->  PushRemove
O    In      Absent  -        -         ->  nothing
```

History / position:

```text
remote watched, local unwatched marker         -> stays unwatched
remote watched, local watched                  -> stays watched, origin kept Local
remote watched at 1970-01-01                   -> finished, no date, sorts last
remote position, local finished                -> ignored
remote position, our push pending              -> ignored
remote position, pushed 2 min ago              -> ignored (echo)
remote position, local written after last pull -> ignored (user acted here)
remote position otherwise                      -> position = duration * pct / 100
```

Schedule / errors:

```text
app closed                          -> no request
provider import switch off          -> no request
nothing changed                     -> exactly 1 request, next tick scheduled
network fails mid-pull              -> snapshot unchanged, same date_from next time
401                                 -> SignInRequired, no retry loop
429 rate_limit                      -> retry after 10 s
429 user_limit_exceeded             -> wait Retry-After
400 RATE_LIMIT                      -> retry ~5 s
```

The same tables, as real `#[test]` cases, are the acceptance gate for S1.
