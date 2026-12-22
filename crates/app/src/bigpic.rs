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
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    Some(if pixels > MAX_PIXELS || w.max(h) > u16::MAX as u32 {
        Err(format!("{w}x{h} is too big"))
    } else {
        catch_unwind(AssertUnwindSafe(|| match format {
            image::ImageFormat::Jpeg => jpeg(data, fit(w, h, max)),
            image::ImageFormat::Png => png(data, fit(w, h, max)),
            _ => whole(data, fit(w, h, max)),
        }))
        .unwrap_or_else(|_| Err("the decoder panicked".into()))
        .map_err(|e| format!("{w}x{h} {format:?}: {e}"))
    })
}

/// `w` x `h` made to fit `max`, never larger.
fn fit(w: u32, h: u32, max: (u32, u32)) -> (u32, u32) {
    let k = (max.0 as f64 / w as f64).min(max.1 as f64 / h as f64).min(1.0);
    (((w as f64 * k).round() as u32).max(1), ((h as f64 * k).round() as u32).max(1))
}

fn jpeg(data: &[u8], to: (u32, u32)) -> Result<Rgba, String> {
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
        _ => return whole(data, to),
    };
    let (w, h) = d.scale(to.0.min(u16::MAX as u32) as u16, to.1.min(u16::MAX as u32) as u16).map_err(|e| e.to_string())?;
    let px = d.decode().map_err(|e| e.to_string())?;
    // The eighth may still be larger than asked for, never smaller.
    let mut s = Shrink::new((w as u32, h as u32), (to.0.min(w as u32), to.1.min(h as u32)));
    px.chunks_exact(w as usize * ch).for_each(|r| s.row(r, ch));
    s.done()
}

fn png(data: &[u8], to: (u32, u32)) -> Result<Rgba, String> {
    let mut d = png::Decoder::new(Cursor::new(data));
    d.set_transformations(png::Transformations::normalize_to_color8());
    let mut r = d.read_info().map_err(|e| e.to_string())?;
    if r.info().interlaced {
        return whole(data, to);
    }
    let ch = r.output_color_type().0.samples();
    let mut s = Shrink::new((r.info().width, r.info().height), to);
    while let Some(row) = r.next_row().map_err(|e| e.to_string())? {
        s.row(row.data(), ch);
    }
    s.done()
}

fn whole(data: &[u8], to: (u32, u32)) -> Result<Rgba, String> {
    let mut rdr = image::ImageReader::new(Cursor::new(data)).with_guessed_format().map_err(|e| e.to_string())?;
    let mut l = image::Limits::default();
    l.max_alloc = Some(MAX_WHOLE);
    rdr.limits(l);
    let img = rdr.decode().map_err(|e| e.to_string())?;
    let (w, h) = (img.width(), img.height());
    let img = match img {
        i @ (image::DynamicImage::ImageRgb8(_) | image::DynamicImage::ImageRgba8(_)) => i,
        i => image::DynamicImage::ImageRgba8(i.into_rgba8()),
    };
    let ch = img.color().channel_count() as usize;
    let mut s = Shrink::new((w, h), to);
    img.as_bytes().chunks_exact(w as usize * ch).for_each(|r| s.row(r, ch));
    s.done()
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
    out: Vec<u8>,
}

impl Shrink {
    /// `to` must not be larger than `from`.
    fn new(from: (u32, u32), to: (u32, u32)) -> Self {
        let n = to.0 as usize * 4;
        Shrink { from, to, line: vec![0; n], sum: vec![0; n], filled: 0, out: Vec::with_capacity(n * to.1 as usize) }
    }

    /// The next row, of `ch` channels: grey, grey + alpha, RGB or RGBA.
    fn row(&mut self, src: &[u8], ch: usize) {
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
            }
        }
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
