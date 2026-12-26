//! What of the app's own data is shared with the user's other devices, as records of Kybisis.
//!
//! The app keeps reading its own files and lists. This turns edits of them into records, and
//! records that came from elsewhere into edits of them. Three kinds behave differently:
//!
//! - **Lists** (favourites, filters, searches, recent subreddits): the records are the list. A
//!   record that is gone is gone from the list.
//! - **Values** (options, API settings, sorts): a record that is missing says nothing, so what the
//!   TV has stays. "Back to the default" is a value too. Only restoring an earlier time, when there
//!   was no record yet, deletes one, and that means the default (not for the API settings).
//! - **Accounts**: gone only when somebody signed out or removed one. So a TV that merely does not
//!   have an account yet, or lost its files, never signs out the others.
//!
//! Not shared: the server's address, Reddit's ID for this installation, and the access tokens,
//! which every device gets for itself and which last an hour.

use crate::prefs::{self, Prefs, ReadPosts};
use crate::seen::{SeenPosts, Visit};
use kybisis_client::{App, Batch, Error, Items, Value};
use rd_core::config::ApiConfig;
use rd_core::session::Saved;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

pub const FAVORITES: &str = "favorites";
pub const FILTER_SUBS: &str = "filter_subs";
pub const FILTER_WORDS: &str = "filter_words";
pub const SEARCHES: &str = "searches";
const RECENT: &str = "recent_subs";
pub const SETTINGS: &str = "settings";
pub const SORTS: &str = "sorts";
const API: &str = "api";
const ACCOUNTS: &str = "accounts";

/// The one record in `api`.
const REDDIT: &str = "reddit";
/// As it is written. In lists, the record's ID is the same in lower case.
pub const NAME: &str = "name";
/// Milliseconds since 1970, for lists with the newest first.
const AT: &str = "at";
pub const VALUE: &str = "value";
const CLIENT: &str = "client_id";
const REDIRECT: &str = "redirect_uri";
const AGENT: &str = "user_agent";
const TOKEN: &str = "refresh_token";

/// The parts of the app that are shared.
pub struct Mine<'a> {
    pub prefs: &'a mut Prefs,
    pub saved: &'a mut Option<Saved>,
    pub accounts: &'a mut Vec<Saved>,
}

/// How they were when they were last the same as the records.
#[derive(Default, Clone)]
pub struct Then {
    prefs: Prefs,
    api: Option<ApiConfig>,
    /// The refresh tokens by [`account_id`].
    tokens: BTreeMap<String, String>,
}

/// What came from other devices.
#[derive(Default, Debug, PartialEq, Eq)]
pub struct News {
    pub prefs: bool,
    /// The API settings, or the login in use.
    pub identity: bool,
    pub accounts: bool,
    /// The posts that were opened.
    pub posts: bool,
}

impl Then {
    pub fn of(m: &Mine) -> Then {
        Then { prefs: m.prefs.clone(), api: api_of(m.saved.as_ref()), tokens: tokens(m) }
    }
}

fn api_of(s: Option<&Saved>) -> Option<ApiConfig> {
    s.map(|s| ApiConfig { client_id: s.client_id.clone(), redirect_uri: s.redirect().to_owned(), user_agent: s.user_agent.clone().filter(|u| !u.is_empty()) })
}

/// With the client ID, which a refresh token belongs to.
fn account_id(s: &Saved) -> Option<String> {
    s.username.as_deref().filter(|n| is_name(n)).map(|n| format!("{}/{}", s.client_id, n.to_ascii_lowercase()))
}

fn signed_in<'a>(m: &'a Mine) -> impl Iterator<Item = (String, &'a Saved)> {
    // The login in use last: its token is the newest.
    m.accounts.iter().chain(m.saved.as_ref()).filter(|s| s.refresh_token.is_some()).filter_map(|s| Some((account_id(s)?, s)))
}

fn tokens(m: &Mine) -> BTreeMap<String, String> {
    signed_in(m).map(|(id, s)| (id, s.refresh_token.clone().unwrap_or_default())).collect()
}

fn fields<const N: usize>(f: [(&str, &str); N]) -> BTreeMap<String, Value> {
    f.into_iter().map(|(k, v)| (k.to_owned(), Value::text(v))).collect()
}

pub fn text<'a>(f: &'a BTreeMap<String, Value>, name: &str) -> Option<&'a str> {
    match f.get(name) {
        Some(Value::Text(t)) => Some(t),
        _ => None,
    }
}

/// Names that Reddit can have. Others stay on this TV, and are not taken from elsewhere: they end
/// up in addresses.
fn is_name(s: &str) -> bool {
    (1..=40).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn is_typed(s: &str) -> bool {
    (1..=300).contains(&s.len()) && !s.chars().any(char::is_control)
}

fn is_token(s: &str) -> bool {
    (1..=2000).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_graphic())
}

// Lists ------------------------------------------------------------------------------------------

struct List {
    collection: &'static str,
    of: fn(&mut Prefs) -> &mut Vec<String>,
    is_ok: fn(&str) -> bool,
    /// Newest first, with at most so many.
    newest: Option<usize>,
}

const LISTS: [List; 5] = [
    List { collection: FAVORITES, of: |p| &mut p.favorites, is_ok: is_name, newest: None },
    List { collection: FILTER_SUBS, of: |p| &mut p.filter_subs, is_ok: is_name, newest: None },
    List { collection: FILTER_WORDS, of: |p| &mut p.filter_words, is_ok: is_typed, newest: None },
    List { collection: SEARCHES, of: |p| &mut p.history, is_ok: is_typed, newest: Some(prefs::SEARCHES_MAX) },
    List { collection: RECENT, of: |p| &mut p.recent_subs, is_ok: is_name, newest: Some(prefs::RECENT_MAX) },
];

