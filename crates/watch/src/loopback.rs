//! The address a sign-in comes back to on this machine: a one-shot HTTP
//! listener on `127.0.0.1` that waits for the browser's redirect and hands the
//! caller what it carried.
//!
//! AniList's implicit grant and MyAnimeList's authorization code both end with
//! the person's browser sent to a redirect URL the app registered. When that URL
//! is `http://localhost:<PORT>/<path>` and the browser runs on this machine (the
//! TV box's own browser, a desktop's), the listener catches it and nobody types
//! anything. MyAnimeList puts the code in the query; AniList puts the token in
//! the **fragment**, which a browser never sends to a server, so the first
//! answer is a tiny page whose script moves the fragment into the query and
//! loads the address again.
//!
//! Only loopback is bound: nothing on the network can reach it, and it answers
//! one sign-in and closes. A browser elsewhere (a phone) cannot reach it; that
//! person pastes what they got instead (`anilist_sign_in::finish_with_text`,
//! `mal_sign_in::finish_with_text`).

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};

/// The port the redirect URLs are registered with
/// (`http://localhost:47615/anilist`, `http://localhost:47615/mal`).
pub const PORT: u16 = 47615;

/// The redirect URL for `path` (`anilist`, `mal`), as it is registered with the
/// service.
pub fn redirect_url(path: &str) -> String {
    format!("http://localhost:{PORT}/{path}")
}

/// Moves a fragment into the query and loads the address again; says what to
/// do when there is neither.
const FRAGMENT_PAGE: &str = "<!doctype html><meta charset=utf-8><title>Signing in</title>\
<p id=m>Finishing the sign-in…</p><script>\
if(location.hash.length>1){location.replace(location.pathname+'?'+location.hash.slice(1));}\
else{document.getElementById('m').textContent='Nothing to sign in with came back. Try again from the app.';}\
</script>";

const DONE_PAGE: &str = "<!doctype html><meta charset=utf-8><title>Signed in</title>\
<p>Done. You can close this page and go back to the app.</p>";

/// One sign-in attempt's hold on the listener. Starting another attempt, or
/// [`cancel`], makes every earlier one stale: its wait ends within a poll and
/// whatever it was waiting to keep must not be kept.
#[derive(Clone, Debug)]
pub struct Attempt(Arc<AtomicBool>);

static CURRENT: Mutex<Option<Attempt>> = Mutex::new(None);

/// Starts an attempt, cancelling the one in flight (they share the port).
pub fn begin() -> Attempt {
    let attempt = Attempt(Arc::new(AtomicBool::new(false)));
    let previous = CURRENT.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).replace(attempt.clone());
    if let Some(previous) = previous {
        previous.cancel();
    }
    attempt
}

/// Cancels the attempt in flight, if any: its listener closes at its next poll.
pub fn cancel() {
    if let Some(current) = CURRENT.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).take() {
        current.cancel();
    }
}

impl Attempt {
    /// An attempt that is no one's current one, for a test that must not be
    /// cancelled by another test's.
    #[cfg(test)]
    pub(crate) fn detached() -> Self {
        Attempt(Arc::new(AtomicBool::new(false)))
    }

    #[cfg(test)]
    pub(crate) fn cancel_for_test(&self) {
        self.cancel();
    }

    fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    /// Whether nothing has cancelled or replaced this attempt.
    pub fn is_current(&self) -> bool {
        !self.0.load(Ordering::SeqCst)
    }
}

/// The longest request line read: anything longer is not a redirect.
const MAX_LINE: u64 = 8 * 1024;

/// How long a taken port is waited for (a cancelled attempt's listener lets go
/// within one poll).
const BIND_PATIENCE: Duration = Duration::from_secs(3);

