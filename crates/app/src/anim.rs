//! Moving GIFs. Each one on screen has a worker that downloads the file once and decodes it frame
//! by frame, holding a single picture (a long GIF decoded whole would not fit the TV's memory).
//! The worker makes the next frame only once the last one was drawn: a GIF scrolled away, covered
//! or in the background stops by itself, and [`prepare`] drops it after a while.

use crate::images::Drawn;
use plx_ui::{Painter, Rect};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::io::Read;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

/// GIFs moving at once; more stay stills until one leaves the screen.
const MAX_RUNNING: usize = 6;
const MAX_BYTES: usize = 16 * 1024 * 1024;
/// What the files and canvases of all of them may take; one that does not fit stays a still.
const BUDGET: usize = 40 * 1024 * 1024;
/// The longest side a frame is shown at.
const MAX_SIDE: u32 = 800;
const KEEP: Duration = Duration::from_secs(8);

#[derive(Default)]
struct Shared {
    /// The next frame to show: width, height, RGBA.
    frame: Mutex<Option<(u32, u32, Vec<u8>)>>,
    /// The frame made last has been on screen.
    shown: AtomicBool,
    failed: AtomicBool,
    stop: AtomicBool,
}

struct Anim {
    sh: Arc<Shared>,
    tex: u32,
    w: f32,
    h: f32,
    last: Instant,
    /// The [`FRAME`] it was drawn in last.
    drawn: u32,
}

/// Memory a GIF holds, out of [`BUDGET`].
struct Held(usize);
static HELD: AtomicUsize = AtomicUsize::new(0);

impl Held {
    fn grow(&mut self, n: usize) -> bool {
        self.0 += n;
        HELD.fetch_add(n, Relaxed) + n <= BUDGET
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        HELD.fetch_sub(self.0, Relaxed);
    }
}

thread_local! {
    static ANIMS: RefCell<HashMap<String, Anim>> = RefCell::new(HashMap::new());
    /// Counts the frames drawn: a GIF the last ones left out is off the screen.
    static FRAME: Cell<u32> = const { Cell::new(0) };
    /// A GIF on screen found every place taken.
    static WANTED: Cell<bool> = const { Cell::new(false) };
}

/// Draws GIF `url` inside `r`, centred. `Loading` until its first frame is here (the caller shows
/// a still), `Failed` when it cannot be shown moving.
pub fn draw(p: Painter, url: &str, r: Rect, rad: f32, tint: [f32; 4]) -> Drawn {
    ANIMS.with_borrow_mut(|all| {
        if !all.contains_key(url) {
            if all.len() >= MAX_RUNNING {
                WANTED.set(true);
                return Drawn::Loading;
            }
            let sh = Arc::new(Shared::default());
            let (s, u) = (sh.clone(), url.to_string());
            if plx_base::task::spawn("gif", move || run(&s, &u)).is_none() {
                return Drawn::Failed;
            }
            all.insert(url.to_string(), Anim { sh, tex: 0, w: 1.0, h: 1.0, last: Instant::now(), drawn: 0 });
        }
        let Some(a) = all.get_mut(url) else { return Drawn::Failed };
        a.last = Instant::now();
        a.drawn = FRAME.get();
        if a.tex == 0 {
            return if a.sh.failed.load(Relaxed) { Drawn::Failed } else { Drawn::Loading };
        }
        let k = (r.w / a.w).min(r.h / a.h);
        let d = Rect::new(r.x + (r.w - a.w * k) / 2.0, r.y + (r.h - a.h * k) / 2.0, a.w * k, a.h * k);
        p.tex(a.tex, d, rad, tint);
        if a.sh.frame.lock().unwrap().is_none() {
            a.sh.shown.store(true, Relaxed);
        }
        Drawn::At(d)
    })
}

/// The size of a GIF on screen, once its first frame is here.
pub fn size_of(url: &str) -> Option<(f32, f32)> {
    ANIMS.with_borrow(|all| all.get(url).filter(|a| a.tex != 0).map(|a| (a.w, a.h)))
}

