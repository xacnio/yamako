//! Atomic JSON persistence in the app's private storage.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{Context, Result};
use serde::{de::DeserializeOwned, Serialize};

/// Load `path`, or `T::default()` when it doesn't exist yet. A corrupt file is
/// moved aside (`*.corrupt`) instead of failing the app start.
pub fn load_or_default<T: DeserializeOwned + Default>(path: &Path) -> T {
    match std::fs::read(path) {
        Ok(bytes) => match serde_json::from_slice(&bytes) {
            Ok(v) => v,
            Err(e) => {
                log::warn!("{}: {e}; starting fresh", path.display());
                let _ = std::fs::rename(path, path.with_extension("corrupt"));
                T::default()
            }
        },
        Err(_) => T::default(),
    }
}

/// Write via a temp file + rename so a crash never leaves half a file.
pub fn save<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    // A temp name of its own: the app and background jobs may save the same
    // file at once, and a shared temp file would be renamed away under one of them.
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!("{}.{n}.tmp", std::process::id()));
    let written = std::fs::write(&tmp, serde_json::to_vec_pretty(value)?)
        .with_context(|| format!("write {}", tmp.display()))
        .and_then(|()| std::fs::rename(&tmp, path).with_context(|| format!("replace {}", path.display())));
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

/// Directory layout under the app's private files dir.
#[derive(Debug, Clone)]
pub struct Paths {
    pub root: PathBuf,
}

impl Paths {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }
    pub fn settings(&self) -> PathBuf {
        self.root.join("settings.json")
    }
    pub fn library(&self) -> PathBuf {
        self.root.join("library.json")
    }
    /// Play auth data. Contains tokens: private storage only, never exported.
    pub fn play_auth(&self) -> PathBuf {
        self.root.join("play_auth.json")
    }
    pub fn bundles(&self) -> PathBuf {
        self.root.join("bundles")
    }
    pub fn downloads(&self) -> PathBuf {
        self.root.join("downloads")
    }
    pub fn work(&self) -> PathBuf {
        self.root.join("work")
    }
    pub fn output(&self) -> PathBuf {
        self.root.join("output")
    }
    /// Security reports of bundles that weren't added.
    pub fn security(&self) -> PathBuf {
        self.root.join("security")
    }
    pub fn keystore(&self) -> PathBuf {
        self.root.join("yamako.keystore")
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn concurrent_saves() {
        let dir = std::env::temp_dir().join(format!("yamako-store-{}", std::process::id()));
        let path = dir.join("x.json");
        let threads: Vec<_> = (0..8)
            .map(|i| {
                let path = path.clone();
                std::thread::spawn(move || (0..50).try_for_each(|j| super::save(&path, &(i, j))))
            })
            .collect();
        for t in threads {
            t.join().unwrap().unwrap();
        }
        let left = std::fs::read_dir(&dir).unwrap().count();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(left, 1);
    }
}
