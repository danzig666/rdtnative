//! The favourite subreddits, shared with the user's other devices through Kybisis
//! (<https://github.com/danzig666/kybisis>): end-to-end encrypted, through a server that the user
//! names. Nothing of it runs until the user connects a device in Settings.
//!
//! The screens keep reading `Prefs::favorites`. While the sharing is on, that list mirrors the
//! records in `sync.db`: an edit goes there first, and what arrives from elsewhere comes back.

use crate::prefs::Prefs;
use crate::store;
use kybisis_client::{App, Connecting, DeviceInfo, Error, Options, Reason, State, Status, Step, Transport, Trouble, Value};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Never changes: devices only connect to others with the same one.
const APP: &str = "io.github.danzig666.rdtnative";
const FAVORITES: &str = "favorites";
/// A record's one field: the name as Reddit writes it. Its ID is the name in lower case.
const NAME: &str = "name";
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

/// What the screens show.
#[derive(Clone, Default)]
pub struct View {
    pub status: Option<Status>,
    pub devices: Vec<DeviceInfo>,
    /// While the user is connecting a device.
    pub step: Option<Step>,
    /// Why the local copy could not be opened.
    pub broken: Option<String>,
}

impl View {
    pub fn is_connected(&self) -> bool {
        self.status.as_ref().is_some_and(|s| s.is_connected)
    }

    /// Whether this TV may add devices, and answer for the others after a restored server.
    pub fn is_admin(&self) -> bool {
        self.is_connected() && self.status.as_ref().is_some_and(|s| s.is_admin)
    }

    /// Another device disconnected this one.
    pub fn is_removed(&self) -> bool {
        self.is_connected() && self.status.as_ref().is_some_and(|s| s.state == State::Removed)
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
    seen: u64,
    broken: Option<String>,
    /// What a request that ran on another thread ended with.
    failed: Arc<Mutex<Option<String>>>,
}

fn path() -> PathBuf {
    store::data_file("sync.db")
}

impl Sync {
    /// At the start of the app: only if the user has used it before.
    pub fn at_start(prefs: &mut Prefs) -> Sync {
        let mut sync = Sync::default();
        if path().exists() {
            sync.open(prefs);
        }
        sync
    }

    fn open(&mut self, prefs: &mut Prefs) {
        // Also for a copy that another thread still has.
        if let Some(old) = self.app.take() {
            old.close();
        }
        let net = Net::new().map(|n| Arc::new(n) as Arc<dyn Transport>);
        let opened = open(path(), prefs, net, store::store_prefs, plx_machine::present::wake_from_worker);
        // The list on the TV stays as it is when this fails.
        self.broken = opened.as_ref().err().map(|e| e.to_string());
        if let Some(e) = &self.broken {
            crate::log(&format!("sync: {e}"));
        }
        self.app = opened.ok();
        self.seen = u64::MAX;
    }

    /// Once per frame. Returns what the screens show if something is new.
    pub fn poll(&mut self, prefs: &mut Prefs) -> Option<View> {
        let version = self.app.as_ref().map_or(0, App::version);
        if version == self.seen {
            return None;
        }
        self.seen = version;
        if let Some(app) = &self.app {
            if take(app, prefs) {
                store::store_prefs(prefs);
            }
        }
        Some(View {
            status: self.app.as_ref().map(App::status),
            devices: self.app.as_ref().map(App::devices).unwrap_or_default(),
            step: self.connecting.as_ref().map(Connecting::step),
            broken: self.broken.clone(),
        })
    }

    /// The user edited the list on this TV. If this fails, the edit does not count.
    pub fn edited(&self, before: &[String], after: &[String]) -> Result<(), String> {
        let Some(app) = &self.app else { return Ok(()) };
        write(app, before, after).map_err(|e| e.to_string())
    }

    pub fn set_visible(&self, visible: bool) {
        if let Some(app) = &self.app {
            app.set_visible(visible);
        }
    }

    /// Another server to meet at, or none.
    pub fn set_server(&mut self, prefs: &mut Prefs, server: &str) {
        prefs.sync_server = address(server);
        store::store_prefs(prefs);
        if self.app.is_some() {
            self.stop();
            self.open(prefs);
        }
    }

    pub fn start(&mut self, prefs: &mut Prefs) {
        if self.app.is_none() {
            self.open(prefs);
        }
        if let Some(app) = &self.app {
            let connecting = app.connect();
            connecting.start(false);
            self.connecting = Some(connecting);
        }
        self.seen = u64::MAX;
    }

    /// Leaves the steps of connecting. The other device hears of it.
    pub fn stop(&mut self) {
        self.connecting = None;
        self.seen = u64::MAX;
    }

    pub fn connecting(&self) -> Option<&Connecting> {
        self.connecting.as_ref()
    }

