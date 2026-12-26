//! Settings → Watch → Accounts: the YouTube account. A code on screen, approved on
//! a phone; then the account's subscriptions are read once, so that what is wrong
//! with the Google client is said here and not on an empty page.

use std::time::{Duration, Instant};

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::{tr, trn};
use heronite_watch::youtube::{self, DeviceCode, Step};

use super::{close_pairing, open_pairing, qr, qr_overlay};
use crate::console::list::Row;
use crate::pages::settings::SettingsPage;
use crate::ui::controls::{action_button, ButtonKind};
use crate::ui::fields::meta_text;

pub(super) const ID: &str = "youtube";
const CONNECT: &str = "watch-youtube-connect";
const SIGN_OUT: &str = "watch-youtube-sign-out";

pub struct Account {
    /// Why this machine cannot sign in: no Google client, or one it cannot use.
    problem: Option<String>,
    signed_in: bool,
    /// How many channels the account follows, once they were read.
    channels: Option<usize>,
    pending: Option<DeviceCode>,
}

impl Account {
    pub fn new(app: &heronite_data::paths::AppPaths) -> Self {
        let signed_in = youtube::signed_in(app);
        let channels = signed_in.then(|| youtube::kept(app)).filter(|feed| feed.asked.is_some()).map(|feed| feed.channels.len());
        Self { problem: youtube::problem(app), signed_in, channels, pending: None }
    }

    fn is_waiting_for(&self, code: &DeviceCode) -> bool {
        self.pending.as_ref().is_some_and(|pending| pending.device_code == code.device_code)
    }

    /// What the account is, in a sentence.
    fn about(&self) -> String {
        if self.pending.is_some() {
            return tr!("Waiting for the approval: the code is on screen.").into();
        }
        match (self.signed_in, self.channels, &self.problem) {
            (true, Some(count), _) => trn!(count, "Follows {n} channel.", "Follows {n} channels."),
            (true, None, _) => tr!("The channels were not read yet.").into(),
            (false, _, None) => tr!("The new videos of the channels you follow. The app can read your lists and change nothing.").into(),
            (false, _, Some(problem)) => problem.clone(),
        }
    }
}

pub(super) fn card(d: &SettingsPage, cx: &mut Context<SettingsPage>) -> AnyElement {
    let account = &d.watch.youtube;
    let title = if account.signed_in { tr!("Signed in to YouTube") } else { "YouTube" };
    let button = if account.signed_in {
        action_button(SIGN_OUT, ButtonKind::Ghost, tr!("Sign out"), true, cx.listener(|d, _, _, cx| sign_out(d, cx)))
    } else {
        action_button(
            CONNECT,
            ButtonKind::Primary,
            tr!("Connect YouTube"),
            account.problem.is_none(),
            cx.listener(|d, _, _, cx| connect(d, cx)),
        )
    };
    let code = account.pending.as_ref().map(|code| {
        div().flex().items_center().gap(px(16.)).children(qr::qr_code(&code.verification_url, 3.0)).child(
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(div().text_size(px(13.)).child(tr!("Code {code}", code = code.user_code.clone())))
                .child(meta_text(tr!("Open {link} on a phone and type the code.", link = code.verification_url.clone()))),
        )
    });
    div()
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .child(div().flex().flex_col().gap(px(3.)).child(div().text_size(px(13.5)).child(title)).child(meta_text(account.about())))
                .child(button),
        )
        .children(code)
        .into_any_element()
}

pub(super) fn rows(d: &SettingsPage) -> Vec<Row> {
    let account = &d.watch.youtube;
    // A console row is the one place a failure can show.
    let about = d.watch.notice.as_ref().map_or_else(|| account.about(), |notice| notice.to_string());
    if account.signed_in {
        return vec![
            Row::info("watch-youtube-account", tr!("Account"), tr!("Signed in")).desc(about),
            Row::action(SIGN_OUT, tr!("Sign out")),
        ];
    }
    vec![Row::action(CONNECT, tr!("Connect YouTube")).desc(about)]
}

/// Whether the row was one of these.
pub(super) fn apply(d: &mut SettingsPage, id: &str, cx: &mut Context<SettingsPage>) -> bool {
    match id {
        CONNECT => connect(d, cx),
        SIGN_OUT => sign_out(d, cx),
        _ => return false,
    }
    true
}

