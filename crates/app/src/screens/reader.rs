//! Reader mode: a web link's article as plain text, without its pictures, scripts or ads. Up and
//! Down scroll (CH▲▼ by the page), Left lists the links in it (OK reads one), OK shows a QR code
//! for a phone and, pressed again, opens the page in the TV's browser, Right goes to the comments
//! of the post it came from, Red fetches it again. A page with no readable article shows the QR
//! code straight away.

use super::common::{self, Color, Hint, State};
use crate::host::{RdArg, RdFx, RdHost, RdMsg};
use crate::i18n::tr;
use crate::store::ArticleState;
use crate::ui;
use plx_machine::machine::{Cx, Edge, Effects, EntryId, FocusKey, Fx, GroupId, Handled, InputEvent, InputKind, Key, Machine, NavOp, ScreenEvent};
use plx_machine::present::Provenance;
use plx_ui::frame::Budget;
use plx_ui::qr::QrCode;
use plx_ui::screen::{AxisMask, At, Dir, DrawFrame, EdgeRule, ElemKind, Focusable, GroupKind, GroupSpec, Placed, RenderStrategy, Screen, ScreenArg, Seat, Step};
use plx_ui::{Painter, Rect};
use rd_core::article::{Article, Kind};
use std::borrow::Cow;
use std::sync::Arc;

const G: GroupId = GroupId(1);
const X0: f32 = ui::EDGE;
const W: f32 = 1920.0 - 2.0 * ui::EDGE;
/// The article's column: wide side margins, a comfortable line length to read from the sofa.
const TX: f32 = 340.0;
const TW: f32 = 1920.0 - 2.0 * TX;
const TOP: f32 = 124.0;
const QR: Rect = Rect::new(735.0, 300.0, 450.0, 450.0);
/// Rows of the links list on screen at once.
const LINK_ROWS: usize = 7;

/// One laid-out line of the article.
struct Line {
    kind: Kind,
    text: String,
    y: f32,
    size: i32,
    /// Its face (the reading font, bold or not).
    code: i32,
}

/// What covers the article.
#[derive(Clone, Copy, PartialEq)]
enum Over {
    None,
    /// The links in it, this one selected.
    Links(usize),
    /// The page's QR code (OK opens it in the browser).
    Qr,
    /// The font picker, this font tried on the page.
    Fonts(usize),
}

pub struct ReaderScreen {
    entry: EntryId,
    url: String,
    /// The article the lines were laid out from, at which text size and in which font.
    laid: Option<(Arc<Article>, i32, usize)>,
    lines: Vec<Line>,
    height: f32,
    scroll: f32,
    /// The scroll to restore once the article is laid out (a link read before).
    restore: Option<f32>,
    over: Over,
    qr: Option<QrCode>,
    /// Where a glide is going (Up, Down, CH▲▼ ease there when "Smooth scrolling" is on).
    target: f32,
    last_ms: u32,
    /// The post the link came from.
    post: Option<String>,
    /// The page under this one is that post's page: Right goes back to it.
    over_post: bool,
    /// The reader's text size (percent; Settings › Display, or Yellow and Blue here).
    scale: i64,
    /// The reader font ([`crate::prefs::READER_FONTS`]; Settings › Display, or Green here).
    face: usize,
    /// BACK went down to close what covers the article: its up edge is ours too.
    back_taken: bool,
    state: State,
}

impl ReaderScreen {
    pub fn new(entry: EntryId, url: String, post: Option<String>) -> Self {
        ReaderScreen {
            entry,
            state: State(format!("reader {url}")),
            url,
            laid: None,
            lines: Vec::new(),
            height: 0.0,
            scroll: 0.0,
            restore: None,
            over: Over::None,
            qr: None,
            back_taken: false,
            scale: 100,
            face: 0,
            target: 0.0,
            last_ms: 0,
            post,
            over_post: false,
        }
    }

