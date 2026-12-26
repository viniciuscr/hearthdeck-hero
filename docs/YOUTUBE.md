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
   that is an hour old, or with Y. A channel that does not answer keeps its videos.
6. **No Shorts**, nothing older than sixty days, ten videos of a channel at the most.

## Cost

A client has 10,000 units a day. Asking costs about one unit for each channel, and a few
more, so 200 channels asked every hour are about half of it.

## Where it is

| | |
|---|---|
| `crates/watch-youtube` | the sign-in and the lists, over the Data API |
| `crates/watch/src/youtube.rs`, `youtube/seen.rs` | what is kept, what was watched, playing |
| `app/src/collection/console/youtube/` | the page, and what plays a video |
| `app/src/fork/watch/settings/youtube.rs` | the account's card |
