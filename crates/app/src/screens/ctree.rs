//! A comment tree as rows: what each row shows, how tall it is and how it is drawn. Shared by the
//! post page's comment column and the two-pane preview.

use super::common;
use crate::host::{MenuKind, RdArg, RdFx, RdHost};
use crate::i18n::tr;
use crate::images::{self, Fit};
use crate::prefs::Prefs;
use crate::richtext;
use crate::store::ThreadState;
use crate::ui::{self, icon::Kind as Icon};
use plx_machine::machine::{Edge, Effects, Fx, InputEvent, InputKind, NavOp, ScreenEvent};
use plx_ui::{Painter, Rect};
use rd_core::comments::{self, Row as CRow};
use rd_core::media::Inline;
use std::collections::HashSet;
use std::rc::Rc;

/// Depth rail colours.
pub const RAILS: [[f32; 4]; 6] = [
    [0.36, 0.58, 1.0, 0.8],
    [0.25, 0.78, 0.55, 0.8],
    [1.0, 0.72, 0.25, 0.8],
    [0.85, 0.4, 0.9, 0.8],
    [1.0, 0.45, 0.45, 0.8],
    [0.3, 0.8, 0.85, 0.8],
];

/// Height of a picture shown under a comment.
pub const COMMENT_PIC_H: f32 = 300.0;
/// The widest a picture's box gets, and the side of an emote.
const COMMENT_PIC_W: f32 = 540.0;
const EMOTE: f32 = 72.0;
const PIC_GAP: f32 = 10.0;

/// One comment row, as drawn: what it is and the data the drawing needs (owned, so it outlives
/// the borrow of the store).
#[derive(Clone)]
pub enum CItem {
    Comment {
        name: String,
        author: String,
        body: String,
        /// The pictures, GIFs and emotes shown under it, and its text without their addresses.
        media: Rc<Vec<Inline>>,
        text: Rc<str>,
        score: i64,
        score_hidden: bool,
        created: i64,
        depth: u32,
        op: bool,
        mod_: bool,
        likes: Option<bool>,
        collapsed: bool,
        hidden: usize,
        flair: Option<String>,
        stickied: bool,
        saved: bool,
        /// Written since the last visit, or brought in by a reload.
        new: bool,
        /// Brought in by a reload while the post was open (highlighted a moment).
        arrived: bool,
    },
    More { id: String, depth: u32, count: i64, cont: bool, parent: String },
}

impl CItem {
    pub fn depth(&self) -> u32 {
        match self {
            CItem::Comment { depth, .. } | CItem::More { depth, .. } => *depth,
        }
    }
}

/// The rows of thread `t`: `op` is the post's author, `me` the signed-in user, `since` the last
/// visit (comments after it are new), `arrived_before` the reloaded comments seen before.
pub fn rows(t: &ThreadState, op: &str, me: &str, since: Option<i64>, arrived_before: &HashSet<String>) -> Vec<CItem> {
    comments::flatten(&t.tree, &t.toggled)
        .into_iter()
        .map(|r| match r {
            CRow::Comment { c, depth, collapsed, hidden_replies } => {
                let arrived = t.arrived.contains(&c.name) && !arrived_before.contains(&c.name);
                // The user's own comments are never news to them.
                let mine = !me.is_empty() && c.author.eq_ignore_ascii_case(me);
                let media = rd_core::media::inline_media(&c.body, &c.embeds);
                CItem::Comment {
                    name: c.name.clone(),
                    author: c.author.clone(),
                    body: c.body.clone(),
                    text: if media.is_empty() { c.body.as_str().into() } else { rd_core::media::text_without(&c.body, &media).into() },
                    media: Rc::new(media),
                    score: c.score,
                    score_hidden: c.score_hidden,
                    created: c.created_utc,
                    depth,
                    op: c.is_submitter || (!op.is_empty() && c.author == op),
                    mod_: c.distinguished.as_deref() == Some("moderator"),
                    likes: c.likes,
                    collapsed,
                    hidden: hidden_replies,
                    flair: c.author_flair_text.clone(),
                    stickied: c.stickied,
                    saved: c.saved,
                    new: !mine && (arrived || since.is_some_and(|s| c.created_utc > s)),
                    arrived,
                }
            }
            CRow::More { m, depth } => CItem::More { id: m.id.clone(), depth, count: m.count, cont: m.is_continue_thread(), parent: m.parent_id.clone() },
        })
        .collect()
}

/// A comment's layout cache key: its name and text (a reload may bring an edit).
pub fn laid_key(name: &str, body: &str) -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    body.hash(&mut h);
    format!("{name}:{:x}", h.finish())
}