    fn article(&self, cx: &Cx<'_, RdHost>) -> Option<Arc<Article>> {
        match &cx.views.store.reading(&self.url)?.state {
            ArticleState::Ready(a) => Some(a.clone()),
            _ => None,
        }
    }

    fn failed(&self, cx: &Cx<'_, RdHost>) -> bool {
        matches!(cx.views.store.reading(&self.url).map(|r| &r.state), Some(ArticleState::Failed))
    }

    /// Design size `n` at the user's text size and the reader's own (Yellow A−, Blue A+).
    fn rs(&self, n: i32) -> i32 {
        ((ui::sz(n) as f32 * self.scale as f32 / 100.0).round() as i32).clamp(12, 79)
    }

    fn body_size(&self) -> i32 {
        self.rs(30)
    }

    fn line_h(size: i32) -> f32 {
        (size as f32 * 1.36).ceil()
    }

    /// The height the article shows in.
    fn view_h() -> f32 {
        1080.0 - common::hint_band() - 16.0 - TOP
    }

    fn max_scroll(&self) -> f32 {
        (self.height - Self::view_h()).max(0.0)
    }

    /// Moves the page by `d`: gliding there (keys, with smooth scrolling on) or at once (the wheel
    /// and the pointer edge, already smooth).
    fn scroll_by(&mut self, d: f32, glide: bool) {
        self.target = (self.target + d).clamp(0.0, self.max_scroll());
        if !glide || !crate::flow::smooth() {
            self.scroll = self.target;
        }
    }

    /// Puts the page at `s` at once.
    fn put(&mut self, s: f32) {
        self.scroll = s.clamp(0.0, self.max_scroll());
        self.target = self.scroll;
    }

    /// Steps the glide; once per drawn frame.
    fn animate(&mut self, now_ms: u32) {
        let dt = now_ms.wrapping_sub(self.last_ms).min(80) as f32;
        self.last_ms = now_ms;
        if (self.scroll - self.target).abs() < 0.5 {
            self.scroll = self.target;
            return;
        }
        self.scroll += (self.target - self.scroll) * (1.0 - (-dt / 45.0).exp());
        ui::animating();
    }

    /// The comments of the post the link came from: back to its page, or its comments in place of
    /// the reader.
    fn comments(&self, fx: &mut Effects<'_, RdHost>) {
        let Some(id) = &self.post else { return };
        let op = if self.over_post { NavOp::Pop } else { NavOp::Replace(RdArg::PostComments { id: id.clone() }) };
        fx.push(Fx::Nav(op));
    }

    fn layout(&mut self, a: &Arc<Article>) {
        let base = self.body_size();
        let (title, heading, code) = (self.rs(44), self.rs(35), self.rs(25));
        let face = self.face;
        if self.laid.as_ref().is_some_and(|(l, s, f)| Arc::ptr_eq(l, a) && *s == base && *f == face) {
            return;
        }
        // Keep the place when the text size changes: the same share of the article.
        let share = if self.height > 0.0 { self.target / self.height } else { 0.0 };
        self.lines.clear();
        let mut y = 0.0;
        let gap = (base as f32 * 0.48).round();
        let mut push = |kind: Kind, text: &str, size: i32, bold: bool, w: f32, y: &mut f32| {
            let lh = Self::line_h(size);
            let code = face_code(face, kind, bold, text);
            if kind == Kind::Code {
                for raw in text.lines() {
                    for l in ui::wrap_code(raw, w, size, code, usize::MAX).into_iter().chain(raw.trim().is_empty().then(String::new)) {
                        self.lines.push(Line { kind, text: l, y: *y, size, code });
                        *y += lh;
                    }
                }
            } else {
                for l in ui::wrap_code(text, w, size, code, usize::MAX) {
                    self.lines.push(Line { kind, text: l, y: *y, size, code });
                    *y += lh;
                }
            }
        };
        if !a.title.is_empty() {
            push(Kind::Heading, &a.title, title, true, TW, &mut y);
            y += gap * 1.5;
        }
        for (i, (k, s)) in a.parts.iter().enumerate() {
            match k {
                Kind::Heading => {
                    y += gap * 0.5;
                    push(*k, s, heading, true, TW, &mut y);
                }
                Kind::Bullet => push(*k, &format!("\u{2022}  {s}"), base, false, TW - 30.0, &mut y),
                Kind::Quote => push(*k, s, base, false, TW - 40.0, &mut y),
                Kind::Code => push(*k, s, code, false, TW - 40.0, &mut y),
                Kind::Body => push(*k, s, base, false, TW, &mut y),
            }
            // Bullets of one list stay together.
            let next_bullet = *k == Kind::Bullet && a.parts.get(i + 1).is_some_and(|(n, _)| *n == Kind::Bullet);
            y += if next_bullet { gap * 0.3 } else { gap };
        }
        self.height = y;
        self.laid = Some((a.clone(), base, face));
        self.put(share * self.height);
    }

