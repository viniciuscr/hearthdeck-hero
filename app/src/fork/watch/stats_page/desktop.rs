//! Desktop layout of the Watch Statistics page: the games' Overview, with the
//! same hero, glass panels and charts, speaking about what was watched.

use chrono::{Datelike, Duration, NaiveDate};
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::stats::{fmt_hours_short, fmt_secs, group_thousands, month_name, month_short};
use heronite_i18n::{n_, tr, trn, weekday_name, weekday_short};
use heronite_watch::stats::{Recap, Span, TitleRow, TOP_TITLES};

use super::{window_label, Recency, TitleArt, WatchStatsPage};
use crate::icons::Icon;
use crate::pages::page_close;
use crate::theme;
use crate::ui::icon;

/// Height of the hero band.
const HERO_H: f32 = 372.;
/// Side padding of the page column.
const PAD: f32 = 32.;
/// Widest the column gets (ultrawide windows keep even margins).
const MAX_W: f32 = 1840.;
/// Gap between panels.
const GAP: f32 = 16.;
/// Panel corner radius.
const R_PANEL: f32 = 20.;
/// Chart height.
const CHART_H: f32 = 200.;

const WEEKDAYS_ON: [&str; 7] = [
    n_!("on Mondays"),
    n_!("on Tuesdays"),
    n_!("on Wednesdays"),
    n_!("on Thursdays"),
    n_!("on Fridays"),
    n_!("on Saturdays"),
    n_!("on Sundays"),
];

// ---------------------------------------------------------------- helpers

/// Glass panel of the page (padding 22 × 24).
fn panel() -> Div {
    div()
        .relative()
        .flex()
        .flex_col()
        .min_w_0()
        .px(px(24.))
        .py(px(22.))
        .rounded(px(R_PANEL))
        .bg(rgba(0x161b24d6))
        .border_1()
        .border_color(theme::white_a(0.08))
        .shadow(vec![BoxShadow {
            color: theme::black_a(0.28),
            offset: point(px(0.), px(12.)),
            blur_radius: px(40.),
            spread_radius: px(0.),
            inset: false,
        }])
}

/// Panel title row: title on the left, `right` (hint or action) on the right.
fn panel_head(title: impl Into<SharedString>, right: impl IntoElement) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.))
        .mb(px(14.))
        .child(
            div()
                .font_family(theme::font_heading())
                .font_weight(theme::W_BOLD)
                .text_size(px(17.))
                .text_color(theme::text_primary())
                .child(title.into()),
        )
        .child(right)
}

/// Muted hint text for [`panel_head`].
fn hint(text: impl Into<SharedString>) -> Div {
    div().text_size(px(12.5)).text_color(theme::text_muted()).whitespace_nowrap().truncate().child(text.into())
}

/// Uppercase small label ("TIME WATCHED · 2026").
fn eyebrow(text: impl Into<SharedString>, alpha: f32) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(10.))
        .font_family(theme::font_heading())
        .font_weight(theme::W_BOLD)
        .text_size(px(12.))
        .text_color(theme::white_a(alpha))
        .child(div().w(px(26.)).h(px(1.)).bg(theme::white_a(alpha * 0.7)))
        .child(text.into().to_uppercase())
}

/// A glass capsule (the window switch, the top-title pill).
fn capsule() -> Div {
    div().flex().items_center().p(px(3.)).gap(px(2.)).rounded_full().bg(rgba(0x161b24d6)).border_1().border_color(theme::white_a(0.08))
}

/// `n` of 12 columns of the page grid (`w` is the column width).
fn span(w: f32, n: usize) -> f32 {
    (w - GAP * 11.) / 12. * n as f32 + GAP * (n - 1) as f32
}

fn bold(text: impl Into<SharedString>) -> Div {
    div().font_weight(theme::W_BOLD).text_color(theme::text_primary()).child(text.into())
}

/// One paragraph with `**bold**` runs (the crate's sentences carry them).
fn sentence(text: impl AsRef<str>) -> StyledText {
    let text = text.as_ref();
    let bytes = text.as_bytes();
    let (mut parts, mut on, mut start, mut i) = (Vec::new(), false, 0, 0);
    while i + 1 < bytes.len() {
        if &bytes[i..i + 2] != b"**" {
            i += 1;
            continue;
        }
        if i > start {
            parts.push((text[start..i].to_string(), on));
        }
        on = !on;
        i += 2;
        start = i;
    }
    parts.push((text[start..].to_string(), on));
    let mut plain = String::new();
    let mut runs = Vec::new();
    for (part, bold) in parts {
        let at = plain.len();
        plain.push_str(&part);
        if bold {
            runs.push((
                at..plain.len(),
                HighlightStyle { font_weight: Some(theme::W_BOLD), color: Some(theme::text_primary().into()), ..Default::default() },
            ));
        }
    }
    StyledText::new(plain).with_highlights(runs)
}

/// "Mon" (Monday = 0).
pub(super) fn weekday(d: usize) -> &'static str {
    weekday_short(d as u32)
}

/// "Monday" (Monday = 0).
fn weekday_long(d: usize) -> &'static str {
    weekday_name(d as u32)
}

/// "on Mondays" (Monday = 0).
fn weekday_on(d: usize) -> &'static str {
    tr(WEEKDAYS_ON[d % 7])
}

fn is_series(row: &TitleRow) -> bool {
    row.kind == "series"
}

/// "Monday, November 30"; the year only when it is not the window's own.
pub(super) fn day_label(d: NaiveDate, today: NaiveDate) -> String {
    let name = weekday_long(d.weekday().num_days_from_monday() as usize);
    if d.year() == today.year() {
        tr!("{weekday}, {month} {day}", weekday = name, month = month_short(d.month()), day = d.day())
    } else {
        tr!("{weekday}, {month} {day}, {year}", weekday = name, month = month_short(d.month()), day = d.day(), year = d.year())
    }
}

/// "Nov 30".
fn short_date(d: NaiveDate) -> String {
    tr!("{month} {day}", month = month_short(d.month()), day = d.day())
}

/// "711h" and "20m" of a big total (all time: "1,402h" alone).
fn total_parts(secs: f64, all: bool) -> (String, Option<String>) {
    if all && secs >= 100. * 3600. {
        return (fmt_hours_short(secs), None);
    }
    let mins = (secs / 60.).round() as u64;
    let (h, m) = (mins / 60, mins % 60);
    if h == 0 {
        (tr!("{m}m", m), None)
    } else {
        (tr!("{h}h", h), Some(tr!("{m}m", m)))
    }
}