/// Every frame, with the GL context: uploads the new frames, drops GIFs not drawn for a while (at
/// once when others wait for their place).
pub fn prepare() {
    ANIMS.with_borrow_mut(|all| {
        let wanted = WANTED.take();
        let frame = FRAME.get().wrapping_add(1);
        FRAME.set(frame);
        all.retain(|_, a| {
            if frame.wrapping_sub(a.drawn) > 2 && (wanted || a.last.elapsed() > KEEP) {
                a.sh.stop.store(true, Relaxed);
                plx_gfx::gfx::delete_tex(a.tex);
                return false;
            }
            let next = a.sh.frame.lock().unwrap().take();
            if let Some((w, h, px)) = next {
                a.tex = plx_gfx::gfx::upload_rgba(a.tex, w as i32, h as i32, px.as_ptr());
                (a.w, a.h) = (w as f32, h as f32);
            }
            true
        });
    });
}

fn run(sh: &Shared, url: &str) {
    let mut held = Held(0);
    let ok = fetch(sh, url, &mut held).is_some_and(|bytes| play(sh, &bytes, &mut held));
    if !ok && !sh.stop.load(Relaxed) {
        crate::log(&format!("gif: cannot show {url}"));
        sh.failed.store(true, Relaxed);
        plx_machine::present::wake_from_worker();
    }
}

fn fetch(sh: &Shared, url: &str, held: &mut Held) -> Option<Vec<u8>> {
    static HTTP: LazyLock<reqwest::blocking::Client> = LazyLock::new(rd_core::session::http_client);
    let get = |u: &str| HTTP.get(u).header("User-Agent", "Mozilla/5.0 (rdtnative)").send().ok()?.error_for_status().ok();
    // GIPHY has no downsized copy of a GIF that is small as it is.
    let mut r = get(url).or_else(|| get(&url.strip_suffix("giphy-downsized.gif").map(|u| format!("{u}giphy.gif"))?))?;
    let mut out = Vec::new();
    let mut part = vec![0; 64 * 1024];
    loop {
        let n = r.read(&mut part).ok()?;
        if n == 0 {
            return Some(out);
        }
        // Gone from the screen meanwhile, or too big.
        if sh.stop.load(Relaxed) || out.len() + n > MAX_BYTES || !held.grow(n) {
            return None;
        }
        out.extend_from_slice(&part[..n]);
    }
}

/// Plays the GIF in `bytes` round and round until told to stop. False when not one frame decodes.
fn play(sh: &Shared, bytes: &[u8], held: &mut Held) -> bool {
    let mut any = false;
    // The canvas, a copy to go back to, and the frame on its way to the screen.
    match Frames::new(bytes) {
        Some(f) if held.grow(f.canvas.len() * 2 + (MAX_SIDE * MAX_SIDE * 4) as usize) => {}
        _ => return false,
    }
    loop {
        let mut frames = 0;
        let Some(mut dec) = Frames::new(bytes) else { return any };
        while let Some((w, h, px, delay)) = dec.next() {
            if sh.stop.load(Relaxed) {
                return true;
            }
            let made = Instant::now();
            sh.shown.store(false, Relaxed);
            *sh.frame.lock().unwrap() = Some((w, h, px));
            plx_machine::present::wake_from_worker();
            any = true;
            frames += 1;
            while !sh.shown.load(Relaxed) || made.elapsed() < delay {
                if sh.stop.load(Relaxed) {
                    return true;
                }
                let left = delay.saturating_sub(made.elapsed());
                std::thread::sleep(left.clamp(Duration::from_millis(4), Duration::from_millis(40)));
            }
        }
        // A still saved as a GIF, or one that breaks off at once.
        if frames <= 1 {
            return any;
        }
    }
}

/// A GIF's frames as whole pictures: each drawn over what the ones before it left.
struct Frames<'a> {
    dec: gif::Decoder<&'a [u8]>,
    w: usize,
    h: usize,
    canvas: Vec<u8>,
    /// What the next frame starts from, when the last one asked for it.
    undo: Undo,
}

enum Undo {
    Keep,
    Clear(usize, usize, usize, usize),
    Back(Vec<u8>),
}

