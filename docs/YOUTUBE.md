# YouTube

The videos of the channels an account follows, in a space of their own beside Games and
Watch, and on [Home](HOME.md). A video is no film: it is in no Watch list, and no
tracker hears of it. Its time counts in Statistics and in Home's week.

## Rules

1. **Everyone's own Google client.** Google ties the access, and its daily limit, to
   whoever registered the client, so no build carries one. `bootstrap.sh --only youtube`
   explains how to make it; see [BOOTSTRAP.md](BOOTSTRAP.md). Without the file (and
   without a sign-in) the menu has no YouTube.
2. **Read only.** The one scope asked for cannot change the account.
3. **The account is for the lists, never for playing.** mpv opens a video's public page
   through yt-dlp, as it does for a trailer, and gets no sign-in and no cookies. Private,
   members-only and some age-restricted videos therefore do not play.
4. **What was watched is kept here** (`watch-youtube.json`). Google lets no app read or
   write the account's history, so nothing is told to YouTube, and a video watched
   elsewhere is new until it is marked (X on it, R3 on Home). Playing videos
   unseen to fill the history in is not done: it is what false views look like.
5. **Local first.** The space shows the last list at once. The channels are asked again
   when that is an hour old, or with L3. A channel that does not answer keeps its videos, and
   when Google refuses the account, the channels already known are still read.
6. **No Shorts**, nothing older than sixty days, ten videos of a channel at the most.
7. **No screen of its own.** The space is drawn by the screens Games and Watch have: tabs
   and shelves from its own theme (`console-youtube.json`, Customize), the grid with its
   filters, every layout. A video is a title whose genre is its channel. What is new here
   is what a shelf or a filter holds, never how it looks.
8. **A picture has more than one address.** The one the account names can stop working, so
   the sizes YouTube makes of every video are tried after it.

## The space

- **Home** — Continue watching, New videos, and a row for each channel, the one with the
  newest video first. Customize moves them, turns them off, or adds one channel's row.
- **Videos** — the grid: all, new or watched; by channel; the newest, A–Z, the oldest or
  the last seen first; and by words.
- **Search** — all of YouTube, by relevance or the most viewed, by length and by how
  long ago it came out, with the last ten searches a press away (X on them forgets them).
  yt-dlp asks, without the account or the Google client. What is found is on this page
  alone, and stays until the next search; a video played or marked joins the others.
- A tab can show everything, what is new, started or watched, or one channel.
- A plays from where it was left, X marks it as watched or not, L3 asks the channels now.

## Cost

A client has 10,000 units a day. The newest videos come from each channel's public feed
(`feeds/videos.xml`), which costs none and needs no sign-in. The account is asked which
channels it follows once a day, or with L3 (one unit for fifty), and for the lengths of
new videos (one for fifty): a few dozen units a day. When Google refuses, the log has its
words; the limit itself is in its console, under the YouTube Data API's **Quotas**.

## Where it is

| | |
|---|---|
| `crates/watch-youtube` | the sign-in and the lists, over the Data API and the public feeds |
| `crates/watch/src/youtube.rs`, `youtube/seen.rs` | what is kept, what was watched, playing |
| `crates/watch/src/youtube/search.rs` | the search, through yt-dlp, and what it found last |
| `crates/watch/src/youtube/library.rs`, `youtube/picture.rs` | the videos as a library, and where their pictures are |
| `app/src/collection/console/youtube/` | the Search tab's rows, what a press does, when the channels are asked, and what plays a video |
| `app/src/fork/watch/videos.rs`, `youtube_prefs.rs` | what tabs, shelves and filters hold; the space's theme |
| `app/src/fork/watch/settings/youtube.rs` | the account's card |
