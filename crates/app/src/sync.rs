//! The app's data, shared with the user's other devices through Kybisis
//! (<https://github.com/danzig666/kybisis>): end-to-end encrypted, through a server that the user
//! names. Nothing of it runs until the user connects a device in Settings.
//!
//! The screens keep reading the app's own data. While the sharing is on, that mirrors the records
//! in `sync.db`: once per frame, what the user changed goes there, and what arrived from elsewhere
//! comes back. `shared.rs` has the form of the records.

use crate::devices::Device;
use crate::prefs::Prefs;
use crate::shared::{self, News, Then};
use crate::store::{self, Store};
use kybisis_client::{App, Connecting, Content, Error, Options, Reason, State, Status, Step, Transport, Trouble};
use std::path::PathBuf;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use rd_core::session::Saved;
use std::time::Duration;

/// Never changes: devices only connect to others with the same one.
const APP: &str = "io.github.danzig666.rdtnative";
/// Of the server that the builder of this app runs, so that nobody has to type it. It is not in the
/// source: `cargo xtask` takes it from the environment or from `kybisis-password.txt`. Whoever has the
/// app can find it there. It only makes new vaults, and other servers cannot use what they are sent.
const PASSWORD: Option<&str> = option_env!("KYBISIS_PASSWORD");
/// The address of that server, from `kybisis-server.txt` in the same way.
const SERVER: Option<&str> = option_env!("KYBISIS_SERVER");
/// Longer than the server takes to answer a request that waits for news.
const TIMEOUT: Duration = Duration::from_secs(90);
/// Closing waits for a request that is on its way.
const CONNECT: Duration = Duration::from_secs(10);

/// The app's own network stack, with the certificates it trusts everywhere else.
struct Net(reqwest::blocking::Client);

impl Net {
    fn new() -> Option<Net> {
        // No redirects: the address is part of what the device signs.
        let http = reqwest::blocking::Client::builder().redirect(reqwest::redirect::Policy::none()).no_gzip().connect_timeout(CONNECT).timeout(TIMEOUT).build();
        http.map(Net).ok()
    }
}

impl Transport for Net {
    fn run(&self, request: http::Request<Vec<u8>>) -> Result<http::Response<Vec<u8>>, String> {
        let request = request.try_into().map_err(|e: reqwest::Error| chain(&e))?;
        let answer = self.0.execute(request).map_err(|e| chain(&e))?;
        let mut out = http::Response::builder().status(answer.status());
        for (name, value) in answer.headers() {
            out = out.header(name, value);
        }
        let body = answer.bytes().map_err(|e| chain(&e))?;
        out.body(body.to_vec()).map_err(|e| e.to_string())
    }
}

/// With its causes: reqwest's own text leaves out why, and a wrong clock is told by it.
fn chain(e: &dyn std::error::Error) -> String {
    let mut out = e.to_string();
    let mut cause = e.source();
    while let Some(c) = cause {
        out.push_str(": ");
        out.push_str(&c.to_string());
        cause = c.source();
    }
    out
}

/// Whether the server wants its password or a link from the first device.
pub fn asks(step: &Step) -> bool {
    matches!(step, Step::Code { trouble: Some(Trouble::NeedsLink | Trouble::WrongPassword), .. })
}

/// What the screens show.
#[derive(Clone, Default)]
pub struct View {
    pub status: Option<Status>,
    pub devices: Vec<Device>,
    /// While the user is connecting a device.
    pub step: Option<Step>,
    /// This TV is the first device, or tries to be.
    pub is_first: bool,
    /// The user is connecting with a recovery sheet.
    pub by_sheet: bool,
    /// Someone with a recovery sheet can get in when every device is lost.
    pub has_sheet: bool,
    /// Why the local copy could not be opened.
    pub broken: Option<String>,
}

impl View {
    pub fn is_connected(&self) -> bool {
        self.status.as_ref().is_some_and(|s| s.is_connected && s.state != State::Removed)
    }

    /// Whether this TV may add devices, and answer for the others after a restored server.
    pub fn is_admin(&self) -> bool {
        self.is_connected() && self.status.as_ref().is_some_and(|s| s.is_admin)
    }

    /// Another device ended the access of this one. It can connect again like a new one.
    pub fn is_removed(&self) -> bool {
        self.status.as_ref().is_some_and(|s| s.state == State::Removed)
    }

    /// Nobody could add or remove devices without this TV.
    pub fn is_only_admin(&self) -> bool {
        self.is_admin() && self.devices.len() > 1 && !self.devices.iter().any(|d| d.is_admin && !d.is_this)
    }

