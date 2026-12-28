# rdtnative

> [!IMPORTANT]
> **Bring your own authorized API credentials.**
>
> rdtnative is an independent, open-source Reddit client for LG webOS TVs. It does not include,
> distribute or provide Reddit API credentials.
>
> Users must supply their own Reddit OAuth client ID authorized for their intended use and comply
> with Reddit's applicable terms and policies.
>
> This project does not authorize, endorse or support the unauthorized use of credentials assigned
> to other applications.
>
> rdtnative is not affiliated with, endorsed by or sponsored by Reddit or LG. API availability is
> subject to Reddit's policies and may change or be discontinued at any time.

A native Reddit client for LG webOS TVs, built for the remote: arrows, OK, BACK, the colour
buttons and the Magic Remote pointer. It is a Rust app with no browser or Android runtime, built
the same way as [ytnative](https://github.com/danzig666/ytnative): the UI core is vendored from
[plx-native](https://github.com/GLinnik21/plx-native) and draws with OpenGL ES.

Runs on webOS 4 and newer; videos need webOS 5 or newer. Install it from the webOS Homebrew
Channel (see [Install](#install)).

| | |
|---|---|
| ![Two panes: the list and a live preview](docs/screenshots/feed-two-panes.jpg) | ![A post and its comments](docs/screenshots/post-comments.jpg) |
| ![Slideshow of a subreddit](docs/screenshots/slideshow.jpg) | ![A subreddit's info page: rules and sidebar](docs/screenshots/subreddit-info.jpg) |
| ![A user profile with their comments](docs/screenshots/profile.jpg) | ![A subreddit's menu](docs/screenshots/subreddit-menu.jpg) |
| ![The keyboard, with typing on a phone](docs/screenshots/keyboard.jpg) | ![A subreddit feed](docs/screenshots/feed-subreddit.jpg) |

Screenshots from the Windows simulator, which runs the same UI code as the TV.

## Features

- **Feeds:** Home, Popular, All, any subreddit, favourites (one or all together), custom feeds
  (multireddits), users, saved posts and search; "Recent subreddits" in the side menu lists the
  ones opened lately, and "Recently opened" the posts you opened on this TV (the last 300).
  Sorts (Best, Hot, New, Top, Rising, Controversial) with time ranges,
  remembered per feed. Endless paging; each feed keeps its place, and the start page can be the
  last feed shown.
- **Six layouts:** Two panes (the default: the list beside the selected post and its whole
  thread; Right goes over to read the comments, Left back to the list), Cards (2-6 per row),
  List, Large, Compact and Dense (one line per post).
- **Posts:** pictures, galleries with captions, comics and long screenshots at reading size (Up and
  Down or CH▲▼ scroll, OK makes them wider, then shows them whole), v.redd.it videos, GIFs, Imgur, RedGIFs, YouTube
  (opens in ytnative or LG's YouTube app), crossposts, and Reddit markdown (headings, quotes,
  lists, code, tables, spoilers, links).
- **Web pages** (test): a link to a website opens in the app as the site made it, with its pictures and
  scripts, drawn through [Lightwebview](https://github.com/sostk/Lightwebview). Up, Down and the
  wheel scroll, CH▲▼ by the page, the Magic Remote's pointer opens links, Yellow and Blue change the size, Green shows
  the text only, Red loads it again, Right goes to the comments, and Left opens a menu (ad blocker, pictures and scripts on or
  off, QR code, the TV's browser). BACK goes back through the pages, then to where you were on Reddit.
  Ads, trackers and cookie notices are left out by the [EasyList](https://easylist.to/) lists, without agreeing to any cookies (Settings › Web pages › "Block ads in web pages").
  No typing, video or sound in pages, and some sites refuse it. Settings › Web pages › "Web links open as: Text only" turns it off.
- **Reader mode:** Green on a web page, or every link with that setting: an article opens as plain text, without the site's pictures, ads or
  scripts: Up and Down scroll, CH▲▼ by the page, Yellow and Blue make the text smaller or larger,
  Green picks one of ten reading fonts (each tried on the page as you go), Left lists the links in
  it to read next, Right goes to the post's comments, Red loads the page again, and it reopens
  where you left it. OK shows a QR code for a phone, and again opens the page in the TV's
  browser. Other links open in the TV's browser or as a QR code.
- **Comments:** threaded with coloured depth rails; "load more" and "continue this thread" in
  place; pictures, moving GIFs and emotes right in the comments; Left goes to the parent, Right
  to the next thread, CH▲ / CH▼ between top-level comments. OK on a comment shows its pictures full screen or follows its link (Reddit
  posts, comments, subreddits and users in the app, web pages in the app or the TV's
  browser), lists them when there are several, and collapses a comment without any. Links to a comment open on that comment. Comments new since your last visit are
  marked (hold OK on a comment for the next one), and **Live mode** keeps match and game threads updating.
- **Lean back:** a **slideshow** or a **video channel** of any feed (the Play button): pictures
  change every few seconds, videos play to the end. An optional **idle screen** shows pictures
  from a subreddit you choose. The TV's screensaver stays away while they play.
- **Player:** speed (0.5×–2×), quality (Auto to 360p), loop and replay, and the remote's
  Play, Pause, Stop, fast-forward and rewind keys.
- **Sync with other devices** (test): shares the favourites, filters, searches, settings, read
  posts, API settings and Reddit logins between the TVs that have rdtnative, through a
  [Kybisis](https://github.com/danzig666/kybisis) server of your own, end-to-end encrypted (Settings ›
  Sync with other devices). Enter the server's address on each device. On the first one, choose
  "This is the first device". On the others, choose "Connect to another device", type the number
  that one device shows on the other, and compare the second number on both. Off until you do this.
  Signing out of an account does so on all of them. An access code adds a device without another one
  nearby. "Devices" shows and renames them, and removes one that is lost. It keeps the logins it had until
  you end them in your Reddit account. The optional Kybisis app for Android can manage the TVs too: add
  the app there, and scan the code that the TV shows.
  "Earlier versions" on the same page brings back chosen favourites, filters, searches and
  settings of an earlier time, on all devices. Logins and the API key are not part of that.
- **Places:** a subreddit's info page (members, rules, sidebar, join) and user profiles (karma,
  cake day, posts and comments).
- **Signed in:** vote, save posts and comments, hide (with undo), join and leave subreddits,
  reply (drafts are kept), your saved and submitted posts, and the inbox, checked every 2 minutes
  with an alert for new messages. Several accounts with a switcher.
- **Typing:** the on-screen keyboard, a phone (scan a QR code, then type or dictate there), a USB
  keyboard, or LG voice search where the TV lets the app use it. Any post or comment can be sent
  to a phone as a QR code.
- **Display:** text size (70-175 %, for any TV size and distance) with a separate size for post and
  comment text, five fonts, ten reading fonts for posts and comments, text in white or softer
  greys everywhere (grey by default, easier on OLED), five themes (including OLED black), eight
  accent colours, picture quality, title lines, clock.
- **Content:** NSFW and spoilers blurred, hidden or shown; read posts dimmed or hidden; hidden
  subreddits and words; pinned posts hidden; scores, flairs and sites on or off.
- **Languages:** English, Hungarian, German, Spanish, French and Russian: the TV's own, or the
  one chosen in Settings › Display › Language.

### Remote

| Button | What it does |
|---|---|
| OK | Open; on a comment, its picture or link, else collapse or expand it |
| Hold OK | The menu of a post, comment or subreddit |
| BACK | Back; on the start page it opens the side menu, and twice quickly leaves the app |
| Red / Green | Downvote / upvote |
| Yellow | Save; right after Hide, undo it |
| Blue | Open the comments |
| CH▲ / CH▼ | In comments: the previous / next top-level comment; in a tall picture, an article or a web page: a page |
| Pointer | Hover and click; push against the top or bottom edge to scroll |

A line at the bottom of the screen shows what the colour buttons do on each page.

## Signing in

Browsing works without an account once the API settings are in. Signing in adds voting, saving,
replies, your home feed and the inbox. How it goes depends on the redirect URI that comes with
your client ID:

| Redirect URI | Signing in |
|---|---|
| rdtnative's page, `https://danzig666.github.io/rdtnative/callback` | Nothing to copy: Reddit's answer comes back to the TV by itself, from the TV's browser, a phone or a computer. |
| An app address such as `myapp://…` | **One copy and paste, on a computer.** Browsers can't open such an address and never hand it to a web page, so nothing can catch it by itself. This can't be avoided; you do it once per account, and the TV keeps the sign-in. |
| Another web address | One copy and paste, on a phone or computer: copy the address the browser ends up on and paste it on the sign-in page. If you can change the redirect URI to rdtnative's page, nothing needs copying. |

1. **Settings › Reddit API:** enter your client ID, with the remote or with "Enter on phone (QR
   code)". Enter the redirect URI that comes with your client ID exactly as you got it (like
   `myapp://callback`); leave it empty only if it is rdtnative's page. Press "Save and connect".
2. **Sign in** (side menu, or Settings › Sign in to Reddit). The TV shows the short address of its
   sign-in page (type it into a browser on the same Wi-Fi; a QR code where a phone can help) and
   the steps for your kind of redirect URI. The sign-in page works for 10 minutes; after that the
   TV shows a new address.
   - **rdtnative's page:** choose "Sign in on this TV" (Reddit opens in the TV's browser; log in
     with the remote and press Allow), or scan the QR code with a phone (or type the address on a
     computer) on the same Wi-Fi as the TV, press "Approve on Reddit", log in and press Allow. The
     TV signs in by itself.
   - **An app address:** on a computer on the same Wi-Fi, type the sign-in page's address into
     Chrome, Edge or Firefox and press "Approve on Reddit". Reddit opens in a new tab; log in if
     asked, but don't press Allow yet.
     - **Chrome or Edge:** in the Reddit tab, press Ctrl+Shift+J (Mac: Cmd+Option+J) first; a
       panel opens. Then press Allow. The page doesn't change, but a red line "Failed to launch
       '…' because the scheme does not have a registered handler" appears in the panel: select
       the whole line and copy it. No such line? Press Allow again.
     - **Firefox:** press Allow. Firefox shows an error page: copy all of its address bar.

     Switch back to the sign-in page's tab and paste it: it goes straight to the TV. Phones can't
     show this address. You do this once per account; the TV keeps the sign-in.
   - **Another web address:** after Allow, copy the address from the address bar (it has code= in
     it) and paste it on the sign-in page.
3. **More accounts:** Settings › Accounts › Add account. Switch between them there or from the
   side menu. Reddit approves whoever is signed in on reddit.com in that browser, so sign out
   there first or open the sign-in page in a private window.

## Install

- **Homebrew Channel:** Settings › Add repository:
  `https://github.com/danzig666/rdtnative/releases/latest/download/repo.json`, then install
  rdtnative from it. New releases show up there as updates.
- **By hand:** download the `.ipk` from [Releases](https://github.com/danzig666/rdtnative/releases)
  and run `ares-install --device <tv> io.github.danzig666.rdtnative_<version>_arm.ipk`.

Then enter your API key (client ID) in Settings › Reddit API and sign in: see
[Signing in](#signing-in). Releasing is described in [docs/release.md](docs/release.md).

## Building

Requirements: Rust stable, `rustup target add armv7-unknown-linux-gnueabi`, and
`python -m pip install ziglang==0.13.0`.

```bash
cargo test                       # rd-core, rd-phone, xtask
cargo xtask build                # cross-build for the TV (+ DT_NEEDED check)
sh native/lwv/fetch.sh           # once, for web pages (also: python -m pip install cmake ninja)
cargo xtask ipk                  # target/ipk/io.github.danzig666.rdtnative_<ver>_arm.ipk
cargo xtask install              # install on a rooted TV over SSH (see docs/debugging.md)
```

To build in your own Kybisis server, put its address into `kybisis-server.txt` and its password into
`kybisis-password.txt` (git ignores both), or into the repository secrets `KYBISIS_SERVER` and `KYBISIS_PASSWORD` for
releases. The TVs then ask for neither. Another address can still be entered. Anyone with the package can find the password, and make new vaults on that server with it, but not open existing ones.

Or install the IPK with LG's CLI: `ares-install --device <tv> target/ipk/*.ipk`.

### Simulator

The app runs in a 1920x1080 window on a PC: Windows (run `tools/fetch-sim-deps.ps1` once), or
Linux with SDL2, SDL2_ttf and libGL (`apt install libsdl2-dev libsdl2-ttf-dev libgl-dev`).

```bash
cargo xtask sim --detach         # build + start it
cargo xtask sim-key down ok      # press remote keys
cargo xtask sim-shot settings    # target/shots/settings.png
```

On a headless Linux machine, run it under `Xvfb :99` with `DISPLAY=:99`.

### Layout

- `crates/rd-core`: the Reddit API (OAuth, session, rate limits, posts, comment trees). Pure Rust.
- `crates/rd-phone`: the one-time "enter on phone" LAN form and QR code.
- `crates/app`: the TV app (plx UI core, SDL2, GLES2).
- `native/lwv`: the page viewer, a process of its own (see [its README](native/lwv/README.md)).
- `vendor/plx`, `xtask`, `ci`, `tools`: from ytnative.

## Credits and license

- [ytnative](https://github.com/danzig666/ytnative): the app shell, build system and TV integration.
- [plx-native](https://github.com/GLinnik21/plx-native) by Gleb Linnik and contributors: the
  vendored UI core (GPL-3.0).
- [ReSync](https://github.com/danzig666/ReSync): the feature reference (no code is copied).
- [Lightwebview](https://github.com/sostk/Lightwebview): the engine of the web pages, with lexbor, litehtml,
  QuickJS-ng and others; [libwebp](https://chromium.googlesource.com/webm/libwebp). Their licences and
  the Liberation fonts' (OFL) are in the app's `web` folder.
- Fonts: Inter (OFL) and the other bundled fonts with their licences in `crates/app/pkg`.

rdtnative is licensed under the GNU GPL v3.0 (see [LICENSE](LICENSE)).