impl List {
    /// `had`: the records that `before` was made from.
    fn put(&self, batch: &mut Batch, before: &[String], after: &[String], had: &Items, now_ms: i64) {
        let has = |list: &[String], id: &str| list.iter().any(|n| n.to_lowercase() == id);
        let mut done = BTreeSet::new();
        for (i, name) in after.iter().enumerate().filter(|(_, n)| (self.is_ok)(n)) {
            let id = name.to_lowercase();
            let is_new = !has(before, &id) || (self.newest.is_some() && i == 0 && before.first() != Some(name));
            if is_new && done.insert(id.clone()) {
                let mut f = fields([(NAME, name)]);
                if self.newest.is_some() {
                    f.insert(AT.to_owned(), Value::Int(now_ms - i as i64));
                }
                batch.put(self.collection, &id, f);
            }
        }
        // For the newest, also those that were too many to be shown.
        for id in had.keys().filter(|id| !has(after, id) && (self.newest.is_some() || has(before, id))) {
            batch.delete(self.collection, id);
        }
    }

    fn take(&self, items: &Items, p: &mut Prefs) -> bool {
        let list = (self.of)(p);
        let ok = items.iter().filter(|(id, _)| (self.is_ok)(id) && id.to_lowercase() == **id);
        let mut found: Vec<(i64, String)> = ok
            .map(|(id, item)| {
                let name = text(&item.fields, NAME).filter(|n| (self.is_ok)(n) && n.to_lowercase() == *id).unwrap_or(id);
                let at = item.fields.get(AT).map_or(0, |v| if let Value::Int(at) = v { *at } else { 0 });
                (at, name.to_owned())
            })
            .collect();
        match self.newest {
            Some(max) => {
                found.sort_by(|a, b| b.cmp(a));
                found.truncate(max);
            }
            None => {
                found.extend(list.iter().filter(|n| !(self.is_ok)(n)).map(|n| (0, n.clone())));
                found.sort_by_key(|(_, n)| n.to_lowercase());
            }
        }
        let found: Vec<String> = found.into_iter().map(|(_, n)| n).collect();
        let changed = found != *list;
        *list = found;
        changed
    }
}

// Values -----------------------------------------------------------------------------------------

/// Settings that are not an option with fixed values. Empty: not set.
const TYPED: [&str; 4] = ["imgur_client_id", "idle_sub", "last_feed", "adult_ok"];

fn typed(p: &Prefs, key: &str) -> String {
    match key {
        "imgur_client_id" => p.imgur_client_id.clone().unwrap_or_default(),
        "idle_sub" => p.idle_sub.clone().unwrap_or_default(),
        "last_feed" => p.last_feed.clone().unwrap_or_default(),
        _ => if p.adult_ok { "on" } else { "" }.to_owned(),
    }
}

fn set_typed(p: &mut Prefs, key: &str, v: &str) {
    let some = (!v.is_empty()).then(|| v.to_owned());
    match key {
        "imgur_client_id" if v.is_empty() || (is_name(v) && v.len() <= 40) => p.imgur_client_id = some,
        "idle_sub" if v.is_empty() || is_name(v) => p.idle_sub = some,
        "last_feed" if v.is_empty() || is_name(v.strip_prefix("r/").unwrap_or(v)) => p.last_feed = some,
        "adult_ok" => p.adult_ok = v == "on",
        _ => {}
    }
}

/// Every setting with its value now.
fn settings(p: &Prefs) -> BTreeMap<&'static str, String> {
    let options = prefs::OPTS.iter().map(|o| (o.key, p.get(o.key).to_owned()));
    options.chain(TYPED.iter().map(|k| (*k, typed(p, k)))).collect()
}

fn is_sort(slot: &str, sort: &str) -> bool {
    is_name(slot.strip_prefix('@').unwrap_or(slot)) && (1..=40).contains(&sort.len()) && sort.bytes().all(|b| b.is_ascii_alphanumeric() || b == b':' || b == b'_')
}

fn put_api(batch: &mut Batch, api: &ApiConfig) {
    // Together, because they belong together.
    batch.put(API, REDDIT, fields([(CLIENT, &api.client_id), (REDIRECT, &api.redirect_uri), (AGENT, api.user_agent.as_deref().unwrap_or_default())]));
}

fn put_account(batch: &mut Batch, id: &str, s: &Saved) {
    let (name, token) = (s.username.as_deref().unwrap_or_default(), s.refresh_token.as_deref().unwrap_or_default());
    batch.put(ACCOUNTS, id, fields([(NAME, name), (CLIENT, &s.client_id), (TOKEN, token)]));
}

// All of it --------------------------------------------------------------------------------------

/// Stores what the user changed on this TV since `then`. `had` has the records of that moment.
/// Returns whether `sync_accounts` or `sync_values` has more now. If the TV forgot that, it would
/// take an account that somebody signed out of for one that the others do not have yet.
pub fn put(app: &App, then: &Then, m: &mut Mine, had: impl Fn(&str) -> Arc<Items>, now_ms: i64) -> Result<bool, Error> {
    let mut before = then.prefs.clone();
    let now = tokens(m);
    let mut values = Vec::new();
    app.batch(|batch| {
        for l in &LISTS {
            let (before, after) = ((l.of)(&mut before), (l.of)(m.prefs));
            if before != after {
                l.put(batch, before, after, &had(l.collection), now_ms);
            }
        }
        let was = settings(&then.prefs);
        for (key, value) in settings(m.prefs).iter().filter(|(k, v)| was.get(*k) != Some(v)) {
            batch.put(SETTINGS, key, fields([(VALUE, value)]));
            values.push(format!("{SETTINGS}/{key}"));
        }
        for (slot, sort) in m.prefs.sub_sorts.iter().filter(|(k, v)| then.prefs.sub_sorts.get(*k) != Some(v) && is_sort(k, v)) {
            batch.put(SORTS, slot, fields([(VALUE, sort)]));
            values.push(format!("{SORTS}/{slot}"));
        }
        if let Some(api) = api_of(m.saved.as_ref()).filter(|a| then.api.as_ref() != Some(a)) {
            put_api(batch, &api);
        }
        for (id, s) in signed_in(m).filter(|(id, _)| then.tokens.get(id) != now.get(id)) {
            put_account(batch, &id, s);
        }
    })?;
    let known = m.prefs.sync_accounts.len();
    let is_new = values.into_iter().fold(false, |any, v| m.prefs.sync_values.insert(v) || any);
    for id in now.into_keys().filter(|id| !then.tokens.contains_key(id)) {
        know(m.prefs, id);
    }
    Ok(is_new || m.prefs.sync_accounts.len() > known)
}

