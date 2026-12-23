//! The posts opened on this TV, as Reddit sent them, for the "Recently opened" list: Reddit does
//! not let the app ask for posts by ID, so each is kept when it is opened (one small file per post
//! in the data folder's `opened`). The order is that of the read posts (`prefs::ReadPosts`).

use rd_core::model::Post;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The most posts kept (the ones saved longest ago go first).
const KEEP: usize = 300;
const PAGE: usize = 50;

/// One save or clear at a time.
static DISK: Mutex<()> = Mutex::new(());

fn dir() -> PathBuf {
    crate::store::data_file("opened")
}

fn file(dir: &Path, id: &str) -> Option<PathBuf> {
    (!id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric())).then(|| dir.join(format!("{id}.json")))
}

/// Keeps `p` as it is now (off the calling thread).
pub fn save(p: &Post) {
    let (id, raw) = (p.id.clone(), p.raw.clone());
    let _ = plx_base::task::spawn("opened", move || {
        if let Err(e) = save_in(&dir(), &id, &raw) {
            crate::log(&format!("opened: save failed: {e}"));
        }
    });
}

fn save_in(dir: &Path, id: &str, raw: &serde_json::Value) -> std::io::Result<()> {
    let Some(f) = file(dir, id) else { return Ok(()) };
    let _one = DISK.lock().unwrap_or_else(|e| e.into_inner());
    std::fs::create_dir_all(dir)?;
    crate::store::write_atomic(&f, &serde_json::to_vec(raw)?, false)?;
    let mut all: Vec<_> = std::fs::read_dir(dir)?.flatten().filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path()))).collect();
    if all.len() > KEEP {
        all.sort();
        for (_, old) in &all[..all.len() - KEEP] {
            let _ = std::fs::remove_file(old);
        }
    }
    Ok(())
}

/// The next page of `ids` (those kept), and the ID to go on after when there may be more.
pub fn page(ids: &[String]) -> (Vec<Post>, Option<String>) {
    page_in(&dir(), ids)
}

fn page_in(dir: &Path, ids: &[String]) -> (Vec<Post>, Option<String>) {
    let mut posts = Vec::new();
    for id in ids {
        let raw = file(dir, id).and_then(|f| std::fs::read(f).ok()).and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok());
        posts.extend(raw.map(|r| Post::from_json(&r)).filter(|p| p.id == *id));
        if posts.len() == PAGE {
            return (posts, Some(id.clone()));
        }
    }
    (posts, None)
}

/// Forgets them all.
pub fn clear() {
    let _one = DISK.lock().unwrap_or_else(|e| e.into_inner());
    let _ = std::fs::remove_dir_all(dir());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opened_posts_come_back_in_pages() {
        let d = std::env::temp_dir().join(format!("rdtnative-opened-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let ids: Vec<String> = (0..60).map(|i| format!("p{i}")).collect();
        for id in ids.iter().filter(|i| *i != "p3") {
            save_in(&d, id, &serde_json::json!({"id": id, "title": format!("Post {id}"), "num_comments": 7})).unwrap();
        }
        save_in(&d, "../x", &serde_json::json!({"id": "x"})).unwrap();
        std::fs::write(d.join("p5.json"), b"broken").unwrap();
        let (a, next) = page_in(&d, &ids);
        assert_eq!((a.len(), a[3].title.as_str(), a[0].num_comments, next.as_deref()), (50, "Post p4", 7, Some("p51")));
        let (b, next) = page_in(&d, &ids[52..]);
        assert_eq!((b.len(), next), (8, None));
        assert!(!d.parent().unwrap().join("x.json").exists());
        let _ = std::fs::remove_dir_all(&d);
    }
}