    /// Read link `i` of the article: a Reddit link in the app, any other one in reader mode.
    fn open_link(&self, url: &str, fx: &mut Effects<'_, RdHost>) {
        match rd_core::listing::parse_reddit_link(url) {
            Some(link) => super::post::open_reddit_link(link, fx),
            None => fx.push(Fx::Nav(NavOp::Push(RdArg::Link { url: url.to_string(), post: self.post.clone() }))),
        }
    }

    fn ok(&mut self, cx: &Cx<'_, RdHost>, fx: &mut Effects<'_, RdHost>) {
        match self.over {
            Over::Links(i) => {
                if let Some((_, url)) = self.article(cx).and_then(|a| a.links.get(i).cloned()) {
                    self.over = Over::None;
                    self.open_link(&url, fx);
                }
            }
            Over::Qr => fx.push(Fx::App(RdFx::OpenBrowser(self.url.clone()))),
            Over::Fonts(i) => {
                self.over = Over::None;
                if let Some((v, name)) = crate::prefs::READER_FONTS.get(i) {
                    fx.push(Fx::App(RdFx::SetPref("reader_font", v.to_string())));
                    fx.push(Fx::App(RdFx::Toast(format!("{} {}", tr("Font:"), tr(name)))));
                }
            }
            Over::None if self.failed(cx) => fx.push(Fx::App(RdFx::OpenBrowser(self.url.clone()))),
            Over::None => self.over = Over::Qr,
        }
    }

    fn key(&mut self, key: Key, sym: u32, wcode: u32, cx: &Cx<'_, RdHost>, fx: &mut Effects<'_, RdHost>) {
        let lh = Self::line_h(self.body_size());
        let n_links = self.article(cx).map_or(0, |a| a.links.len());
        if let Over::Fonts(i) = self.over {
            let n = crate::prefs::READER_FONTS.len();
            match key {
                Key::Up => self.over = Over::Fonts(i.saturating_sub(1)),
                Key::Down => self.over = Over::Fonts((i + 1).min(n - 1)),
                Key::Left | Key::Right => self.over = Over::None,
                Key::Ok => self.ok(cx, fx),
                _ => {}
            }
            return;
        }
        if let Over::Links(i) = self.over {
            match key {
                Key::Up => self.over = Over::Links(i.saturating_sub(1)),
                Key::Down => self.over = Over::Links((i + 1).min(n_links.saturating_sub(1))),
                Key::Left | Key::Right => self.over = Over::None,
                Key::Ok => self.ok(cx, fx),
                _ => {
                    if let Some(d) = plx_ui::consts::page_dir(sym, wcode) {
                        let j = i as i64 + d as i64 * LINK_ROWS as i64;
                        self.over = Over::Links(j.clamp(0, n_links.saturating_sub(1) as i64) as usize);
                    }
                }
            }
            return;
        }
        match key {
            Key::Up => self.scroll_by(-3.0 * lh, true),
            Key::Down => self.scroll_by(3.0 * lh, true),
            Key::Right => self.comments(fx),
            Key::Left if n_links > 0 && self.article(cx).is_some() => {
                // Start from the first link below the top of the screen's text, roughly: the list
                // keeps the page's order.
                self.over = Over::Links(0);
            }
            Key::Ok => self.ok(cx, fx),
            _ => {
                if let Some(d) = plx_ui::consts::page_dir(sym, wcode) {
                    self.scroll_by(d as f32 * (Self::view_h() - 2.0 * lh), true);
                }
            }
        }
    }
}