fn connect(d: &mut SettingsPage, cx: &mut Context<SettingsPage>) {
    d.watch.notice = None;
    // The file may have been put there since the page was opened.
    d.watch.youtube.problem = youtube::problem(&d.ctx.app);
    cx.notify();
    if d.watch.youtube.problem.is_some() {
        return;
    }
    let app = d.ctx.app.clone();
    cx.spawn(async move |this, cx| {
        let started = cx.background_spawn(async move { youtube::start(&app) }).await;
        this.update(cx, |d, cx| {
            match started {
                Ok(code) => {
                    d.watch.youtube.pending = Some(code.clone());
                    let overlay = open_pairing(d, tr!("Connect YouTube"), Some(&code.user_code), &code.verification_url, cx);
                    wait(d, code, overlay, cx);
                }
                Err(error) => fail(d, &error, cx),
            }
            cx.notify();
        })
        .ok();
    })
    .detach();
}

fn fail(d: &mut SettingsPage, error: &anyhow::Error, cx: &mut Context<SettingsPage>) {
    log::warn!("youtube: {error:#}");
    d.watch.notice = Some(format!("{error:#}").into());
    cx.notify();
}

/// Asks until the code is approved, refused or out of time, or another attempt
/// took its place.
fn wait(d: &SettingsPage, code: DeviceCode, overlay: Option<Entity<qr_overlay::QrOverlay>>, cx: &mut Context<SettingsPage>) {
    let app = d.ctx.app.clone();
    cx.spawn(async move |this, cx| {
        let mut interval = code.interval_secs.max(1);
        let deadline = Instant::now() + Duration::from_secs(code.expires_in);
        let ended = loop {
            cx.background_executor().timer(Duration::from_secs(interval)).await;
            if !this.update(cx, |d, _| d.watch.youtube.is_waiting_for(&code)).unwrap_or(false) {
                break None;
            }
            if Instant::now() >= deadline {
                break Some(Err(anyhow::anyhow!("{}", tr!("The code ran out: connect again."))));
            }
            let (app, asked) = (app.clone(), code.clone());
            match cx.background_spawn(async move { youtube::poll(&app, &asked) }).await {
                Ok(Step::Approved(_)) => break Some(Ok(())),
                Ok(Step::Ended(why)) => break Some(Err(anyhow::anyhow!(why))),
                Ok(Step::SlowDown) => interval += youtube::SLOW_DOWN,
                Ok(Step::Pending) => {}
                // The network may come back while the person is still typing.
                Err(error) => log::debug!("youtube sign-in: {error:#}"),
            }
        };
        this.update(cx, |d, cx| {
            close_pairing(d, overlay.as_ref(), cx);
            // Another attempt's code stays.
            if d.watch.youtube.is_waiting_for(&code) {
                d.watch.youtube.pending = None;
            }
            match ended {
                Some(Ok(())) => {
                    (d.watch.youtube.signed_in, d.watch.youtube.channels) = (true, None);
                    d.watch.notice = None;
                    read_channels(d, cx);
                }
                Some(Err(error)) => fail(d, &error, cx),
                None => {}
            }
            cx.notify();
        })
        .ok();
    })
    .detach();
}

fn read_channels(d: &SettingsPage, cx: &mut Context<SettingsPage>) {
    let app = d.ctx.app.clone();
    cx.spawn(async move |this, cx| {
        let read = cx.background_spawn(async move { youtube::refresh(&app, true) }).await;
        this.update(cx, |d, cx| {
            match read {
                Ok(Some(feed)) => d.watch.youtube.channels = Some(feed.channels.len()),
                Ok(None) => {}
                Err(error) => fail(d, &error, cx),
            }
            cx.notify();
        })
        .ok();
    })
    .detach();
}

/// Google is told too, so the network is waited for off this thread.
fn sign_out(d: &mut SettingsPage, cx: &mut Context<SettingsPage>) {
    d.watch.notice = None;
    (d.watch.youtube.signed_in, d.watch.youtube.channels) = (false, None);
    let app = d.ctx.app.clone();
    cx.spawn(async move |this, cx| {
        let Err(error) = cx.background_spawn(async move { youtube::sign_out(&app) }).await else { return };
        this.update(cx, |d, cx| {
            d.watch.youtube.signed_in = youtube::signed_in(&d.ctx.app);
            fail(d, &error, cx);
        })
        .ok();
    })
    .detach();
    cx.notify();
}
