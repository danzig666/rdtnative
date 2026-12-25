//! One page: its process, the thread that reads what it sends, and the lines that tell it what to do.

use super::wire::{self, Msg};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex};

pub struct Setup {
    /// The page's size on the screen.
    pub size: (u32, u32),
    /// Its width in CSS pixels: fewer make everything larger.
    pub css_width: u32,
    pub images: bool,
    pub scripts: bool,
    pub block_ads: bool,
    /// Where pages' files are kept between visits.
    pub cache: Option<PathBuf>,
}

#[derive(Default)]
struct Inbox {
    msgs: Vec<Msg>,
    /// The process ended, or sent something it should not.
    ended: bool,
}

pub struct Session {
    child: Child,
    to: Option<ChildStdin>,
    inbox: Arc<Mutex<Inbox>>,
}

impl Session {
    pub fn start(s: &Setup) -> Result<Session, String> {
        let exe = super::helper().ok_or("no page program")?;
        let fonts = exe.with_file_name("web");
        let own = std::env::current_exe().ok().and_then(|e| Some(e.parent()?.to_path_buf())).unwrap_or_default();
        let mut cmd = Command::new(&exe);
        cmd.arg("--fonts").arg(fonts).arg("--app-fonts").arg(own);
        cmd.arg("--size").arg(format!("{}x{}", s.size.0, s.size.1)).arg("--css-width").arg(s.css_width.to_string());
        if let Some(c) = &s.cache {
            cmd.arg("--cache").arg(c);
        }
        if !s.images {
            cmd.arg("--no-images");
        }
        if !s.block_ads {
            cmd.arg("--ads");
        }
        if !s.scripts {
            cmd.arg("--no-scripts");
        }
        // Fixtures on this machine; the TV build has no way to ask for it.
        #[cfg(any(windows, feature = "sim"))]
        if std::env::var_os("RDTNATIVE_SIM_LOCAL_PAGES").is_some() {
            cmd.arg("--allow-local");
        }
        let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|e| format!("{}: {e}", exe.display()))?;
        let (to, from) = (child.stdin.take(), child.stdout.take().ok_or("no pipe")?);
        crate::log(&format!("web: page process {}", child.id()));
        let inbox = Arc::new(Mutex::new(Inbox::default()));
        let mine = inbox.clone();
        let started = std::thread::Builder::new().name("web page".into()).spawn(move || read(from, &mine));
        if let Err(e) = started {
            let _ = child.kill();
            let _ = child.wait();
            return Err(e.to_string());
        }
        Ok(Session { child, to, inbox })
    }

    /// Sends a command (`native/lwv/src/main.cpp`, `command`).
    pub fn tell(&mut self, line: &str) {
        let line = line.replace(['\n', '\r'], " ");
        if let Some(to) = &mut self.to {
            if to.write_all(format!("{line}\n").as_bytes()).and_then(|()| to.flush()).is_err() {
                self.to = None;
            }
        }
    }

    /// What came since the last call, and whether the process has ended.
    pub fn take(&self) -> (Vec<Msg>, bool) {
        let mut i = self.inbox.lock().unwrap();
        (std::mem::take(&mut i.msgs), i.ended)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.to = None;
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn read(mut from: impl Read, inbox: &Mutex<Inbox>) {
    loop {
        let msg = next(&mut from);
        let mut i = inbox.lock().unwrap();
        match msg {
            Some(m) => {
                // A newer frame takes the place of one not drawn yet; the letters and pictures between
                // them stay.
                if matches!(m, Msg::Frame(_)) {
                    i.msgs.retain(|o| !matches!(o, Msg::Frame(_)));
                }
                let quiet = matches!(m, Msg::Atlas { .. } | Msg::AtlasClear | Msg::Image { .. } | Msg::Drop(_));
                i.msgs.push(m);
                if quiet {
                    continue;
                }
            }
            None => i.ended = true,
        }
        let ended = i.ended;
        drop(i);
        plx_machine::present::wake_from_worker();
        if ended {
            return;
        }
    }
}

fn next(from: &mut impl Read) -> Option<Msg> {
    let mut head = [0u8; 8];
    from.read_exact(&mut head).ok()?;
    let kind = u32::from_le_bytes([head[0], head[1], head[2], head[3]]);
    let len = u32::from_le_bytes([head[4], head[5], head[6], head[7]]) as usize;
    if len > wire::MAX {
        return None;
    }
    let mut body = Vec::new();
    body.try_reserve_exact(len).ok()?;
    from.take(len as u64).read_to_end(&mut body).ok()?;
    (body.len() == len).then_some(body).and_then(|b| wire::parse(kind, b))
}