/// The lists that are on the TV already go in once. Later the records count.
pub fn seed_lists(app: &App, p: &mut Prefs, only_new: bool, now_ms: i64) -> Result<(), Error> {
    app.batch(|batch| {
        for l in LISTS.iter().filter(|l| !only_new || l.collection != FAVORITES) {
            l.put(batch, &[], (l.of)(p), &Items::new(), now_ms);
        }
    })
}

/// Adds what the other devices have no value for, once this TV has read everything that they have.
pub fn fill(app: &App, m: &mut Mine) -> Result<(), Error> {
    let (values, sorts) = (app.list(SETTINGS), app.list(SORTS));
    let default = settings(&Prefs::default());
    let mut new = Vec::new();
    app.batch(|batch| {
        for (key, value) in settings(m.prefs).iter().filter(|(k, v)| !values.contains_key(**k) && default.get(*k) != Some(v)) {
            batch.put(SETTINGS, key, fields([(VALUE, value)]));
            new.push(format!("{SETTINGS}/{key}"));
        }
        for (slot, sort) in m.prefs.sub_sorts.iter().filter(|(k, v)| !sorts.contains_key(*k) && is_sort(k, v)) {
            batch.put(SORTS, slot, fields([(VALUE, sort)]));
            new.push(format!("{SORTS}/{slot}"));
        }
        if let Some(api) = api_of(m.saved.as_ref()).filter(|_| app.get(API, REDDIT).is_none()) {
            put_api(batch, &api);
        }
    })?;
    m.prefs.sync_values.extend(new);
    fill_accounts(app, m)
}

fn fill_accounts(app: &App, m: &mut Mine) -> Result<(), Error> {
    let there = app.list(ACCOUNTS);
    let mine: BTreeMap<String, &Saved> = signed_in(m).filter(|(id, _)| !there.contains_key(id) && !m.prefs.sync_accounts.contains(id)).collect();
    app.batch(|batch| mine.iter().for_each(|(id, s)| put_account(batch, id, s)))?;
    for id in mine.into_keys().collect::<Vec<_>>() {
        know(m.prefs, id);
    }
    Ok(())
}

fn know(p: &mut Prefs, id: String) {
    if !p.sync_accounts.contains(&id) {
        p.sync_accounts.push(id);
    }
}

/// The user signed out, or Reddit refused the login. In that case others may have a newer one, so
/// `only_this` keeps a record with another token.
pub fn delete_account(app: &App, p: &mut Prefs, s: &Saved, only_this: bool) -> Result<(), Error> {
    let Some(id) = account_id(s) else { return Ok(()) };
    if let Some(item) = app.get(ACCOUNTS, &id) {
        if !only_this || text(&item.fields, TOKEN) == s.refresh_token.as_deref() {
            app.delete(ACCOUNTS, &id)?;
        }
    }
    p.sync_accounts.retain(|k| *k != id);
    Ok(())
}

pub fn has_account(app: &App, s: &Saved) -> bool {
    account_id(s).is_some_and(|id| app.get(ACCOUNTS, &id).is_some())
}

/// The token that another device got for the same account.
pub fn newer_token(app: &App, s: &Saved) -> Option<String> {
    let item = app.get(ACCOUNTS, &account_id(s)?)?;
    text(&item.fields, TOKEN).filter(|t| is_token(t) && s.refresh_token.as_deref() != Some(t)).map(str::to_owned)
}

/// Makes the app's data what the records say. `keeps`: the records are about to be replaced, so
/// accounts that are missing were not signed out.
pub fn take(app: &App, m: &mut Mine, keeps: bool) -> Result<News, Error> {
    let mut news = News::default();
    for l in &LISTS {
        news.prefs |= l.take(&app.list(l.collection), m.prefs);
    }
    let was = settings(m.prefs);
    if !keeps {
        let known: BTreeSet<String> = [SETTINGS, SORTS].iter().flat_map(|c| app.list(c).keys().map(|id| format!("{c}/{id}")).collect::<Vec<_>>()).collect();
        for gone in m.prefs.sync_values.clone().iter().filter(|k| !known.contains(*k)) {
            match gone.split_once('/') {
                Some((SETTINGS, key)) => match prefs::opt(key) {
                    Some(o) => m.prefs.set(key, o.default),
                    None => set_typed(m.prefs, key, ""),
                },
                Some((SORTS, slot)) => drop(m.prefs.sub_sorts.remove(slot)),
                _ => {}
            }
        }
        news.prefs |= m.prefs.sync_values != known;
        m.prefs.sync_values = known;
    }
    for (key, item) in app.list(SETTINGS).iter() {
        let Some(v) = text(&item.fields, VALUE) else { continue };
        match prefs::opt(key) {
            // A newer version of the app may have options and values that this one lacks.
            Some(o) if o.values.iter().any(|(k, _)| *k == v) => m.prefs.set(key, v),
            Some(_) => {}
            None => set_typed(m.prefs, key, v),
        }
    }
    news.prefs |= settings(m.prefs) != was;
    for (slot, item) in app.list(SORTS).iter() {
        if let Some(v) = text(&item.fields, VALUE).filter(|v| is_sort(slot, v)) {
            news.prefs |= m.prefs.sub_sorts.insert(slot.clone(), v.to_owned()).as_deref() != Some(v);
        }
    }
    take_api(app, m, &mut news)?;
    take_accounts(app, m, keeps, &mut news);
    Ok(news)
}

