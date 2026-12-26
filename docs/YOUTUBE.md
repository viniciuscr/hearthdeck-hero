# YouTube

The new videos of the channels an account follows, on a page of their own beside Games
and Watch, and on [Home](HOME.md). A video is no film: it is in no Watch list, and no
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
   elsewhere is new until it is marked (X on the page, R3 on Home). Playing videos
   unseen to fill the history in is not done: it is what false views look like.
5. **Local first.** The page shows the last list at once. The account is asked again when
   that is an hour old, or with Y. A channel that does not answer keeps its videos, and
   when Google refuses the account, the channels already known are still read.
6. **No Shorts**, nothing older than sixty days, ten videos of a channel at the most.

## Cost

A client has 10,000 units a day. The newest videos come from each channel's public feed
(`feeds/videos.xml`), which costs none and needs no sign-in. The account is asked which
channels it follows once a day, or with Y (one unit for fifty), and for the lengths of
new videos (one for fifty): a few dozen units a day. When Google refuses, the log has its
words; the limit itself is in its console, under the YouTube Data API's **Quotas**.

## Where it is

| | |
|---|---|
| `crates/watch-youtube` | the sign-in and the lists, over the Data API and the public feeds |
| `crates/watch/src/youtube.rs`, `youtube/seen.rs` | what is kept, what was watched, playing |
| `app/src/collection/console/youtube/` | the page, and what plays a video |
| `app/src/fork/watch/settings/youtube.rs` | the account's card |
