//! Draws a page's rectangles, letters and pictures: one program, one buffer per page, a call per run of
//! rectangles on the screen. Scrolling only changes where they are drawn.
//!
//! The vendored renderer keeps attribute 0 on its own buffer and never sets it again, so that is put back
//! after each use here.

use super::wire::{self, Anchor, Frame, Msg, STRIDE};
use std::collections::HashMap;
use std::os::raw::{c_char, c_int, c_uint, c_void};

/// Side of the letters' texture (`kAtlas` in wire.hpp).
pub const ATLAS: u32 = 2048;
/// Rectangles the index buffer covers (four vertices each, 16-bit indices).
const INDEXED: usize = 16384;

const TEXTURE_2D: c_uint = 0x0DE1;
const FLOAT: c_uint = 0x1406;
const UNSIGNED_BYTE: c_uint = 0x1401;
const UNSIGNED_SHORT: c_uint = 0x1403;
const ARRAY: c_uint = 0x8892;
const ELEMENTS: c_uint = 0x8893;
const ARRAY_BINDING: c_uint = 0x8894;
const RGBA: c_uint = 0x1908;
const ONE: c_uint = 1;
const SRC_ALPHA: c_uint = 0x0302;
const ONE_MINUS_SRC_ALPHA: c_uint = 0x0303;
const UNPACK_ALIGNMENT: c_uint = 0x0CF5;
// Coverage in one byte: alpha on the TV's GLES2, red on the simulator's core profile, which has no alpha
// textures.
#[cfg(not(any(windows, feature = "sim")))]
const COVERAGE: (c_int, c_uint) = (0x1906, 0x1906);
#[cfg(any(windows, feature = "sim"))]
const COVERAGE: (c_int, c_uint) = (0x8229, 0x1903);

extern "C" {
    fn glCreateProgram() -> c_uint;
    fn glAttachShader(p: c_uint, s: c_uint);
    fn glBindAttribLocation(p: c_uint, i: c_uint, name: *const c_char);
    fn glLinkProgram(p: c_uint);
    fn glGetProgramiv(p: c_uint, what: c_uint, out: *mut c_int);
    fn glGetUniformLocation(p: c_uint, name: *const c_char) -> c_int;
    fn glUniform1i(l: c_int, v: c_int);
    fn glUniform2f(l: c_int, x: f32, y: f32);
    fn glGenBuffers(n: c_int, out: *mut c_uint);
    fn glDeleteBuffers(n: c_int, b: *const c_uint);
    fn glBindBuffer(target: c_uint, b: c_uint);
    fn glBufferData(target: c_uint, size: isize, data: *const c_void, usage: c_uint);
    fn glEnableVertexAttribArray(i: c_uint);
    fn glDisableVertexAttribArray(i: c_uint);
    fn glVertexAttribPointer(i: c_uint, size: c_int, ty: c_uint, normalized: u8, stride: c_int, at: *const c_void);
    fn glDrawElements(mode: c_uint, count: c_int, ty: c_uint, at: *const c_void);
    fn glGetIntegerv(what: c_uint, out: *mut c_int);
    fn glGenTextures(n: c_int, out: *mut c_uint);
    fn glDeleteTextures(n: c_int, t: *const c_uint);
    fn glActiveTexture(unit: c_uint);
    fn glBindTexture(target: c_uint, t: c_uint);
    fn glPixelStorei(what: c_uint, v: c_int);
    fn glTexParameteri(target: c_uint, what: c_uint, v: c_int);
    fn glTexImage2D(target: c_uint, level: c_int, inner: c_int, w: c_int, h: c_int, border: c_int, format: c_uint, ty: c_uint, data: *const c_void);
    fn glTexSubImage2D(target: c_uint, level: c_int, x: c_int, y: c_int, w: c_int, h: c_int, format: c_uint, ty: c_uint, data: *const c_void);
    fn glBlendFuncSeparate(sc: c_uint, dc: c_uint, sa: c_uint, da: c_uint);
}

#[cfg(not(any(windows, feature = "sim")))]
extern "C" {
    fn glCreateShader(kind: c_uint) -> c_uint;
    fn glShaderSource(s: c_uint, n: c_int, text: *const *const c_char, lengths: *const c_int);
    fn glCompileShader(s: c_uint);
    fn glGetShaderiv(s: c_uint, what: c_uint, out: *mut c_int);
    fn glGetShaderInfoLog(s: c_uint, room: c_int, len: *mut c_int, out: *mut c_char);
    fn glGetProgramInfoLog(p: c_uint, room: c_int, len: *mut c_int, out: *mut c_char);
}