    /// The server came back from a backup, and this TV may say whether to use it.
    pub fn asks_restored(&self) -> bool {
        self.is_admin() && self.status.as_ref().is_some_and(|s| s.state == State::Restored)
    }
}

#[derive(Default)]
pub struct Sync {
    app: Option<App>,
    connecting: Option<Connecting>,
    is_first: bool,
    by_sheet: bool,
    seen: u64,
    broken: Option<String>,
    /// The app's data when it was last the same as `had`.
    then: Then,
    had: Option<Arc<Content>>,
    days: shared::Days,
    /// Posts that were opened lately. They go into the records when the app saves its own lists.
    pub opened: shared::Opened,
    /// What this TV has and the others lack was added since it is connected.
    filled: bool,
    /// The user wants what the others have instead of the lists on this TV.
    replaces: bool,
    /// What a request that ran on another thread ended with.
    failed: Arc<Mutex<Option<String>>>,
}

fn path() -> PathBuf {
    store::data_file("sync.db")
}

impl Sync {
    /// At the start of the app: only if the user has used it before.
    pub fn at_start(store: &mut Store) -> Sync {
        let mut sync = Sync::default();
        if path().exists() {
            sync.open(store);
        }
        sync
    }

    fn open(&mut self, store: &mut Store) {
        // Also for a copy that another thread still has.
        if let Some(old) = self.app.take() {
            old.close();
        }
        let net = Net::new().map(|n| Arc::new(n) as Arc<dyn Transport>);
        let opened = open(path(), store, net, store::store_prefs, plx_machine::present::wake_from_worker);
        // The list on the TV stays as it is when this fails.
        self.broken = opened.as_ref().err().map(|e| e.to_string());
        if let Some(e) = &self.broken {
            crate::log(&format!("sync: {e}"));
        }
        self.app = opened.ok();
        // From here on the records count.
        self.then = Then::of(&store.mine());
        self.had = None;
        self.days = Default::default();
        self.filled = false;
        self.seen = u64::MAX;
    }

    /// Once per frame. Returns what the screens show if something is new, and what other devices
    /// changed. An error is about an edit on this TV that could not be stored, and does not count.
    pub fn poll(&mut self, store: &mut Store) -> (Option<View>, News, Option<String>) {
        let mut error = None;
        if let Some(app) = self.app.clone().filter(|_| store::EDITED.swap(false, Relaxed)) {
            if let Err(e) = self.put(&app, store) {
                error = Some(e.to_string());
                self.seen = u64::MAX;
            }
        }
        let mut news = News::default();
        let view = self.look(store, &mut news, &mut error);
        (view, news, error)
    }

    fn put(&mut self, app: &App, store: &mut Store) -> Result<(), Error> {
        let now_ms = now_ms();
        // Before the first look, nothing of this TV is newer than the records.
        let Some(had) = self.had.clone() else { return Ok(()) };
        let mut mine = store.mine();
        let is_new = shared::put(app, &self.then, &mut mine, |c| had.collection(c), now_ms)?;
        self.then = Then::of(&mine);
        if is_new {
            store::store_prefs(&store.prefs);
            store::EDITED.store(false, Relaxed);
        }
        Ok(())
    }

    /// Stores the posts that were opened lately.
    pub fn put_opened(&mut self) {
        match &self.app {
            Some(app) => {
                if let Err(e) = self.opened.put(app) {
                    crate::log(&format!("sync: {e}"));
                }
            }
            None => self.opened = Default::default(),
        }
    }

    fn take(&mut self, app: &App, store: &mut Store) -> Result<News, Error> {
        let status = app.status();
        let content = app.content();
        let mut news = shared::take(app, &mut store.mine(), self.replaces)?;
        if !status.is_connected || status.state == State::Removed {
            self.filled = false;
        } else if !self.filled && status.state == State::Current && self.connecting.as_ref().is_none_or(|c| matches!(c.step(), Step::Done { .. })) {
            // Everything has been read. The order matters: what is there already wins.
            self.replaces = false;
            shared::fill(app, &mut store.mine())?;
            self.filled = true;
            news.prefs = true;
        }
        if self.filled && status.state == State::Current {
            crate::devices::note(app, now_ms())?;
        }
        self.put_opened();
        let (read, seen) = shared::take_posts(app, &mut self.days, &mut store.read, &mut store.seen)?;
        if read {
            store::store_read(&store.read);
        }
        if seen {
            crate::seen::save(&store.seen);
        }
        news.posts = read || seen;
        self.had = Some(content);
        self.then = Then::of(&store.mine());
        Ok(news)
    }

