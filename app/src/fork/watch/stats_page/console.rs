//! Console mode: the same numbers as the desktop page, laid out for a TV —
//! LB / RB pick the span, ↑ ↓ scroll.

use chrono::Datelike;
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::stats::{fmt_hours_short, fmt_secs};
use heronite_i18n::{tr, trn};
use heronite_watch::stats::{Recap, Span};

use super::desktop::{axis_label, day_part_icon, day_part_name, day_part_range, nice_axis, series_color, weekday};
use super::WatchStatsPage;
use crate::console::kit::{self, u};
use crate::fork::watch::settings::recap::Recency;
use crate::icons::Icon;
use crate::theme;
use crate::ui::icon;

fn panel(title: &str) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(u(14.))
        .p(u(22.))
        .rounded(u(18.))
        .bg(theme::black_a(0.3))
        .border_1()
        .border_color(theme::white_a(0.08))
        .child(div().text_size(u(18.)).font_weight(theme::W_BOLD).child(title.to_string()))
}

fn tile(label: &str, value: String, sub: String) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(u(6.))
        .flex_1()
        .min_w_0()
        .p(u(20.))
        .rounded(u(18.))
        .bg(theme::black_a(0.3))
        .border_1()
        .border_color(theme::white_a(0.08))
        .child(div().text_size(u(14.)).text_color(theme::text_muted()).child(label.to_string()))
        .child(kit::title(value, 34.))
        .child(div().text_size(u(14.)).truncate().text_color(theme::text_dim()).child(sub))
}

impl WatchStatsPage {
    fn console_chart(&self, recap: &Recap) -> AnyElement {
        let span = recap.period.span;
        let title = match span {
            Span::Week | Span::Month => tr!("Day by day"),
            Span::Year => tr!("Month by month"),
            Span::All => tr!("Year by year"),
        };
        let max = recap.buckets.iter().map(|bucket| bucket.seconds).fold(0., f64::max);
        let (step, top) = nice_axis(max / 3600.);
        let top_secs = top * 3600.;
        let h = 190.;
        let lines = (top / step).round().max(1.) as usize;
        let n = recap.buckets.len();
        let bars = recap.buckets.iter().map(|bucket| {
            let mut bar = div().w_full().max_w(u(if n <= 12 { 40. } else { 22. })).flex().flex_col().rounded_t(u(5.)).overflow_hidden();
            let top_sum: f64 = bucket.top.iter().map(|share| share.seconds).sum();
            let other = (bucket.seconds - top_sum).max(0.);
            let segments: Vec<(f64, Hsla)> = std::iter::once((other, theme::chart_other()))
                .chain(bucket.top.iter().rev().map(|share| (share.seconds, series_color(recap.slot_of(&share.provider, &share.id)))))
                .collect();
            for (secs, color) in segments.into_iter().rev() {
                let px_h = (secs / top_secs) as f32 * h;
                if px_h >= 0.5 {
                    bar = bar.child(div().w_full().h(u(px_h)).bg(color));
                }
            }
            div().flex_1().min_w_0().h_full().flex().flex_col().justify_end().items_center().px(u(if n > 20 { 2. } else { 6. })).child(bar)
        });
        let labels = recap.buckets.iter().map(|bucket| {
            let text = match span {
                Span::Week => weekday(bucket.start.weekday().num_days_from_monday() as usize).to_string(),
                Span::Month => bucket.start.day().to_string(),
                Span::Year => heronite_data::stats::month_short(bucket.start.month()).to_string(),
                Span::All => bucket.start.year().to_string(),
            };
            div().flex_1().min_w_0().flex().justify_center().text_size(u(12.)).text_color(theme::text_dim()).child(text)
        });
        let grid = (0..=lines).map(|i| {
            div().absolute().left_0().right_0().bottom(u(h * i as f32 / lines as f32)).h(px(1.)).bg(theme::white_a(if i == 0 {
                0.14
            } else {
                0.06
            }))
        });
        let axis = (0..=lines).map(|i| {
            div()
                .absolute()
                .right(u(8.))
                .bottom(u(h * i as f32 / lines as f32 - 8.))
                .text_size(u(12.))
                .text_color(theme::text_dim())
                .child(axis_label(step * i as f64))
        });
        let mut legend = div().flex().flex_wrap().gap(u(18.)).pl(u(44.)).children(
            recap.titles.iter().take(heronite_watch::stats::TOP_TITLES).enumerate().map(|(slot, row)| {
                div()
                    .flex()
                    .items_center()
                    .gap(u(8.))
                    .text_size(u(14.))
                    .text_color(theme::text_muted())
                    .child(div().size(u(10.)).rounded_full().bg(series_color(Some(slot))))
                    .child(row.title.clone())
            }),
        );
        if recap.titles.len() > heronite_watch::stats::TOP_TITLES {
            legend = legend.child(tr!("Other titles"));
        }
        panel(title)
            .child(div().flex().child(div().relative().flex_none().w(u(44.)).h(u(h)).children(axis)).child(
                div().relative().flex_1().h(u(h)).children(grid).child(div().absolute().inset_0().flex().items_end().children(bars)),
            ))
            .child(div().flex().pl(u(44.)).children(labels))
            .child(legend)
            .into_any_element()
    }