const VS: &std::ffi::CStr = c"
attribute vec2 a_pos;
attribute vec2 a_uv;
attribute vec4 a_shape;
attribute vec4 a_col;
uniform vec2 u_at;
varying vec2 v_uv;
varying vec4 v_shape;
varying vec4 v_col;
void main() {
    vec2 p = (a_pos - u_at) / vec2(960.0, 540.0);
    gl_Position = vec4(p.x - 1.0, 1.0 - p.y, 0.0, 1.0);
    v_uv = a_uv;
    v_shape = a_shape;
    v_col = vec4(a_col.rgb * a_col.a, a_col.a);
}
";

// v_shape: half the box, its corner radius, then the kind: -2 a picture, -1 a letter, 0 filled, above 0 the
// width of an outline.
#[cfg(not(any(windows, feature = "sim")))]
const FS: &std::ffi::CStr = c"
precision highp float;
uniform sampler2D u_atlas;
uniform sampler2D u_img;
varying vec2 v_uv;
varying vec4 v_shape;
varying vec4 v_col;
void main() {
    if (v_shape.w < -1.5) {
        gl_FragColor = texture2D(u_img, v_uv) * v_col;
    } else if (v_shape.w < -0.5) {
        gl_FragColor = v_col * texture2D(u_atlas, v_uv / 2048.0).a;
    } else {
        vec2 q = abs(v_uv) - v_shape.xy + v_shape.z;
        float d = length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - v_shape.z;
        float c = clamp(0.5 - d, 0.0, 1.0);
        if (v_shape.w > 0.0) c -= clamp(0.5 - d - v_shape.w, 0.0, 1.0);
        gl_FragColor = v_col * c;
    }
}
";
#[cfg(any(windows, feature = "sim"))]
const FS: &std::ffi::CStr = c"
precision highp float;
uniform sampler2D u_atlas;
uniform sampler2D u_img;
varying vec2 v_uv;
varying vec4 v_shape;
varying vec4 v_col;
void main() {
    if (v_shape.w < -1.5) {
        gl_FragColor = texture2D(u_img, v_uv) * v_col;
    } else if (v_shape.w < -0.5) {
        gl_FragColor = v_col * texture2D(u_atlas, v_uv / 2048.0).r;
    } else {
        vec2 q = abs(v_uv) - v_shape.xy + v_shape.z;
        float d = length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - v_shape.z;
        float c = clamp(0.5 - d, 0.0, 1.0);
        if (v_shape.w > 0.0) c -= clamp(0.5 - d - v_shape.w, 0.0, 1.0);
        gl_FragColor = v_col * c;
    }
}
";

/// The program and the index buffer, made once (the main thread's, as all GL here).
#[derive(Clone, Copy)]
struct Shared {
    program: c_uint,
    at: c_int,
    indices: c_uint,
}

thread_local! {
    static SHARED: std::cell::OnceCell<Option<Shared>> = const { std::cell::OnceCell::new() };
}

fn shared() -> Option<Shared> {
    SHARED.with(|s| *s.get_or_init(|| unsafe { make() }))
}

/// The program cannot be made on this TV, so pages cannot be shown (the log has the reason).
pub fn broken() -> bool {
    shared().is_none()
}

/// The vendored compiler ends the app when a shader does not compile; a page can do without.
#[cfg(not(any(windows, feature = "sim")))]
unsafe fn compile(kind: c_uint, text: &std::ffi::CStr) -> Option<c_uint> {
    let s = glCreateShader(kind);
    glShaderSource(s, 1, &text.as_ptr(), std::ptr::null());
    glCompileShader(s);
    let mut ok = 0;
    glGetShaderiv(s, 0x8B81, &mut ok);
    if ok == 0 {
        let mut why = [0u8; 1024];
        glGetShaderInfoLog(s, 1023, std::ptr::null_mut(), why.as_mut_ptr().cast());
        crate::log(&format!("web: shader {kind:#x}: {}", std::ffi::CStr::from_ptr(why.as_ptr().cast()).to_string_lossy().trim()));
        return None;
    }
    Some(s)
}
/// The simulator's core profile needs the vendored compiler's preamble.
#[cfg(any(windows, feature = "sim"))]
unsafe fn compile(kind: c_uint, text: &std::ffi::CStr) -> Option<c_uint> {
    Some(plx_gfx::gfx::gfx_compile(kind, text.as_ptr()))
}