impl Machine<RdHost> for ReaderScreen {
    type Ev = ScreenEvent<RdHost>;
    fn step(&mut self, ev: &Self::Ev, cx: &Cx<'_, RdHost>, fx: &mut Effects<'_, RdHost>) -> Handled {
        // BACK closes what covers the article first; the next BACK leaves.
        if common::back_any(ev) && (self.back_taken || self.over != Over::None) {
            if common::back_down(ev) {
                self.over = Over::None;
                self.back_taken = true;
                fx.invalidate(Provenance::Input);
            } else if matches!(ev, ScreenEvent::Input(InputEvent { kind: InputKind::Key { edge: Edge::Up, .. }, .. })) {
                self.back_taken = false;
            }
            return Handled::Yes;
        }
        if let Some(c) = common::color_key(ev).filter(|_| cx.views.store.prefs.on("color_keys")) {
            if common::undo_hide_first(c, cx, fx) {
                return Handled::Yes;
            }
            let d = match c {
                Color::Yellow => -1,
                Color::Blue => 1,
                Color::Red => {
                    self.over = Over::None;
                    fx.push(Fx::App(RdFx::LoadArticle(self.url.clone(), true)));
                    fx.push(Fx::App(RdFx::Toast(tr("Loading the page again\u{2026}").to_string())));
                    fx.invalidate(Provenance::Input);
                    return Handled::Yes;
                }
                Color::Green => {
                    if self.article(cx).is_some() {
                        self.over = if matches!(self.over, Over::Fonts(_)) { Over::None } else { Over::Fonts(self.face) };
                        fx.invalidate(Provenance::Input);
                    }
                    return Handled::Yes;
                }
            };
            let sizes = crate::prefs::opt("reader_scale").map_or(&[][..], |o| o.values);
            let now = cx.views.store.prefs.get("reader_scale");
            if let Some(i) = sizes.iter().position(|(v, _)| *v == now) {
                let j = (i as i64 + d).clamp(0, sizes.len() as i64 - 1) as usize;
                if j != i {
                    fx.push(Fx::App(RdFx::SetPref("reader_scale", sizes[j].0.to_string())));
                    fx.push(Fx::App(RdFx::Toast(format!("{} {}", tr("Text size"), sizes[j].1))));
                }
            }
            return Handled::Yes;
        }
        if let Some(dy) = common::wheel_dy(ev) {
            self.scroll_by(-dy * Self::line_h(self.body_size()), false);
            fx.invalidate(Provenance::Input);
            return Handled::Yes;
        }
        match ev {
            ScreenEvent::Mount => {
                self.restore = cx.views.store.reading(&self.url).map(|r| r.scroll).filter(|s| *s > 0.0);
                fx.push(Fx::App(RdFx::LoadArticle(self.url.clone(), false)));
                Handled::Yes
            }
            ScreenEvent::Unmount => {
                if self.laid.is_some() {
                    fx.push(Fx::App(RdFx::KeepReadAt(self.url.clone(), self.target)));
                }
                Handled::Yes
            }
            ScreenEvent::Input(InputEvent { kind: InputKind::Key { key, sym, wcode, edge, .. }, .. }) if *key != Key::Back => {
                if *edge == Edge::Up || (*edge == Edge::Repeat && *key == Key::Ok) {
                    return Handled::Yes;
                }
                // Colour keys stay the app's (none is bound here).
                if *key == Key::Other && plx_ui::consts::page_dir(*sym, *wcode).is_none() {
                    return Handled::No;
                }
                self.key(*key, *sym, *wcode, cx, fx);
                fx.invalidate(Provenance::Input);
                Handled::Yes
            }
            ScreenEvent::Activate(_) => {
                self.ok(cx, fx);
                fx.invalidate(Provenance::Input);
                Handled::Yes
            }
            ScreenEvent::Async(_, RdMsg::Changed) => {
                fx.invalidate(Provenance::Lifecycle);
                Handled::Yes
            }
            ScreenEvent::Input(_) => Handled::No,
            _ => Handled::Yes,
        }
    }
}