    fn console_titles(&mut self, recap: &Recap, window: &Window) -> Div {
        let scale = window.scale_factor();
        let max = recap.titles.first().map_or(1., |title| title.seconds.max(1.));
        let total = recap.totals.seconds.max(1.);
        let mut p = panel(tr!("Most watched"));
        for title in recap.titles.iter().take(6) {
            let art = self.art_of(&title.kind, &title.id).cloned();
            let cover = self.image(art.as_ref(), 40., 54., false, scale);
            p = p.child(
                div()
                    .flex()
                    .items_center()
                    .gap(u(16.))
                    .child(
                        div()
                            .flex_none()
                            .w(u(40.))
                            .h(u(54.))
                            .rounded(u(6.))
                            .overflow_hidden()
                            .bg(theme::white_a(0.06))
                            .children(cover.map(|s| img(s).size_full().object_fit(ObjectFit::Cover))),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .gap(u(6.))
                            .child(div().text_size(u(17.)).truncate().child(title.title.clone()))
                            .child(
                                div().h(u(6.)).w_full().rounded_full().bg(theme::white_a(0.07)).child(
                                    div()
                                        .h_full()
                                        .w(relative((title.seconds / max) as f32))
                                        .rounded_full()
                                        .bg(series_color(recap.slot_of(&title.provider, &title.id))),
                                ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_end()
                            .min_w(u(90.))
                            .child(div().text_size(u(17.)).font_weight(theme::W_BOLD).child(fmt_secs(title.seconds)))
                            .child(
                                div()
                                    .text_size(u(13.))
                                    .text_color(theme::text_dim())
                                    .child(format!("{:.0}%", title.seconds / total * 100.)),
                            ),
                    ),
            );
        }
        p
    }

    fn console_habits(&self, recap: &Recap) -> Div {
        let max_cell = recap.heat.iter().flatten().copied().fold(0., f64::max).max(1.);
        let total: f64 = recap.day_parts.iter().sum::<f64>().max(1.);
        let accent: Hsla = theme::accent().into();
        let mut heat = div().flex().flex_col().gap(u(4.));
        for (day, hours) in recap.heat.iter().enumerate() {
            heat = heat.child(
                div()
                    .flex()
                    .items_center()
                    .gap(u(4.))
                    .child(div().flex_none().w(u(40.)).text_size(u(13.)).text_color(theme::text_dim()).child(weekday(day)))
                    .children(hours.iter().map(|value| {
                        let t = (*value / max_cell) as f32;
                        div().flex_1().h(u(20.)).rounded(u(4.)).bg(if *value <= 0. {
                            theme::white_a(0.05)
                        } else {
                            Hsla { a: 0.12 + 0.88 * t.powf(0.7), ..accent }
                        })
                    })),
            );
        }
        let parts = div().flex().gap(u(16.)).children((0..4).map(|i| {
            let share = recap.day_parts[i] / total;
            div()
                .flex()
                .flex_col()
                .flex_1()
                .gap(u(4.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(u(6.))
                        .text_size(u(14.))
                        .text_color(theme::text_muted())
                        .child(icon(day_part_icon(i), px(16.), theme::text_muted()))
                        .child(format!("{} {}", day_part_name(i), day_part_range(i))),
                )
                .child(kit::title(format!("{:.0}%", share * 100.), 24.))
        }));
        panel(tr!("When you watch")).child(heat).child(parts)
    }

    pub(super) fn render_console(&mut self, window: &mut Window, _cx: &mut Context<Self>) -> AnyElement {
        let tabs: Vec<SharedString> = Recency::ALL.iter().map(|recency| recency.name().into()).collect();
        let top = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(u(36.))
            .h(u(76.))
            .px(u(46.))
            .child(kit::wordmark(tr!("STATISTICS")))
            .child(kit::tabs(&tabs, self.recency.index()))
            .child(div().flex_1())
            .child(kit::clock());
        let recap = self.recap.clone();
        let body: AnyElement = match recap.as_deref() {
            None => kit::empty(Icon::BarChart, tr!("Reading your viewing history…"), "").into_any_element(),
            Some(recap) if recap.totals.sessions == 0 => kit::empty(
                Icon::BarChart,
                tr!("Nothing watched in this window yet."),
                tr!("Sessions are recorded from now on, so a new log starts empty."),
            )
            .into_any_element(),
            Some(recap) => {
                let all = recap.period.span == Span::All;
                let sessions = trn!(recap.totals.sessions, "{n} session", "{n} sessions");
                let average = recap.totals.seconds / recap.totals.sessions.max(1) as f64;
                let kpis = div()
                    .flex()
                    .gap(u(16.))
                    .child(tile(
                        tr!("Time watched"),
                        if all { fmt_hours_short(recap.totals.seconds) } else { fmt_secs(recap.totals.seconds) },
                        sessions.clone(),
                    ))
                    .child(tile(
                        tr!("Days watched"),
                        if all { recap.days_played.to_string() } else { format!("{} / {}", recap.days_played, recap.days_elapsed) },
                        if recap.undated > 0 {
                            format!("{} {}", recap.undated, tr!("without a date"))
                        } else if recap.current_streak > 1 {
                            format!("{} {}", tr!("{n}-day", n = recap.current_streak), tr!("streak"))
                        } else {
                            tr!("No streak yet").to_string()
                        },
                    ))
                    .child(tile(tr!("Titles"), recap.totals.titles.to_string(), tr!("Films and series").to_string()))
                    .child(tile(
                        tr!("Typical session"),
                        if recap.totals.sessions > 0 { fmt_secs(average) } else { "\u{2014}".into() },
                        sessions.clone(),
                    ));
                let chart = self.console_chart(recap);
                let titles = self.console_titles(recap, window);
                let habits = self.console_habits(recap);
                div()
                    .id("console-watch-stats")
                    .flex()
                    .flex_col()
                    .gap(u(16.))
                    .px(u(46.))
                    .pb(u(24.))
                    .overflow_y_scroll()
                    .track_scroll(&self.console_scroll)
                    .child(kpis)
                    .child(chart)
                    .child(div().flex().items_start().gap(u(16.)).child(titles.flex_1().min_w_0()).child(habits.flex_1().min_w_0()))
                    .into_any_element()
            }
        };
        div().flex().flex_col().size_full().child(top).child(div().flex_1().min_h_0().flex().flex_col().child(body)).into_any_element()
    }
}