unsafe fn make() -> Option<Shared> {
    let (vertex, fragment) = (compile(0x8B31, VS)?, compile(0x8B30, FS)?);
    let program = glCreateProgram();
    glAttachShader(program, vertex);
    glAttachShader(program, fragment);
    for (i, n) in [c"a_pos", c"a_uv", c"a_shape", c"a_col"].iter().enumerate() {
        glBindAttribLocation(program, i as c_uint, n.as_ptr());
    }
    glLinkProgram(program);
    let mut ok = 0;
    glGetProgramiv(program, 0x8B82, &mut ok);
    if ok == 0 {
        #[cfg(not(any(windows, feature = "sim")))]
        {
            let mut why = [0u8; 1024];
            glGetProgramInfoLog(program, 1023, std::ptr::null_mut(), why.as_mut_ptr().cast());
            crate::log(&format!("web: {}", std::ffi::CStr::from_ptr(why.as_ptr().cast()).to_string_lossy().trim()));
        }
        crate::log("web: the page program did not link");
        return None;
    }
    plx_gfx::gfx::use_prog(program);
    glUniform1i(glGetUniformLocation(program, c"u_atlas".as_ptr()), 0);
    glUniform1i(glGetUniformLocation(program, c"u_img".as_ptr()), 1);
    let mut indices = 0;
    glGenBuffers(1, &mut indices);
    let all: Vec<u16> = (0..INDEXED).flat_map(|q| [0, 1, 2, 2, 1, 3].map(|c| (q * 4 + c) as u16)).collect();
    glBindBuffer(ELEMENTS, indices);
    glBufferData(ELEMENTS, (all.len() * 2) as isize, all.as_ptr().cast(), 0x88E4);
    glBindBuffer(ELEMENTS, 0);
    Some(Shared { program, at: glGetUniformLocation(program, c"u_at".as_ptr()), indices })
}

unsafe fn texture() -> c_uint {
    let mut t = 0;
    glGenTextures(1, &mut t);
    glBindTexture(TEXTURE_2D, t);
    for (what, v) in [(0x2801, 0x2601), (0x2800, 0x2601), (0x2802, 0x812F), (0x2803, 0x812F)] {
        glTexParameteri(TEXTURE_2D, what, v);
    }
    t
}

/// What the graphics chip holds of one page.
#[derive(Default)]
pub struct PageGl {
    frame: Frame,
    vertices: c_uint,
    atlas: c_uint,
    images: HashMap<u32, (c_uint, usize)>,
    drawn: bool,
}

impl PageGl {
    /// Takes the drawing messages, in the order they came; `true` when there is something new to show.
    pub fn apply(&mut self, msgs: Vec<Msg>) -> bool {
        let mut new = false;
        // SAFETY: plain GL calls on the main thread; every size was checked against its bytes (wire.rs).
        unsafe {
            for m in msgs {
                match m {
                    Msg::Event(_) => {}
                    Msg::Commit => new = true,
                    Msg::AtlasClear => {} // its places are given out again, and overwritten
                    Msg::Atlas { x, y, w, h, alpha } => {
                        if self.atlas == 0 {
                            self.atlas = texture();
                            let none = vec![0u8; (ATLAS * ATLAS) as usize];
                            glTexImage2D(TEXTURE_2D, 0, COVERAGE.0, ATLAS as c_int, ATLAS as c_int, 0, COVERAGE.1, UNSIGNED_BYTE, none.as_ptr().cast());
                        }
                        glBindTexture(TEXTURE_2D, self.atlas);
                        glPixelStorei(UNPACK_ALIGNMENT, 1);
                        glTexSubImage2D(TEXTURE_2D, 0, x as c_int, y as c_int, w as c_int, h as c_int, COVERAGE.1, UNSIGNED_BYTE, alpha.as_ptr().cast());
                        glPixelStorei(UNPACK_ALIGNMENT, 4);
                    }
                    Msg::Image { id, w, h, rgba } => {
                        let slot = self.images.entry(id).or_insert_with(|| (texture(), 0));
                        slot.1 = rgba.len();
                        glBindTexture(TEXTURE_2D, slot.0);
                        glPixelStorei(UNPACK_ALIGNMENT, 4);
                        glTexImage2D(TEXTURE_2D, 0, RGBA as c_int, w as c_int, h as c_int, 0, RGBA, UNSIGNED_BYTE, rgba.as_ptr().cast());
                    }
                    Msg::Drop(ids) => {
                        for (t, _) in ids.iter().filter_map(|i| self.images.remove(i)) {
                            glDeleteTextures(1, &t);
                        }
                    }
                    Msg::Frame(mut f) => {
                        let mut before = 0;
                        glGetIntegerv(ARRAY_BINDING, &mut before);
                        if self.vertices == 0 {
                            glGenBuffers(1, &mut self.vertices);
                        }
                        glBindBuffer(ARRAY, self.vertices);
                        glBufferData(ARRAY, f.vertices.len() as isize, f.vertices.as_ptr().cast(), 0x88E8);
                        glBindBuffer(ARRAY, before as c_uint);
                        f.vertices = Vec::new();
                        self.drawn = true;
                        self.frame = f;
                        new = true;
                    }
                }
            }
        }
        new
    }