impl Focusable<RdHost> for ReaderScreen {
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

const HINTS: &[Hint] = &[(Some(Color::Red), "Reload"), (Some(Color::Green), "Font"), (Some(Color::Yellow), "A\u{2212}"), (Some(Color::Blue), "A+"), (None, "\u{2191}\u{2193} scroll"), (None, "CH\u{25B2}\u{25BC} page"), (None, "\u{2190} links"), (None, "OK QR code \u{b7} browser"), (None, "BACK returns")];
const COMMENTS_HINT: Hint = (None, "\u{2192} comments");
const FAILED_HINTS: &[Hint] = &[(Some(Color::Red), "Try again"), (None, "OK opens it in the TV's browser"), (None, "BACK returns")];
const LINK_HINTS: &[Hint] = &[(None, "OK reads it"), (None, "\u{2191}\u{2193} choose"), (None, "BACK returns")];
const FONT_HINTS: &[Hint] = &[(None, "\u{2191}\u{2193} try a font"), (None, "OK keeps it"), (None, "BACK cancels")];
const QR_HINTS: &[Hint] = &[(None, "OK opens it in the TV's browser"), (None, "BACK returns")];

impl Screen<RdHost> for ReaderScreen {
    fn name(&self) -> &'static str {
        "reader"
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
        if self.qr.is_none() && (self.over == Over::Qr || self.failed(cx)) {
            self.qr = QrCode::new(&self.url).ok().map(|mut q| {
                q.prepare(QR);
                q
            });
        }
    }
    fn draw(&mut self, f: &mut DrawFrame<'_, '_, RdHost>) {
        let cx = f.cx;
        let p = f.painter;
        let m = f.measure;
        let host = rd_core::media::host(&self.url);
        self.scale = cx.views.store.prefs.num("reader_scale").clamp(50, 250);
        self.face = match self.over {
            Over::Fonts(i) => i,
            _ => {
                let v = cx.views.store.prefs.get("reader_font");
                crate::prefs::READER_FONTS.iter().position(|(k, _)| *k == v).unwrap_or(0)
            }
        };
        let Some(a) = self.article(cx) else {
            ui::text_raw(p, &host, 960.0, 120.0, ui::sz(40), ui::WHITE, ui::ALIGN_CENTER, true);
            if self.failed(cx) {
                ui::text(p, "No readable article here. OK opens it in the TV's browser, or scan the code with a phone", 960.0, 120.0 + ui::sz(40) as f32 * 1.5, ui::sz(26), ui::DIM, ui::ALIGN_CENTER, false);
                self.draw_qr(p);
                for (i, l) in ui::wrap_lines(m, &self.url, 1400.0, ui::sz(22), false, 3).iter().enumerate() {
                    ui::text_raw(p, l, 960.0, QR.y + QR.h + 60.0 + i as f32 * 34.0, ui::sz(22), ui::FAINT, ui::ALIGN_CENTER, false);
                }
                if self.post.is_some() {
                    common::key_hints(p, m, cx, 1080.0, &common::with_hint(FAILED_HINTS, COMMENTS_HINT));
                } else {
                    common::key_hints(p, m, cx, 1080.0, FAILED_HINTS);
                }
            } else {
                ui::text(p, "Getting the article\u{2026}", 960.0, 120.0 + ui::sz(40) as f32 * 1.5, ui::sz(28), ui::DIM, ui::ALIGN_CENTER, false);
                ui::spinner(p, cx.views.now_ms, 960.0, 540.0);
            }
            common::toast(p, m, cx);
            return;
        };
        self.layout(&a);
        // Where it was left last time (the page may be drawn before it is mounted).
        if let Some(s) = self.restore.take() {
            self.put(s);
        }
        self.animate(cx.views.now_ms);
        // Header: the site, reading time and how far down.
        let max = self.max_scroll();
        let pct = if max <= 0.0 { 100 } else { (self.scroll / max * 100.0).round() as i32 };
        ui::text_raw(p, &host, X0, 44.0, ui::sz(26), ui::accent(), ui::ALIGN_LEFT, true);
        let meta = format!("{} {}  \u{b7}  {pct}%", a.minutes, tr("min read"));
        ui::text_raw(p, &meta, X0 + W, 46.0, ui::sz(22), ui::DIM, ui::ALIGN_RIGHT, false);
        ui::fill(p, Rect::new(X0, 96.0, W, 4.0), 2.0, ui::surface(0.12));
        ui::fill(p, Rect::new(X0, 96.0, (W * pct as f32 / 100.0).max(4.0), 4.0), 2.0, ui::accent());
        // The article.
        let view = Self::view_h();
        // The text slides under the header (clipped there).
        let first = self.lines.partition_point(|l| l.y + Self::line_h(l.size) < self.scroll);
        let scope = plx_ui::screen::ClipScope::open_in(p, Rect::new(0.0, TOP - 6.0, 1920.0, 1080.0 - TOP + 6.0));
        for l in self.lines.iter().skip(first) {
            let y = TOP + l.y - self.scroll;
            if y > TOP + view {
                break;
            }
            let lh = Self::line_h(l.size);
            let (x, ink) = match l.kind {
                Kind::Quote => {
                    ui::fill(p, Rect::new(TX + 4.0, y, 4.0, lh), 1.0, ui::accent());
                    (TX + 40.0, ui::DIM)
                }
                Kind::Code => {
                    ui::fill(p, Rect::new(TX, y, TW, lh), 0.0, ui::surface(0.08));
                    (TX + 20.0, [0.62, 0.87, 0.81, 1.0])
                }
                Kind::Heading => (TX, if l.size == self.rs(44) { ui::WHITE } else { ui::accent() }),
                Kind::Bullet if !l.text.starts_with('\u{2022}') => (TX + 30.0, ui::WHITE),
                _ => (TX, ui::WHITE),
            };
            ui::text_code(p, &l.text, x, y + (lh - l.size as f32 * 1.25) / 2.0, l.size, ink, ui::ALIGN_LEFT, l.code);
        }
        drop(scope);
        match self.over {
            Over::Links(i) => self.draw_links(f, &a, i),
            Over::Fonts(i) => self.draw_fonts(f, i),
            Over::Qr => {
                cover(p);
                ui::text_raw(p, &host, 960.0, 120.0, ui::sz(40), ui::WHITE, ui::ALIGN_CENTER, true);
                ui::text(p, "Scan to open it on your phone", 960.0, 120.0 + ui::sz(40) as f32 * 1.5, ui::sz(26), ui::DIM, ui::ALIGN_CENTER, false);
                self.draw_qr(p);
                common::key_hints(p, m, cx, 1080.0, QR_HINTS);
            }
            Over::None if self.post.is_some() => common::key_hints(p, m, cx, 1080.0, &common::with_hint(HINTS, COMMENTS_HINT)),
            Over::None => common::key_hints(p, m, cx, 1080.0, HINTS),
        }
        common::toast(p, m, cx);
    }
    fn render(&self) -> RenderStrategy {
        RenderStrategy::Page
    }
}