pub fn indent(depth: u32) -> f32 {
    depth.min(10) as f32 * ui::ls(26.0).min(34.0)
}

/// The height of row `c` in a column `w` wide.
pub fn height(c: &CItem, w: f32) -> f32 {
    let ms = ui::sz(21);
    match c {
        CItem::Comment { name, text, media, depth, collapsed, .. } => {
            let x = indent(*depth) + 20.0;
            let head = ms as f32 * ui::LH;
            if *collapsed {
                return head + 2.0 * 7.0;
            }
            let w = w - x - 34.0;
            let laid = richtext::cached(&laid_key(name, text), text, w, ui::csz(25));
            7.0 + head + 2.0 + laid.h + media_boxes(media, w).1 + 9.0
        }
        CItem::More { .. } => ms as f32 * ui::LH + 14.0,
    }
}

/// The row of the parent of row `i`.
pub fn parent_row(rows: &[CItem], i: usize) -> Option<usize> {
    let depth = rows.get(i)?.depth();
    if depth == 0 {
        return None;
    }
    (0..i).rev().find(|&j| matches!(&rows[j], CItem::Comment { depth: d, .. } if *d + 1 == depth))
}

/// The next row at the same or a shallower depth (skips a thread).
pub fn next_sibling(rows: &[CItem], i: usize) -> Option<usize> {
    let depth = rows.get(i)?.depth();
    ((i + 1)..rows.len()).find(|&j| rows[j].depth() <= depth)
}

/// Votes on comment `c` (the same vote again takes it back).
pub fn vote(c: Option<CItem>, dir: i8, fx: &mut Effects<'_, RdHost>) {
    if let Some(CItem::Comment { name, likes, .. }) = c {
        let d = match (dir, likes) {
            (1, Some(true)) | (-1, Some(false)) => 0,
            _ => dir,
        };
        fx.push(Fx::App(RdFx::Vote { fullname: name, dir: d }));
    }
}

/// Saves comment `c`, or unsaves it.
pub fn save(c: Option<CItem>, fx: &mut Effects<'_, RdHost>) {
    if let Some(CItem::Comment { name, saved, .. }) = c {
        fx.push(Fx::App(RdFx::Save { fullname: name, on: !saved }));
    }
}

/// Where each of `media` goes in a column `w` wide, from the end of the text, and the height they
/// take: emotes in a line, pictures side by side when two fit.
fn media_boxes(media: &[Inline], w: f32) -> (Vec<Rect>, f32) {
    let pics = media.iter().filter(|m| !m.emote).count();
    let per_row = if pics > 1 && w >= 700.0 { 2 } else { 1 };
    let pw = ((w - PIC_GAP * (per_row as f32 - 1.0)) / per_row as f32).min(COMMENT_PIC_W);
    let per_line = (((w + PIC_GAP) / (EMOTE + PIC_GAP)) as usize).max(1);
    let emotes = media.len() - pics;
    let emotes_h = emotes.div_ceil(per_line) as f32 * (EMOTE + PIC_GAP);
    let (mut e, mut n) = (0, 0);
    let out = media
        .iter()
        .map(|m| {
            let (i, cols, cw, ch, y0) = if m.emote { (&mut e, per_line, EMOTE, EMOTE, 8.0) } else { (&mut n, per_row, pw, COMMENT_PIC_H, 8.0 + emotes_h) };
            let r = Rect::new((*i % cols) as f32 * (cw + PIC_GAP), y0 + (*i / cols) as f32 * (ch + PIC_GAP), cw, ch);
            *i += 1;
            r
        })
        .collect();
    (out, emotes_h + pics.div_ceil(per_row) as f32 * (COMMENT_PIC_H + PIC_GAP))
}

/// The links OK follows in a comment: Reddit links and web pages in its text, in order, without
/// the pictures already shown under it.
pub fn comment_links(body: &str, media: &[Inline]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for (u, _) in rd_core::markdown::links(&rd_core::markdown::parse(body)) {
        let lower = u.to_ascii_lowercase();
        let web = lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("/r/") || lower.starts_with("/u/");
        if web && !shows(media, &u) && !out.contains(&u) {
            out.push(u);
        }
    }
    out
}

/// `url` is one of `media` (by its own address, or another one of the same picture).
pub fn shows(media: &[Inline], url: &str) -> bool {
    media.iter().any(|m| m.link == url) || rd_core::media::inline_of(url).is_some_and(|i| media.iter().any(|m| m.still == i.still))
}

