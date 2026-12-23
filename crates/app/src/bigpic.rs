//! Pictures too big to unpack whole on a TV: a JPEG is decoded at a half, quarter or eighth of
//! its size, a PNG row by row, and both are averaged down to the wanted size as the rows come.
//! Other formats (and interlaced PNGs) are unpacked whole, up to a limit.

use std::io::Cursor;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::Mutex;

/// Pictures over this many pixels are decoded here (16 MB as RGBA).
const BIG: u64 = 4_000_000;
/// The most pixels taken on at all.
const MAX_PIXELS: u64 = 120_000_000;
/// A progressive JPEG keeps up to 6 bytes a pixel until its last scan.
const MAX_PROGRESSIVE: u64 = 30_000_000;
/// What a format that must be unpacked whole may take.
const MAX_WHOLE: u64 = 64 * 1024 * 1024;

/// One at a time: the workers together must not fill the TV's memory.
static ONE: Mutex<()> = Mutex::new(());

pub type Rgba = (u32, u32, Vec<u8>);

/// `data` decoded to fit `max` when it is a big picture; `None` when it is not (decode it as
/// usual), `Some(Err)` when it cannot be shown.
pub fn decode(data: &[u8], max: (u32, u32)) -> Option<Result<Rgba, String>> {
    let rdr = image::ImageReader::new(Cursor::new(data)).with_guessed_format().ok()?;
    let format = rdr.format()?;
    let (w, h) = rdr.into_dimensions().ok()?;
    let pixels = w as u64 * h as u64;
    if pixels <= BIG && w <= 4096 && h <= 4096 {
        return None;
    }
    Some(shrink(data, format, (w, h), Shrink::new((w, h), fit(w, h, max))).and_then(Shrink::done))
}

/// How many rows a strip of a tall picture has (the last one may have fewer).
pub const STRIP_H: u32 = 512;
/// A tall picture's strips are at most this wide.
const TALL_W: u32 = 1600;
/// The most pixels a tall picture is unpacked to at once, and all its strips have together.
const TALL_PIXELS: u64 = 24_000_000;

/// A tall picture cut into strips of [`STRIP_H`] rows, each a JPEG: sharp at reading size without
/// ever being in memory whole as pixels to draw.
pub struct Strips {
    pub w: u32,
    pub h: u32,
    pub jpegs: Vec<Vec<u8>>,
}

/// `data` as strips, however small the file is.
pub fn strips(data: &[u8]) -> Result<Strips, String> {
    let rdr = image::ImageReader::new(Cursor::new(data)).with_guessed_format().map_err(|e| e.to_string())?;
    let format = rdr.format().ok_or("not a picture")?;
    let (w, h) = rdr.into_dimensions().map_err(|e| e.to_string())?;
    // A JPEG is unpacked at the smallest of 1/1, 1/2, 1/4 and 1/8 that is not below what is asked.
    let cap = [1u32, 2, 4, 8].into_iter().find(|d| w.div_ceil(*d) as u64 * h.div_ceil(*d) as u64 <= TALL_PIXELS).unwrap_or(8);
    let to = fit(w, h, (TALL_W.min((w / cap).max(1)), u16::MAX as u32));
    let mut s = Shrink::new((w, h), to);
    s.strips = Some(Vec::new());
    let s = shrink(data, format, (w, h), s)?;
    if s.rows != s.to.1 {
        return Err("cut short".into());
    }
    let (w, h) = s.to;
    let mut s = s;
    s.cut()?;
    Ok(Strips { w, h, jpegs: s.strips.unwrap_or_default() })
}

/// Decodes `data` into `s`.
fn shrink(data: &[u8], format: image::ImageFormat, (w, h): (u32, u32), s: Shrink) -> Result<Shrink, String> {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    if w as u64 * h as u64 > MAX_PIXELS || w.max(h) > u16::MAX as u32 {
        return Err(format!("{w}x{h} is too big"));
    }
    catch_unwind(AssertUnwindSafe(|| match format {
        image::ImageFormat::Jpeg => jpeg(data, s),
        image::ImageFormat::Png => png(data, s),
        _ => whole(data, s),
    }))
    .unwrap_or_else(|_| Err("the decoder panicked".into()))
    .map_err(|e| format!("{w}x{h} {format:?}: {e}"))
}

/// `w` x `h` made to fit `max`, never larger.
fn fit(w: u32, h: u32, max: (u32, u32)) -> (u32, u32) {
    let k = (max.0 as f64 / w as f64).min(max.1 as f64 / h as f64).min(1.0);
    (((w as f64 * k).round() as u32).max(1), ((h as f64 * k).round() as u32).max(1))
}

