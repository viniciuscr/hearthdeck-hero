//! The Watch space's Statistics page: the games' Overview layout, speaking
//! about films and series.
//!
//! `☰ → Statistics` (and the sidebar's Statistics in the desktop window) shows
//! this while the Watch space is on screen, and the games' page otherwise — the
//! same space switch the Collection already does. The numbers come from
//! `heronite-watch-stats`; the posters come from the Watch library's own
//! projection, read once in the background.
//!
//! The shape is the games' page (`app/src/pages/stats`): a hero band with the
//! period's total, then the chart, the most watched titles, when you watch, the
//! records, the calendar and the providers. The pure numbers live in the crate;
//! this file owns the view state and the loading.
//!
//! Deliberately one screen, not a tabbed year in review: a film is finished or
//! it is not, and a series is episodes. A couch still reads it with LB / RB.

mod console;
mod desktop;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use chrono::{Datelike, NaiveDate};
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::paths::AppPaths;
use heronite_i18n::tr;
use heronite_watch::stats::{self, Recap, Span};

use crate::console::{hint, Btn, Hint, Pad, PadTarget};
use crate::pages::{PageCtx, PageEvent};
use crate::services::widgets::Covers;

/// The window the page is showing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Recency {
    Week,
    Month,
    #[default]
    Year,
    All,
}

impl Recency {
    pub const ALL: [Recency; 4] = [Recency::Week, Recency::Month, Recency::Year, Recency::All];

    pub fn span(self) -> Span {
        match self {
            Recency::Week => Span::Week,
            Recency::Month => Span::Month,
            Recency::Year => Span::Year,
            Recency::All => Span::All,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Recency::Week => tr!("This week"),
            Recency::Month => tr!("This month"),
            Recency::Year => tr!("This year"),
            Recency::All => tr!("Everything"),
        }
    }

    /// The window before this one, for the hero's comparison line.
    pub fn previous_name(self) -> &'static str {
        match self {
            Recency::Week => tr!("last week"),
            Recency::Month => tr!("last month"),
            Recency::Year => tr!("last year"),
            Recency::All => tr!("All time"),
        }
    }

    pub fn index(self) -> usize {
        Recency::ALL.iter().position(|recency| *recency == self).unwrap_or(2)
    }

    pub fn from_index(index: usize) -> Self {
        Recency::ALL.get(index).copied().unwrap_or_default()
    }
}

/// A title's pictures, from the Watch library's projection.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct TitleArt {
    pub poster: Option<String>,
    pub background: Option<String>,
}

pub struct WatchStatsPage {
    app: AppPaths,
    recency: Recency,
    /// Computed off the UI thread: the log is a file read and a pass over it.
    recap: Option<Arc<Recap>>,
    loading: bool,
    /// Day the numbers were computed for: a new day computes again.
    computed_on: Option<NaiveDate>,
    /// The session log they were computed from: another one computes again.
    log: stats::Version,
    /// The last job started; older results are dropped.
    job: u64,
    /// Poster and backdrop per `(kind, id)`, read once from the projection.
    art: Arc<HashMap<(String, String), TitleArt>>,
    art_loaded: bool,
    covers: Covers,
    scroll: ScrollHandle,
    /// Scroll of the console layout.
    console_scroll: ScrollHandle,
}

impl WatchStatsPage {
    pub fn new(ctx: &PageCtx, cx: &mut Context<Self>) -> Self {
        let covers = Covers::new(&ctx.data_paths, &ctx.app, cx, |this: &mut Self| &mut this.covers);
        Self {
            app: ctx.app.clone(),
            recency: Recency::default(),
            recap: None,
            loading: false,
            computed_on: None,
            log: stats::Version::default(),
            job: 0,
            art: Arc::new(HashMap::new()),
            art_loaded: false,
            covers,
            scroll: ScrollHandle::new(),
            console_scroll: ScrollHandle::new(),
        }
    }

