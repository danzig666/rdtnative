//! What the page program sends (`native/lwv/src/wire.hpp`): `[u32 type][u32 length][bytes]`, little-endian,
//! in screen pixels of the document. Frames become ready-made vertices here, on the reading thread.

use serde_json::Value;

/// Bytes of one vertex: position, texture (or box-local) coordinates, shape, colour.
pub const STRIDE: usize = 36;
/// Rectangles drawn by one call at most: what is off the screen is left out by whole calls.
const CHUNK: usize = 256;
/// The largest message taken (a 4096 x 4096 picture and its header).
pub const MAX: usize = 4096 * 4096 * 4 + 64;

const HEAD: usize = 20;
const STICK: usize = 52;
const QUAD: usize = 60;

/// What a rectangle scrolls with.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Anchor {
    Page,
    /// `position: fixed`: it stays on the screen.
    Fixed,
    /// The `position: sticky` box of this index.
    Stick(usize),
}

impl Anchor {
    fn from(v: i32, sticks: usize) -> Self {
        match v {
            -2 => Anchor::Fixed,
            v if v >= 0 && (v as usize) < sticks => Anchor::Stick(v as usize),
            _ => Anchor::Page,
        }
    }
}

/// Consecutive rectangles drawn together.
#[derive(Debug)]
pub struct Run {
    pub anchor: Anchor,
    /// The picture they show (0: none).
    pub image: u32,
    pub first: usize,
    pub count: usize,
    /// Where they are, top and bottom.
    pub y: (f32, f32),
}

/// A sticky box (`[x, y, w, h]` each) and the insets that hold it (left, top, right, bottom; NaN: none).
#[derive(Debug, Clone)]
pub struct Stick {
    pub at: [f32; 4],
    pub limit: [f32; 4],
    pub inset: [f32; 4],
    pub parent: i32,
}

#[derive(Default)]
pub struct Frame {
    pub width: f32,
    pub height: f32,
    pub background: [u8; 4],
    pub sticks: Vec<Stick>,
    pub vertices: Vec<u8>,
    pub runs: Vec<Run>,
}

pub enum Msg {
    Event(Value),
    /// The letters' texture starts empty again.
    AtlasClear,
    Atlas { x: u32, y: u32, w: u32, h: u32, alpha: Vec<u8> },
    Image { id: u32, w: u32, h: u32, rgba: Vec<u8> },
    Drop(Vec<u32>),
    Frame(Frame),
    /// Pictures sent again (canvases) are to be shown.
    Commit,
}

fn u(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}
fn f(b: &[u8], at: usize) -> f32 {
    f32::from_bits(u(b, at))
}
fn four(b: &[u8], at: usize) -> [f32; 4] {
    [f(b, at), f(b, at + 4), f(b, at + 8), f(b, at + 12)]
}

/// One message; `None` when it is not what it says it is.
pub fn parse(kind: u32, mut b: Vec<u8>) -> Option<Msg> {
    match kind {
        1 => serde_json::from_str(&String::from_utf8_lossy(&b)).ok().map(Msg::Event),
        2 if b.len() >= 16 => {
            let (x, y, w, h) = (u(&b, 0), u(&b, 4), u(&b, 8), u(&b, 12));
            if w == 0 {
                return Some(Msg::AtlasClear);
            }
            let inside = w <= super::gl::ATLAS && h <= super::gl::ATLAS && x <= super::gl::ATLAS - w && y <= super::gl::ATLAS - h;
            (inside && b.len() == 16 + (w * h) as usize).then(|| Msg::Atlas { x, y, w, h, alpha: b.split_off(16) })
        }
        3 if b.len() >= 12 => {
            let (id, w, h) = (u(&b, 0), u(&b, 4), u(&b, 8));
            let right = id != 0 && (1..=4096).contains(&w) && (1..=4096).contains(&h) && b.len() == 12 + (w * h * 4) as usize;
            right.then(|| Msg::Image { id, w, h, rgba: b.split_off(12) })
        }
        4 => Some(Msg::Drop(b.chunks_exact(4).map(|c| u(c, 0)).collect())),
        5 => frame(&b).map(Msg::Frame),
        6 => Some(Msg::Commit),
        _ => None,
    }
}

