# lwv-page: web pages in the app

`lwv-page` is a small program shipped beside rdtnative. The app starts it when a link opens as a web
page and ends it when the page is left. It loads the page with
[Lightwebview](https://github.com/sostk/Lightwebview) (its scripts, layout and network code), and writes
rectangles, letters and pictures to standard output; the app draws those itself (`crates/app/src/web`,
`crates/app/src/screens/web.rs`) and writes the remote's keys to the program's standard input. A page that
hangs, crashes or needs too much memory costs this process, not the app.

- `src/main.cpp`: the page, focus, scrolling, history; commands in, events out
- `src/paint.cpp`, `src/text.cpp`, `src/pictures.cpp`: display list to quads, the glyph atlas, PNG/JPEG/WebP
- `src/net_rules.cpp`: public addresses only (checked for each connection, so redirects and pictures too),
  links the app opens itself, ad hosts, old character sets
- `src/blocker.cpp`: the ad blocker: requests not made and elements hidden, by EasyList, EasyPrivacy and the EasyList Cookie List as
  `cargo xtask ipk` compiled them (`xtask/src/blocklist.rs`; `fetch.sh` gets the lists). Not done: rules that are
  regular expressions, replace what is loaded, or need more than CSS
- `src/wire.hpp`: the messages (little endian; `crates/app/src/web/wire.rs` reads them)
- `src/tv_compat.h`: fixes for zig's old 32-bit ARM glibc
- `patches/lightwebview`: what is changed in Lightwebview

Limits: 128 MB for a page's scripts, 300 MB for the process, less when the TV runs out of memory.
There is no typing into pages, no video or sound, no right-to-left text, and nothing is remembered between
pages opened (cookies end with the process).

## Building

    sh native/lwv/fetch.sh                 # once: Lightwebview at a fixed commit, its dependencies, libwebp
    python -m pip install cmake ninja
    cargo xtask ipk                        # builds it with the app

Without the fetched sources, or with `RDTNATIVE_NO_WEB=1`, the package has no `lwv-page` and links open in
reader mode, as they did before.

For Linux (the simulator): `cmake -S native/lwv -B build -G Ninja && ninja -C build lwv-page`, then start
the simulator with `RDTNATIVE_LWV_PAGE=build/lwv-page`. `RDTNATIVE_SIM_OPEN=<address>` opens a page at the
start and `RDTNATIVE_SIM_LOCAL_PAGES=1` allows local addresses (simulator only).

`test/pages` has pages for trying things; `test/render.py` draws what `lwv-page` wrote into a PNG:

    (echo "open https://example.com/"; sleep 3) | lwv-page --fonts <web fonts> --app-fonts crates/app/pkg > out.bin
    python native/lwv/test/render.py out.bin out.png