    fn look(&mut self, store: &mut Store, news: &mut News, error: &mut Option<String>) -> Option<View> {
        let version = self.app.as_ref().map_or(0, App::version);
        if version == self.seen {
            return None;
        }
        self.seen = version;
        if let Some(app) = self.app.clone() {
            match self.take(&app, store) {
                Ok(n) => *news = n,
                Err(e) => *error = Some(e.to_string()),
            }
            if news.prefs {
                store::store_prefs(&store.prefs);
            }
            if news.accounts {
                crate::accounts::store(&store.accounts);
            }
            if let Some(s) = store.saved.as_ref().filter(|_| news.identity) {
                if let Err(e) = store::store_saved(s) {
                    crate::log(&format!("api: save failed: {e}"));
                }
            }
            // That was not the user.
            store::EDITED.store(false, Relaxed);
        }
        let step = self.connecting.as_ref().map(Connecting::step);
        // From here on, another device can be the first one.
        self.is_first &= !matches!(step, None | Some(Step::Code { .. })) || step.as_ref().is_some_and(asks);
        Some(View {
            status: self.app.as_ref().map(App::status),
            devices: self.app.as_ref().map(crate::devices::list).unwrap_or_default(),
            step,
            is_first: self.is_first,
            by_sheet: self.by_sheet && self.connecting.is_some(),
            has_sheet: self.app.as_ref().is_some_and(App::has_recovery_sheet),
            broken: self.broken.clone(),
        })
    }

    /// The user signed out of `account`, or Reddit refused it (`only_this`).
    pub fn signed_out(&self, prefs: &mut Prefs, account: &Saved, only_this: bool) {
        let Some(app) = &self.app else { return };
        if let Err(e) = shared::delete_account(app, prefs, account, only_this) {
            crate::log(&format!("sync: {e}"));
        }
        store::store_prefs(prefs);
    }

    /// The login that another device has for the same account, if Reddit refuses this one.
    pub fn newer_token(&self, account: &Saved) -> Option<String> {
        shared::newer_token(self.app.as_ref()?, account)
    }

    /// Whether other devices use this account too.
    pub fn is_shared(&self, account: &Saved) -> bool {
        self.app.as_ref().is_some_and(|app| shared::has_account(app, account))
    }

    pub fn clear_read(&mut self) {
        self.opened.forget_read();
        if let Some(Err(e)) = self.app.as_ref().map(shared::clear_read) {
            crate::log(&format!("sync: {e}"));
        }
    }

    /// For what takes a while, on another thread.
    pub fn app(&self) -> Option<App> {
        self.app.clone()
    }

    pub fn set_visible(&self, visible: bool) {
        if let Some(app) = &self.app {
            app.set_visible(visible);
        }
    }

    /// Another server to meet at, or none.
    pub fn set_server(&mut self, store: &mut Store, server: &str) {
        store.prefs.sync_server = address(server);
        store::store_prefs(&store.prefs);
        if self.app.is_some() {
            self.stop();
            self.open(store);
        }
    }

    /// `first`: there is no other device yet, so this one makes the vault.
    pub fn start(&mut self, store: &mut Store, first: bool) {
        if self.app.is_none() {
            self.open(store);
        }
        self.replaces = false;
        self.by_sheet = false;
        if let Some(app) = &self.app {
            let connecting = app.connect();
            if first {
                connecting.create();
            } else {
                connecting.start(false);
            }
            self.connecting = Some(connecting);
            self.is_first = first;
        }
        self.seen = u64::MAX;
    }

    /// Connects with the code of a recovery sheet, or its link.
    pub fn recover(&mut self, store: &mut Store, sheet: &str) {
        if self.app.is_none() {
            self.open(store);
        }
        self.replaces = false;
        self.is_first = false;
        if let Some(app) = &self.app {
            let connecting = app.connect();
            connecting.enter(sheet);
            self.connecting = Some(connecting);
            self.by_sheet = true;
        }
        self.seen = u64::MAX;
    }

    /// Asks the server now what is new. Otherwise that happens about once an hour.
    pub fn refresh(&self) {
        // Kybisis does so whenever somebody starts looking.
        self.set_visible(true);
    }

    /// Something changed that the next look has to show.
    pub fn look_again(&mut self) {
        self.seen = u64::MAX;
    }

