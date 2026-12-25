//! Web pages opened in the app, drawn by the app.
//!
//! A page runs in a process of its own (`native/lwv`, "lwv-page", built on Lightwebview): it loads the
//! page, runs its scripts, lays it out and sends rectangles, letters and pictures down a pipe. The app
//! only draws those ([`gl`]) and sends the remote's keys back ([`session`]), so a page that hangs,
//! crashes or runs out of memory costs its own process, never the app, and leaving a page is ending it.

pub mod gl;
pub mod session;
pub mod wire;

use std::path::PathBuf;

/// The page program, beside the app's own binary (the simulator: `RDTNATIVE_LWV_PAGE`).
pub fn helper() -> Option<PathBuf> {
    static AT: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    AT.get_or_init(|| {
        let own = std::env::var_os("RDTNATIVE_LWV_PAGE").map(PathBuf::from).or_else(|| Some(std::env::current_exe().ok()?.with_file_name("lwv-page")))?;
        own.is_file().then_some(own)
    })
    .clone()
}

/// This build can show web pages (without the page program links open in reader mode, as before).
pub fn available() -> bool {
    helper().is_some()
}

/// `url` is a page to show (not a video site or a file, nor an address in the home network).
pub fn openable(url: &str) -> bool {
    #[cfg(any(windows, feature = "sim"))]
    if std::env::var_os("RDTNATIVE_SIM_LOCAL_PAGES").is_some() {
        return true;
    }
    rd_core::article::readable(url)
}