/// The face of article text of `kind` in reader font `face` (0: the app's own font). A paragraph
/// with a character the reading font lacks stays in the app's font.
fn face_code(face: usize, kind: Kind, bold: bool, text: &str) -> i32 {
    if kind == Kind::Code {
        ui::mono_code(false)
    } else if face == 0 {
        ui::font_code(bold)
    } else {
        plx_gfx::text::fit_style(plx_gfx::text::reading_style(face - 1, bold), text)
    }
}

/// Covers the whole page in its own colour (under the links list and the QR code).
fn cover(p: Painter) {
    let bg = ui::bg_rgb();
    let c = [bg.0, bg.1, bg.2, 1.0];
    p.rect(Rect::new(0.0, 0.0, 1920.0, 1080.0), 0.0, c, c, 0.0);
}

impl ReaderScreen {
    fn draw_qr(&self, p: Painter) {
        if let Some(qr) = &self.qr {
            ui::fill(p, Rect::new(QR.x - 24.0, QR.y - 24.0, QR.w + 48.0, QR.h + 48.0), 24.0, ui::WHITE);
            qr.draw(p, QR);
        }
    }

    fn draw_links(&self, f: &mut DrawFrame<'_, '_, RdHost>, a: &Article, sel: usize) {
        let p = f.painter;
        let m = f.measure;
        cover(p);
        ui::text(p, "Links in this page", X0, 60.0, ui::sz(36), ui::WHITE, ui::ALIGN_LEFT, true);
        ui::text_raw(p, &format!("{} / {}", sel + 1, a.links.len()), X0 + W, 66.0, ui::sz(24), ui::DIM, ui::ALIGN_RIGHT, false);
        let row = 112.0;
        let top = sel.saturating_sub(LINK_ROWS - 1);
        for (j, (label, url)) in a.links.iter().enumerate().skip(top).take(LINK_ROWS) {
            let y = 140.0 + (j - top) as f32 * row;
            let r = Rect::new(X0 - 24.0, y, W + 48.0, row - 10.0);
            if j == sel {
                ui::fill(p, r, 14.0, ui::surface(0.12));
                p.rring(r, 14.0, 3.0, ui::accent());
            }
            ui::text_cut(p, m, label, X0, y + 12.0, W, ui::sz(30), if j == sel { ui::WHITE } else { ui::DIM }, ui::ALIGN_LEFT, true);
            ui::text_cut(p, m, url, X0, y + 12.0 + ui::sz(30) as f32 * 1.4, W, ui::sz(22), ui::FAINT, ui::ALIGN_LEFT, false);
        }
        common::key_hints(p, m, f.cx, 1080.0, LINK_HINTS);
    }