    /// Leaves the steps of connecting. The other device hears of it.
    pub fn stop(&mut self) {
        self.connecting = None;
        self.seen = u64::MAX;
    }

    /// The user saw the same number on both. Without `merge`, the lists of the others replace
    /// those on this TV.
    pub fn confirm(&mut self, prefs: &mut Prefs, merge: bool) {
        let Some(c) = &self.connecting else { return };
        self.replaces = !merge;
        if !merge {
            // They are about to be missing without anybody having signed out.
            prefs.sync_accounts.clear();
            prefs.sync_values.clear();
            store::store_prefs(prefs);
        }
        c.confirm(merge);
    }

    pub fn connecting(&self) -> Option<&Connecting> {
        self.connecting.as_ref()
    }

    /// Forgets the other devices. The data stays.
    pub fn disconnect(&mut self) {
        self.stop();
        self.later(App::disconnect);
    }

    /// The user takes what a restored server has.
    pub fn confirm_restored(&mut self) {
        self.later(App::confirm_restored);
    }

    /// Runs what may wait for the network.
    fn later(&self, what: fn(&App) -> Result<(), Error>) {
        let Some(app) = self.app.clone() else { return };
        let failed = self.failed.clone();
        plx_base::task::spawn("sync", move || {
            if let Err(e) = what(&app) {
                crate::log(&format!("sync: {e}"));
                *failed.lock().unwrap() = Some(e.to_string());
                plx_machine::present::wake_from_worker();
            }
        });
    }

    pub fn take_failed(&self) -> Option<String> {
        self.failed.lock().unwrap().take()
    }

    /// At the end of the program, which does not wait for a request that is on its way. Every edit
    /// is stored already.
    pub fn forget(&mut self) {
        self.stop();
        std::mem::forget(self.app.take());
    }
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

/// Opens the local copy. The lists that are on the TV already go into it once.
fn open(path: PathBuf, store: &mut Store, net: Option<Arc<dyn Transport>>, save: fn(&Prefs), changed: impl Fn() + Send + std::marker::Sync + 'static) -> Result<App, Error> {
    // `sync_ready` is about this file. Without it an empty file would empty the list.
    let prefs = &mut store.prefs;
    if !path.exists() && (prefs.sync_ready || prefs.sync_lists) {
        (prefs.sync_ready, prefs.sync_lists) = (false, false);
        prefs.sync_accounts.clear();
        prefs.sync_values.clear();
        save(prefs);
    }
    let mut options = Options::new(path, APP);
    options.device_name = device_name();
    options.relay = server(prefs);
    options.password = PASSWORD.map(String::from);
    options.is_shared = true;
    options.transport = Some(net.ok_or_else(|| Error::Local("no network stack".into()))?);
    let app = App::open(options, changed)?;
    if !prefs.sync_ready || !prefs.sync_lists {
        shared::seed_lists(&app, prefs, prefs.sync_ready, now_ms())?;
        shared::seed_posts(&app, &store.read, &store.seen)?;
        (prefs.sync_ready, prefs.sync_lists) = (true, true);
        save(prefs);
    }
    Ok(app)
}

/// With the model, because two TVs would ask about each other by the same name.
fn device_name() -> String {
    if let Some(name) = std::env::var("RDTNATIVE_SIM_NAME").ok().filter(|_| cfg!(any(windows, feature = "sim"))) {
        return name;
    }
    let model = plx_platform::tv::device::device().model.trim();
    if model.is_empty() { "LG TV".into() } else { format!("LG TV {model}") }
}

/// The server that the user named, else the one that is built in.
pub fn server(prefs: &Prefs) -> Option<String> {
    chosen(prefs, SERVER)
}

fn chosen(prefs: &Prefs, built_in: Option<&str>) -> Option<String> {
    prefs.sync_server.clone().or_else(|| built_in.and_then(address))
}

/// A server's address as someone types it: `https://` may be left out.
fn address(typed: &str) -> Option<String> {
    let t = typed.trim().trim_end_matches('/');
    if t.is_empty() {
        return None;
    }
    Some(if t.contains("://") { t.to_owned() } else { format!("https://{t}") })
}

/// The problem with a typed server address.
pub fn check_server(typed: &str) -> Option<&'static str> {
    let ok = address(typed).is_none_or(|a| {
        reqwest::Url::parse(&a).is_ok_and(|u| {
            let local = matches!(u.host_str(), Some("127.0.0.1" | "localhost"));
            (u.scheme() == "https" || (u.scheme() == "http" && local)) && u.path() == "/" && u.query().is_none() && u.fragment().is_none() && u.username().is_empty()
        })
    });
    (!ok).then_some("This is not a server's address. It looks like sync.example.org")
}