    /// A page has been drawn (else there is nothing to show yet).
    pub fn ready(&self) -> bool {
        self.drawn
    }

    pub fn background(&self) -> [f32; 4] {
        let b = self.frame.background;
        [b[0] as f32 / 255.0, b[1] as f32 / 255.0, b[2] as f32 / 255.0, 1.0]
    }

    /// The document's height in screen pixels.
    pub fn height(&self) -> f32 {
        self.frame.height
    }

    /// Bytes of its pictures.
    pub fn image_bytes(&self) -> usize {
        self.images.values().map(|(_, n)| n).sum()
    }

    /// Draws the page scrolled to `x`, `y` in the top `w` x `h` pixels of the screen (the caller clips).
    pub fn draw(&self, x: f32, y: f32, w: f32, h: f32) {
        let Some(sh) = shared().filter(|_| self.drawn && self.vertices != 0 && !self.frame.runs.is_empty()) else { return };
        let (x, y) = (x.round(), y.round());
        let moved = wire::shifts(&self.frame.sticks, [x, y, w, h]);
        // SAFETY: GL calls on the main thread; the runs index the vertices they were counted from.
        unsafe {
            let mut before = 0;
            glGetIntegerv(ARRAY_BINDING, &mut before);
            plx_gfx::gfx::use_prog(sh.program);
            glBindBuffer(ARRAY, self.vertices);
            glBindBuffer(ELEMENTS, sh.indices);
            for i in 1..4 {
                glEnableVertexAttribArray(i);
            }
            glBlendFuncSeparate(ONE, ONE_MINUS_SRC_ALPHA, ONE, ONE_MINUS_SRC_ALPHA);
            glActiveTexture(0x84C0);
            glBindTexture(TEXTURE_2D, self.atlas);
            let (mut base, mut image, mut at) = (usize::MAX, 0, [f32::NAN; 2]);
            for r in &self.frame.runs {
                let from = match r.anchor {
                    Anchor::Page => [x, y],
                    Anchor::Fixed => [0.0, 0.0],
                    Anchor::Stick(i) => moved.get(i).map_or([x, y], |s| [x - s[0].round(), y - s[1].round()]),
                };
                if r.y.1 <= from[1] || r.y.0 >= from[1] + h {
                    continue;
                }
                if from != at {
                    at = from;
                    glUniform2f(sh.at, from[0], from[1]);
                }
                if r.image != 0 && r.image != image {
                    image = r.image;
                    glActiveTexture(0x84C1);
                    glBindTexture(TEXTURE_2D, self.images.get(&image).map_or(0, |i| i.0));
                    glActiveTexture(0x84C0);
                }
                // 16-bit indices reach INDEXED rectangles from where the attributes point.
                let half = INDEXED / 2;
                if r.first / half * half != base {
                    base = r.first / half * half;
                    let start = base * 4 * STRIDE;
                    glVertexAttribPointer(0, 2, FLOAT, 0, STRIDE as c_int, start as *const c_void);
                    glVertexAttribPointer(1, 2, FLOAT, 0, STRIDE as c_int, (start + 8) as *const c_void);
                    glVertexAttribPointer(2, 4, FLOAT, 0, STRIDE as c_int, (start + 16) as *const c_void);
                    glVertexAttribPointer(3, 4, UNSIGNED_BYTE, 1, STRIDE as c_int, (start + 32) as *const c_void);
                }
                glDrawElements(4, (r.count * 6) as c_int, UNSIGNED_SHORT, ((r.first - base) * 12) as *const c_void);
            }
            glActiveTexture(0x84C1);
            glBindTexture(TEXTURE_2D, 0);
            glActiveTexture(0x84C0);
            glBlendFuncSeparate(SRC_ALPHA, ONE_MINUS_SRC_ALPHA, ONE, ONE_MINUS_SRC_ALPHA);
            for i in 1..4 {
                glDisableVertexAttribArray(i);
            }
            glBindBuffer(ELEMENTS, 0);
            glBindBuffer(ARRAY, before as c_uint);
            glVertexAttribPointer(0, 2, FLOAT, 0, 0, std::ptr::null());
        }
    }
}

impl Drop for PageGl {
    fn drop(&mut self) {
        // SAFETY: names this page made; screens go on the main thread.
        unsafe {
            for (t, _) in self.images.values() {
                glDeleteTextures(1, t);
            }
            if self.atlas != 0 {
                glDeleteTextures(1, &self.atlas);
            }
            if self.vertices != 0 {
                glDeleteBuffers(1, &self.vertices);
            }
        }
    }
}
