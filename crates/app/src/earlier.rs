//! Earlier versions of the shared lists and settings, from Kybisis' restore points on this TV.
//!
//! Only what somebody would want back is offered. Reddit logins and the API settings are not: an
//! old login may be revoked, and another client ID signs everybody out. Neither are the posts and
//! subreddits opened lately.

use crate::prefs;
use crate::shared::{self, FAVORITES, FILTER_SUBS, FILTER_WORDS, SEARCHES, SETTINGS, SORTS};
use kybisis_client::{App, Difference, Error, RecordKey, Value, Why};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq)]
pub enum What {
    /// It was in the list then.
    Back,
    /// It was added to the list later.
    Gone,
    /// The value of a setting then.
    Value(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    pub key: RecordKey,
    pub label: String,
    pub what: What,
}

/// A time, and what restoring it would change.
#[derive(Clone, Debug)]
pub struct Earlier {
    pub id: i64,
    pub at_ms: u64,
    pub why: Why,
    pub changes: Vec<Change>,
}

/// The newest first. Takes a while, so not on the thread that draws.
pub fn load(app: &App) -> Result<Vec<Earlier>, Error> {
    let mut all: Vec<Earlier> = Vec::new();
    // Before this TV was connected, a missing record says nothing about what it had.
    let mut is_after = true;
    for p in app.points()? {
        is_after &= p.why != Why::Connect;
        let changes: Vec<Change> = match app.differences(p.id) {
            Ok(d) => d.iter().filter_map(|d| change(d, is_after)).collect(),
            // It made room for a newer one since.
            Err(Error::Invalid(_)) => continue,
            Err(e) => return Err(e),
        };
        // Most changes are posts that were opened. The latest time is enough for what is the same.
        if !changes.is_empty() && all.last().is_none_or(|e| e.changes != changes) {
            all.push(Earlier { id: p.id, at_ms: p.at_ms, why: p.why, changes });
        }
    }
    Ok(all)
}

fn change(d: &Difference, is_after: bool) -> Option<Change> {
    let (c, id) = (d.key.collection.as_str(), d.key.id.as_str());
    let tr = crate::i18n::tr;
    let (label, what) = match c {
        FAVORITES | FILTER_SUBS | FILTER_WORDS | SEARCHES => {
            let what = match (&d.then, &d.now) {
                (Some(_), None) => What::Back,
                (None, Some(_)) => What::Gone,
                _ => return None,
            };
            let name = d.then.as_ref().or(d.now.as_ref()).and_then(|f| shared::text(f, shared::NAME)).unwrap_or(id);
            let label = match c {
                FAVORITES => format!("{}: r/{name}", tr("Favourites")),
                FILTER_SUBS => format!("{}: r/{name}", tr("Hidden subreddits")),
                FILTER_WORDS => format!("{}: {name}", tr("Hidden words")),
                _ => format!("{}: {name}", tr("Searches")),
            };
            (label, what)
        }
        SETTINGS | SORTS => {
            // Without a record it was the default.
            let default = || match prefs::opt(id) {
                Some(o) => o.default.to_owned(),
                None => String::new(),
            };
            let value = |f: &Option<BTreeMap<String, Value>>| f.as_ref().and_then(|f| shared::text(f, shared::VALUE)).map(str::to_owned);
            let then = value(&d.then).or_else(|| (is_after && d.then.is_none()).then(default))?;
            if value(&d.now).unwrap_or_else(default) == then {
                return None;
            }
            let (label, value) = if c == SORTS {
                (format!("{}: {id}", tr("Sort order")), if then.is_empty() { tr("Default").to_owned() } else { then })
            } else if let Some(o) = prefs::opt(id) {
                let (_, named) = o.values.iter().find(|(v, _)| *v == then)?;
                (tr(o.label).to_owned(), tr(named).to_owned())
            } else {
                let label = match id {
                    "idle_sub" => "Idle screen subreddit",
                    "imgur_client_id" => "Imgur client ID",
                    _ => return None,
                };
                (tr(label).to_owned(), if then.is_empty() { tr("Not set").to_owned() } else { then })
            };
            (label, What::Value(value))
        }
        _ => return None,
    };
    Some(Change { key: d.key.clone(), label, what })
}