    /// Forgets the other devices. The favourites stay.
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

/// Opens the local copy. The favourites that are on the TV already go into it once.
fn open(path: PathBuf, prefs: &mut Prefs, net: Option<Arc<dyn Transport>>, save: fn(&Prefs), changed: impl Fn() + Send + std::marker::Sync + 'static) -> Result<App, Error> {
    // `sync_ready` is about this file. Without it an empty file would empty the list.
    if !path.exists() && prefs.sync_ready {
        prefs.sync_ready = false;
        save(prefs);
    }
    let mut options = Options::new(path, APP);
    options.device_name = device_name();
    options.relay = prefs.sync_server.clone();
    options.is_shared = true;
    options.transport = Some(net.ok_or_else(|| Error::Local("no network stack".into()))?);
    let app = App::open(options, changed)?;
    if !prefs.sync_ready {
        write(&app, &[], &prefs.favorites)?;
        prefs.sync_ready = true;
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

/// Names that Reddit can have. Others stay on this TV, and are not taken from elsewhere: they end
/// up in addresses.
fn is_name(s: &str) -> bool {
    (1..=40).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn write(app: &App, before: &[String], after: &[String]) -> Result<(), Error> {
    let has = |list: &[String], name: &str| list.iter().any(|f| f.eq_ignore_ascii_case(name));
    let here = app.list(FAVORITES);
    app.batch(|batch| {
        for name in after.iter().filter(|n| is_name(n) && !has(before, n)) {
            batch.put(FAVORITES, &name.to_ascii_lowercase(), BTreeMap::from([(NAME.to_owned(), Value::text(name.as_str()))]));
        }
        for id in before.iter().filter(|n| !has(after, n)).map(|n| n.to_ascii_lowercase()) {
            if here.contains_key(&id) {
                batch.delete(FAVORITES, &id);
            }
        }
    })
}

/// Makes the TV's list what the records say. Returns whether that changed it.
fn take(app: &App, prefs: &mut Prefs) -> bool {
    let items = app.list(FAVORITES);
    let named = items.iter().filter(|(id, _)| is_name(id) && !id.bytes().any(|b| b.is_ascii_uppercase())).map(|(id, item)| match item.fields.get(NAME) {
        Some(Value::Text(name)) if name.eq_ignore_ascii_case(id) => name.clone(),
        _ => id.clone(),
    });
    let mut list: Vec<String> = named.collect();
    list.extend(prefs.favorites.iter().filter(|f| !is_name(f)).cloned());
    list.sort_by_key(|s| s.to_ascii_lowercase());
    let changed = list != prefs.favorites;
    prefs.favorites = list;
    changed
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
    }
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
        Trouble::Because(Reason::OldSheet) => "The server does not know this recovery sheet",
        Trouble::Offline => "The server cannot be reached",
        Trouble::NotAdmin => "This TV may not add devices. Use the device that manages the others",
        Trouble::NoVault => "This server needs a setup link first. Whoever runs it can make one",
        Trouble::TwoVaults => "Both devices already share favourites with others. Disconnect one of them first",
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

    fn opened(path: &std::path::Path, prefs: &mut Prefs) -> App {
        open(path.to_owned(), prefs, Some(Arc::new(NoNet)), |_| {}, || {}).unwrap()
    }

    fn prefs(names: &[&str]) -> Prefs {
        let mut p = Prefs::default();
        p.favorites = names.iter().map(|s| s.to_string()).collect();
        p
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
        let mut p = prefs(&["AskReddit", "pics"]);
        let app = opened(&file, &mut p);
        assert!(p.sync_ready);
        assert!(!take(&app, &mut p));
        // Another device removes one: a restart does not bring it back.
        app.delete(FAVORITES, "pics").unwrap();
        assert!(take(&app, &mut p));
        assert_eq!(p.favorites, ["AskReddit"]);
        app.close();
        p.favorites = vec!["AskReddit".into(), "pics".into()];
        let app = opened(&file, &mut p);
        assert!(take(&app, &mut p));
        assert_eq!(p.favorites, ["AskReddit"]);
        app.close();
        // The file is gone: the list on the TV is what counts again, not an empty file.
        for f in std::fs::read_dir(&d).unwrap() {
            std::fs::remove_file(f.unwrap().path()).unwrap();
        }
        let app = opened(&file, &mut p);
        assert!(!take(&app, &mut p));
        assert_eq!(p.favorites, ["AskReddit"]);
        app.close();
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn edits_go_in_and_strange_names_stay_out() {
        let d = dir("edits");
        let mut p = prefs(&["pics", "user/x/m/y"]);
        let app = opened(&d.join("sync.db"), &mut p);
        let before = p.favorites.clone();
        p.toggle_favorite("CATS");
        p.toggle_favorite("PICS");
        write(&app, &before, &p.favorites).unwrap();
        assert_eq!(app.list(FAVORITES).keys().collect::<Vec<_>>(), ["cats"]);
        let name = |s: &str| BTreeMap::from([(NAME.to_owned(), Value::text(s))]);
        app.put(FAVORITES, "dogs", name("Dogs")).unwrap();
        app.put(FAVORITES, "birds", name("../x?y")).unwrap();
        app.put(FAVORITES, "../evil", name("evil")).unwrap();
        app.put(FAVORITES, "CATS", name("cats")).unwrap();
        assert!(take(&app, &mut p));
        assert_eq!(p.favorites, ["birds", "CATS", "Dogs", "user/x/m/y"]);
        app.close();
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn server_addresses_as_people_type_them() {
        assert_eq!(address(" sync.example.org/ ").as_deref(), Some("https://sync.example.org"));
        assert_eq!(address("  "), None);
        for ok in ["", "sync.example.org", "https://sync.example.org:8443", "http://127.0.0.1:8080"] {
            assert_eq!(check_server(ok), None, "{ok}");
        }
        for bad in ["http://sync.example.org", "sync.example.org/path", "https://a b", "ftp://x", "https://me@x.org"] {
            assert!(check_server(bad).is_some(), "{bad}");
        }
    }
}