impl<'a> Frames<'a> {
    fn new(bytes: &'a [u8]) -> Option<Self> {
        let mut o = gif::DecodeOptions::new();
        o.set_color_output(gif::ColorOutput::RGBA);
        let dec = o.read_info(bytes).ok()?;
        let (w, h) = (dec.width() as usize, dec.height() as usize);
        if w == 0 || h == 0 || w * h > 2_100_000 {
            return None;
        }
        Some(Frames { dec, w, h, canvas: vec![0; w * h * 4], undo: Undo::Keep })
    }

    fn next(&mut self) -> Option<(u32, u32, Vec<u8>, Duration)> {
        match std::mem::replace(&mut self.undo, Undo::Keep) {
            Undo::Keep => {}
            Undo::Clear(x, y, w, h) => {
                for row in y..y + h {
                    let i = (row * self.w + x) * 4;
                    self.canvas[i..i + w * 4].fill(0);
                }
            }
            Undo::Back(c) => self.canvas = c,
        }
        let f = self.dec.read_next_frame().ok()??;
        let (fx, fy, fw, fh) = (f.left as usize, f.top as usize, f.width as usize, f.height as usize);
        // A frame may stick out of the picture.
        let (cw, ch) = (fw.min(self.w.saturating_sub(fx)), fh.min(self.h.saturating_sub(fy)));
        self.undo = match f.dispose {
            gif::DisposalMethod::Background if cw > 0 => Undo::Clear(fx, fy, cw, ch),
            gif::DisposalMethod::Previous => Undo::Back(self.canvas.clone()),
            _ => Undo::Keep,
        };
        if cw > 0 {
            for y in 0..ch {
                let src = &f.buffer[y * fw * 4..][..cw * 4];
                let dst = &mut self.canvas[((fy + y) * self.w + fx) * 4..][..cw * 4];
                for (d, s) in dst.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
                    if s[3] != 0 {
                        d.copy_from_slice(s);
                    }
                }
            }
        }
        // As browsers do: a frame time of 0 or 10 ms means 100 ms.
        let ms = if f.delay <= 1 { 100 } else { f.delay as u64 * 10 };
        let (w, h) = (self.w as u32, self.h as u32);
        let (w, h, px) = crate::images::shrunk(w, h, &self.canvas, (MAX_SIDE, MAX_SIDE)).unwrap_or_else(|| (w, h, self.canvas.clone()));
        Some((w, h, px, Duration::from_millis(ms)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gif2(dispose: gif::DisposalMethod) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut e = gif::Encoder::new(&mut out, 2, 1, &[255, 0, 0, 0, 0, 255]).unwrap();
            let f = |left, w, px: Vec<u8>, dispose| gif::Frame { left, width: w, height: 1, buffer: px.into(), dispose, delay: 0, ..Default::default() };
            e.write_frame(&f(0, 2, vec![0, 0], gif::DisposalMethod::Keep)).unwrap();
            e.write_frame(&f(0, 1, vec![1], dispose)).unwrap();
            e.write_frame(&f(1, 1, vec![1], gif::DisposalMethod::Keep)).unwrap();
        }
        out
    }

    #[test]
    fn frames_build_on_each_other() {
        const R: [u8; 4] = [255, 0, 0, 255];
        const B: [u8; 4] = [0, 0, 255, 255];
        for (dispose, last) in [
            (gif::DisposalMethod::Keep, [B, B]),
            (gif::DisposalMethod::Previous, [R, B]),
            (gif::DisposalMethod::Background, [[0; 4], B]),
        ] {
            let bytes = gif2(dispose);
            let mut f = Frames::new(&bytes).unwrap();
            assert_eq!(f.next().unwrap().2, [R, R].concat());
            let two = f.next().unwrap();
            assert_eq!((two.2, two.3), ([B, R].concat(), Duration::from_millis(100)));
            assert_eq!(f.next().unwrap().2, last.concat());
            assert!(f.next().is_none());
        }
        assert!(Frames::new(b"not a gif").is_none());
    }
}