fn jpeg(data: &[u8], mut s: Shrink) -> Result<Shrink, String> {
    let to = s.to;
    use jpeg_decoder::{CodingProcess, PixelFormat};
    let mut d = jpeg_decoder::Decoder::new(Cursor::new(data));
    d.read_info().map_err(|e| e.to_string())?;
    let info = d.info().ok_or("no header")?;
    if info.coding_process == CodingProcess::DctProgressive && info.width as u64 * info.height as u64 > MAX_PROGRESSIVE {
        return Err("too big for a progressive JPEG".into());
    }
    let ch = match info.pixel_format {
        PixelFormat::L8 => 1,
        PixelFormat::RGB24 => 3,
        _ => return whole(data, s),
    };
    let (w, h) = d.scale(to.0.min(u16::MAX as u32) as u16, to.1.min(u16::MAX as u32) as u16).map_err(|e| e.to_string())?;
    let px = d.decode().map_err(|e| e.to_string())?;
    // The eighth may still be larger than asked for, never smaller.
    s.resize((w as u32, h as u32), (to.0.min(w as u32), to.1.min(h as u32)));
    px.chunks_exact(w as usize * ch).try_for_each(|r| s.row(r, ch))?;
    Ok(s)
}

fn png(data: &[u8], mut s: Shrink) -> Result<Shrink, String> {
    let mut d = png::Decoder::new(Cursor::new(data));
    d.set_transformations(png::Transformations::normalize_to_color8());
    let mut r = d.read_info().map_err(|e| e.to_string())?;
    if r.info().interlaced {
        return whole(data, s);
    }
    let ch = r.output_color_type().0.samples();
    while let Some(row) = r.next_row().map_err(|e| e.to_string())? {
        s.row(row.data(), ch)?;
    }
    Ok(s)
}

fn whole(data: &[u8], mut s: Shrink) -> Result<Shrink, String> {
    let mut rdr = image::ImageReader::new(Cursor::new(data)).with_guessed_format().map_err(|e| e.to_string())?;
    let mut l = image::Limits::default();
    l.max_alloc = Some(MAX_WHOLE);
    rdr.limits(l);
    let img = rdr.decode().map_err(|e| e.to_string())?;
    let w = img.width();
    let img = match img {
        i @ (image::DynamicImage::ImageRgb8(_) | image::DynamicImage::ImageRgba8(_)) => i,
        i => image::DynamicImage::ImageRgba8(i.into_rgba8()),
    };
    let ch = img.color().channel_count() as usize;
    img.as_bytes().chunks_exact(w as usize * ch).try_for_each(|r| s.row(r, ch))?;
    Ok(s)
}

/// Averages rows down to a smaller picture as they come. A source pixel is `to` units long and a
/// result pixel `from` units, so each one's share is a whole number.
struct Shrink {
    from: (u32, u32),
    to: (u32, u32),
    /// The row, narrowed (8.8 fixed point).
    line: Vec<u32>,
    /// The result row being summed, how much of it is in, and the rows done.
    sum: Vec<u32>,
    filled: u32,
    rows: u32,
    out: Vec<u8>,
    /// Cut into strips as the rows come (`out` holds the one being filled).
    strips: Option<Vec<Vec<u8>>>,
}

impl Shrink {
    /// `to` must not be larger than `from`.
    fn new(from: (u32, u32), to: (u32, u32)) -> Self {
        let n = to.0 as usize * 4;
        Shrink { from, to, line: vec![0; n], sum: vec![0; n], filled: 0, rows: 0, out: Vec::new(), strips: None }
    }

    /// Other sizes than it was made for (a JPEG unpacked smaller), before the first row.
    fn resize(&mut self, from: (u32, u32), to: (u32, u32)) {
        *self = Shrink { strips: self.strips.take(), ..Shrink::new(from, to) };
    }

