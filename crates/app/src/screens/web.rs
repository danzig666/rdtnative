//! A web page as it looks, in the app: its text, pictures and links, drawn from what the page's own
//! process sends (`crate::web`). Up and Down go to the next link or scroll, CH▲▼ go by the page, the
//! pointer clicks and scrolls, OK opens the marked link (with none marked, the page's menu), Left past the
//! last link that way is the menu, Right the comments of the post it came from, BACK the page before and
//! then the app. A page that does not load offers another way to read it.

use super::common::{self, Color, Hint, State};
use crate::host::{RdArg, RdFx, RdHost};
use crate::i18n::tr;
use crate::ui;
use crate::web::gl::PageGl;
use crate::web::session::{Session, Setup};
use crate::web::wire::{Msg, STRIDE};
use plx_machine::machine::{Cx, Edge, Effects, EntryId, FocusKey, Fx, GroupId, Handled, InputEvent, InputKind, Key, Machine, NavOp, ScreenEvent};
use plx_machine::present::Provenance;
use plx_ui::frame::Budget;
use plx_ui::qr::QrCode;
use plx_ui::screen::{AxisMask, At, Dir, DrawFrame, EdgeRule, ElemKind, Focusable, GroupKind, GroupSpec, Placed, RenderStrategy, Screen, ScreenArg, Seat, Step};
use plx_ui::Rect;
use serde_json::Value;
use std::borrow::Cow;

const G: GroupId = GroupId(1);
const QR: Rect = Rect::new(735.0, 300.0, 450.0, 450.0);
/// The page has this long to answer BACK (a script may hold it) before the app leaves it.
const BACK_MS: u32 = 2500;
/// A press the page does not answer is forgotten after this long.
const PRESS_MS: u32 = 8000;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Act {
    Reload,
    Text,
    Qr,
    Browser,
    Comments,
    Pictures,
    Ads,
    Scripts,
    Smaller,
    Larger,
    Leave,
}

#[derive(Clone, Copy, PartialEq)]
enum Over {
    None,
    /// The page's menu, this row marked.
    Menu(usize),
    Qr,
}

/// What the marked link covers, in screen pixels of the document (of the screen when `fixed`).
#[derive(Clone, Copy, PartialEq)]
struct Mark {
    at: Rect,
    fixed: bool,
}

pub struct WebScreen {
    entry: EntryId,
    /// Where it is now, and its title.
    url: String,
    title: String,
    /// The post the link came from.
    post: Option<String>,
    over_post: bool,
    session: Option<Session>,
    page: PageGl,
    /// The size the page was started with.
    view: (f32, f32),
    loading: bool,
    /// The site of a link on its way, until its page is drawn: the page shown is the one before.
    opening: Option<String>,
    /// OK or a click was sent at this time and the page has not dealt with it yet.
    pressed: Option<u32>,
    /// Why there is no page to show.
    failed: Option<String>,
    /// A document came at least once: BACK may have somewhere to go in it.
    came: bool,
    /// Scrolled to (drawn), and going to.
    at: (f32, f32),
    to: (f32, f32),
    /// A new document: the old one stays as it is until the new one is drawn, at once where it should be.
    turning: bool,
    /// Until the next key, scrolling is the page's own (a new document, or back where one was left): at once.
    jump: bool,
    mark: Option<Mark>,
    /// A drop-down of the page is open: BACK closes it.
    list: bool,
    /// BACK was sent at this time and has not been answered.
    asked_back: Option<u32>,
    paused: bool,
    covered: bool,
    /// The last arrow key was held, not pressed: the edges do nothing.
    held: bool,
    over: Over,
    qr: Option<(String, QrCode)>,
    back_taken: bool,
    last_ms: u32,
    state: State,
}

impl WebScreen {
    pub fn new(entry: EntryId, url: String, post: Option<String>) -> Self {
        WebScreen {
            entry,
            state: State(format!("web {url}")),
            title: String::new(),
            url,
            post,
            over_post: false,
            session: None,
            page: PageGl::default(),
            view: (1920.0, 1080.0),
            loading: false,
            opening: None,
            pressed: None,
            failed: None,
            came: false,
            at: (0.0, 0.0),
            to: (0.0, 0.0),
            turning: false,
            jump: true,
            mark: None,
            list: false,
            asked_back: None,
            paused: false,
            covered: false,
            held: false,
            over: Over::None,
            qr: None,
            back_taken: false,
            last_ms: 0,
        }
    }