/// Axis step and top (hours) for a chart whose tallest bar is `max_h`.
pub(super) fn nice_axis(max_h: f64) -> (f64, f64) {
    const STEPS: [f64; 13] = [0.25, 0.5, 1., 2., 3., 5., 10., 20., 25., 50., 100., 200., 500.];
    let step = STEPS.into_iter().find(|s| (max_h / s).ceil() <= 4.).unwrap_or(1000.);
    (step, ((max_h / step).ceil()).max(1.) * step)
}

pub(super) fn axis_label(h: f64) -> String {
    if h == 0. {
        "0".into()
    } else if h < 1. {
        tr!("{m}m", m = (h * 60.).round())
    } else if h.fract() == 0. {
        tr!("{h}h", h)
    } else {
        tr!("{h}h", h = heronite_i18n::decimal(h, 1))
    }
}

/// Colour of chart slot `slot` (see [`Recap::slot_of`]); `None` = "Other".
pub(super) fn series_color(slot: Option<usize>) -> Hsla {
    match slot {
        Some(i) if i < TOP_TITLES => theme::chart_series(i).into(),
        _ => theme::chart_other(),
    }
}

pub(super) fn day_part_name(i: usize) -> &'static str {
    match i {
        0 => tr!("Night"),
        1 => tr!("Morning"),
        2 => tr!("Afternoon"),
        _ => tr!("Evening"),
    }
}

pub(super) fn day_part_range(i: usize) -> &'static str {
    ["0–6h", "6–12h", "12–18h", "18–24h"][i.min(3)]
}

pub(super) fn day_part_color(i: usize) -> Hsla {
    theme::chart_ramp([0.2, 0.42, 0.68, 1.][i.min(3)]).into()
}

pub(super) fn day_part_icon(i: usize) -> Icon {
    [Icon::Moon, Icon::Sunrise, Icon::Sun, Icon::Sunset][i.min(3)]
}

/// Panels side by side in 12-column spans (`wide`), else stacked.
fn row(wide: bool, items: Vec<(Div, usize)>) -> AnyElement {
    if !wide {
        return div().flex().flex_col().gap(px(GAP)).children(items.into_iter().map(|(d, _)| d)).into_any_element();
    }
    div()
        .flex()
        .items_stretch()
        .gap(px(GAP))
        .children(items.into_iter().map(|(d, n)| {
            div().flex().flex_col().flex_grow(1.).flex_shrink(1.).flex_basis(relative(n as f32 / 12.)).min_w_0().child(d.flex_1())
        }))
        .into_any_element()
}

fn empty_notice() -> AnyElement {
    panel()
        .items_center()
        .gap(px(8.))
        .py(px(56.))
        .child(icon(Icon::BarChart, px(28.), theme::text_dim()))
        .child(div().text_size(px(15.)).text_color(theme::text_primary()).child(tr!("Nothing watched in this window yet.")))
        .child(
            div()
                .text_size(px(13.))
                .text_color(theme::text_dim())
                .child(tr!("Sessions are recorded from now on, so a new log starts empty.")),
        )
        .into_any_element()
}

fn notice(ic: Icon, title: impl Into<SharedString>, body: impl Into<SharedString>) -> AnyElement {
    panel()
        .items_center()
        .gap(px(8.))
        .py(px(56.))
        .child(icon(ic, px(28.), theme::text_dim()))
        .child(div().text_size(px(15.)).text_color(theme::text_primary()).child(title.into()))
        .child(div().text_size(px(13.)).text_color(theme::text_dim()).child(body.into()))
        .into_any_element()
}

// ---------------------------------------------------------------- the page