    /// Asks for the window's numbers the first time it is shown, again when the
    /// window changes, on a new day, and when something was watched since. The old
    /// numbers stay on screen until the new ones are in.
    fn ensure(&mut self, cx: &mut Context<Self>) {
        let today = stats::today();
        if self.loading || (self.recap.is_some() && self.computed_on == Some(today) && self.log == stats::version(&self.app)) {
            return;
        }
        self.refresh(cx);
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let span = self.recency.span();
        let today = stats::today();
        let app = self.app.clone();
        self.job += 1;
        let id = self.job;
        self.loading = true;
        self.log = stats::version(&self.app);
        cx.spawn(async move |this, cx| {
            let started = Instant::now();
            let recap = cx.background_spawn(async move { stats::recap_on(&app, span, today) }).await;
            log::debug!("watch statistics: {} sessions over {span:?} in {:.1?}", recap.totals.sessions, started.elapsed());
            this.update(cx, |this, cx| {
                if this.job == id {
                    this.recap = Some(Arc::new(recap));
                    this.computed_on = Some(today);
                    this.loading = false;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Reads the Watch projection for the titles' posters and backdrops, once.
    /// A projection that is missing or broken is simply no art.
    fn load_art(&mut self, cx: &mut Context<Self>) {
        if self.art_loaded {
            return;
        }
        self.art_loaded = true;
        let root = self.app.cache.join(heronite_watch::library::ROOT);
        cx.spawn(async move |this, cx| {
            let art = cx
                .background_spawn(async move {
                    let paths = heronite_data::DataPaths::at(root);
                    match heronite_watch::library::Titles::from_projection(&paths) {
                        Ok(titles) => titles
                            .titles()
                            .iter()
                            .map(|title| {
                                let key = (title.key.kind.as_str().to_owned(), title.key.id.as_str().to_owned());
                                (key, TitleArt { poster: title.art.poster.clone(), background: title.art.background.clone() })
                            })
                            .collect(),
                        Err(error) => {
                            log::debug!("watch statistics: no title art from the projection: {error:#}");
                            HashMap::new()
                        }
                    }
                })
                .await;
            this.update(cx, |this, cx| {
                this.art = Arc::new(art);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Frees the poster textures when the page leaves the screen; they load
    /// again from the disk cache when it comes back.
    pub fn hidden(&mut self, window: &mut Window) {
        self.covers.release(window);
    }

    fn pick(&mut self, recency: Recency, cx: &mut Context<Self>) {
        if self.recency == recency {
            return;
        }
        self.recency = recency;
        self.recap = None;
        self.computed_on = None;
        self.loading = false;
        // A job still reading the old window must not land on the new one.
        self.job += 1;
        self.scroll.set_offset(point(px(0.), px(0.)));
        self.console_scroll.set_offset(point(px(0.), px(0.)));
        cx.notify();
    }

    /// The art of a title, as the projection named it.
    pub(super) fn art_of(&self, kind: &str, id: &str) -> Option<&TitleArt> {
        self.art.get(&(kind.to_owned(), id.to_owned()))
    }
}

impl EventEmitter<PageEvent> for WatchStatsPage {}

impl Render for WatchStatsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.covers.drop_evicted(window);
        self.ensure(cx);
        self.load_art(cx);
        if crate::console::active() {
            self.render_console(window, cx).into_any_element()
        } else {
            self.render_desktop(window, cx).into_any_element()
        }
    }
}

impl PadTarget for WatchStatsPage {
    fn on_pad(&mut self, pad: Pad, _window: &mut Window, cx: &mut Context<Self>) -> bool {
        match pad {
            // LB / RB walk the windows, like the tabs do elsewhere.
            Pad::LB | Pad::RB => {
                let at = self.recency.index();
                let len = Recency::ALL.len();
                let next = if pad == Pad::RB { (at + 1) % len } else { (at + len - 1) % len };
                self.pick(Recency::from_index(next), cx);
                true
            }
            Pad::Up | Pad::Down | Pad::ScrollUp | Pad::ScrollDown if crate::console::active() => {
                let h = &self.console_scroll;
                let off = h.offset();
                let step = if matches!(pad, Pad::Up | Pad::Down) { px(140.) } else { px(220.) };
                let y = if matches!(pad, Pad::Down | Pad::ScrollDown) { off.y - step } else { off.y + step };
                h.set_offset(point(off.x, y.clamp(-h.max_offset().y, px(0.))));
                cx.notify();
                true
            }
            _ => false,
        }
    }

    fn hints(&self, _cx: &App) -> Vec<Hint> {
        vec![hint(Btn::LB, tr!("Earlier window")), hint(Btn::RB, tr!("Later window"))]
    }
}

/// "November 2026".
pub(super) fn month_year(date: NaiveDate) -> String {
    tr!("{month} {year}", month = heronite_data::stats::month_name(date.month()), year = date.year())
}

/// The label of the window the page is showing.
pub(super) fn window_label(recap: &Recap, recency: Recency) -> String {
    match recency {
        Recency::Week => recency.name().to_string(),
        Recency::Month => month_year(recap.period.start),
        Recency::Year => recap.period.start.year().to_string(),
        Recency::All => tr!("All time").to_string(),
    }
}