    fn start(&mut self, cx: &Cx<'_, RdHost>) {
        let prefs = &cx.views.store.prefs;
        self.view = (1920.0, (1080.0 - common::hint_band()).floor());
        self.page = PageGl::default();
        self.failed = None;
        self.came = false;
        self.mark = None;
        self.list = false;
        self.asked_back = None;
        self.opening = None;
        self.pressed = None;
        self.paused = false;
        self.loading = true;
        self.turning = true;
        let setup = Setup {
            size: (self.view.0 as u32, self.view.1 as u32),
            css_width: prefs.num("web_zoom").clamp(320, 3840) as u32,
            images: prefs.on("web_images"),
            scripts: prefs.on("web_scripts"),
            block_ads: prefs.on("web_block_ads"),
            cache: Some(crate::store::data_file("web-cache")),
        };
        match Session::start(&setup) {
            Ok(s) => {
                self.session = Some(s);
                self.tell(&format!("open {}", self.url));
            }
            Err(e) => {
                crate::log(&format!("web: {e}"));
                self.fail(tr("The page viewer did not start.").to_string());
            }
        }
    }

    fn tell(&mut self, line: &str) {
        if let Some(s) = &mut self.session {
            s.tell(line);
        }
    }

    fn fail(&mut self, why: String) {
        self.failed = Some(why);
        self.loading = false;
        self.opening = None;
        self.pressed = None;
        self.mark = None;
        self.over = Over::Menu(0);
    }

    /// The page's process works only while the page is what the user sees.
    fn pace(&mut self) {
        let pause = self.covered || !crate::FOREGROUND.load(std::sync::atomic::Ordering::Relaxed);
        if pause != self.paused {
            self.paused = pause;
            self.tell(if pause { "pause" } else { "resume" });
        }
    }

    fn acts(&self, cx: &Cx<'_, RdHost>) -> Vec<(Act, String)> {
        let prefs = &cx.views.store.prefs;
        let on = |k: &str| tr(if prefs.on(k) { "On" } else { "Off" });
        let failed = self.failed.is_some();
        let mut v = vec![
            (Act::Reload, tr(if failed { "Try again" } else { "Reload" }).to_string()),
            (Act::Text, tr("Text only (reader mode)").to_string()),
            (Act::Browser, tr("Open in the TV's browser").to_string()),
            (Act::Qr, tr("QR code for a phone").to_string()),
        ];
        if self.post.is_some() {
            v.push((Act::Comments, tr("Comments of the post").to_string()));
        }
        if !failed {
            v.push((Act::Smaller, tr("Smaller text").to_string()));
            v.push((Act::Larger, tr("Larger text").to_string()));
            v.push((Act::Pictures, format!("{}: {}", tr("Pictures"), on("web_images"))));
        }
        v.push((Act::Ads, format!("{}: {}", tr("Ad blocker"), on("web_block_ads"))));
        v.push((Act::Scripts, format!("{}: {}", tr("Scripts"), on("web_scripts"))));
        v.push((Act::Leave, tr("Back to Reddit").to_string()));
        v
    }

    fn act(&mut self, a: Act, cx: &Cx<'_, RdHost>, fx: &mut Effects<'_, RdHost>) {
        self.over = Over::None;
        match a {
            Act::Reload => self.reload(cx, fx),
            Act::Text => {
                self.keep_menu_if_failed();
                fx.push(Fx::Nav(NavOp::Push(RdArg::Reader { url: self.url.clone(), post: self.post.clone() })));
            }
            Act::Browser => {
                self.keep_menu_if_failed();
                fx.push(Fx::App(RdFx::OpenBrowser(self.url.clone())));
            }
            Act::Qr => self.over = Over::Qr,
            Act::Comments => self.comments(fx),
            Act::Pictures => self.switch("web_images", "images", cx, fx),
            Act::Ads => self.switch("web_block_ads", "ads", cx, fx),
            Act::Scripts => self.switch("web_scripts", "scripts", cx, fx),
            Act::Smaller => self.zoom(1, cx, fx),
            Act::Larger => self.zoom(-1, cx, fx),
            Act::Leave => fx.push(Fx::Nav(NavOp::Pop)),
        }
    }

    fn keep_menu_if_failed(&mut self) {
        if self.failed.is_some() {
            self.over = Over::Menu(0);
        }
    }

    fn reload(&mut self, cx: &Cx<'_, RdHost>, fx: &mut Effects<'_, RdHost>) {
        self.over = Over::None;
        if self.failed.is_some() || self.session.is_none() {
            self.start(cx);
        } else {
            self.loading = true;
            self.tell("reload");
            fx.push(Fx::App(RdFx::Toast(tr("Loading the page again\u{2026}").to_string())));
        }
    }

