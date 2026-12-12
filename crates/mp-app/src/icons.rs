//! App icons as local files for `gpui::img`: installed apps get theirs from
//! Android (rendered to PNG by the Java bridge), Play icons are downloaded
//! once into the cache with ureq.

use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use crate::queue::{self, Msg};

static DIR: Mutex<Option<PathBuf>> = Mutex::new(None);
static PENDING: Mutex<Option<HashSet<String>>> = Mutex::new(None);
static RUNNING: AtomicUsize = AtomicUsize::new(0);
const MAX_PARALLEL: usize = 6;

pub fn init(cache_dir: PathBuf) {
    let dir = cache_dir.join("play-icons");
    let _ = std::fs::create_dir_all(&dir);
    *DIR.lock().unwrap() = Some(dir);
}

/// Ask Play's image server for a small square icon.
fn sized(url: &str) -> String {
    if url.contains("googleusercontent.com") {
        let base = url.split('=').next().unwrap_or(url);
        format!("{base}=s144")
    } else if url.contains("avatars.githubusercontent.com") {
        format!("{url}{}s=96", if url.contains('?') { "&" } else { "?" })
    } else {
        url.to_string()
    }
}

fn file_for(url: &str) -> Option<PathBuf> {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    url.hash(&mut h);
    Some(DIR.lock().ok()?.as_ref()?.join(format!("{:016x}.png", h.finish())))
}

/// Local file for a Play icon URL; starts a download and returns `None`
/// when it isn't cached yet (a redraw follows when it lands).
pub fn remote(url: &str) -> Option<PathBuf> {
    let path = file_for(url)?;
    if path.exists() {
        return Some(path);
    }
    let mut pending = PENDING.lock().ok()?;
    let set = pending.get_or_insert_with(HashSet::new);
    if set.contains(url) || RUNNING.load(Ordering::Acquire) >= MAX_PARALLEL {
        return None;
    }
    set.insert(url.to_string());
    RUNNING.fetch_add(1, Ordering::AcqRel);
    let url = url.to_string();
    std::thread::spawn(move || {
        let ok = fetch(&sized(&url), &path).map_err(|e| log::warn!("icon {url}: {e:#}")).is_ok();
        RUNNING.fetch_sub(1, Ordering::AcqRel);
        if ok {
            if let Ok(mut p) = PENDING.lock() {
                p.get_or_insert_with(HashSet::new).remove(&url);
            }
        }
        // Failed URLs stay "pending" so they aren't retried every frame.
        queue::push(Msg::Redraw);
    });
    None
}

fn fetch(url: &str, dest: &PathBuf) -> anyhow::Result<()> {
    let mut resp = ureq::get(url).call()?;
    let bytes = resp.body_mut().with_config().limit(4 << 20).read_to_vec()?;
    let tmp = dest.with_extension("tmp");
    std::fs::write(&tmp, &bytes)?;
    std::fs::rename(&tmp, dest)?;
    Ok(())
}

/// Launcher icons of installed packages, looked up once per package.
/// Rendering to PNG is a slow JNI call, so it runs on a worker thread, never while drawing.
#[derive(Default)]
pub struct LocalIcons {
    known: HashMap<String, Option<PathBuf>>,
    asked: HashSet<String>,
}

/// Icons the worker finished, picked up on the next draw.
static DONE: Mutex<Option<HashMap<String, Option<PathBuf>>>> = Mutex::new(None);
static WORKER: std::sync::OnceLock<Mutex<std::sync::mpsc::Sender<String>>> = std::sync::OnceLock::new();

/// Where the Java bridge keeps the PNG of `pkg` (next to our cache folder).
fn android_file(pkg: &str) -> Option<PathBuf> {
    let dir = DIR.lock().ok()?.as_ref()?.parent()?.join("icons");
    Some(dir.join(format!("{pkg}.png")))
}

fn ask_worker(pkg: String) {
    let tx = WORKER.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        std::thread::spawn(move || {
            for pkg in rx {
                let path = crate::platform::app_icon(&pkg).map(PathBuf::from);
                if let Ok(mut d) = DONE.lock() {
                    d.get_or_insert_with(HashMap::new).insert(pkg, path);
                }
                queue::push(Msg::Redraw);
            }
        });
        Mutex::new(tx)
    });
    if let Ok(tx) = tx.lock() {
        let _ = tx.send(pkg);
    }
}

impl LocalIcons {
    pub fn get(&mut self, pkg: &str) -> Option<PathBuf> {
        if let Some(v) = self.known.get(pkg) {
            return v.clone();
        }
        if let Some(v) = DONE.lock().ok().and_then(|mut d| d.get_or_insert_with(HashMap::new).remove(pkg)) {
            self.known.insert(pkg.to_string(), v.clone());
            return v;
        }
        if let Some(f) = android_file(pkg).filter(|f| f.exists()) {
            self.known.insert(pkg.to_string(), Some(f.clone()));
            return Some(f);
        }
        if self.asked.insert(pkg.to_string()) {
            ask_worker(pkg.to_string());
        }
        None
    }
    pub fn set(&mut self, pkg: &str, path: Option<PathBuf>) {
        self.known.insert(pkg.to_string(), path);
    }
    /// The app changed (installed or patched): render its icon again.
    pub fn forget(&mut self, pkg: &str) {
        self.known.remove(pkg);
        self.asked.remove(pkg);
        if let Some(f) = android_file(pkg) {
            let _ = std::fs::remove_file(f);
        }
    }
}