/// The page that shows a comment's pictures full screen (none: it has only emotes or nothing).
pub fn pictures_page(post_id: &str, author: &str, media: &[Inline]) -> Option<RdArg> {
    let items: Vec<Inline> = media.iter().filter(|m| !m.emote).cloned().collect();
    (!items.is_empty()).then(|| RdArg::Pictures { post: post_id.to_string(), title: format!("u/{author}"), items })
}

/// What OK does on an open comment.
pub enum Ok {
    /// Shows its pictures full screen.
    Pictures(RdArg),
    /// Opens its one link.
    Link(String),
    /// Lists its pictures and links to pick from.
    List,
    /// Collapses it.
    Toggle,
}

pub fn ok_action(c: &CItem, post_id: &str) -> Ok {
    let CItem::Comment { author, body, media, collapsed: false, .. } = c else { return Ok::Toggle };
    let links = comment_links(body, media);
    match (pictures_page(post_id, author, media), links.as_slice()) {
        (Some(p), []) => Ok::Pictures(p),
        (None, [url]) => Ok::Link(url.clone()),
        (None, []) => Ok::Toggle,
        _ => Ok::List,
    }
}

/// OK on comment `c` of thread `thread` (post `post_id`): its pictures or its link open, several
/// things are listed to pick from. False when it has none (OK then opens or closes the comment).
pub fn open(c: &CItem, thread: &str, post_id: &str, fx: &mut Effects<'_, RdHost>) -> bool {
    let CItem::Comment { name, .. } = c else { return false };
    match ok_action(c, post_id) {
        Ok::Pictures(p) => fx.push(Fx::Nav(NavOp::Push(p))),
        Ok::Link(url) => super::post::open_link(&url, post_id, fx),
        Ok::List => fx.push(Fx::Nav(NavOp::Present(RdArg::Menu(MenuKind::Links(thread.to_string(), name.clone()))))),
        Ok::Toggle => return false,
    }
    true
}

/// Draws one picture, GIF or emote of a comment in `r`; hidden behind a blur while `hidden`.
fn draw_media(p: Painter, m: &dyn plx_machine::machine::Measure, item: &Inline, r: Rect, hidden: bool, moving: bool, now_ms: u32) {
    let rad = if item.emote { 0.0 } else { 10.0 };
    if !item.emote {
        ui::fill(p, r, rad, [0.0, 0.0, 0.0, 0.35]);
    }
    if hidden {
        images::draw(p, images::BLUR, &item.still, r, rad, Fit::Cover, [0.6, 0.6, 0.6, 1.0]);
        return;
    }
    let mut badge = false;
    if let Some(gif) = &item.gif {
        if moving {
            if let images::Drawn::At(_) = crate::anim::draw(p, gif, r, rad, ui::WHITE) {
                return;
            }
        }
        badge = !item.emote;
    }
    match images::draw(p, images::THUMB, &item.still, r, rad, Fit::Contain, ui::WHITE) {
        images::Drawn::Loading => ui::spinner(p, now_ms, r.x + r.w / 2.0, r.y + r.h / 2.0),
        images::Drawn::Failed if !item.emote => {
            ui::text(p, "Couldn't load the picture", r.x + r.w / 2.0, r.y + r.h / 2.0 - 14.0, ui::sz(20), ui::FAINT, ui::ALIGN_CENTER, false);
        }
        _ => {}
    }
    if badge {
        common::badge(p, m, r.x + 10.0, r.y + r.h - 40.0, "GIF", common::BADGE_BG, ui::WHITE, ui::sz(18));
    }
}

/// CH▼ (`true`) / CH▲ on a comment list (Page Down / Page Up on a keyboard).
pub fn thread_key(ev: &ScreenEvent<RdHost>) -> Option<bool> {
    match ev {
        ScreenEvent::Input(InputEvent { kind: InputKind::Key { sym, wcode, edge: Edge::Down | Edge::Repeat, .. }, .. }) => plx_ui::consts::page_dir(*sym, *wcode).map(|d| d > 0),
        _ => None,
    }
}

/// The comment that keeps its place when the rows change while row `at` is being read: that
/// comment, or the one above a "load more" (whose first reply then takes its row). Its row, its
/// name and how far under it `at` is.
pub fn anchor(rows: &[CItem], at: usize) -> Option<(usize, String, usize)> {
    rows.iter().enumerate().take(at + 1).rev().find_map(|(i, r)| match r {
        CItem::Comment { name, .. } => Some((i, name.clone(), at - i)),
        _ => None,
    })
}