    /// Turns a setting of pages over, for this page too.
    fn switch(&mut self, pref: &'static str, command: &str, cx: &Cx<'_, RdHost>, fx: &mut Effects<'_, RdHost>) {
        let on = !cx.views.store.prefs.on(pref);
        fx.push(Fx::App(RdFx::SetPref(pref, if on { "on" } else { "off" }.into())));
        let what = tr(match pref {
            "web_images" => "Pictures",
            "web_block_ads" => "Ad blocker",
            _ => "Scripts",
        });
        fx.push(Fx::App(RdFx::Toast(format!("{what}: {}", tr(if on { "On" } else { "Off" })))));
        if self.failed.is_some() {
            // The next try has it.
            let act = if pref == "web_block_ads" { Act::Ads } else { Act::Scripts };
            let row = self.acts(cx).iter().position(|(a, _)| *a == act).unwrap_or(0);
            self.over = Over::Menu(row);
        } else {
            self.loading = true;
            // (The viewer's command is whether there are ads.)
            self.tell(&format!("{command} {}", (on != (pref == "web_block_ads")) as u8));
        }
    }

    /// `d`: 1 the next width (smaller text), -1 the one before.
    fn zoom(&mut self, d: i64, cx: &Cx<'_, RdHost>, fx: &mut Effects<'_, RdHost>) {
        let sizes = crate::prefs::opt("web_zoom").map_or(&[][..], |o| o.values);
        let now = cx.views.store.prefs.get("web_zoom");
        let Some(i) = sizes.iter().position(|(v, _)| *v == now) else { return };
        // The values go from small text to large.
        let j = (i as i64 - d).clamp(0, sizes.len() as i64 - 1) as usize;
        if j != i {
            fx.push(Fx::App(RdFx::SetPref("web_zoom", sizes[j].0.to_string())));
            fx.push(Fx::App(RdFx::Toast(format!("{} {}", tr("Text size"), tr(sizes[j].1)))));
            self.turning = true;
            self.tell(&format!("zoom {}", sizes[j].0));
        }
    }

    fn comments(&self, fx: &mut Effects<'_, RdHost>) {
        let Some(id) = &self.post else { return };
        let op = if self.over_post { NavOp::Pop } else { NavOp::Replace(RdArg::PostComments { id: id.clone() }) };
        fx.push(Fx::Nav(op));
    }

    fn back(&mut self, now: u32, fx: &mut Effects<'_, RdHost>) {
        // Nothing before this page, or the page does not answer: out.
        if !self.came || self.session.is_none() || self.asked_back.is_some() {
            return fx.push(Fx::Nav(NavOp::Pop));
        }
        if !self.list {
            self.asked_back = Some(now);
        }
        self.over = Over::None;
        self.tell("back");
    }

    /// Everything the page's process sent since the last time.
    fn news(&mut self, fx: &mut Effects<'_, RdHost>) {
        let Some(s) = &self.session else { return };
        let (msgs, ended) = s.take();
        let mut drawing = Vec::new();
        for m in msgs {
            match m {
                Msg::Event(e) => self.event(&e, fx),
                Msg::Frame(f) => {
                    if self.turning {
                        self.turning = false;
                        self.jump = true;
                        self.at = self.to;
                    }
                    // Some pages are empty until their scripts have run: still on its way.
                    if !self.loading || f.vertices.len() > 40 * 4 * STRIDE {
                        self.opening = None;
                    }
                    drawing.push(Msg::Frame(f));
                }
                m => drawing.push(m),
            }
        }
        if self.page.apply(drawing) {
            fx.invalidate(Provenance::Lifecycle);
            if self.failed.is_none() && crate::web::gl::broken() {
                self.fail(tr("The page viewer did not start.").to_string());
            }
        }
        if ended {
            self.session = None;
            if self.covered {
                return; // started again when it is seen again
            }
            if self.failed.is_none() {
                self.fail(tr("This page stopped working.").to_string());
            }
        }
    }

