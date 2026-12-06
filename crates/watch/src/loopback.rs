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

use std::io::{BufRead, BufReader, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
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

/// Waits up to `timeout` for the browser to come back to `/<path>` and returns
/// the query it carried (`code=…&state=…`, `access_token=…&…`). Any other path
/// is answered 404 and the wait goes on. An error when the port is taken or the
/// time runs out.
pub fn catch(path: &str, timeout: Duration) -> Result<String> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, PORT))
        .with_context(|| format!("port {PORT} is in use: close what holds it, or paste what the browser shows instead"))?;
    catch_on(&listener, path, timeout)
}

/// [`catch`] on a listener the caller bound (a test binds port 0).
pub fn catch_on(listener: &TcpListener, path: &str, timeout: Duration) -> Result<String> {
    listener.set_nonblocking(true).context("the sign-in listener")?;
    let deadline = Instant::now() + timeout;
    let wanted = format!("/{path}");
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                if let Some(query) = answer(stream, &wanted)? {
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

/// Answers one request; the query when it is the redirect with one.
fn answer(mut stream: TcpStream, wanted: &str) -> Result<Option<String>> {
    stream.set_nonblocking(false).ok();
    stream.set_read_timeout(Some(Duration::from_secs(5))).ok();
    let mut line = String::new();
    BufReader::new(&stream).read_line(&mut line).ok();
    // `GET /anilist?access_token=… HTTP/1.1`
    let target = line.split_whitespace().nth(1).unwrap_or_default();
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let (status, body, caught) = if path != wanted {
        ("404 Not Found", "Not here.", None)
    } else if query.is_empty() {
        ("200 OK", FRAGMENT_PAGE, None)
    } else {
        ("200 OK", DONE_PAGE, Some(query.to_owned()))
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
    use std::io::Read;

    fn get(port: u16, target: &str) -> String {
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        write!(stream, "GET {target} HTTP/1.1\r\nHost: localhost\r\n\r\n").unwrap();
        let mut reply = String::new();
        stream.read_to_string(&mut reply).unwrap();
        reply
    }

    #[test]
    fn the_fragment_page_comes_first_and_the_query_is_caught() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let browser = std::thread::spawn(move || {
            let stray = get(port, "/favicon.ico");
            let first = get(port, "/anilist");
            let second = get(port, "/anilist?access_token=abc&token_type=Bearer");
            (stray, first, second)
        });
        let query = catch_on(&listener, "anilist", Duration::from_secs(5)).unwrap();
        let (stray, first, second) = browser.join().unwrap();
        assert_eq!(query, "access_token=abc&token_type=Bearer");
        assert!(stray.starts_with("HTTP/1.1 404"), "{stray}");
        assert!(first.contains("location.hash"), "the page that moves the fragment: {first}");
        assert!(second.contains("Done."), "{second}");
    }

    #[test]
    fn nobody_coming_back_is_a_timeout() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        assert!(catch_on(&listener, "mal", Duration::from_millis(200)).is_err());
    }

    #[test]
    fn the_redirect_urls_are_the_registered_ones() {
        assert_eq!(redirect_url("anilist"), "http://localhost:47615/anilist");
        assert_eq!(redirect_url("mal"), "http://localhost:47615/mal");
    }
}