    /// The rows since the last cut as a strip.
    fn cut(&mut self) -> Result<(), String> {
        let Some(strips) = self.strips.as_mut().filter(|_| !self.out.is_empty()) else { return Ok(()) };
        // JPEG has no alpha: over black, as the full screen shows it.
        let rgb: Vec<u8> = self.out.chunks_exact(4).flat_map(|p| [0, 1, 2].map(|i| (p[i] as u32 * p[3] as u32 / 255) as u8)).collect();
        let mut jpeg = Vec::new();
        let h = (self.out.len() / 4) as u32 / self.to.0;
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 92)
            .encode(&rgb, self.to.0, h, image::ExtendedColorType::Rgb8)
            .map_err(|e| e.to_string())?;
        strips.push(jpeg);
        self.out.clear();
        Ok(())
    }

    /// The next row, of `ch` channels: grey, grey + alpha, RGB or RGBA.
    fn row(&mut self, src: &[u8], ch: usize) -> Result<(), String> {
        let (fw, tw) = (self.from.0, self.to.0);
        let (mut x, mut have, mut acc) = (0usize, 0u32, [0u32; 4]);
        for p in src.chunks_exact(ch) {
            let c = match *p {
                [l] => [l, l, l, 255],
                [l, a] => [l, l, l, a],
                [r, g, b] => [r, g, b, 255],
                _ => [p[0], p[1], p[2], p[3]],
            };
            let mut left = tw;
            while left > 0 {
                let take = left.min(fw - have);
                (0..4).for_each(|i| acc[i] += c[i] as u32 * take);
                have += take;
                left -= take;
                if have == fw {
                    (0..4).for_each(|i| self.line[x * 4 + i] = ((acc[i] as u64 * 256) / fw as u64) as u32);
                    (x, have, acc) = (x + 1, 0, [0; 4]);
                }
            }
        }
        let fh = self.from.1;
        let mut left = self.to.1;
        while left > 0 {
            let take = left.min(fh - self.filled);
            self.sum.iter_mut().zip(&self.line).for_each(|(s, l)| *s += l * take);
            self.filled += take;
            left -= take;
            if self.filled == fh {
                self.out.extend(self.sum.iter().map(|s| ((s / fh + 128) >> 8).min(255) as u8));
                self.sum.fill(0);
                self.filled = 0;
                self.rows += 1;
                if self.rows % STRIP_H == 0 {
                    self.cut()?;
                }
            }
        }
        Ok(())
    }

    fn done(self) -> Result<Rgba, String> {
        if self.out.len() != self.to.0 as usize * self.to.1 as usize * 4 {
            return Err("cut short".into());
        }
        Ok((self.to.0, self.to.1, self.out))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{DynamicImage, ImageFormat, RgbImage};

    /// Red grows to the right, green downwards.
    fn sample(w: u32, h: u32, f: ImageFormat) -> Vec<u8> {
        let img = RgbImage::from_fn(w, h, |x, y| image::Rgb([(x * 255 / w) as u8, (y * 255 / h) as u8, 90]));
        let mut out = Cursor::new(vec![]);
        DynamicImage::ImageRgb8(img).write_to(&mut out, f).unwrap();
        out.into_inner()
    }

    #[test]
    fn big_pictures_come_out_at_the_wanted_size() {
        for (w, h, f, want) in [
            (2600, 1700, ImageFormat::Jpeg, (1920, 1255)),
            (2600, 1700, ImageFormat::Png, (1920, 1255)),
            (400, 5000, ImageFormat::Png, (173, 2160)),
            (400, 5000, ImageFormat::Jpeg, (173, 2160)),
        ] {
            let (rw, rh, px) = decode(&sample(w, h, f), (1920, 2160)).expect("is big").unwrap();
            assert_eq!((rw, rh, px.len()), (want.0, want.1, (want.0 * want.1 * 4) as usize));
            for (x, y) in [(0, 0), (rw / 2, rh / 2), (rw - 1, rh - 1), (rw - 1, 0)] {
                let i = ((y * rw + x) * 4) as usize;
                let near = |a: u8, b: u32| (a as i32 - b as i32).abs() <= 4;
                assert!(near(px[i], x * 255 / rw) && near(px[i + 1], y * 255 / rh) && near(px[i + 2], 90) && px[i + 3] == 255, "{f:?} {w}x{h} at {x},{y}: {:?}", &px[i..i + 4]);
            }
        }
    }

    #[test]
    fn tall_pictures_come_in_strips() {
        for (w, h, f, want, n) in [
            (300, 1300, ImageFormat::Png, (300, 1300), 3),
            (300, 1024, ImageFormat::Jpeg, (300, 1024), 2),
            (2000, 5000, ImageFormat::Jpeg, (1600, 4000), 8),
        ] {
            let s = strips(&sample(w, h, f)).unwrap();
            assert_eq!((s.w, s.h, s.jpegs.len()), (want.0, want.1, n), "{f:?} {w}x{h}");
            let mut top = 0;
            for j in &s.jpegs {
                let img = image::load_from_memory(j).unwrap().into_rgb8();
                assert_eq!(img.width(), s.w);
                let (x, y) = (s.w / 2, img.height() - 1);
                let near = |a: u8, b: u32| (a as i32 - b as i32).abs() <= 5;
                let px = img.get_pixel(x, y).0;
                assert!(near(px[0], x * 255 / s.w) && near(px[1], (top + y) * 255 / s.h) && near(px[2], 90), "{px:?} at {}", top + y);
                top += img.height();
            }
            assert_eq!(top, s.h);
        }
        let mut cut = sample(300, 1300, ImageFormat::Png);
        cut.truncate(cut.len() / 2);
        assert!(strips(&cut).is_err() && strips(b"no picture").is_err());
    }

    #[test]
    fn small_and_broken_pictures() {
        assert!(decode(&sample(800, 600, ImageFormat::Jpeg), (1920, 2160)).is_none(), "not big");
        assert!(decode(b"no picture", (1920, 2160)).is_none());
        let mut cut = sample(300, 4200, ImageFormat::Png);
        cut.truncate(cut.len() / 2);
        assert!(decode(&cut, (1920, 2160)).unwrap().is_err());
    }

    /// `BIGPIC=<file> cargo test ... -- --ignored --nocapture`: decodes a file, writes <file>.out.png.
    #[test]
    #[ignore]
    fn a_file() {
        for f in std::env::var("BIGPIC").unwrap().split(';') {
            let t = std::time::Instant::now();
            match decode(&std::fs::read(f).unwrap(), (1920, 2160)) {
                Some(Ok((w, h, px))) => {
                    println!("{f}: {w}x{h} in {:?}", t.elapsed());
                    image::save_buffer(format!("{f}.out.png"), &px, w, h, image::ExtendedColorType::Rgba8).unwrap();
                }
                Some(Err(e)) => println!("{f}: {e}"),
                None => println!("{f}: not big"),
            }
        }
    }
}