    fn event(&mut self, e: &Value, fx: &mut Effects<'_, RdHost>) {
        let word = |k: &str| e[k].as_str().unwrap_or_default().to_string();
        let kind = word("t");
        match kind.as_str() {
            "view" => {
                self.to = (e["x"].as_f64().unwrap_or(0.0) as f32, e["y"].as_f64().unwrap_or(0.0) as f32);
                // Far away (back to where a page was left) at once, not gliding over all of it.
                let far = (self.to.1 - self.at.1).abs() > 2.5 * self.view.1;
                if !self.turning && (self.jump || far || !crate::flow::smooth()) {
                    self.at = self.to;
                }
                self.list = e["list"].as_bool().unwrap_or(false);
                let n = |i: usize| e["focus"][i].as_f64().unwrap_or(0.0) as f32;
                self.mark = e["focus"].is_array().then(|| Mark { at: Rect::new(n(0), n(1), n(2), n(3)), fixed: e["fixed"].as_bool().unwrap_or(false) });
            }
            // A link, before anything is asked of the site.
            "opening" => {
                self.pressed = None;
                self.opening = Some(rd_core::media::host(&word("url")));
            }
            "pressed" => self.pressed = None,
            "start" => {
                self.asked_back = None;
                self.pressed = None;
                self.loading = true;
                self.url = word("url");
                self.opening = Some(rd_core::media::host(&self.url));
            }
            "document" => {
                self.came = true;
                self.failed = None;
                self.turning = true;
                self.title.clear();
                self.mark = None;
                self.url = word("url");
                let status = e["status"].as_i64().unwrap_or(0);
                if status >= 400 {
                    fx.push(Fx::App(RdFx::Toast(format!("{} {status}. {}", tr("The site answered with an error:"), tr("The menu (Left) has other ways to open it.")))));
                }
            }
            "done" => {
                self.loading = false;
                if !self.turning {
                    self.opening = None;
                }
            }
            // Given up for BACK, which comes next.
            "error" if self.asked_back.is_some() => {}
            "error" => {
                crate::log(&format!("web: {} did not load: {}", rd_core::media::host(&self.url), word("error")));
                self.asked_back = None;
                self.fail(reason(&word("error")));
            }
            "unsupported" => self.fail(format!("{} {}", tr("This kind of file cannot be shown here:"), word("type"))),
            "url" => {
                self.asked_back = None;
                self.url = word("url");
            }
            "went" => self.asked_back = None,
            "nowhere" => fx.push(Fx::Nav(NavOp::Pop)),
            "title" => self.title = word("title").split_whitespace().collect::<Vec<_>>().join(" "),
            "elsewhere" => {
                let url = word("url");
                self.loading = false;
                self.opening = None;
                self.pressed = None;
                self.asked_back = None;
                if !url.starts_with("http://") && !url.starts_with("https://") {
                    fx.push(Fx::App(RdFx::Toast(tr("This link opens another app, which the TV does not have.").to_string())));
                } else {
                    super::post::open_link(&url, self.post.as_deref().unwrap_or_default(), fx);
                }
            }
            "edge" if !self.held => {
                if e["dx"].as_i64() == Some(-1) {
                    self.over = Over::Menu(0);
                } else if self.mark.is_none() {
                    self.comments(fx);
                }
            }
            "typing" => fx.push(Fx::App(RdFx::Toast(tr("Typing into pages is not possible here. The menu (Left) opens the TV's browser.").to_string()))),
            "fatal" => {
                crate::log(&format!("web: {e}"));
                self.fail(tr(if word("error") == "memory" { "This page needs more memory than the TV has to spare." } else { "The page viewer did not start." }).to_string());
            }
            _ => {}
        }
        if kind != "view" {
            crate::log(&format!("web: {kind} {}", rd_core::media::host(&word("url"))));
        }
        fx.invalidate(Provenance::Lifecycle);
    }

    fn ok(&mut self, cx: &Cx<'_, RdHost>, fx: &mut Effects<'_, RdHost>) {
        match self.over {
            Over::Menu(i) => {
                if let Some((a, _)) = self.acts(cx).get(i) {
                    self.act(*a, cx, fx);
                }
            }
            Over::Qr => fx.push(Fx::App(RdFx::OpenBrowser(self.url.clone()))),
            Over::None if self.mark.is_some() || self.list => {
                self.pressed = Some(cx.views.now_ms);
                self.tell("activate");
            }
            // Pressed again while the link is on its way.
            Over::None if self.opening.is_some() => {}
            Over::None => self.over = Over::Menu(0),
        }
    }

    fn key(&mut self, key: Key, sym: u32, wcode: u32, cx: &Cx<'_, RdHost>, fx: &mut Effects<'_, RdHost>) {
        match self.over {
            Over::Menu(i) => {
                let n = self.acts(cx).len();
                match key {
                    Key::Up => self.over = Over::Menu(i.saturating_sub(1)),
                    Key::Down => self.over = Over::Menu((i + 1).min(n - 1)),
                    Key::Left | Key::Right if self.failed.is_none() => self.over = Over::None,
                    Key::Ok => self.ok(cx, fx),
                    _ => {}
                }
            }
            Over::Qr => {
                if key == Key::Ok {
                    self.ok(cx, fx);
                }
            }
            Over::None => {
                let go = match key {
                    Key::Up => "move 0 -1".to_string(),
                    Key::Down => "move 0 1".to_string(),
                    Key::Left => "move -1 0".to_string(),
                    Key::Right => "move 1 0".to_string(),
                    Key::Ok => return self.ok(cx, fx),
                    _ => match plx_ui::consts::page_dir(sym, wcode) {
                        Some(d) => format!("page {d}"),
                        None => return,
                    },
                };
                self.tell(&go);
            }
        }
    }