fn take_api(app: &App, m: &mut Mine, news: &mut News) -> Result<(), Error> {
    let Some(item) = app.get(API, REDDIT) else { return Ok(()) };
    let of = |name| text(&item.fields, name).unwrap_or_default();
    let Ok(api) = ApiConfig::from_fields(of(CLIENT), of(REDIRECT), of(AGENT)) else { return Ok(()) };
    if api_of(m.saved.as_ref()).as_ref() == Some(&api) {
        return Ok(());
    }
    // Logins of another client ID do not work any more here, but they are not lost.
    fill_accounts(app, m)?;
    news.prefs = true;
    let saved = api.merged(m.saved.as_ref());
    crate::accounts::reconcile(m.accounts, Some(&saved));
    *m.saved = Some(saved);
    news.identity = true;
    news.accounts = true;
    Ok(())
}

fn take_accounts(app: &App, m: &mut Mine, keeps: bool, news: &mut News) {
    let Some(mut saved) = m.saved.clone() else { return };
    let there = app.list(ACCOUNTS);
    if !keeps {
        let gone: Vec<String> = m.prefs.sync_accounts.iter().filter(|id| !there.contains_key(*id)).cloned().collect();
        if !gone.is_empty() {
            let is_gone = |s: &Saved| account_id(s).is_some_and(|id| gone.contains(&id));
            m.prefs.sync_accounts.retain(|id| !gone.contains(id));
            news.prefs = true;
            news.accounts |= m.accounts.iter().any(is_gone);
            m.accounts.retain(|s| !is_gone(s));
            if saved.refresh_token.is_some() && is_gone(&saved) {
                saved = crate::accounts::signed_out(&saved);
                news.identity = true;
            }
        }
    }
    // Whoever chose to browse without an account on this TV goes on with that.
    let had_none = m.accounts.is_empty() && saved.refresh_token.is_none();
    for (id, item) in there.iter() {
        let of = |name| text(&item.fields, name).unwrap_or_default();
        let (name, token) = (of(NAME), of(TOKEN));
        let theirs = Saved { username: Some(name.to_owned()), refresh_token: Some(token.to_owned()), ..crate::accounts::signed_out(&saved) };
        if of(CLIENT) != saved.client_id || !is_token(token) || account_id(&theirs).as_ref() != Some(id) {
            continue;
        }
        if !keeps && !m.prefs.sync_accounts.contains(id) {
            know(m.prefs, id.clone());
            news.prefs = true;
        }
        let is_it = |s: &Saved| account_id(s).as_ref() == Some(id);
        if !m.accounts.iter().any(|s| is_it(s) && s.refresh_token == theirs.refresh_token) {
            crate::accounts::upsert(m.accounts, theirs.clone());
            news.accounts = true;
        }
        if saved.refresh_token.is_some() && is_it(&saved) && saved.refresh_token != theirs.refresh_token {
            saved = theirs;
            news.identity = true;
        }
    }
    if (had_none || news.identity) && saved.refresh_token.is_none() {
        if let Some(first) = m.accounts.first().and_then(|a| a.username.as_deref()).and_then(|n| crate::accounts::switch_to(m.accounts, &saved, n)) {
            saved = first;
            news.identity = true;
        }
    }
    *m.saved = Some(saved);
}

// Posts ------------------------------------------------------------------------------------------

/// The posts opened (dimmed or left out in feeds): a record per day, with the time by post.
const READ: &str = "read";
/// When each post was last visited, and how many comments it had: `[time, comments]`.
const VISITS: &str = "visits";
/// Of those that were read before the sharing began nobody knows when. These hold so many each.
const EARLIER: usize = 50;

/// What the user opened and is not in the records yet.
#[derive(Default)]
pub struct Opened {
    read: BTreeMap<String, i64>,
    visits: BTreeMap<String, Visit>,
}

/// The records that the app's own lists were made from.
#[derive(Default)]
pub struct Days {
    read: Arc<Items>,
    visits: Arc<Items>,
}

impl Opened {
    /// `at`: seconds since 1970.
    pub fn read(&mut self, id: &str, at: i64) {
        self.read.insert(id.to_owned(), at);
    }
    pub fn visit(&mut self, id: &str, v: Visit) {
        self.visits.insert(id.to_owned(), v);
    }
    pub fn forget_read(&mut self) {
        self.read.clear();
    }

    /// Stores them. They are kept if that fails.
    pub fn put(&mut self, app: &App) -> Result<(), Error> {
        let mut days: BTreeMap<(&str, String), BTreeMap<String, Value>> = BTreeMap::new();
        for (id, at) in self.read.iter().filter(|(id, _)| is_post(id)) {
            days.entry((READ, day(*at))).or_default().insert(id.clone(), Value::Int(*at));
        }
        for (id, v) in self.visits.iter().filter(|(id, _)| is_post(id)) {
            days.entry((VISITS, day(v.at))).or_default().insert(id.clone(), visit_value(*v));
        }
        app.batch(|batch| days.into_iter().for_each(|((collection, day), posts)| batch.put(collection, &day, posts)))?;
        *self = Opened::default();
        Ok(())
    }
}