/// Waits up to `timeout` for the browser to come back to `/<path>` with a query
/// that `accept` approves and returns that query (`code=…&state=…`,
/// `access_token=…&…`). Any other path is answered 404, a query `accept`
/// refuses is answered 400, and the wait goes on in both cases. An error when
/// the port is taken, the attempt is cancelled or the time runs out.
pub fn catch(path: &str, timeout: Duration, attempt: &Attempt, accept: &dyn Fn(&str) -> bool) -> Result<String> {
    let started = Instant::now();
    let listener = loop {
        match TcpListener::bind((Ipv4Addr::LOCALHOST, PORT)) {
            Ok(listener) => break listener,
            Err(error) if error.kind() == std::io::ErrorKind::AddrInUse && started.elapsed() < BIND_PATIENCE && attempt.is_current() => {
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(error) => {
                return Err(error)
                    .with_context(|| format!("port {PORT} is in use: close what holds it, or paste what the browser shows instead"));
            }
        }
    };
    catch_on(&listener, path, timeout, attempt, accept)
}

/// [`catch`] on a listener the caller bound (a test binds port 0).
pub fn catch_on(listener: &TcpListener, path: &str, timeout: Duration, attempt: &Attempt, accept: &dyn Fn(&str) -> bool) -> Result<String> {
    listener.set_nonblocking(true).context("the sign-in listener")?;
    let deadline = Instant::now() + timeout;
    let wanted = format!("/{path}");
    loop {
        if !attempt.is_current() {
            bail!("the sign-in was cancelled");
        }
        match listener.accept() {
            Ok((stream, _)) => {
                if let Some(query) = answer(stream, &wanted, accept)? {
                    return Ok(query);
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                if Instant::now() >= deadline {
                    bail!("the sign-in was not finished in time");
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(error) => return Err(error).context("the sign-in listener"),
        }
    }
}

/// Answers one request; the query when it is the redirect with one `accept`
/// approves.
fn answer(mut stream: TcpStream, wanted: &str, accept: &dyn Fn(&str) -> bool) -> Result<Option<String>> {
    stream.set_nonblocking(false).ok();
    stream.set_read_timeout(Some(Duration::from_secs(2))).ok();
    let mut line = String::new();
    BufReader::new((&stream).take(MAX_LINE)).read_line(&mut line).ok();
    // `GET /anilist?access_token=… HTTP/1.1`
    let target = line.split_whitespace().nth(1).unwrap_or_default();
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let (status, body, caught) = if !line.ends_with('\n') {
        // Cut at the limit, or never finished: not a request line.
        ("414 URI Too Long", "Too long.", None)
    } else if path != wanted {
        ("404 Not Found", "Not here.", None)
    } else if query.is_empty() {
        ("200 OK", FRAGMENT_PAGE, None)
    } else if accept(query) {
        ("200 OK", DONE_PAGE, Some(query.to_owned()))
    } else {
        ("400 Bad Request", "That is not this app's sign-in.", None)
    };
    let reply = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(reply.as_bytes()).ok();
    Ok(caught)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn get(port: u16, target: &str) -> String {
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        write!(stream, "GET {target} HTTP/1.1\r\nHost: localhost\r\n\r\n").unwrap();
        let mut reply = String::new();
        stream.read_to_string(&mut reply).unwrap();
        reply
    }

    fn own_attempt() -> Attempt {
        Attempt::detached()
    }

    #[test]
    fn the_fragment_page_comes_first_and_the_query_is_caught() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let browser = std::thread::spawn(move || {
            let stray = get(port, "/favicon.ico");
            let first = get(port, "/anilist");
            let junk = get(port, "/anilist?x=1");
            let second = get(port, "/anilist?access_token=abc&token_type=Bearer");
            (stray, first, junk, second)
        });
        let accept = |query: &str| query.contains("access_token=");
        let query = catch_on(&listener, "anilist", Duration::from_secs(5), &own_attempt(), &accept).unwrap();
        let (stray, first, junk, second) = browser.join().unwrap();
        assert_eq!(query, "access_token=abc&token_type=Bearer");
        assert!(stray.starts_with("HTTP/1.1 404"), "{stray}");
        assert!(first.contains("location.hash"), "the page that moves the fragment: {first}");
        assert!(junk.starts_with("HTTP/1.1 400"), "a query that fails validation is refused: {junk}");
        assert!(second.contains("Done."), "{second}");
    }

    #[test]
    fn a_junk_request_does_not_end_the_wait() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let browser = std::thread::spawn(move || get(port, "/mal?error=nope"));
        let accept = |query: &str| query.contains("state=mine");
        let waited = catch_on(&listener, "mal", Duration::from_millis(600), &own_attempt(), &accept);
        assert!(browser.join().unwrap().starts_with("HTTP/1.1 400"));
        assert!(format!("{:#}", waited.unwrap_err()).contains("not finished in time"), "it kept waiting until the time ran out");
    }

    #[test]
    fn an_overlong_request_line_is_no_redirect() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let browser = std::thread::spawn(move || {
            let long = format!("/mal?code={}", "a".repeat(20_000));
            let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
            write!(stream, "GET {long} HTTP/1.1\r\n\r\n").ok();
            let mut reply = String::new();
            stream.read_to_string(&mut reply).ok();
        });
        let waited = catch_on(&listener, "mal", Duration::from_millis(600), &own_attempt(), &|_| true);
        browser.join().unwrap();
        assert!(waited.is_err(), "a truncated line is not accepted as a valid redirect");
    }

    #[test]
    fn cancelling_frees_the_port_quickly() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let attempt = own_attempt();
        let waiting = attempt.clone();
        let started = Instant::now();
        let handle = std::thread::spawn(move || {
            let result = catch_on(&listener, "mal", Duration::from_secs(60), &waiting, &|_| true);
            drop(listener);
            result
        });
        std::thread::sleep(Duration::from_millis(250));
        attempt.cancel();
        let result = handle.join().unwrap();
        assert!(format!("{:#}", result.unwrap_err()).contains("cancelled"));
        assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
        assert!(TcpListener::bind((Ipv4Addr::LOCALHOST, port)).is_ok(), "the port is free again");
    }

    #[test]
    fn a_new_attempt_makes_the_old_one_stale() {
        let first = begin();
        assert!(first.is_current());
        let second = begin();
        assert!(!first.is_current());
        assert!(second.is_current());
        cancel();
        assert!(!second.is_current());
    }

    #[test]
    fn nobody_coming_back_is_a_timeout() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        assert!(catch_on(&listener, "mal", Duration::from_millis(200), &own_attempt(), &|_| true).is_err());
    }

    #[test]
    fn the_redirect_urls_are_the_registered_ones() {
        assert_eq!(redirect_url("anilist"), "http://localhost:47615/anilist");
        assert_eq!(redirect_url("mal"), "http://localhost:47615/mal");
    }
}
