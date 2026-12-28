//! What the connected devices know about each other. Kybisis keeps the list of devices, with the name each
//! had when it was connected and whether it manages the others. Everything else is a record that a
//! device writes about itself, encrypted like the rest: the server sees none of it.

use crate::shared::text;
use kybisis_client::{App, Error, Value};
use std::collections::BTreeMap;

const DEVICES: &str = "devices";
/// Given by the user. Without it, the name from the list of devices counts.
const NAME: &str = "name";
const MODEL: &str = "model";
const SYSTEM: &str = "system";
const VERSION: &str = "version";
/// Milliseconds since 1970.
const ADDED: &str = "added";
const SEEN: &str = "seen";
/// Once a day is enough to tell a lost device from one in use, and costs hardly any requests.
const DAY: i64 = 24 * 60 * 60 * 1000;
pub const NAME_MAX: usize = 60;

pub type Key = [u8; 32];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub key: Key,
    pub name: String,
    pub is_admin: bool,
    pub is_this: bool,
    pub model: Option<String>,
    pub system: Option<String>,
    pub version: Option<String>,
    pub added_ms: Option<i64>,
    pub seen_ms: Option<i64>,
}

fn id(key: &Key) -> String {
    key.iter().map(|b| format!("{b:02x}")).collect()
}

/// A record can have anything in it.
fn shown(f: &BTreeMap<String, Value>, name: &str) -> Option<String> {
    let s: String = text(f, name)?.chars().filter(|c| !c.is_control()).take(NAME_MAX).collect();
    Some(s.trim().to_owned()).filter(|s| !s.is_empty())
}

fn time(f: &BTreeMap<String, Value>, name: &str) -> Option<i64> {
    match f.get(name) {
        Some(Value::Int(ms)) if *ms > 0 => Some(*ms),
        _ => None,
    }
}

pub fn list(app: &App) -> Vec<Device> {
    let records = app.list(DEVICES);
    let of = |d: kybisis_client::DeviceInfo| {
        let none = BTreeMap::new();
        let f = records.get(&id(&d.key)).map_or(&none, |r| &r.fields);
        Device {
            key: d.key,
            name: shown(f, NAME).unwrap_or(d.name),
            is_admin: d.is_admin,
            is_this: d.is_this,
            model: shown(f, MODEL),
            system: shown(f, SYSTEM),
            version: shown(f, VERSION),
            added_ms: time(f, ADDED),
            seen_ms: time(f, SEEN),
        }
    };
    app.devices().into_iter().map(of).collect()
}

/// Writes down what the others should know about this TV, if that has changed or is a day old.
pub fn note(app: &App, now_ms: i64) -> Result<(), Error> {
    let hw = plx_platform::tv::device::device();
    note_as(app, now_ms, [(MODEL, hw.model.trim()), (SYSTEM, plx_platform::tv::device::info().release.trim()), (VERSION, crate::update::current_version())])
}

fn note_as(app: &App, now_ms: i64, about: [(&str, &str); 3]) -> Result<(), Error> {
    let Some(own) = app.devices().into_iter().find(|d| d.is_this) else { return Ok(()) };
    let id = id(&own.key);
    let there = app.get(DEVICES, &id);
    let new = due(there.as_ref().map(|r| &r.fields), now_ms, about);
    if new.is_empty() { Ok(()) } else { app.put(DEVICES, &id, new) }
}

/// The fields that are not as they should be.
fn due(there: Option<&BTreeMap<String, Value>>, now_ms: i64, about: [(&str, &str); 3]) -> BTreeMap<String, Value> {
    let is = |name: &str| there.and_then(|f| f.get(name));
    let mut new: BTreeMap<String, Value> = about.into_iter().filter(|(_, v)| !v.is_empty()).map(|(k, v)| (k.to_owned(), Value::text(v))).filter(|(k, v)| is(k) != Some(v)).collect();
    // Also if the clock was wrong once.
    if !matches!(is(SEEN), Some(Value::Int(at)) if (now_ms - at).abs() < DAY) {
        new.insert(SEEN.to_owned(), Value::Int(now_ms));
    }
    if is(ADDED).is_none() {
        new.insert(ADDED.to_owned(), Value::Int(now_ms));
    }
    new
}