    /// The font picker: a panel on the right, each font's name in that font; the page behind
    /// shows the one chosen.
    fn draw_fonts(&self, f: &mut DrawFrame<'_, '_, RdHost>, sel: usize) {
        let p = f.painter;
        let m = f.measure;
        let fonts = crate::prefs::READER_FONTS;
        let row = 72.0;
        let panel = Rect::new(1260.0, 110.0, 620.0, 40.0 + row * fonts.len() as f32 + 70.0);
        let bg = ui::bg_rgb();
        let c = [bg.0 * 0.8, bg.1 * 0.8, bg.2 * 0.8, 1.0];
        p.rect(panel, 20.0, c, c, 0.0);
        p.rring(panel, 20.0, 2.0, ui::surface(0.2));
        ui::text(p, "Reader mode font", panel.x + 36.0, panel.y + 28.0, ui::sz(28), ui::WHITE, ui::ALIGN_LEFT, true);
        for (i, (_, name)) in fonts.iter().enumerate() {
            let y = panel.y + 90.0 + i as f32 * row;
            let r = Rect::new(panel.x + 16.0, y, panel.w - 32.0, row - 8.0);
            if i == sel {
                ui::fill(p, r, 12.0, ui::surface(0.12));
                p.rring(r, 12.0, 3.0, ui::accent());
            }
            let name = tr(name);
            let code = face_code(i, Kind::Body, false, &name);
            let ink = if i == sel { ui::WHITE } else { ui::DIM };
            ui::text_code(p, &name, r.x + 22.0, y + (row - 8.0 - ui::sz(30) as f32 * 1.25) / 2.0, ui::sz(30), ink, ui::ALIGN_LEFT, code);
        }
        common::key_hints(p, m, f.cx, 1080.0, FONT_HINTS);
    }
}