/// How the sharing goes, in a few words.
pub fn state_text(state: State) -> &'static str {
    match state {
        State::Local => "Not connected",
        State::Syncing => "Updating\u{2026}",
        State::Current => "Up to date",
        State::Offline => "Offline",
        State::Unavailable => "The server does not answer",
        State::Clock => "This TV's date is wrong",
        State::Full => "The server has no more room",
        State::Restored => "The server was restored from a backup: open rdtnative on the device that manages the others",
        State::Removed => "This TV was removed",
        State::Storage => "This TV's storage is full",
        State::Failing => "Something went wrong",
        State::Moving => "Moving to another server\u{2026}",
    }
}

/// A recovery sheet, for the screen. The code opens everything: it must not get into logs, messages or
/// files. The library keeps it where it keeps the keys.
pub struct Sheet {
    /// In groups of four.
    pub code: String,
    /// The content of the QR code.
    pub link: String,
    /// An earlier sheet may still work.
    pub earlier_lingers: bool,
}

/// The page that makes one.
#[derive(Default)]
pub enum Making {
    #[default]
    No,
    Waiting,
    Failed(String),
    /// The present one, new or not.
    Made(Sheet),
}

/// The present recovery sheet, if this TV made it or was connected with it.
pub fn present_sheet(app: &App) -> Option<Sheet> {
    let sheet = app.recovery_sheet().unwrap_or_else(|e| {
        crate::log(&format!("sync: reading the recovery sheet: {e}"));
        None
    });
    sheet.map(|s| Sheet { code: s.code.grouped().to_string(), link: s.link, earlier_lingers: false })
}

/// Makes a recovery sheet. An earlier one stops working. Waits for the network.
pub fn make_sheet(app: &App) -> Result<Sheet, String> {
    let new = app.new_recovery_sheet().map_err(|e| e.to_string())?;
    if let Some(e) = &new.earlier_lingers {
        crate::log(&format!("sync: an earlier recovery sheet may still work: {e}"));
    }
    Ok(Sheet { code: new.code.grouped().to_string(), link: new.link, earlier_lingers: new.earlier_lingers.is_some() })
}

/// The problem with a typed recovery code. It has a checksum, so this finds typing mistakes.
pub fn check_sheet(typed: &str) -> Option<&'static str> {
    // Which server does not matter here.
    kybisis_client::read_sheet(typed, Some("")).err().map(|_| "That is not an access code. It has 32 letters and digits: look for a typing mistake")
}