    /// Where the menu's rows are.
    fn menu(&self, n: usize) -> (Rect, f32) {
        let row = (ui::sz(28) as f32 * 1.3 + 22.0).min(780.0 / n as f32);
        let h = row * n as f32 + 190.0;
        (Rect::new(60.0, ((1080.0 - common::hint_band() - h) / 2.0).max(20.0), 760.0, h), row)
    }

    fn row_at(&self, x: f32, y: f32, cx: &Cx<'_, RdHost>) -> Option<usize> {
        let n = self.acts(cx).len();
        let (r, row) = self.menu(n);
        let i = ((y - r.y - 170.0) / row).floor();
        (x >= r.x && x < r.x + r.w && i >= 0.0 && (i as usize) < n).then_some(i as usize)
    }

    fn animate(&mut self, now_ms: u32) {
        let dt = now_ms.wrapping_sub(self.last_ms).min(80) as f32;
        self.last_ms = now_ms;
        if self.turning || self.at == self.to {
            return;
        }
        if (self.at.0 - self.to.0).abs() < 0.5 && (self.at.1 - self.to.1).abs() < 0.5 {
            self.at = self.to;
            return;
        }
        let k = 1.0 - (-dt / 45.0).exp();
        self.at.0 += (self.to.0 - self.at.0) * k;
        self.at.1 += (self.to.1 - self.at.1) * k;
        ui::animating();
    }
}

/// libcurl's words, for people.
fn reason(error: &str) -> String {
    let e = error.to_ascii_lowercase();
    let why = if e.contains("resolve") {
        "The site's address was not found."
    } else if e.contains("certificate") || e.contains("ssl") || e.contains("tls") {
        "The site's certificate is not one the TV trusts."
    } else if e.contains("timeout") || e.contains("timed out") {
        "The site took too long to answer."
    } else if e.contains("connect") {
        "The site cannot be reached."
    } else {
        return format!("{} {error}", tr("The page did not load:"));
    };
    tr(why).to_string()
}

impl Machine<RdHost> for WebScreen {
    type Ev = ScreenEvent<RdHost>;
    fn step(&mut self, ev: &Self::Ev, cx: &Cx<'_, RdHost>, fx: &mut Effects<'_, RdHost>) -> Handled {
        if common::back_any(ev) {
            if common::back_down(ev) {
                self.back_taken = true;
                fx.invalidate(Provenance::Input);
                match self.over {
                    Over::Qr if self.failed.is_some() => self.over = Over::Menu(0),
                    Over::Qr => self.over = Over::None,
                    Over::Menu(_) if self.failed.is_none() => self.over = Over::None,
                    _ => self.back(cx.views.now_ms, fx),
                }
            }
            return Handled::Yes;
        }
        if let Some(c) = common::color_key(ev).filter(|_| cx.views.store.prefs.on("color_keys")) {
            if common::undo_hide_first(c, cx, fx) {
                return Handled::Yes;
            }
            match c {
                Color::Red => self.reload(cx, fx),
                Color::Green => self.act(Act::Text, cx, fx),
                Color::Yellow if self.failed.is_none() => self.zoom(1, cx, fx),
                Color::Blue if self.failed.is_none() => self.zoom(-1, cx, fx),
                _ => {}
            }
            fx.invalidate(Provenance::Input);
            return Handled::Yes;
        }
        if let Some(dy) = common::wheel_dy(ev) {
            if self.over == Over::None {
                let (x, y) = ui::pointer();
                self.jump = false;
                self.tell(&format!("wheel {x:.0} {y:.0} {:.1}", -dy * 52.0));
                fx.invalidate(Provenance::Input);
            }
            return Handled::Yes;
        }
        match ev {
            ScreenEvent::Mount => {
                self.start(cx);
                Handled::Yes
            }
            ScreenEvent::Cover => {
                self.covered = true;
                self.pace();
                Handled::Yes
            }
            ScreenEvent::Uncover => {
                self.covered = false;
                if !self.came && self.failed.is_none() {
                    // It only led somewhere else in the app.
                    fx.push(Fx::Nav(NavOp::Pop));
                } else if self.session.is_none() && self.failed.is_none() {
                    self.start(cx);
                }
                self.pace();
                fx.invalidate(Provenance::Lifecycle);
                Handled::Yes
            }
            ScreenEvent::Unmount => {
                self.session = None;
                Handled::Yes
            }
            ScreenEvent::Input(InputEvent { kind: InputKind::Key { key, sym, wcode, edge, .. }, .. }) => {
                if *edge == Edge::Up || (*edge == Edge::Repeat && *key == Key::Ok) {
                    return Handled::Yes;
                }
                if *key == Key::Other && plx_ui::consts::page_dir(*sym, *wcode).is_none() {
                    return Handled::No;
                }
                self.held = *edge == Edge::Repeat;
                self.jump = false;
                self.key(*key, *sym, *wcode, cx, fx);
                fx.invalidate(Provenance::Input);
                Handled::Yes
            }
            ScreenEvent::Input(InputEvent { kind: InputKind::Pointer { x, y, .. }, .. }) => {
                match self.over {
                    Over::Menu(_) => {
                        if let Some(i) = self.row_at(*x, *y, cx) {
                            self.over = Over::Menu(i);
                        }
                    }
                    Over::Qr => {}
                    Over::None if *y < self.view.1 => self.tell(&format!("hover {x:.0} {y:.0}")),
                    Over::None => {}
                }
                fx.invalidate(Provenance::Input);
                Handled::Yes
            }
            ScreenEvent::Input(InputEvent { kind: InputKind::Click { x, y, .. }, .. }) => {
                match self.over {
                    Over::Menu(_) => match self.row_at(*x, *y, cx) {
                        Some(i) => {
                            self.over = Over::Menu(i);
                            self.ok(cx, fx);
                        }
                        None if self.failed.is_none() => self.over = Over::None,
                        None => {}
                    },
                    Over::Qr => self.ok(cx, fx),
                    // The line of hints is the menu's button.
                    Over::None if *y >= self.view.1 => self.over = Over::Menu(0),
                    Over::None => {
                        self.pressed = Some(cx.views.now_ms);
                        self.tell(&format!("click {x:.0} {y:.0}"));
                    }
                }
                fx.invalidate(Provenance::Input);
                Handled::Yes
            }
            ScreenEvent::Tick(_) => {
                self.pace();
                self.news(fx);
                Handled::Yes
            }
            ScreenEvent::Input(_) => Handled::Yes,
            _ => Handled::Yes,
        }
    }
}