impl WatchStatsPage {
    pub(super) fn render_desktop(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let vw = f32::from(crate::ui::content_size(window).width);
        let panel_w = vw - 24.;
        let col_w = (panel_w - 2. * PAD).clamp(320., MAX_W);
        let wide = col_w >= 1100.;
        let scale = window.scale_factor();
        let recap = self.recap.clone();
        let recency = self.recency;
        let hero = self.render_hero(recap.as_deref(), recency, panel_w, col_w, scale, cx);
        let body: Vec<AnyElement> = match recap.as_deref() {
            None => vec![notice(Icon::BarChart, tr!("Reading your viewing history…"), "")],
            Some(r) if r.totals.sessions == 0 => vec![empty_notice()],
            Some(r) => self.render_panels(r, col_w, wide, scale),
        };
        let page = theme::stats_page_bg();
        let ink = |a: f32| Hsla { a, ..Hsla::from(page) };
        let mut content = div().relative().flex().flex_col().w_full().pb(px(36.));
        // The top title's backdrop under the panels, like the games' page.
        if let Some(art) = recap.as_deref().and_then(|r| r.titles.first()).and_then(|t| self.art_of(&t.kind, &t.id).cloned()) {
            if let Some(src) = self.image(Some(&art), panel_w / 4., 300., true, scale) {
                content = content.child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .top(px(HERO_H))
                        .bottom_0()
                        .child(img(src).size_full().object_fit(ObjectFit::Cover).opacity(0.5))
                        .child(div().absolute().left_0().right_0().top_0().h(px(330.)).bg(linear_gradient(
                            180.,
                            linear_color_stop(ink(1.), 0.),
                            linear_color_stop(ink(0.74), 1.),
                        )))
                        .child(div().absolute().left_0().right_0().top(px(330.)).bottom_0().bg(ink(0.8))),
                );
            }
        }
        content =
            content.child(hero).child(div().relative().flex().flex_col().gap(px(GAP)).w(px(col_w)).mx_auto().pt(px(GAP)).children(body));
        div()
            .size_full()
            .p(px(12.))
            .pt(px(2.))
            .child(
                div()
                    .relative()
                    .size_full()
                    .rounded(px(theme::R_SHEET))
                    .overflow_hidden()
                    .bg(page)
                    .border_1()
                    .border_color(theme::glass_border())
                    .text_color(theme::text_primary())
                    .font_family(theme::font_body())
                    .child(div().id("watch-stats-page").size_full().overflow_y_scroll().track_scroll(&self.scroll).child(content))
                    .child(page_close(cx).absolute().top(px(20.)).right(px(20.))),
            )
            .into_any_element()
    }

    fn render_hero(
        &mut self,
        recap: Option<&Recap>,
        recency: Recency,
        panel_w: f32,
        col_w: f32,
        scale: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        let page = theme::stats_page_bg();
        let ink = |a: f32| Hsla { a, ..Hsla::from(page) };
        let art = recap
            .and_then(|r| r.titles.first())
            .and_then(|t| self.art_of(&t.kind, &t.id).cloned())
            .filter(|art| art.background.is_some() || art.poster.is_some());
        let mut hero = div().relative().w_full().h(px(HERO_H)).flex_none().bg(linear_gradient(
            120.,
            linear_color_stop(Hsla { a: 1., ..Hsla::from(theme::river_gap()) }, 0.),
            linear_color_stop(ink(1.), 1.),
        ));
        if let Some(src) = self.image(art.as_ref(), panel_w, HERO_H, true, scale) {
            hero = hero.child(img(src).absolute().inset_0().size_full().object_fit(ObjectFit::Cover).rounded_t(px(theme::R_SHEET - 1.)));
        }
        hero = hero
            .child(div().absolute().top_0().bottom_0().left_0().w(relative(0.72)).bg(linear_gradient(
                90.,
                linear_color_stop(ink(0.9), 0.),
                linear_color_stop(ink(0.16), 1.),
            )))
            .child(div().absolute().top_0().bottom_0().right_0().w(relative(0.28)).bg(linear_gradient(
                90.,
                linear_color_stop(ink(0.16), 0.),
                linear_color_stop(ink(0.3), 1.),
            )))
            .child(div().absolute().left_0().right_0().bottom(px(118.)).h(px(144.)).bg(linear_gradient(
                180.,
                linear_color_stop(ink(0.), 0.),
                linear_color_stop(ink(0.7), 1.),
            )))
            .child(div().absolute().left_0().right_0().bottom(px(-1.)).h(px(119.)).bg(linear_gradient(
                180.,
                linear_color_stop(ink(0.7), 0.),
                linear_color_stop(ink(1.), 1.),
            )));

        let controls = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(12.))
            .child(self.render_windows(cx))
            .child(div().flex_1())
            .children(self.render_top_pill(recap, scale));
        let mut column = div().relative().flex().flex_col().w(px(col_w)).h_full().mx_auto().pt(px(28.)).child(controls);
        if let Some(recap) = recap {
            column = column.child(self.render_total(recap, recency));
        }
        hero.child(column)
    }

    fn render_windows(&self, cx: &mut Context<Self>) -> Div {
        let mut seg = capsule();
        for recency in Recency::ALL {
            let on = self.recency == recency;
            seg = seg.child(
                div()
                    .id(SharedString::from(format!("watch-stats-window-{}", recency.index())))
                    .flex()
                    .items_center()
                    .h(px(34.))
                    .px(px(16.))
                    .rounded_full()
                    .font_family(theme::font_heading())
                    .font_weight(theme::W_BOLD)
                    .text_size(px(13.))
                    .when(on, |d| d.bg(theme::accent()).text_color(theme::on_accent()))
                    .when(!on, |d| {
                        d.text_color(theme::text_muted())
                            .cursor_pointer()
                            .hover(|s| s.bg(theme::white_a(0.06)).text_color(theme::text_primary()))
                            .on_click(cx.listener(move |this, _, _, cx| this.pick(recency, cx)))
                    })
                    .child(tr(recency.name())),
            );
        }
        seg
    }

    fn render_top_pill(&mut self, recap: Option<&Recap>, scale: f32) -> Option<Div> {
        let top = recap?.titles.first()?;
        let art = self.art_of(&top.kind, &top.id).cloned();
        let thumb = self.image(art.as_ref(), 24., 32., false, scale);
        Some(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .pl(px(5.))
                .pr(px(14.))
                .py(px(5.))
                .rounded_full()
                .bg(rgba(0x0a0c1099))
                .border_1()
                .border_color(theme::white_a(0.08))
                .text_size(px(12.))
                .text_color(theme::text_muted())
                .child(
                    div()
                        .w(px(24.))
                        .h(px(32.))
                        .rounded(px(6.))
                        .overflow_hidden()
                        .bg(theme::white_a(0.06))
                        .children(thumb.map(|s| img(s).size_full().object_fit(ObjectFit::Cover))),
                )
                .child(tr!("Most watched"))
                .child(
                    div().max_w(px(260.)).truncate().font_weight(theme::W_BOLD).text_color(theme::text_primary()).child(top.title.clone()),
                ),
        )
    }

    fn render_total(&self, recap: &Recap, recency: Recency) -> Div {
        let all = recency == Recency::All;
        let eyebrow_text = tr!("Time watched · {period}", period = window_label(recap, recency));
        let (main, small) = total_parts(recap.totals.seconds, all);
        let number = div()
            .flex()
            .items_baseline()
            .gap(px(6.))
            .mt(px(8.))
            .mb(px(12.))
            .font_family(theme::font_heading())
            .font_weight(theme::W_BOLD)
            .text_color(theme::text_primary())
            .child(div().text_size(px(96.)).line_height(px(96.)).child(main))
            .children(small.map(|s| div().text_size(px(48.)).text_color(theme::white_a(0.78)).child(s)));

        let mut story = div().flex().flex_wrap().items_center().gap(px(14.)).text_size(px(16.)).text_color(theme::white_a(0.78));
        if let Some(prev) = recap.previous_seconds {
            let name = recency.previous_name();
            if prev <= 0. {
                story = story.child(div().child(tr!("Nothing watched in {name}", name)));
            } else {
                let change = (recap.totals.seconds / prev - 1.) * 100.;
                if change.abs() < 1. {
                    story = story.child(div().child(tr!("Same as {name}", name)));
                } else if change > 0. {
                    story = story
                        .child(comparison_badge(tr!("▲ +{pct}% vs {name}", pct = format!("{change:.0}"), name = name), theme::success()));
                } else {
                    story = story.child(comparison_badge(
                        tr!("▼ {pct}% vs {name}", pct = format!("{:.0}", -change), name = name),
                        theme::danger_text(),
                    ));
                }
            }
        }
        let sep = || div().size(px(4.)).rounded_full().bg(theme::white_a(0.35));
        story = story.child(if all {
            fact(recap.days_played.to_string(), tr!("days watched").into())
        } else {
            fact(recap.days_played.to_string(), tr!("of {days} days", days = recap.days_elapsed))
        });
        if recap.current_streak > 1 {
            story = story.child(sep()).child(fact(tr!("{n}-day", n = recap.current_streak), tr!("streak").into()));
        }
        story = story.child(sep()).child(fact(
            group_thousands(recap.totals.sessions as u64),
            if recap.totals.sessions == 1 { tr!("session").into() } else { tr!("sessions").into() },
        ));
        // In the total and on no day of the chart: said, or the two seem to disagree.
        if recap.undated > 0 {
            story = story.child(sep()).child(fact(group_thousands(recap.undated as u64), tr!("without a date").into()));
        }
        div().mt_auto().pb(px(30.)).child(eyebrow(eyebrow_text, 0.7)).child(number).child(story)
    }

    fn render_panels(&mut self, recap: &Recap, col_w: f32, wide: bool, scale: f32) -> Vec<AnyElement> {
        let mut out = vec![self.render_chart(recap)];
        out.push(self.render_titles(recap, col_w, scale));
        let habits = self.render_habits(recap);
        let records = self.render_records(recap, if wide { span(col_w, 8) } else { col_w }, scale);
        out.push(row(wide, vec![(habits, 4), (records, 8)]));
        let providers = self.render_providers(recap);
        if recap.period.span == Span::Year {
            let calendar = self.render_calendar(recap, if wide { span(col_w, 8) } else { col_w });
            out.push(row(wide, vec![(calendar, 8), (providers, 4)]));
        } else {
            out.push(providers.into_any_element());
        }
        out
    }

    /// The day-by-day (week and month), month-by-month (year) or year-by-year
    /// (all time) chart: one stacked bar per column, coloured by title.
    fn render_chart(&self, recap: &Recap) -> AnyElement {
        let span = recap.period.span;
        let today = recap.period.end - Duration::days(1);
        let title = match span {
            Span::Week | Span::Month => tr!("Day by day"),
            Span::Year => tr!("Month by month"),
            Span::All => tr!("Year by year"),
        };
        let hint_text = match span {
            Span::Week | Span::Month => recap
                .busiest_day()
                .map(|day| tr!("Busiest day: {day} · {time}", day = day_label(day.date, today), time = fmt_secs(day.seconds))),
            Span::Year => recap
                .busiest_bucket()
                .filter(|b| b.seconds > 0.)
                .map(|b| tr!("Busiest month: {month} · {time}", month = month_name(b.start.month()), time = fmt_secs(b.seconds))),
            Span::All => recap
                .busiest_bucket()
                .filter(|b| b.seconds > 0.)
                .map(|b| tr!("Busiest year: {year} · {time}", year = b.start.year(), time = fmt_secs(b.seconds))),
        };
        let max = recap.buckets.iter().map(|bucket| bucket.seconds).fold(0., f64::max);
        let (step, top) = nice_axis(max / 3600.);
        let top_secs = top * 3600.;
        let lines = (top / step).round().max(1.) as usize;
        let grid = (0..=lines).map(|i| {
            let y = CHART_H * i as f32 / lines as f32;
            div().absolute().left_0().right_0().bottom(px(y)).h(px(1.)).bg(theme::white_a(if i == 0 { 0.12 } else { 0.06 }))
        });
        let labels = (0..=lines).map(|i| {
            let y = CHART_H * i as f32 / lines as f32;
            div()
                .absolute()
                .right(px(8.))
                .bottom(px(y - 7.))
                .text_size(px(11.))
                .line_height(px(14.))
                .text_color(theme::text_dim())
                .child(axis_label(step * i as f64))
        });
        let n = recap.buckets.len();
        let bars = recap.buckets.iter().map(|bucket| {
            let mut bar = div()
                .w_full()
                .max_w(px(if n <= 7 {
                    46.
                } else if n <= 12 {
                    34.
                } else {
                    24.
                }))
                .flex()
                .flex_col()
                .gap(px(2.))
                .rounded_t(px(4.))
                .overflow_hidden();
            let top_sum: f64 = bucket.top.iter().map(|share| share.seconds).sum();
            let other = (bucket.seconds - top_sum).max(0.);
            let segments: Vec<(f64, Hsla)> = std::iter::once((other, theme::chart_other()))
                .chain(bucket.top.iter().rev().map(|share| (share.seconds, series_color(recap.slot_of(&share.provider, &share.id)))))
                .collect();
            for (secs, color) in segments.into_iter().rev() {
                let h = (secs / top_secs) as f32 * CHART_H;
                if h >= 0.5 {
                    bar = bar.child(div().w_full().h(px(h)).bg(color));
                }
            }
            if bucket.future {
                bar = bar.child(div().w_full().h(px(2.)).bg(theme::white_a(0.05)));
            }
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .flex_col()
                .justify_end()
                .items_center()
                .px(px(if n > 20 {
                    2.
                } else if n > 12 {
                    4.
                } else {
                    6.
                }))
                .child(bar)
        });
        let x_labels = recap.buckets.iter().map(|bucket| {
            let current = match span {
                Span::Week | Span::Month => bucket.start == today,
                _ => bucket.start <= today && today < bucket.end,
            };
            let text = match span {
                Span::Week => tr!(
                    "{weekday} {day}",
                    weekday = weekday(bucket.start.weekday().num_days_from_monday() as usize),
                    day = bucket.start.day()
                ),
                Span::Month if n > 20 => {
                    let day = bucket.start.day();
                    if day == 1 || day % 5 == 0 {
                        day.to_string()
                    } else {
                        String::new()
                    }
                }
                Span::Month => bucket.start.day().to_string(),
                Span::Year => month_short(bucket.start.month()).to_string(),
                Span::All => bucket.start.year().to_string(),
            };
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .justify_center()
                .text_size(px(11.5))
                .whitespace_nowrap()
                .text_color(if current { theme::accent() } else { theme::text_dim() })
                .when(current, |d| d.font_weight(theme::W_BOLD))
                .when(bucket.future, |d| d.opacity(0.45))
                .child(text)
        });
        let mut legend = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(16.))
            .mt(px(18.))
            .pt(px(14.))
            .border_t_1()
            .border_color(theme::white_a(0.08))
            .children(recap.titles.iter().take(TOP_TITLES).enumerate().map(|(slot, row)| {
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .max_w(px(220.))
                    .text_size(px(12.5))
                    .text_color(theme::text_muted())
                    .child(div().flex_none().size(px(8.)).rounded_full().bg(series_color(Some(slot))))
                    .child(div().truncate().child(row.title.clone()))
            }));
        if recap.titles.len() > TOP_TITLES {
            legend = legend.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .text_size(px(12.5))
                    .text_color(theme::text_muted())
                    .child(div().flex_none().size(px(8.)).rounded_full().bg(theme::chart_other()))
                    .child(tr!("Other titles")),
            );
        }
        panel()
            .child(panel_head(title, hint(hint_text.unwrap_or_default())))
            .child(
                div().flex().child(div().relative().flex_none().w(px(40.)).h(px(CHART_H)).children(labels)).child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .child(div().relative().h(px(CHART_H)).children(grid).child(div().absolute().inset_0().flex().children(bars)))
                        .child(div().flex().mt(px(8.)).children(x_labels)),
                ),
            )
            .when(!recap.titles.is_empty(), |p| p.child(legend))
            .into_any_element()
    }

    /// The period's titles, most watched first, as a shelf of posters.
    fn render_titles(&mut self, recap: &Recap, col_w: f32, scale: f32) -> AnyElement {
        let cols = if col_w >= 1100. { 8 } else { 4 };
        let inner = col_w - 48.;
        let cw = ((inner - 16. * (cols - 1) as f32) / cols as f32).max(80.);
        let ch = cw * 4. / 3.;
        let max = recap.titles.first().map_or(1., |title| title.seconds.max(1.));
        let mut covers = Vec::new();
        for (rank, title_row) in recap.titles.iter().take(cols).enumerate() {
            let art = self.art_of(&title_row.kind, &title_row.id).cloned();
            let src = self.image(art.as_ref(), cw, ch, false, scale);
            let has_src = src.is_some();
            let color = series_color(recap.slot_of(&title_row.provider, &title_row.id));
            let first = rank == 0;
            let sessions = trn!(title_row.sessions, "{n} session", "{n} sessions");
            let pct = format!("{:.0}", title_row.seconds / recap.totals.seconds.max(1.) * 100.);
            let meta = match recap.period.span {
                Span::Week => tr!("{sessions} · {pct}% of the week", sessions, pct),
                Span::Month => tr!("{sessions} · {pct}% of the month", sessions, pct),
                Span::Year => tr!("{sessions} · {pct}% of the year", sessions, pct),
                Span::All => tr!("{sessions} · {pct}% of the total", sessions, pct),
            };
            let kind = is_series(title_row).then(|| tr!("series"));
            covers.push(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .child(
                        div()
                            .relative()
                            .w(px(cw))
                            .h(px(ch))
                            .rounded(px(16.))
                            .overflow_hidden()
                            .bg(rgb(0x11151c))
                            .when(first, |d| d.border_2().border_color(Hsla { a: 0.55, ..Hsla::from(theme::accent()) }))
                            .shadow(vec![BoxShadow {
                                color: theme::black_a(0.45),
                                offset: point(px(0.), px(10.)),
                                blur_radius: px(30.),
                                spread_radius: px(0.),
                                inset: false,
                            }])
                            .children(src.map(|s| img(s).absolute().inset_0().size_full().object_fit(ObjectFit::Cover)))
                            .when(!has_src, |d| {
                                d.child(
                                    div()
                                        .absolute()
                                        .inset_0()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .bg(linear_gradient(
                                            160.,
                                            linear_color_stop(Hsla { a: 0.55, ..Hsla::from(theme::accent()) }, 0.),
                                            linear_color_stop(theme::black_a(0.9), 1.),
                                        ))
                                        .child(icon(Icon::Tv, px(26.), theme::white_a(0.45))),
                                )
                            })
                            .child(div().absolute().left_0().right_0().bottom_0().h(relative(0.55)).bg(linear_gradient(
                                180.,
                                linear_color_stop(theme::black_a(0.), 0.),
                                linear_color_stop(Hsla { a: 0.9, ..Hsla::from(theme::stats_page_bg()) }, 1.),
                            )))
                            .children(kind.map(|kind| {
                                div()
                                    .absolute()
                                    .right(px(10.))
                                    .top(px(10.))
                                    .h(px(22.))
                                    .px(px(9.))
                                    .flex()
                                    .items_center()
                                    .rounded_full()
                                    .bg(rgba(0x0a0c10b3))
                                    .border_1()
                                    .border_color(theme::white_a(0.18))
                                    .font_family(theme::font_heading())
                                    .font_weight(theme::W_BOLD)
                                    .text_size(px(11.))
                                    .child(kind)
                            }))
                            .child(
                                div()
                                    .absolute()
                                    .left(px(12.))
                                    .bottom(px(4.))
                                    .font_family(theme::font_heading())
                                    .font_weight(theme::W_BOLD)
                                    .text_size(px((cw * 0.3).clamp(30., 58.)))
                                    .line_height(px((cw * 0.3).clamp(30., 58.)))
                                    .child((rank + 1).to_string()),
                            ),
                    )
                    .child(
                        div()
                            .h(px(4.))
                            .mt(px(12.))
                            .mb(px(10.))
                            .rounded_full()
                            .bg(theme::white_a(0.08))
                            .child(div().h_full().w(relative((title_row.seconds / max) as f32)).rounded_full().bg(color)),
                    )
                    .child(div().text_size(px(13.)).font_weight(theme::W_BOLD).truncate().child(title_row.title.clone()))
                    .child(
                        div()
                            .mt(px(2.))
                            .font_family(theme::font_heading())
                            .font_weight(theme::W_BOLD)
                            .text_size(px(20.))
                            .child(fmt_secs(title_row.seconds)),
                    )
                    .child(div().mt(px(1.)).text_size(px(12.)).text_color(theme::text_muted()).truncate().child(meta)),
            );
        }
        let total = trn!(recap.titles.len(), "{n} title", "{n} titles");
        let head = div().flex().items_center().gap(px(14.)).child(hint(tr!(
            "{titles} · {time}",
            titles = total,
            time = fmt_secs(recap.totals.seconds)
        )));
        panel()
            .child(panel_head(tr!("Most watched"), head))
            .child(div().grid().grid_cols(cols as u16).gap(px(16.)).children(covers))
            .into_any_element()
    }

    /// When the watching happens: a weekday × hour grid, the parts of the day
    /// and the weekend's share.
    fn render_habits(&self, recap: &Recap) -> Div {
        let max_cell = recap.heat.iter().flatten().copied().fold(0., f64::max).max(1.);
        let mut heat = div().flex().flex_col().gap(px(2.));
        for (day, hours) in recap.heat.iter().enumerate() {
            heat = heat.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .child(div().flex_none().w(px(32.)).text_size(px(11.)).text_color(theme::text_dim()).child(weekday(day)))
                    .children(hours.iter().map(|value| {
                        div().flex_1().h(px(21.)).rounded(px(4.)).bg(if *value <= 0. {
                            theme::chart_empty()
                        } else {
                            theme::chart_ramp(((*value / max_cell) as f32).powf(0.7)).into()
                        })
                    })),
            );
        }
        let hours = div().flex().mt(px(4.)).child(div().flex_none().w(px(32.))).children(
            (0..4).map(|quarter| div().flex_1().text_size(px(11.)).text_color(theme::text_dim()).child(format!("{:02}", quarter * 6))),
        );
        let scale = div()
            .flex()
            .items_center()
            .justify_end()
            .gap(px(3.))
            .mt(px(8.))
            .text_size(px(11.))
            .text_color(theme::text_dim())
            .child(tr!("Less"))
            .children((0..10).map(|i| div().w(px(14.)).h(px(8.)).rounded(px(2.)).bg(theme::chart_ramp(i as f32 / 9.))))
            .child(tr!("More"));

        let total: f64 = recap.day_parts.iter().sum::<f64>().max(1.);
        let best_part = recap.day_parts.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).map_or(0, |(i, _)| i);
        let day_totals: Vec<f64> = recap.heat.iter().map(|row| row.iter().sum()).collect();
        let best_day = day_totals.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).map_or(0, |(i, _)| i);
        let part_bar = div().flex().gap(px(2.)).h(px(14.)).children((0..4).filter(|i| recap.day_parts[*i] > 0.).map(|i| {
            div().h_full().flex_grow(0.).flex_basis(relative((recap.day_parts[i] / total) as f32)).rounded(px(3.)).bg(day_part_color(i))
        }));
        let part_list = div().grid().grid_cols(4).gap(px(8.)).mt(px(12.)).children((0..4).map(|i| {
            let share = recap.day_parts[i] / total * 100.;
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_size(px(12.))
                        .text_color(theme::text_muted())
                        .child(icon(day_part_icon(i), px(14.), theme::text_muted()))
                        .child(day_part_name(i)),
                )
                .child(
                    div()
                        .font_family(theme::font_heading())
                        .font_weight(theme::W_BOLD)
                        .text_size(px(22.))
                        .text_color(if i == best_part { theme::accent() } else { theme::text_primary() })
                        .child(format!("{share:.0}%")),
                )
                .child(div().text_size(px(11.)).text_color(theme::text_dim()).child(day_part_range(i)))
        }));
        let weekend = recap.weekend_seconds / total;
        let weekend_bar = div()
            .flex()
            .items_center()
            .gap(px(12.))
            .mt(px(14.))
            .text_size(px(12.5))
            .text_color(theme::text_muted())
            .child(tr!("Weekends"))
            .child(
                div()
                    .flex_1()
                    .flex()
                    .gap(px(2.))
                    .h(px(8.))
                    .child(div().h_full().flex_basis(relative(weekend as f32)).flex_grow(0.).rounded(px(4.)).bg(theme::chart_ramp(1.)))
                    .child(
                        div().h_full().flex_basis(relative(1. - weekend as f32)).flex_grow(0.).rounded(px(4.)).bg(theme::chart_ramp(0.2)),
                    ),
            )
            .child(sentence(tr!("**{pct}%** of your time", pct = format!("{:.0}", weekend * 100.))));
        let day = weekday_on(best_day);
        let lead = match best_part {
            0 => tr!("You watch most on **{day}**, usually in the **night**.", day),
            1 => tr!("You watch most on **{day}**, usually in the **morning**.", day),
            2 => tr!("You watch most on **{day}**, usually in the **afternoon**.", day),
            _ => tr!("You watch most on **{day}**, usually in the **evening**.", day),
        };
        panel()
            .flex_1()
            .child(panel_head(tr!("When you watch"), div()))
            .child(div().mt(px(-6.)).mb(px(14.)).text_size(px(13.)).text_color(theme::text_muted()).child(sentence(lead)))
            .child(heat)
            .child(hours)
            .child(scale)
            .child(
                div()
                    .mt(px(18.))
                    .pt(px(18.))
                    .border_t_1()
                    .border_color(theme::white_a(0.08))
                    .child(part_bar)
                    .child(part_list)
                    .child(weekend_bar),
            )
    }

    /// The record cards: the longest session, the busiest day, the streak and
    /// the longest break (or the titles that took the window).
    fn render_records(&mut self, recap: &Recap, w: f32, scale: f32) -> Div {
        let today = recap.period.end - Duration::days(1);
        let card_w = (w - GAP) / 2.;
        let mut cards: Vec<Div> = Vec::new();
        let overall = recap.titles.first().and_then(|t| self.art_of(&t.kind, &t.id).cloned());
        if let Some(longest) = &recap.longest {
            let art = self.art_of(&longest.kind, &longest.id).cloned();
            let day = day_label(longest.started_at.date_naive(), today);
            let detail = sentence(tr!("**{game}** · {day}", game = longest.title, day = day));
            cards.push(self.record(art.as_ref(), card_w, tr!("Longest session"), fmt_secs(longest.seconds), detail, scale));
        }
        if let Some(day) = recap.busiest_day() {
            let art = overall.clone();
            let detail = sentence(tr!("**{day}** · your most intense day", day = day_label(day.date, today)));
            cards.push(self.record(art.as_ref(), card_w, tr!("Busiest day"), fmt_secs(day.seconds), detail, scale));
        }
        if recap.longest_streak.0 > 1 {
            if let Some(end) = recap.longest_streak.1 {
                let start = end - Duration::days(recap.longest_streak.0 as i64 - 1);
                let detail = sentence(tr!("**{from} – {to}** · every single day", from = short_date(start), to = short_date(end)));
                cards.push(self.record(
                    overall.as_ref(),
                    card_w,
                    tr!("Longest streak"),
                    trn!(recap.longest_streak.0, "{n} day", "{n} days"),
                    detail,
                    scale,
                ));
            }
        }
        match &recap.longest_break {
            Some(gap) => {
                let (a, z) = (gap.last + Duration::days(1), gap.back - Duration::days(1));
                let detail = sentence(tr!(
                    "**{from} – {to}** · back on {back}",
                    from = short_date(a),
                    to = short_date(z),
                    back = short_date(gap.back)
                ));
                cards.push(self.record(
                    overall.as_ref(),
                    card_w,
                    tr!("Longest break"),
                    trn!(gap.days, "{n} day", "{n} days"),
                    detail,
                    scale,
                ));
            }
            None => {
                let detail = sentence(trn!(recap.totals.titles, "**{n} title** watched", "**{n} titles** watched"));
                cards.push(self.record(overall.as_ref(), card_w, tr!("Titles"), recap.totals.titles.to_string(), detail, scale));
            }
        }
        div().grid().grid_cols(2).gap(px(GAP)).flex_1().children(cards)
    }

    /// One record card: art on the right, label, value and detail.
    fn record(&mut self, art: Option<&TitleArt>, w: f32, label: &str, value: String, detail: StyledText, scale: f32) -> Div {
        let src = self.image(art, w * 0.78, 240., true, scale);
        let fill = rgb(0x161b24);
        let ink = |a: f32| Hsla { a, ..Hsla::from(fill) };
        let mut card = div()
            .relative()
            .flex()
            .flex_col()
            .min_h(px(208.))
            .rounded(px(R_PANEL))
            .overflow_hidden()
            .bg(Hsla { a: 0.94, ..Hsla::from(fill) })
            .border_1()
            .border_color(theme::white_a(0.08));
        if let Some(src) = src {
            card = card
                .child(
                    img(src).absolute().top_0().bottom_0().right_0().w(relative(0.78)).h_full().object_fit(ObjectFit::Cover).opacity(0.9),
                )
                .child(div().absolute().top_0().bottom_0().left_0().w(relative(0.32)).bg(linear_gradient(
                    90.,
                    linear_color_stop(ink(0.97), 0.),
                    linear_color_stop(ink(0.9), 1.),
                )))
                .child(div().absolute().top_0().bottom_0().left(relative(0.32)).right_0().bg(linear_gradient(
                    90.,
                    linear_color_stop(ink(0.9), 0.),
                    linear_color_stop(ink(0.35), 1.),
                )));
        }
        card.child(
            div()
                .relative()
                .flex()
                .flex_col()
                .flex_1()
                .px(px(22.))
                .py(px(20.))
                .child(
                    div()
                        .font_family(theme::font_heading())
                        .font_weight(theme::W_BOLD)
                        .text_size(px(11.5))
                        .text_color(theme::text_muted())
                        .child(label.to_uppercase()),
                )
                .child(
                    div()
                        .mt_auto()
                        .font_family(theme::font_heading())
                        .font_weight(theme::W_BOLD)
                        .text_size(px(46.))
                        .line_height(px(48.))
                        .child(value),
                )
                .child(div().mt(px(8.)).text_size(px(13.)).text_color(theme::white_a(0.82)).child(detail)),
        )
    }

    /// The year at a glance: every day, darker the less was watched.
    fn render_calendar(&self, recap: &Recap, w: f32) -> Div {
        let year = recap.period.start.year();
        let jan1 = NaiveDate::from_ymd_opt(year, 1, 1).unwrap_or(recap.period.start);
        let offset = jan1.weekday().num_days_from_monday() as i64;
        let first_monday = jan1 - Duration::days(offset);
        let dec31 = NaiveDate::from_ymd_opt(year, 12, 31).unwrap_or(jan1);
        let weeks = ((dec31 - first_monday).num_days() / 7 + 1) as usize;
        let inner = w - 48. - 34.;
        let gap = 3.;
        let cell = ((inner - gap * (weeks - 1) as f32) / weeks as f32).floor().max(4.);
        let max = recap.busiest_day().map_or(1., |day| day.seconds.max(1.));
        let today = recap.period.end - Duration::days(1);
        let mut columns = Vec::with_capacity(weeks);
        for week in 0..weeks {
            let mut column = div().flex().flex_col().gap(px(gap));
            for weekday_index in 0..7 {
                let date = first_monday + Duration::days((week * 7 + weekday_index) as i64);
                if date.year() != year {
                    column = column.child(div().w(px(cell)).h(px(cell)));
                    continue;
                }
                let seconds = recap.day_seconds(date);
                let color: Hsla = if date > today {
                    theme::white_a(0.022)
                } else if seconds <= 0. {
                    theme::chart_empty()
                } else {
                    theme::chart_ramp(((seconds / max) as f32).powf(0.6)).into()
                };
                column = column.child(div().w(px(cell)).h(px(cell)).rounded(px(3.)).bg(color));
            }
            columns.push(column);
        }
        let grid = div().flex().gap(px(gap)).children(columns);
        let step = cell + gap;
        let months = div().relative().h(px(18.)).ml(px(34.)).children((1..=12).filter_map(|month| {
            let date = NaiveDate::from_ymd_opt(year, month, 1)?;
            let column = ((date - first_monday).num_days() / 7) as f32;
            Some(
                div()
                    .absolute()
                    .top_0()
                    .left(px(column * step))
                    .text_size(px(11.5))
                    .text_color(theme::text_muted())
                    .child(month_short(month)),
            )
        }));
        let weekdays = div().flex().flex_col().gap(px(gap)).w(px(34.)).children((0..7).map(|index| {
            div()
                .h(px(cell))
                .flex()
                .items_center()
                .text_size(px(11.))
                .text_color(theme::text_dim())
                .children((index % 2 == 0).then(|| weekday(index)))
        }));
        let scale = div()
            .flex()
            .items_center()
            .justify_end()
            .gap(px(3.))
            .mt(px(8.))
            .text_size(px(11.))
            .text_color(theme::text_dim())
            .child(tr!("Less"))
            .children((0..10).map(|i| div().w(px(14.)).h(px(8.)).rounded(px(2.)).bg(theme::chart_ramp(i as f32 / 9.))))
            .child(tr!("More"));
        let played = recap.days_played.max(1);
        let typical = recap.totals.seconds / played as f64;
        let best_month = recap.buckets.iter().filter(|b| b.seconds > 0.).max_by(|a, b| a.seconds.total_cmp(&b.seconds));
        let fact = |big: String, small: String| {
            div()
                .flex()
                .flex_col()
                .child(div().font_family(theme::font_heading()).font_weight(theme::W_BOLD).text_size(px(24.)).child(big))
                .child(div().text_size(px(12.5)).text_color(theme::text_muted()).child(small))
        };
        let mut facts = div().grid().grid_cols(4).gap(px(16.)).mt(px(22.)).pt(px(18.)).border_t_1().border_color(theme::white_a(0.08));
        facts = facts.child(fact(fmt_secs(typical), tr!("Typical session").into()));
        facts = facts.child(fact(recap.days_elapsed.saturating_sub(recap.days_played).to_string(), tr!("Days without a session").into()));
        if let Some(bucket) = best_month {
            let days = recap.days.iter().filter(|day| bucket.start <= day.date && day.date < bucket.end && day.sessions > 0).count();
            facts = facts.child(fact(
                month_name(bucket.start.month()).to_string(),
                tr!("{days} of {total} days", days, total = (bucket.end - bucket.start).num_days()),
            ));
        }
        facts = facts.child(fact(
            format!("{:.0}%", recap.totals.finished as f64 / recap.totals.sessions.max(1) as f64 * 100.),
            tr!("finished").into(),
        ));
        panel()
            .child(panel_head(
                tr!("Every day of {year}", year),
                div()
                    .flex()
                    .items_baseline()
                    .gap(px(4.))
                    .text_size(px(12.5))
                    .text_color(theme::text_muted())
                    .child(bold(recap.days_played.to_string()))
                    .child(tr!("days watched")),
            ))
            .child(months)
            .child(div().flex().child(weekdays).child(grid))
            .child(scale.mt(px(6.)))
            .child(facts)
    }

    /// Films against series, and which providers played them.
    fn render_providers(&self, recap: &Recap) -> Div {
        let total = (recap.film_seconds + recap.series_seconds).max(1.);
        let kinds = div()
            .flex()
            .gap(px(2.))
            .h(px(10.))
            .my(px(10.))
            .child(
                div()
                    .h_full()
                    .flex_grow(0.)
                    .flex_basis(relative((recap.film_seconds / total) as f32))
                    .rounded(px(3.))
                    .bg(series_color(Some(0))),
            )
            .child(
                div()
                    .h_full()
                    .flex_grow(0.)
                    .flex_basis(relative((recap.series_seconds / total) as f32))
                    .rounded(px(3.))
                    .bg(series_color(Some(1))),
            );
        let kind_labels = div().flex().gap_x(px(16.)).gap_y(px(6.)).text_size(px(12.)).text_color(theme::text_muted()).children(
            [(tr!("films"), recap.film_seconds, series_color(Some(0))), (tr!("series"), recap.series_seconds, series_color(Some(1)))]
                .into_iter()
                .map(|(name, seconds, color)| {
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(div().size(px(8.)).rounded_full().bg(color))
                        .child(name)
                        .child(div().text_color(theme::text_primary()).child(format!("{:.0}%", seconds / total * 100.)))
                }),
        );
        let provider_total: f64 = recap.providers.iter().map(|provider| provider.seconds).sum::<f64>().max(1.);
        let alphas = [0.95, 0.6, 0.34, 0.2, 0.12, 0.08];
        let accent: Hsla = theme::accent().into();
        let bar = div().flex().gap(px(2.)).h(px(10.)).my(px(10.)).children(recap.providers.iter().enumerate().map(|(i, provider)| {
            div()
                .h_full()
                .flex_grow(0.)
                .flex_basis(relative((provider.seconds / provider_total) as f32))
                .rounded(px(3.))
                .bg(Hsla { a: alphas[i.min(5)], ..accent })
        }));
        let labels = div().flex().flex_wrap().gap_x(px(16.)).gap_y(px(6.)).text_size(px(12.)).text_color(theme::text_muted()).children(
            recap.providers.iter().enumerate().map(|(i, provider)| {
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(div().size(px(8.)).rounded_full().bg(Hsla { a: alphas[i.min(5)], ..accent }))
                    .child(provider_name(&provider.provider))
                    .child(div().text_color(theme::text_primary()).child(format!("{:.0}%", provider.seconds / provider_total * 100.)))
            }),
        );
        panel().flex_1().child(panel_head(tr!("Where you watch from"), hint(tr!("Films and series")))).child(kinds).child(kind_labels).when(
            !recap.providers.is_empty(),
            |p| {
                p.child(
                    div()
                        .mt(px(20.))
                        .pt(px(16.))
                        .border_t_1()
                        .border_color(theme::white_a(0.08))
                        .child(div().text_size(px(13.)).text_color(theme::text_muted()).child(tr!("Providers")))
                        .child(bar)
                        .child(labels),
                )
            },
        )
    }

    /// A poster/backdrop texture for a title: the poster when `cover`, else the
    /// backdrop (falling back to the poster).
    pub(super) fn image(&mut self, art: Option<&TitleArt>, w: f32, h: f32, wide: bool, scale: f32) -> Option<ImageSource> {
        let art = art?;
        let url =
            if wide { art.background.as_deref().or(art.poster.as_deref()) } else { art.poster.as_deref().or(art.background.as_deref()) };
        self.covers.get(url, w, h, scale)
    }
}

