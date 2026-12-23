//! Tall pictures (comics, long screenshots) for the full-screen reading view: downloaded once and
//! kept as compressed strips; the picture cache unpacks the few that are on screen.

use crate::bigpic::Strips;
use std::sync::{Arc, Mutex};

#[derive(Clone)]
pub enum State {
    Loading,
    Failed,
    Ready(Arc<Strips>),
}

/// How many tall pictures are kept.
const KEEP: usize = 3;

/// The one asked for last is last.
static PICS: Mutex<Vec<(String, State)>> = Mutex::new(Vec::new());

/// A picture `w` x `h` whose text would be too small to read with all of it on the screen.
pub fn is_tall(w: f32, h: f32) -> bool {
    w > 0.0 && h > 2.0 * w
}

/// Picture `url`; the first call starts loading it.
pub fn get(url: &str) -> State {
    let mut pics = PICS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(i) = pics.iter().position(|(u, _)| u == url) {
        let p = pics.remove(i);
        let s = p.1.clone();
        pics.push(p);
        return s;
    }
    pics.push((url.to_string(), State::Loading));
    let over = pics.len().saturating_sub(KEEP);
    pics.drain(..over);
    drop(pics);
    let u = url.to_string();
    let spawned = plx_base::task::spawn("tallpic", move || {
        let state = match load(&u) {
            Ok(s) => State::Ready(Arc::new(s)),
            Err(e) => {
                crate::log(&format!("img: tall picture not shown in strips: {e}"));
                State::Failed
            }
        };
        set(&u, state);
        plx_machine::present::wake_from_worker();
    });
    if spawned.is_none() {
        set(url, State::Failed);
        return State::Failed;
    }
    State::Loading
}

fn set(url: &str, s: State) {
    if let Some(p) = PICS.lock().unwrap_or_else(|e| e.into_inner()).iter_mut().find(|p| p.0 == url) {
        p.1 = s;
    }
}

fn load(url: &str) -> Result<Strips, String> {
    let r = rd_core::session::http_client().get(url).header("User-Agent", "Mozilla/5.0 (rdtnative)").send();
    let bytes = r.and_then(|r| r.error_for_status()).and_then(|r| r.bytes()).map_err(|e| e.without_url().to_string())?;
    crate::bigpic::strips(&bytes)
}

/// The address the picture cache knows strip `i` of picture `url` by.
pub fn strip_url(url: &str, i: usize) -> String {
    format!("strip:{i}:{url}")
}

/// `None`: not a strip's address; `Some(None)`: its picture is gone.
pub fn strip(addr: &str) -> Option<Option<Vec<u8>>> {
    let (i, url) = addr.strip_prefix("strip:")?.split_once(':')?;
    let i: usize = i.parse().ok()?;
    let pics = PICS.lock().unwrap_or_else(|e| e.into_inner());
    Some(pics.iter().find(|p| p.0 == url).and_then(|p| match &p.1 {
        State::Ready(s) => s.jpegs.get(i).cloned(),
        _ => None,
    }))
}