impl Focusable<RdHost> for WebScreen {
    fn groups(&self, _cx: &Cx<'_, RdHost>, out: &mut Vec<GroupSpec>) {
        out.push(GroupSpec {
            id: G,
            kind: GroupKind::Column,
            seat: Seat::Remembered,
            reachable: AxisMask::BOTH,
            edge: [EdgeRule::Stop; 4],
            extent: Rect::new(0.0, 0.0, 1920.0, 1080.0),
            len: 1,
            elem: ElemKind::Bare,
        });
    }
    fn group_of(&self, _key: &u32, _cx: &Cx<'_, RdHost>) -> Option<GroupId> {
        Some(G)
    }
    fn neighbour(&self, _key: FocusKey<u32>, _dir: Dir, _cx: &Cx<'_, RdHost>) -> Step<u32> {
        Step::Edge
    }
    fn place(&self, _key: &u32, _cx: &Cx<'_, RdHost>, _at: At) -> Option<Placed> {
        let r = Rect::new(0.0, 0.0, 1920.0, 1080.0);
        Some(Placed { rect: r, rest_rect: r, clip: r, index: Some(0) })
    }
    fn reconcile(&self, _want: FocusKey<u32>, _cx: &Cx<'_, RdHost>) -> FocusKey<u32> {
        FocusKey { entry: self.entry, elem: 0 }
    }
    fn seat(&self, _g: GroupId, _from: Placed, _cx: &Cx<'_, RdHost>) -> FocusKey<u32> {
        FocusKey { entry: self.entry, elem: 0 }
    }
}

const HINTS: &[Hint] = &[
    (Some(Color::Red), "Reload"),
    (Some(Color::Green), "Text only"),
    (Some(Color::Yellow), "A\u{2212}"),
    (Some(Color::Blue), "A+"),
    (None, "\u{2191}\u{2193} links, scroll"),
    (None, "CH\u{25B2}\u{25BC} page"),
    (None, "OK opens the link"),
    (None, "\u{2190} menu"),
    (None, "BACK returns"),
];
const MENU_HINTS: &[Hint] = &[(None, "\u{2191}\u{2193} choose"), (None, "BACK returns")];
const QR_HINTS: &[Hint] = &[(None, "OK opens it in the TV's browser"), (None, "BACK returns")];
const COMMENTS_HINT: Hint = (None, "\u{2192} comments");