/// An empty name brings back the one from the list of devices.
pub fn rename(app: &App, key: &Key, name: &str) -> Result<(), Error> {
    let (id, name) = (id(key), name.trim());
    if !name.is_empty() {
        return app.put(DEVICES, &id, BTreeMap::from([(NAME.to_owned(), Value::text(name))]));
    }
    match app.get(DEVICES, &id) {
        Some(r) if r.fields.contains_key(NAME) => app.batch(|b| b.clear_field(DEVICES, &id, NAME)),
        _ => Ok(()),
    }
}

/// Ends the access of another device. It gets nothing that is written from now on. Waits for the network.
pub fn remove(app: &App, key: &Key) -> Result<(), Error> {
    app.remove_device(*key)?;
    let id = id(key);
    if app.get(DEVICES, &id).is_some() {
        app.delete(DEVICES, &id)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use kybisis_client::{Options, Transport};
    use std::sync::Arc;

    struct NoNet;
    impl Transport for NoNet {
        fn run(&self, _: http::Request<Vec<u8>>) -> Result<http::Response<Vec<u8>>, String> {
            Err("no network".into())
        }
    }

    fn app(name: &str) -> (std::path::PathBuf, App) {
        let dir = std::env::temp_dir().join(format!("rdtnative-devices-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut options = Options::new(dir.join("sync.db"), "a.b");
        options.transport = Some(Arc::new(NoNet));
        let app = App::open(options, || {}).unwrap();
        (dir, app)
    }

    #[test]
    fn an_empty_name_brings_the_first_one_back() {
        let (dir, a) = app("rename");
        let (key, id) = ([7; 32], id(&[7; 32]));
        let name = || a.get(DEVICES, &id).and_then(|r| shown(&r.fields, NAME));
        rename(&a, &key, "").unwrap();
        assert!(a.get(DEVICES, &id).is_none());
        rename(&a, &key, "  Bedroom ").unwrap();
        assert_eq!(name().as_deref(), Some("Bedroom"));
        rename(&a, &key, " ").unwrap();
        assert_eq!(name(), None);
        drop(a);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_tv_without_a_connection_writes_nothing_about_itself() {
        let (dir, a) = app("note");
        note(&a, 5).unwrap();
        assert!(a.list(DEVICES).is_empty());
        drop(a);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn what_is_due_is_written_once_a_day() {
        let about = [(MODEL, "OLED"), (SYSTEM, ""), (VERSION, "1.0")];
        let first = due(None, 1_000, about);
        assert_eq!(first.keys().map(String::as_str).collect::<Vec<_>>(), [ADDED, MODEL, SEEN, VERSION]);
        assert!(due(Some(&first), 1_000 + DAY - 1, about).is_empty());
        let next = due(Some(&first), 1_000 + DAY, about);
        assert_eq!(next, BTreeMap::from([(SEEN.to_owned(), Value::Int(1_000 + DAY))]));
        let newer = due(Some(&first), 1_001, [(MODEL, "OLED"), (SYSTEM, ""), (VERSION, "1.1")]);
        assert_eq!(newer, BTreeMap::from([(VERSION.to_owned(), Value::text("1.1"))]));
        // The clock was far ahead before.
        assert_eq!(time(&due(Some(&BTreeMap::from([(SEEN.to_owned(), Value::Int(90 * DAY))])), DAY, about), SEEN), Some(DAY));
    }

    #[test]
    fn what_another_device_wrote_is_shown_safely() {
        let f = BTreeMap::from([(NAME.to_owned(), Value::text(format!("a\n{}", "b".repeat(200)))), (MODEL.to_owned(), Value::text(" \t")), (SEEN.to_owned(), Value::Int(-1))]);
        assert_eq!(shown(&f, NAME).unwrap().len(), NAME_MAX);
        assert_eq!((shown(&f, MODEL), time(&f, SEEN)), (None, None));
    }
}