/// What went wrong while connecting, for the user.
pub fn trouble_text(trouble: Trouble) -> &'static str {
    match trouble {
        Trouble::Because(Reason::NotACode) => "That is not a number or link of another device",
        Trouble::Because(Reason::Expired) => "The number is wrong or has expired, or the other device stopped",
        Trouble::Because(Reason::Used) => "Another device has used that number",
        Trouble::Because(Reason::WrongDigits) => "That was not the number of the other device",
        Trouble::Because(Reason::Declined) => "The other device said no",
        Trouble::Because(Reason::NoRelay) => "Enter the server's address first",
        Trouble::Because(Reason::OtherApp) => "That belongs to another app",
        Trouble::Because(Reason::OldSheet) => "The server does not know this access code. A newer one may have replaced it, or it is from another server",
        Trouble::Offline => "The server cannot be reached",
        Trouble::NotAdmin => "This TV may not add devices. Use the device that manages the others",
        Trouble::NoVault => "Neither device is connected yet. Choose “This is the first device” on one of them",
        Trouble::NeedsLink => "This server has a password for the first device. Whoever runs it knows it, or can make a setup link",
        Trouble::WrongPassword => "That is not the password of this server. Capital letters matter",
        Trouble::TwoVaults => "Both devices already share data with others. Disconnect one of them first",
        Trouble::SameVault => "These devices are connected already",
        Trouble::SetupRefused => "The setup link was used already or is too old",
        Trouble::TooMany => "The server allows no more new users for now. Try again later",
        Trouble::Failed => "Something went wrong",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct NoNet;
    impl Transport for NoNet {
        fn run(&self, _: http::Request<Vec<u8>>) -> Result<http::Response<Vec<u8>>, String> {
            Err("no network".into())
        }
    }

    fn opened(path: &std::path::Path, store: &mut Store) -> App {
        open(path.to_owned(), store, Some(Arc::new(NoNet)), |_| {}, || {}).unwrap()
    }

    fn store(names: &[&str]) -> Store {
        let mut s = Store::new();
        (s.prefs, s.saved, s.accounts) = Default::default();
        s.prefs.favorites = names.iter().map(|s| s.to_string()).collect();
        s
    }

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("rdtnative-sync-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn what_is_here_goes_in_once_and_deletions_stay() {
        let d = dir("once");
        let file = d.join("sync.db");
        let mut s = store(&["AskReddit", "pics"]);
        s.prefs.filter_words = vec!["spoiler".into()];
        let take = |app: &App, s: &mut Store| shared::take(app, &mut s.mine(), false).unwrap().prefs;
        let app = opened(&file, &mut s);
        assert!(s.prefs.sync_ready && s.prefs.sync_lists);
        assert!(!take(&app, &mut s));
        // Another device removes one: a restart does not bring it back.
        app.delete(shared::FAVORITES, "pics").unwrap();
        assert!(take(&app, &mut s));
        assert_eq!(s.prefs.favorites, ["AskReddit"]);
        app.close();
        s.prefs.favorites = vec!["AskReddit".into(), "pics".into()];
        let app = opened(&file, &mut s);
        assert!(take(&app, &mut s));
        assert_eq!(s.prefs.favorites, ["AskReddit"]);
        app.close();
        // The file is gone: the lists on the TV are what counts again, not an empty file.
        for f in std::fs::read_dir(&d).unwrap() {
            std::fs::remove_file(f.unwrap().path()).unwrap();
        }
        let app = opened(&file, &mut s);
        assert!(!take(&app, &mut s));
        assert_eq!((s.prefs.favorites.len(), s.prefs.filter_words.len()), (1, 1));
        app.close();
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn an_update_from_favourites_only_loses_nothing() {
        let d = dir("update");
        let file = d.join("sync.db");
        let mut s = store(&["pics"]);
        opened(&file, &mut s).close();
        s.prefs.sync_lists = false;
        // Removed elsewhere while the older version ran: it must not come back.
        let app = opened(&file, &mut s);
        app.delete(shared::FAVORITES, "pics").unwrap();
        app.close();
        s.prefs.sync_lists = false;
        s.prefs.filter_subs = vec!["cats".into()];
        s.prefs.imgur_client_id = Some("abc123".into());
        s.prefs.set("nsfw", "hide");
        s.read.add("p1");
        let login = Saved { client_id: "abcdefghijklmn".into(), username: Some("Bob".into()), refresh_token: Some("RT".into()), ..Default::default() };
        (s.saved, s.accounts) = (Some(login.clone()), vec![login]);
        let app = opened(&file, &mut s);
        shared::take(&app, &mut s.mine(), false).unwrap();
        shared::take_posts(&app, &mut Default::default(), &mut s.read, &mut s.seen).unwrap();
        assert!(s.prefs.favorites.is_empty());
        assert_eq!(s.prefs.filter_subs, ["cats"]);
        assert_eq!((s.prefs.imgur_id(), s.prefs.get("nsfw")), ("abc123", "hide"));
        assert!(s.read.contains("p1"));
        assert_eq!(s.saved.unwrap().refresh_token.as_deref(), Some("RT"));
        assert_eq!(s.accounts.len(), 1);
        app.close();
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn server_addresses_as_people_type_them() {
        assert_eq!(address(" sync.example.org/ ").as_deref(), Some("https://sync.example.org"));
        assert_eq!(address("  "), None);
        assert!(SERVER.is_none_or(|s| check_server(s).is_none()), "kybisis-server.txt has no address of a server");
        let mut prefs = Prefs::default();
        assert_eq!(chosen(&prefs, None), None);
        assert_eq!(chosen(&prefs, Some("sync.example.org")).as_deref(), Some("https://sync.example.org"));
        prefs.sync_server = Some("https://other.example.org".into());
        assert_eq!(chosen(&prefs, Some("sync.example.org")).as_deref(), Some("https://other.example.org"));
        for ok in ["", "sync.example.org", "https://sync.example.org:8443", "http://127.0.0.1:8080"] {
            assert_eq!(check_server(ok), None, "{ok}");
        }
        for bad in ["http://sync.example.org", "sync.example.org/path", "https://a b", "ftp://x", "https://me@x.org"] {
            assert!(check_server(bad).is_some(), "{bad}");
        }
    }
}