fn is_post(id: &str) -> bool {
    (1..=16).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric())
}

fn day(at: i64) -> String {
    format!("{:05}", at.max(0) / 86_400)
}

fn visit_value(v: Visit) -> Value {
    Value::Array(vec![Value::Int(v.at), Value::Int(v.comments)])
}

/// The posts opened before the sharing began.
pub fn seed_posts(app: &App, read: &ReadPosts, seen: &SeenPosts) -> Result<(), Error> {
    let mut earlier = read.after(None);
    earlier.reverse();
    app.batch(|batch| {
        // Their order is known. As times, their places come before every real one.
        let places: Vec<(usize, &String)> = earlier.iter().enumerate().filter(|(_, id)| is_post(id)).collect();
        for (n, part) in places.chunks(EARLIER).enumerate() {
            batch.put(READ, &format!("earlier{n:03}"), part.iter().map(|(i, id)| ((*id).clone(), Value::Int(*i as i64))).collect());
        }
        let mut days: BTreeMap<String, BTreeMap<String, Value>> = BTreeMap::new();
        for (id, v) in seen.all().filter(|(id, _)| is_post(id)) {
            days.entry(day(v.at)).or_default().insert(id.to_owned(), visit_value(v));
        }
        for (day, posts) in days {
            for (n, part) in posts.into_iter().collect::<Vec<_>>().chunks(1000).enumerate() {
                let id = if n == 0 { day.clone() } else { format!("{day}-{n}") };
                batch.put(VISITS, &id, part.iter().cloned().collect());
            }
        }
    })
}

/// Makes the read posts and the visits what the records say, if those are new. Returns whether
/// each of them changed.
pub fn take_posts(app: &App, days: &mut Days, read: &mut ReadPosts, seen: &mut SeenPosts) -> Result<(bool, bool), Error> {
    let (r, v) = (app.list(READ), app.list(VISITS));
    let mut changed = (false, false);
    if !Arc::ptr_eq(&r, &days.read) && *r != *days.read {
        let mut newest: BTreeMap<&str, i64> = BTreeMap::new();
        for (id, value) in r.values().flat_map(|day| &day.fields) {
            if let (true, Value::Int(at)) = (is_post(id), value) {
                let known = newest.entry(id).or_insert(*at);
                *known = (*known).max(*at);
            }
        }
        let mut order: Vec<(i64, &str)> = newest.into_iter().map(|(id, at)| (at, id)).collect();
        order.sort_unstable();
        let mut now = ReadPosts::default();
        for (_, id) in &order[order.len().saturating_sub(prefs::READ_MAX)..] {
            now.add(id);
        }
        changed.0 = now.after(None) != read.after(None);
        *read = now;
        drop_old(app, READ, &r, prefs::READ_MAX)?;
        days.read = r;
    }
    if !Arc::ptr_eq(&v, &days.visits) && *v != *days.visits {
        let mut all: Vec<(i64, &str, i64)> = Vec::new();
        for (id, value) in v.values().flat_map(|day| &day.fields).filter(|(id, _)| is_post(id)) {
            if let Value::Array(a) = value {
                if let [Value::Int(at), Value::Int(comments)] = a[..] {
                    all.push((at, id, comments));
                }
            }
        }
        all.sort_unstable();
        let mut now = SeenPosts::default();
        for (at, id, comments) in all {
            now.visit(id, Visit { at, comments });
        }
        changed.1 = !now.all().eq(seen.all());
        *seen = now;
        drop_old(app, VISITS, &v, crate::seen::SEEN_MAX)?;
        days.visits = v;
    }
    Ok(changed)
}

/// Deletes the oldest days that nobody needs, because newer ones have enough posts.
fn drop_old(app: &App, collection: &str, items: &Items, enough: usize) -> Result<(), Error> {
    let mut have = 0;
    let mut old = Vec::new();
    // "earlier…" is older than every day, although it comes after them.
    let (earlier, days): (Vec<_>, Vec<_>) = items.iter().partition(|(id, _)| id.starts_with('e'));
    for (id, item) in days.iter().rev().chain(earlier.iter().rev()) {
        if have >= enough {
            old.push((*id).clone());
        }
        have += item.fields.len();
    }
    app.batch(|batch| old.iter().for_each(|id| batch.delete(collection, id)))
}