fn frame(b: &[u8]) -> Option<Frame> {
    if b.len() < HEAD {
        return None;
    }
    let (sticks, quads) = (u(b, 12) as usize, u(b, 16) as usize);
    let from = HEAD.checked_add(sticks.checked_mul(STICK)?)?;
    if b.len() != from.checked_add(quads.checked_mul(QUAD)?)? {
        return None;
    }
    let mut out = Frame { width: f(b, 0), height: f(b, 4), background: [b[8], b[9], b[10], b[11]], ..Default::default() };
    for s in b[HEAD..from].chunks_exact(STICK) {
        out.sticks.push(Stick { at: four(s, 0), limit: four(s, 16), inset: four(s, 32), parent: u(s, 48) as i32 });
    }
    out.vertices.reserve_exact(quads * 4 * STRIDE);
    for (i, q) in b[from..].chunks_exact(QUAD).enumerate() {
        let (top, bottom) = (f(q, 4), f(q, 12));
        let anchor = Anchor::from(u(q, 52) as i32, sticks);
        let image = u(q, 56);
        // x and texture x from the left or right edge, y from the top or bottom one.
        for (cx, cy) in [(0, 4), (8, 4), (0, 12), (8, 12)] {
            for at in [cx, cy, cx + 16, cy + 16] {
                out.vertices.extend_from_slice(&q[at..at + 4]);
            }
            out.vertices.extend_from_slice(&q[32..52]);
        }
        match out.runs.last_mut() {
            Some(r) if r.anchor == anchor && r.count < CHUNK && (image == 0 || r.image == 0 || r.image == image) => {
                r.count += 1;
                r.image = r.image.max(image);
                r.y = (r.y.0.min(top), r.y.1.max(bottom));
            }
            _ => out.runs.push(Run { anchor, image, first: i, count: 1, y: (top, bottom) }),
        }
    }
    Some(out)
}