/// A provider's name from the registries, else its id.
fn provider_name(id: &str) -> String {
    if id == "youtube" {
        return "YouTube".into();
    }
    heronite_watch::registry::providers()
        .iter()
        .find(|provider| provider.id() == id)
        .map_or_else(|| id.to_string(), |provider| provider.name().to_string())
}

/// "**213** of 284 days" (bold number, dimmer rest); `rev` puts the label first.
fn fact(strong: String, rest: String) -> Div {
    div()
        .flex()
        .items_baseline()
        .gap(px(5.))
        .whitespace_nowrap()
        .child(div().font_weight(theme::W_BOLD).text_color(theme::text_primary()).child(strong))
        .child(div().child(rest))
}

/// A tinted comparison pill ("▲ +12% vs last month").
fn comparison_badge(text: String, color: Rgba) -> Div {
    let tint: Hsla = color.into();
    div()
        .flex()
        .items_center()
        .h(px(28.))
        .px(px(12.))
        .rounded_full()
        .bg(Hsla { a: 0.14, ..tint })
        .border_1()
        .border_color(Hsla { a: 0.3, ..tint })
        .text_color(color)
        .font_family(theme::font_heading())
        .font_weight(theme::W_BOLD)
        .text_size(px(13.))
        .child(text)
}