/// The user cleared the history of read posts, for all devices.
pub fn clear_read(app: &App) -> Result<(), Error> {
    app.batch(|batch| app.list(READ).keys().for_each(|day| batch.delete(READ, day)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use kybisis_client::{Options, Transport};

    struct NoNet;
    impl Transport for NoNet {
        fn run(&self, _: http::Request<Vec<u8>>) -> Result<http::Response<Vec<u8>>, String> {
            Err("no network".into())
        }
    }

    const ID: &str = "abcdefghijklmn";
    const OTHER: &str = "zyxwvutsrqponm";

    /// A TV with its own data, and records that a test can also edit as if it were another device.
    struct Tv {
        dir: std::path::PathBuf,
        app: App,
        prefs: Prefs,
        saved: Option<Saved>,
        accounts: Vec<Saved>,
        then: Then,
        had: Arc<kybisis_client::Content>,
    }

    impl Tv {
        fn new(name: &str) -> Tv {
            let dir = std::env::temp_dir().join(format!("rdtnative-shared-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let mut options = Options::new(dir.join("sync.db"), "a.b");
            options.transport = Some(Arc::new(NoNet));
            let app = App::open(options, || {}).unwrap();
            let had = app.content();
            Tv { dir, app, prefs: Prefs::default(), saved: None, accounts: Vec::new(), then: Then::default(), had }
        }
        fn with(mut self, client: &str, name: &str, token: &str) -> Tv {
            let s = login(client, name, token);
            self.accounts.push(s.clone());
            self.saved = Some(s);
            self
        }
        fn mine<R>(&mut self, f: impl FnOnce(&App, &mut Mine) -> R) -> R {
            f(&self.app, &mut Mine { prefs: &mut self.prefs, saved: &mut self.saved, accounts: &mut self.accounts })
        }
        fn take(&mut self) -> News {
            let news = self.mine(|app, m| take(app, m, false).unwrap());
            self.same();
            news
        }
        fn same(&mut self) {
            self.had = self.app.content();
            self.then = self.mine(|_, m| Then::of(m));
        }
        fn fill(&mut self) {
            self.mine(|app, m| fill(app, m).unwrap());
            self.same();
        }
        fn put(&mut self, now_ms: i64) -> bool {
            let (then, had) = (self.then.clone(), self.had.clone());
            let is_new = self.mine(|app, m| put(app, &then, m, |c| had.collection(c), now_ms).unwrap());
            self.same();
            is_new
        }
        fn active(&self) -> (Option<&str>, Option<&str>) {
            self.saved.as_ref().map_or((None, None), |s| (s.username.as_deref(), s.refresh_token.as_deref()))
        }
        /// What another device would write.
        fn login_elsewhere(&self, client: &str, name: &str, token: &str) {
            let s = login(client, name, token);
            self.app.batch(|b| put_account(b, &account_id(&s).unwrap(), &s)).unwrap();
        }
        fn api_elsewhere(&self, client: &str) {
            self.app.batch(|b| put_api(b, &ApiConfig::from_fields(client, "", "").unwrap())).unwrap();
        }
    }

    impl Drop for Tv {
        fn drop(&mut self) {
            self.app.close();
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn login(client: &str, name: &str, token: &str) -> Saved {
        Saved {
            client_id: client.into(),
            device_id: "d".repeat(30),
            username: Some(name.into()),
            refresh_token: Some(token.into()),
            access_token: Some("SHORT-LIVED".into()),
            ..Saved::default()
        }
    }

    #[test]
    fn a_new_tv_gets_the_api_settings_and_the_login() {
        let mut tv = Tv::new("new");
        tv.api_elsewhere(ID);
        tv.login_elsewhere(ID, "Bob", "RT");
        let news = tv.take();
        assert!(news.identity && news.accounts);
        assert_eq!(tv.active(), (Some("Bob"), Some("RT")));
        let s = tv.saved.clone().unwrap();
        assert!(s.access_token.is_none() && !s.device_id.is_empty());
        assert_eq!(tv.take(), News::default());
    }

    #[test]
    fn a_missing_record_never_signs_anybody_out() {
        let mut tv = Tv::new("missing").with(ID, "Bob", "RT");
        tv.prefs.imgur_client_id = Some("abc".into());
        assert_eq!(tv.take(), News::default());
        assert_eq!(tv.active(), (Some("Bob"), Some("RT")));
        tv.fill();
        // What others get is what they need, and nothing of this TV alone.
        let account = tv.app.get(ACCOUNTS, "abcdefghijklmn/bob").unwrap();
        assert_eq!(account.fields, fields([(NAME, "Bob"), (CLIENT, ID), (TOKEN, "RT")]));
        let everything = format!("{:?}", tv.app.content());
        assert!(!everything.contains("SHORT-LIVED") && !everything.contains(&"d".repeat(30)));
        assert_eq!(text(&tv.app.get(SETTINGS, "imgur_client_id").unwrap().fields, VALUE), Some("abc"));
        assert_eq!(tv.take(), News::default());
    }

    #[test]
    fn signing_out_elsewhere_signs_out_here() {
        let mut tv = Tv::new("out").with(ID, "Bob", "RT");
        tv.fill();
        tv.login_elsewhere(ID, "Alice", "RT2");
        tv.take();
        assert_eq!(tv.accounts.len(), 2);
        assert_eq!(tv.active().0, Some("Bob"));
        tv.app.delete(ACCOUNTS, "abcdefghijklmn/bob").unwrap();
        assert!(tv.take().identity);
        assert_eq!(tv.accounts.len(), 1);
        // It does not go back in.
        tv.fill();
        assert!(tv.app.get(ACCOUNTS, "abcdefghijklmn/bob").is_none());
        assert_eq!(tv.saved.as_ref().unwrap().client_id, ID);
    }

    #[test]
    fn a_login_made_while_connected_does_not_come_back() {
        let mut tv = Tv::new("later");
        tv.take();
        tv.fill();
        tv = tv.with(ID, "Bob", "RT");
        assert!(tv.put(1), "the TV has to remember the account");
        assert!(!tv.put(2));
        // While this TV is off, the user signs out on another one.
        tv.app.delete(ACCOUNTS, "abcdefghijklmn/bob").unwrap();
        tv.then = Then::default();
        tv.take();
        tv.fill();
        assert!(tv.accounts.is_empty() && tv.app.list(ACCOUNTS).is_empty());
        assert_eq!(tv.active(), (None, None));
    }

    #[test]
    fn a_refused_login_does_not_end_a_newer_one() {
        let mut tv = Tv::new("refused").with(ID, "Bob", "OLD");
        tv.fill();
        tv.login_elsewhere(ID, "Bob", "NEW");
        let old = login(ID, "Bob", "OLD");
        assert_eq!(newer_token(&tv.app, &old).as_deref(), Some("NEW"));
        delete_account(&tv.app, &mut tv.prefs, &old, true).unwrap();
        assert!(tv.app.get(ACCOUNTS, "abcdefghijklmn/bob").is_some());
        assert!(tv.take().identity);
        assert_eq!(tv.active(), (Some("Bob"), Some("NEW")));
        let new = tv.saved.clone().unwrap();
        assert_eq!(newer_token(&tv.app, &new), None);
        delete_account(&tv.app, &mut tv.prefs, &new, true).unwrap();
        assert!(tv.app.get(ACCOUNTS, "abcdefghijklmn/bob").is_none());
    }

    #[test]
    fn a_login_refused_here_only_stays_for_the_others() {
        let mut tv = Tv::new("here").with(ID, "Bob", "RT");
        tv.fill();
        let bob = tv.saved.clone().unwrap();
        assert!(has_account(&tv.app, &bob));
        // What the host does: it goes on without an account.
        tv.saved = Some(crate::accounts::signed_out(&bob));
        tv.put(1);
        tv.take();
        assert_eq!(tv.active(), (None, None), "it would fail again at once");
        assert!(has_account(&tv.app, &bob) && tv.accounts.len() == 1);
    }

    #[test]
    fn another_client_id_keeps_the_logins_of_this_tv() {
        let mut tv = Tv::new("client").with(ID, "Bob", "RT");
        tv.api_elsewhere(OTHER);
        tv.login_elsewhere(OTHER, "Carol", "RT3");
        tv.take();
        assert_eq!(tv.active(), (Some("Carol"), Some("RT3")));
        assert!(tv.app.get(ACCOUNTS, "abcdefghijklmn/bob").is_some());
        // Back again, and so is the login.
        tv.api_elsewhere(ID);
        tv.take();
        assert_eq!(tv.active(), (Some("Bob"), Some("RT")));
    }

    #[test]
    fn replacing_the_lists_signs_nobody_out() {
        let mut tv = Tv::new("replace").with(ID, "Bob", "RT");
        tv.fill();
        tv.prefs.sync_accounts.clear();
        tv.mine(|app, m| take(app, m, true).unwrap());
        assert!(tv.prefs.sync_accounts.is_empty());
        // Now the records are those of the others.
        tv.app.delete(ACCOUNTS, "abcdefghijklmn/bob").unwrap();
        tv.take();
        assert_eq!(tv.active(), (Some("Bob"), Some("RT")));
    }

    #[test]
    fn settings_go_both_ways_and_back_to_the_default() {
        let mut tv = Tv::new("settings");
        tv.prefs.set("nsfw", "hide");
        tv.put(1);
        assert_eq!(text(&tv.app.get(SETTINGS, "nsfw").unwrap().fields, VALUE), Some("hide"));
        assert_eq!(tv.app.list(SETTINGS).len(), 1);
        let default = Prefs::default().get("nsfw").to_owned();
        tv.app.put(SETTINGS, "nsfw", fields([(VALUE, &default)])).unwrap();
        tv.app.put(SETTINGS, "clock", fields([(VALUE, "nonsense")])).unwrap();
        tv.app.put(SETTINGS, "from_the_future", fields([(VALUE, "x")])).unwrap();
        tv.app.put(SETTINGS, "idle_sub", fields([(VALUE, "../x")])).unwrap();
        tv.app.put(SORTS, "@popular", fields([(VALUE, "top:week")])).unwrap();
        assert!(tv.take().prefs);
        assert_eq!(tv.prefs.get("nsfw"), default);
        assert_eq!(tv.prefs.get("clock"), "off");
        assert_eq!(tv.prefs.idle_sub, None);
        assert_eq!(tv.prefs.sub_sorts["@popular"], "top:week");
    }

    #[test]
    fn lists_merge_and_strange_names_stay_out() {
        let mut tv = Tv::new("lists");
        tv.prefs.favorites = vec!["pics".into(), "user/x/m/y".into()];
        tv.put(1);
        tv.prefs.toggle_favorite("CATS");
        tv.prefs.toggle_favorite("PICS");
        tv.put(2);
        assert_eq!(tv.app.list(FAVORITES).keys().collect::<Vec<_>>(), ["cats"]);
        for (id, name) in [("dogs", "Dogs"), ("birds", "../x?y"), ("../evil", "evil"), ("CATS", "cats")] {
            tv.app.put(FAVORITES, id, fields([(NAME, name)])).unwrap();
        }
        assert!(tv.take().prefs);
        assert_eq!(tv.prefs.favorites, ["birds", "CATS", "Dogs", "user/x/m/y"]);
    }

    #[test]
    fn the_newest_searches_come_first_and_can_be_forgotten() {
        let mut tv = Tv::new("searches");
        for (n, q) in ["one", "two", "One"].iter().enumerate() {
            tv.prefs.remember_search(q);
            tv.put(1000 * (n as i64 + 1));
        }
        assert_eq!(tv.prefs.history, ["One", "two"]);
        let mut theirs = fields([(NAME, "theirs")]);
        theirs.insert(AT.into(), Value::Int(2500));
        tv.app.put(SEARCHES, "theirs", theirs).unwrap();
        tv.take();
        assert_eq!(tv.prefs.history, ["One", "theirs", "two"]);
        for n in 0..40 {
            tv.prefs.remember_search(&format!("q{n}"));
            tv.put(10_000 + n);
        }
        assert_eq!(tv.app.list(SEARCHES).len(), prefs::SEARCHES_MAX);
        assert_eq!(tv.prefs.history[0], "q39");
        tv.prefs.history.clear();
        tv.put(20_000);
        assert!(tv.app.list(SEARCHES).is_empty());
    }

    #[test]
    fn read_posts_and_visits_go_both_ways() {
        let tv = Tv::new("posts");
        let (mut read, mut seen, mut days) = (ReadPosts::default(), SeenPosts::default(), Days::default());
        for n in 0..5200 {
            read.add(&format!("old{n}"));
        }
        seen.visit("a", Visit { at: 90_000, comments: 3 });
        seed_posts(&tv.app, &read, &seen).unwrap();
        assert_eq!(take_posts(&tv.app, &mut days, &mut read, &mut seen).unwrap(), (false, false));
        assert_eq!(read.after(None).len(), prefs::READ_MAX);
        // One that was read here, one elsewhere on the same day, and an earlier visit elsewhere.
        let mut opened = Opened::default();
        opened.read("here", 2_000_000);
        opened.visit("a", Visit { at: 2_000_000, comments: 9 });
        opened.put(&tv.app).unwrap();
        tv.app.put(READ, &day(2_000_001), BTreeMap::from([("there".into(), Value::Int(2_000_001))])).unwrap();
        tv.app.put(VISITS, &day(100_000), BTreeMap::from([("a".into(), visit_value(Visit { at: 100_000, comments: 4 }))])).unwrap();
        assert_eq!(take_posts(&tv.app, &mut days, &mut read, &mut seen).unwrap(), (true, true));
        assert_eq!(read.after(None)[..3], ["there", "here", "old5199"]);
        assert_eq!(seen.get("a"), Some(Visit { at: 2_000_000, comments: 9 }));
        // Whole records of the oldest go once the others are enough.
        for n in 0..200 {
            opened.read(&format!("new{n}"), 3_000_000 + n);
        }
        opened.put(&tv.app).unwrap();
        take_posts(&tv.app, &mut days, &mut read, &mut seen).unwrap();
        let count = || tv.app.list(READ).values().map(|d| d.fields.len()).sum::<usize>();
        assert!((prefs::READ_MAX..prefs::READ_MAX + 2 * EARLIER).contains(&count()), "{}", count());
        clear_read(&tv.app).unwrap();
        take_posts(&tv.app, &mut days, &mut read, &mut seen).unwrap();
        assert!(read.after(None).is_empty());
        assert!(seen.get("a").is_some());
    }

    #[test]
    fn earlier_lists_and_settings_come_back_but_no_login() {
        use crate::earlier::{load, What};
        let mut tv = Tv::new("earlier").with(ID, "Bob", "RT");
        tv.fill();
        // It may be from the middle of that. The next change makes another one.
        tv.app.forget_points().unwrap();
        tv.prefs.favorites = vec!["aww".into(), "Rust".into()];
        tv.prefs.set("text_scale", "150");
        tv.put(1);
        assert_eq!(tv.prefs.get("text_scale"), "150");
        let first = load(&tv.app).unwrap();
        let names = |all: &[crate::earlier::Earlier]| -> Vec<(String, What)> { all.iter().flat_map(|e| &e.changes).map(|c| (c.key.id.clone(), c.what.clone())).collect() };
        assert_eq!(first.len(), 1);
        let was = names(&first);
        assert!(was.contains(&("rust".into(), What::Gone)) && was.iter().any(|(id, w)| id == "text_scale" && matches!(w, What::Value(v) if v.starts_with("100%"))));

        // Somebody ruins it, on another device.
        tv.prefs.favorites = vec!["ads".into()];
        tv.login_elsewhere(ID, "Eve", "EV");
        tv.put(2);
        let all = load(&tv.app).unwrap();
        let shown: BTreeSet<&str> = all[0].changes.iter().map(|c| c.key.collection.as_str()).collect();
        assert!(!shown.contains(ACCOUNTS) && !shown.contains(API), "{shown:?}");
        let keys = all[0].changes.iter().filter(|c| c.key.collection == SETTINGS).map(|c| c.key.clone()).collect();
        assert_eq!(tv.app.restore(all[0].id, &keys).unwrap(), 1);
        assert!(tv.take().prefs);
        assert_eq!(tv.prefs.get("text_scale"), Prefs::default().get("text_scale"));
        assert_eq!(tv.prefs.favorites, ["ads"]);
        assert!(tv.accounts.iter().any(|a| a.username.as_deref() == Some("Eve")));

        // That can be taken back, and then nothing is different from that time.
        let back = load(&tv.app).unwrap();
        assert_eq!(back[0].why, kybisis_client::Why::Restore);
        let keys = back[0].changes.iter().map(|c| c.key.clone()).collect();
        assert_eq!(tv.app.restore(back[0].id, &keys).unwrap(), 1);
        tv.take();
        assert_eq!(tv.prefs.get("text_scale"), "150");
    }

    #[test]
    fn a_tv_that_was_off_takes_a_restored_default() {
        let mut tv = Tv::new("default");
        tv.app.batch(|b| {
            b.put(SETTINGS, "text_scale", fields([(VALUE, "120")]));
            b.put(SORTS, "rust", fields([(VALUE, "new")]));
        }).unwrap();
        tv.take();
        assert_eq!((tv.prefs.get("text_scale"), tv.prefs.sub_sorts.len()), ("120", 1));
        // Another TV restored a time without them while this one was off. It only has its files.
        tv.app.batch(|b| {
            b.delete(SETTINGS, "text_scale");
            b.delete(SORTS, "rust");
        }).unwrap();
        assert!(tv.take().prefs);
        tv.fill();
        assert!(tv.app.get(SETTINGS, "text_scale").is_none() && tv.app.get(SORTS, "rust").is_none());
        assert_eq!((tv.prefs.get("text_scale"), tv.prefs.sub_sorts.len()), ("100", 0));
        // What this TV has and the others never had goes to them.
        tv.prefs.set("theme", "black");
        tv.same();
        tv.take();
        tv.fill();
        assert!(tv.app.get(SETTINGS, "theme").is_some());
        assert_eq!(tv.take(), News::default());
        assert_eq!(tv.prefs.get("theme"), "black");
    }
}