/// How far each sticky box is moved with the page scrolled to `view` (`[x, y, w, h]`): to stay inside the
/// view's insets, never out of its limit (Lightwebview's `sticky_shifts`).
pub fn shifts(sticks: &[Stick], view: [f32; 4]) -> Vec<[f32; 2]> {
    let along = |at: f32, size: f32, from: f32, room: f32, start: f32, end: f32, view: f32, span: f32| {
        let mut d = 0f32;
        if !end.is_nan() {
            d = d.min((view + span - end - (at + size)).max((from - at).min(0.0)));
        }
        if !start.is_nan() {
            d = d.max((view + start - at).min((from + room - (at + size)).max(0.0)));
        }
        d
    };
    let mut out: Vec<[f32; 2]> = Vec::with_capacity(sticks.len());
    for s in sticks {
        let up = usize::try_from(s.parent).ok().and_then(|p| out.get(p).copied()).unwrap_or([0.0; 2]);
        let one = |i: usize| up[i] + along(s.at[i] + up[i], s.at[i + 2], s.limit[i] + up[i], s.limit[i + 2], s.inset[i], s.inset[i + 2], view[i], view[i + 2]);
        out.push([one(0), one(1)]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quad(y0: f32, y1: f32, anchor: i32, image: u32) -> Vec<u8> {
        let mut q = Vec::new();
        for v in [10.0, y0, 20.0, y1, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0f32] {
            q.extend(v.to_le_bytes());
        }
        q.extend([1, 2, 3, 4]);
        q.extend(anchor.to_le_bytes());
        q.extend(image.to_le_bytes());
        q
    }

    fn message(sticks: u32, quads: &[Vec<u8>]) -> Vec<u8> {
        let mut b = Vec::new();
        b.extend(1920f32.to_le_bytes());
        b.extend(5000f32.to_le_bytes());
        b.extend([255, 254, 253, 255]);
        b.extend(sticks.to_le_bytes());
        b.extend((quads.len() as u32).to_le_bytes());
        b.extend(vec![0u8; sticks as usize * STICK]);
        b.extend(quads.concat());
        b
    }

    #[test]
    fn a_frame_becomes_vertices_and_runs() {
        let b = message(1, &[quad(0.0, 5.0, -1, 0), quad(5.0, 30.0, -1, 7), quad(1.0, 2.0, -1, 0), quad(1.0, 2.0, -1, 8), quad(3.0, 4.0, -2, 0), quad(3.0, 4.0, 0, 0), quad(3.0, 4.0, 9, 0)]);
        let Some(Msg::Frame(f)) = parse(5, b) else { panic!("not a frame") };
        assert_eq!((f.width, f.height, f.background), (1920.0, 5000.0, [255, 254, 253, 255]));
        assert_eq!(f.vertices.len(), 7 * 4 * STRIDE);
        let runs: Vec<_> = f.runs.iter().map(|r| (r.anchor, r.image, r.first, r.count)).collect();
        // A stick that is not there scrolls with the page.
        assert_eq!(runs, [(Anchor::Page, 7, 0, 3), (Anchor::Page, 8, 3, 1), (Anchor::Fixed, 0, 4, 1), (Anchor::Stick(0), 0, 5, 1), (Anchor::Page, 0, 6, 1)]);
        assert_eq!(f.runs[0].y, (0.0, 30.0));
        // The last corner of the first one: right, bottom, and the texture's.
        let v = &f.vertices[3 * STRIDE..4 * STRIDE];
        assert_eq!((four(v, 0), four(v, 16)), ([20.0, 5.0, 3.0, 4.0], [5.0, 6.0, 7.0, 8.0]));
        assert_eq!(v[32..], [1, 2, 3, 4]);
    }

    #[test]
    fn what_is_cut_short_or_lies_is_refused() {
        let mut b = message(0, &[quad(0.0, 1.0, -1, 0)]);
        b.pop();
        assert!(parse(5, b).is_none());
        let mut b = message(0, &[]);
        b[16..20].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(parse(5, b).is_none());
        let words = |v: &[u32]| v.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<u8>>();
        assert!(parse(3, words(&[1, 70000, 70000, 0])).is_none());
        assert!(parse(3, words(&[1, 1, 1, 0])).is_some());
        assert!(parse(2, words(&[2047, 0, 2, 2, 0])).is_none());
        assert!(parse(2, words(&[u32::MAX, 0, 2, 2, 0])).is_none());
        assert!(matches!(parse(2, words(&[0, 0, 0, 0])), Some(Msg::AtlasClear)));
        assert!(parse(99, Vec::new()).is_none());
    }

    #[test]
    fn long_runs_are_cut_for_culling() {
        let b = message(0, &vec![quad(0.0, 1.0, -1, 0); CHUNK * 2 + 1]);
        let Some(Msg::Frame(f)) = parse(5, b) else { panic!("not a frame") };
        assert_eq!(f.runs.iter().map(|r| r.count).collect::<Vec<_>>(), [CHUNK, CHUNK, 1]);
    }

    #[test]
    fn a_sticky_header_follows_until_its_section_ends() {
        let n = f32::NAN;
        let s = [Stick { at: [0.0, 100.0, 500.0, 50.0], limit: [0.0, 100.0, 500.0, 1000.0], inset: [n, 10.0, n, n], parent: -1 }];
        let at = |y: f32| shifts(&s, [0.0, y, 1920.0, 1080.0])[0];
        assert_eq!(at(0.0), [0.0, 0.0]);
        assert_eq!(at(300.0), [0.0, 210.0]);
        assert_eq!(at(3000.0), [0.0, 950.0]);
    }
}