/// The top-level row (a comment, or "load more" at the end) after or before row `at`; from inside
/// a thread, up goes to the comment that started it.
pub fn next_top(rows: &[CItem], at: Option<usize>, forward: bool) -> Option<usize> {
    let top = |r: &CItem| matches!(r, CItem::Comment { depth: 0, .. } | CItem::More { depth: 0, .. });
    match (at, forward) {
        (None, true) => rows.iter().position(top),
        (None, false) => None,
        (Some(i), true) => rows.iter().skip(i + 1).position(top).map(|j| i + 1 + j),
        (Some(i), false) => rows.iter().take(i).rposition(top),
    }
}

/// How one row is drawn besides its data.
pub struct Look {
    /// Focused, and how far its highlight has eased in (0..1).
    pub focus: Option<f32>,
    /// A reloaded comment's fading glow (0: none).
    pub glow: f32,
    /// The comment a link pointed at.
    pub target: bool,
    /// Its pictures are blurred until revealed (a covered post in the preview).
    pub cover: bool,
    /// Its spoilers are revealed.
    pub revealed: bool,
    /// A "load more" row whose load is in flight.
    pub loading: bool,
    /// The column it is clipped to.
    pub clip: Rect,
    pub now_ms: u32,
}

/// Draws row `c` in `r`.
pub fn draw(p: Painter, m: &dyn plx_machine::machine::Measure, prefs: &Prefs, c: &CItem, r: Rect, look: &Look) {
    let ms = ui::sz(21);
    let depth = c.depth();
    let x0 = r.x + indent(depth);
    // Depth rails.
    for d in 0..depth.min(10) {
        let rx = r.x + indent(d) + 6.0;
        ui::fill(p, Rect::new(rx, r.y - 6.0, 3.0, r.h + 12.0), 1.5, ui::with_alpha(RAILS[d as usize % RAILS.len()], 0.45));
    }
    let card = Rect::new(x0, r.y, r.x + r.w - x0, r.h);
    if let Some(t) = look.focus {
        ui::fill(p, card, 14.0, ui::surface(0.05 + 0.09 * t));
        p.rring(card, 14.0, 3.0, ui::with_alpha(ui::accent(), 0.25 + 0.65 * t));
    } else {
        ui::fill(p, card, 14.0, ui::surface(0.05));
    }
    if look.glow > 0.0 {
        ui::fill(p, card, 14.0, ui::with_alpha(ui::accent(), 0.18 * look.glow));
    }
    // The comment a link pointed at stays marked.
    if look.focus.is_none() && look.target {
        ui::fill(p, card, 14.0, ui::with_alpha(ui::accent(), 0.08));
        p.rring(card, 14.0, 2.0, ui::with_alpha(ui::accent(), 0.5));
    }
    let rail = RAILS[depth as usize % RAILS.len()];
    ui::fill(p, Rect::new(card.x, card.y + 10.0, 5.0, card.h - 20.0), 2.5, rail);
    let x = card.x + 20.0;
    match c {
        CItem::Comment { name, author, body, media, text, score, score_hidden, created, op, mod_, likes, collapsed, hidden, flair, stickied, saved, new, .. } => {
            let y = card.y + 7.0;
            let mut hx = x;
            let author_col = if *mod_ {
                [0.3, 0.85, 0.45, 1.0]
            } else if *op {
                [0.45, 0.65, 1.0, 1.0]
            } else {
                [1.0, 1.0, 1.0, 0.9]
            };
            hx += ui::text_raw(p, author, hx, y, ms, author_col, ui::ALIGN_LEFT, true) + 10.0;
            let bs = (ms as f32 * 0.9) as i32;
            if *new {
                hx += common::badge(p, m, hx, y + 2.0, tr("NEW"), ui::accent(), ui::WHITE, bs) + 8.0;
            }
            if *op {
                hx += common::badge(p, m, hx, y + 2.0, "OP", [0.25, 0.45, 0.9, 1.0], ui::WHITE, bs) + 8.0;
            }
            if *mod_ {
                hx += common::badge(p, m, hx, y + 2.0, "MOD", [0.15, 0.6, 0.3, 1.0], ui::WHITE, bs) + 8.0;
            }
            if *stickied {
                hx += common::badge(p, m, hx, y + 2.0, "PINNED", [0.15, 0.6, 0.3, 1.0], ui::WHITE, bs) + 8.0;
            }
            if let (Some(fl), true) = (flair, prefs.on("show_flair")) {
                let fl: String = fl.chars().take(30).collect();
                hx += common::badge(p, m, hx, y + 2.0, &fl, [1.0, 1.0, 1.0, 0.12], ui::DIM, bs) + 8.0;
            }
            if *saved {
                let s = ms as f32 * 1.05;
                ui::icon::draw(p, Icon::Star, Rect::new(hx, y + ms as f32 * 0.12, s, s), common::SAVED_STAR, true);
                hx += s + 8.0;
            }
            let mut meta = Vec::new();
            if prefs.on("show_scores") {
                meta.push(if *score_hidden { "\u{2022} points".to_string() } else { format!("{} points", common::short_count(*score)) });
            }
            meta.push(rd_core::listing::age(*created, rd_core::now_secs() as i64));
            if *collapsed && *hidden > 0 {
                meta.push(format!("+{hidden} hidden"));
            }
            let col = match likes {
                Some(true) => ui::UPVOTE,
                Some(false) => ui::DOWNVOTE,
                None => ui::FAINT,
            };
            ui::text_cut(p, m, &meta.join("  \u{b7}  "), hx + 6.0, y, card.x + card.w - hx - 20.0, ms, col, ui::ALIGN_LEFT, false);
            if !*collapsed {
                // The same width `height` laid it out at.
                let w = r.x + r.w - x - 34.0;
                let laid = richtext::cached(&laid_key(name, text), text, w, ui::csz(25));
                let ty = y + ms as f32 * ui::LH + 2.0;
                richtext::draw(p, &laid, x, ty, look.clip, [0.93, 0.93, 0.95, 1.0], look.revealed);
                // Its pictures, under the text; not before its spoilers are revealed.
                let hidden = (body.contains(">!") || look.cover) && !look.revealed;
                for (item, b) in media.iter().zip(media_boxes(media, w).0) {
                    let b = Rect::new(x + b.x, ty + laid.h + b.y, b.w, b.h);
                    if b.y < look.clip.y + look.clip.h && b.y + b.h > look.clip.y {
                        draw_media(p, m, item, b, hidden, prefs.on("move_gifs"), look.now_ms);
                    }
                }
            }
        }
        CItem::More { count, cont, .. } => {
            let label = if look.loading {
                "Loading\u{2026}".to_string()
            } else if *cont {
                "Continue this thread \u{203a}".to_string()
            } else if *count > 0 {
                format!("Load {} more {}", count, if *count == 1 { "reply" } else { "replies" })
            } else {
                "Load more replies".to_string()
            };
            ui::text_raw(p, &label, x, card.y + 7.0, ms, ui::accent(), ui::ALIGN_LEFT, true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_ok_follows() {
        let body = "See [the article](https://example.com/story) and \
                    https://www.reddit.com/r/rust/comments/abc123/title/ and /r/pics, \
                    plus https://i.redd.it/abcdef.jpg and [the article](https://example.com/story) again.";
        let media = rd_core::media::inline_media(body, &[]);
        assert_eq!(media.len(), 1);
        assert_eq!(
            comment_links(body, &media),
            vec!["https://example.com/story".to_string(), "https://www.reddit.com/r/rust/comments/abc123/title/".to_string(), "https://www.reddit.com/r/pics".to_string()]
        );
        assert!(comment_links("no links here", &[]).is_empty());
    }

    #[test]
    fn channel_keys_step_over_replies() {
        let more = |depth| CItem::More { id: String::new(), count: 1, depth, cont: false, parent: String::new() };
        // Two threads and the "load more" at the end.
        let rows = [more(0), more(1), more(2), more(0), more(1), more(0)];
        let go = |at, fwd| next_top(&rows, at, fwd);
        assert_eq!((go(None, true), go(Some(0), true), go(Some(1), true), go(Some(4), true), go(Some(5), true)), (Some(0), Some(3), Some(3), Some(5), None));
        assert_eq!((go(Some(5), false), go(Some(4), false), go(Some(3), false), go(Some(0), false), go(None, false)), (Some(3), Some(3), Some(0), None, None));
    }

    #[test]
    fn media_boxes_fit_the_column() {
        let pic = rd_core::media::inline_of("https://i.redd.it/a.jpg").unwrap();
        let emote = Inline { emote: true, ..pic.clone() };
        let (r, h) = media_boxes(&[pic.clone(), emote, pic.clone(), pic.clone()], 1000.0);
        assert_eq!(h, EMOTE + PIC_GAP + 2.0 * (COMMENT_PIC_H + PIC_GAP));
        assert!(r[0].y > r[1].y + r[1].h, "emotes come first");
        assert_eq!(r[0].y, r[2].y, "two side by side");
        assert!(r[2].x + r[2].w <= 1000.0 && r[3].y > r[0].y);
        assert_eq!(media_boxes(&[pic.clone(), pic], 400.0).0[1].x, 0.0, "a narrow column stacks them");
        assert_eq!(media_boxes(&[], 400.0).1, 0.0);
    }
}