impl Screen<RdHost> for WebScreen {
    fn name(&self) -> &'static str {
        "web"
    }
    fn state(&self) -> &dyn plx_machine::machine::LogicalState {
        &self.state
    }
    fn crumb(&self, _cx: &Cx<'_, RdHost>) -> Option<Cow<'_, str>> {
        None
    }
    fn prepare(&mut self, _b: &mut Budget, cx: &Cx<'_, RdHost>) {
        let post_ids = [RdArg::Post { id: String::new(), comment: None }.id(), RdArg::PostComments { id: String::new() }.id()];
        self.over_post = cx.views.beneath.is_some_and(|b| post_ids.contains(&b));
        if self.over == Over::Qr && self.qr.as_ref().is_none_or(|(u, _)| *u != self.url) {
            self.qr = QrCode::new(&self.url).ok().map(|mut q| {
                q.prepare(QR);
                (self.url.clone(), q)
            });
        }
    }
    fn draw(&mut self, f: &mut DrawFrame<'_, '_, RdHost>) {
        let cx = f.cx;
        let p = f.painter;
        let m = f.measure;
        let now = cx.views.now_ms;
        let host = rd_core::media::host(&self.url);
        self.animate(now);
        let (w, h) = self.view;
        let shown = self.page.ready() && self.failed.is_none();
        if self.pressed.is_some_and(|t| now.wrapping_sub(t) > PRESS_MS) {
            self.pressed = None;
        } else if self.pressed.is_some() {
            ui::animating();
        }
        let waited = |t: Option<u32>| t.is_some_and(|t| now.wrapping_sub(t) > 150);
        if shown {
            let bg = self.page.background();
            p.rect(Rect::new(0.0, 0.0, w, h), 0.0, bg, bg, 0.0);
            let scope = plx_ui::screen::ClipScope::open_in(p, Rect::new(0.0, 0.0, w, h));
            self.page.draw(self.at.0, self.at.1, w, h);
            if let Some(k) = self.mark.filter(|_| self.over == Over::None && !self.turning) {
                let (dx, dy) = if k.fixed { (0.0, 0.0) } else { (self.at.0.round(), self.at.1.round()) };
                let r = Rect::new(k.at.x - dx - 6.0, k.at.y - dy - 4.0, k.at.w + 12.0, k.at.h + 8.0);
                // A dark line around the accent's: it shows on any page.
                p.rring(Rect::new(r.x - 2.0, r.y - 2.0, r.w + 4.0, r.h + 4.0), 10.0, 2.0, [0.0, 0.0, 0.0, 0.55]);
                p.rring(r, 8.0, 4.0, ui::accent());
                if self.pressed.is_some() || self.opening.is_some() {
                    let a = ui::accent();
                    ui::fill(p, r, 8.0, [a[0], a[1], a[2], 0.35]);
                }
            }
            drop(scope);
            // How far down.
            let full = self.page.height();
            if full > h * 1.2 {
                let bar = (h * h / full).max(40.0);
                let y = (h - bar) * (self.at.1 / (full - h)).clamp(0.0, 1.0);
                ui::fill(p, Rect::new(w - 9.0, y, 6.0, bar), 3.0, [0.5, 0.5, 0.5, 0.75]);
            }
        }
        if !shown && self.failed.is_none() {
            ui::text_raw(p, &host, 960.0, 120.0, ui::sz(40), ui::WHITE, ui::ALIGN_CENTER, true);
            ui::text(p, "Loading the page\u{2026}", 960.0, 120.0 + ui::sz(40) as f32 * 1.5, ui::sz(28), ui::DIM, ui::ALIGN_CENTER, false);
            ui::spinner(p, now, 960.0, 540.0);
        } else if let Some(site) = self.opening.as_ref().filter(|_| shown && self.over == Over::None) {
            // The page before is still there: dimmed, with what is coming over it.
            ui::fill(p, Rect::new(0.0, 0.0, w, h), 0.0, [0.0, 0.0, 0.0, 0.45]);
            let text = format!("{} {site}", tr("Opening"));
            let size = ui::sz(32);
            let wide = (ui::text_width(m, &text, size, true) + 190.0).min(1700.0);
            let r = Rect::new((1920.0 - wide) / 2.0, (h - 120.0) / 2.0, wide, 120.0);
            p.shadow(r, 60.0, 30.0, 8.0, [0.0, 0.0, 0.0, 0.5]);
            ui::fill(p, r, 60.0, [0.12, 0.12, 0.14, 0.97]);
            ui::spinner_at(p, now, r.x + 68.0, r.y + 60.0, 26.0);
            ui::text_cut(p, m, &text, r.x + 124.0, r.y + (120.0 - size as f32 * 1.3) / 2.0, wide - 180.0, size, ui::WHITE, ui::ALIGN_LEFT, true);
        } else if shown && self.over == Over::None && (self.loading || self.turning || waited(self.pressed) || waited(self.asked_back)) {
            let r = Rect::new(1920.0 - 96.0, 20.0, 70.0, 70.0);
            ui::fill(p, r, 35.0, [0.05, 0.05, 0.07, 0.85]);
            ui::spinner_at(p, now, r.x + 35.0, r.y + 35.0, 18.0);
        }
        // BACK was not answered: the page's script holds it.
        if self.asked_back.is_some_and(|t| now.wrapping_sub(t) > BACK_MS) {
            crate::log("web: the page does not answer BACK");
            self.asked_back = None;
            self.session = None;
            self.fail(tr("This page stopped working.").to_string());
        } else if self.asked_back.is_some() {
            ui::animating();
        }
        match self.over {
            Over::None if self.post.is_some() => common::key_hints(p, m, cx, 1080.0, &common::with_hint(HINTS, COMMENTS_HINT)),
            Over::None => common::key_hints(p, m, cx, 1080.0, HINTS),
            Over::Menu(i) => {
                self.draw_menu(f, i, &host);
                common::key_hints(p, m, cx, 1080.0, MENU_HINTS);
            }
            Over::Qr => {
                let bg = ui::bg_rgb();
                let c = [bg.0, bg.1, bg.2, 1.0];
                p.rect(Rect::new(0.0, 0.0, 1920.0, 1080.0), 0.0, c, c, 0.0);
                ui::text_raw(p, &host, 960.0, 120.0, ui::sz(40), ui::WHITE, ui::ALIGN_CENTER, true);
                ui::text(p, "Scan to open it on your phone", 960.0, 120.0 + ui::sz(40) as f32 * 1.5, ui::sz(26), ui::DIM, ui::ALIGN_CENTER, false);
                if let Some((_, qr)) = &self.qr {
                    ui::fill(p, Rect::new(QR.x - 24.0, QR.y - 24.0, QR.w + 48.0, QR.h + 48.0), 24.0, ui::WHITE);
                    qr.draw(p, QR);
                }
                for (i, l) in ui::wrap_lines(m, &self.url, 1400.0, ui::sz(22), false, 3).iter().enumerate() {
                    ui::text_raw(p, l, 960.0, QR.y + QR.h + 60.0 + i as f32 * 34.0, ui::sz(22), ui::FAINT, ui::ALIGN_CENTER, false);
                }
                common::key_hints(p, m, cx, 1080.0, QR_HINTS);
            }
        }
        common::toast(p, m, cx);
    }
    fn render(&self) -> RenderStrategy {
        RenderStrategy::Page
    }
}

impl WebScreen {
    fn draw_menu(&self, f: &mut DrawFrame<'_, '_, RdHost>, sel: usize, host: &str) {
        let (p, m) = (f.painter, f.measure);
        let acts = self.acts(f.cx);
        let (r, row) = self.menu(acts.len());
        p.rect(Rect::new(0.0, 0.0, 1920.0, 1080.0), 0.0, ui::SCRIM, ui::SCRIM, 0.0);
        let bg = ui::bg_rgb();
        let c = [bg.0, bg.1, bg.2, 1.0];
        p.rect(r, 20.0, c, c, 0.0);
        p.rring(r, 20.0, 2.0, ui::surface(0.2));
        let (x, w) = (r.x + 36.0, r.w - 72.0);
        let title = if self.title.is_empty() { host } else { &self.title };
        ui::text_cut(p, m, title, x, r.y + 24.0, w, ui::sz(28).min(40), ui::WHITE, ui::ALIGN_LEFT, true);
        let mut y = r.y + 24.0 + ui::sz(28).min(40) as f32 * 1.4;
        match &self.failed {
            Some(why) => {
                for l in ui::wrap_lines(m, why, w, ui::sz(22).min(28), false, 2) {
                    ui::text_raw(p, &l, x, y, ui::sz(22).min(28), ui::accent(), ui::ALIGN_LEFT, false);
                    y += ui::sz(22).min(28) as f32 * 1.35;
                }
            }
            None => {
                ui::text_cut(p, m, &self.url, x, y, w, ui::sz(20).min(26), ui::DIM, ui::ALIGN_LEFT, false);
            }
        }
        for (i, (_, label)) in acts.iter().enumerate() {
            let b = Rect::new(r.x + 16.0, r.y + 170.0 + i as f32 * row, r.w - 32.0, row - 6.0);
            if i == sel {
                ui::fill(p, b, 12.0, ui::surface(0.12));
                p.rring(b, 12.0, 3.0, ui::accent());
            }
            let size = ui::sz(26).min((row * 0.62) as i32);
            ui::text_cut(p, m, label, b.x + 22.0, b.y + (b.h - size as f32 * 1.25) / 2.0, b.w - 44.0, size, if i == sel { ui::WHITE } else { ui::DIM }, ui::ALIGN_LEFT, false);
        }
    }
}
