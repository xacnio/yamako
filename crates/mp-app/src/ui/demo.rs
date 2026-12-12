//! Sample data for screenshots, on when `files/demo.on` exists.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use mp_core::library::{InstalledBundle, ManagedApp, PatchedWith};
use mp_core::settings::PatchSource;
use mp_core::updates::AppStatus;
use mp_engine::{AppReport, BundleStatus, Engine, Report, Source};
use mp_github::patches::BundleInfo;

use super::settings::SettingsPage;
use super::{tasks::BgTask, Job, Screen, Stage, Yamako};

const MAIN: &str = "MorpheApp/morphe-patches";
const EXTRA: &str = "example/extra-patches";

/// (package, label, installed version, patches applied)
const APPS: &[(&str, &str, &str, usize)] = &[
    ("com.example.video", "Video App", "19.44.38", 28),
    ("com.example.photo", "Photo App", "352.1.0", 14),
    ("com.example.music", "Music App", "9.0.12", 9),
    ("com.example.chat", "Chat App", "2025.04.0", 6),
    ("com.example.maps", "Maps App", "37.8.4", 11),
];

/// Gradient and a 24px glyph per app.
const ICONS: &[(&str, &str, &str)] = &[
    ("#4f7cff", "#2b3fc4", "M18 4l2 4h-3l-2-4h-2l2 4h-3l-2-4H8l2 4H7L5 4H4c-1.1 0-1.99.9-1.99 2L2 18c0 1.1.9 2 2 2h16c1.1 0 2-.9 2-2V4h-4z"),
    ("#14b8a6", "#0f766e", "M21 19V5c0-1.1-.9-2-2-2H5c-1.1 0-2 .9-2 2v14c0 1.1.9 2 2 2h14c1.1 0 2-.9 2-2zM8.5 13.5l2.5 3.01L14.5 12l4.5 6H5l3.5-4.5z"),
    ("#f5b20b", "#d97706", "M12 3v10.55c-.59-.34-1.27-.55-2-.55-2.21 0-4 1.79-4 4s1.79 4 4 4 4-1.79 4-4V7h4V3h-6z"),
    ("#ec4899", "#be185d", "M20 2H4c-1.1 0-2 .9-2 2v18l4-4h14c1.1 0 2-.9 2-2V4c0-1.1-.9-2-2-2z"),
    ("#64748b", "#334155", "M12 2C8.13 2 5 5.13 5 9c0 5.25 7 13 7 13s7-7.75 7-13c0-3.87-3.13-7-7-7zm0 9.5c-1.38 0-2.5-1.12-2.5-2.5s1.12-2.5 2.5-2.5 2.5 1.12 2.5 2.5-1.12 2.5-2.5 2.5z"),
];

fn icon_svg((from, to, glyph): (&str, &str, &str)) -> String {
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 96 96"><defs><linearGradient id="g" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="{from}"/><stop offset="1" stop-color="{to}"/></linearGradient></defs><rect width="96" height="96" fill="url(#g)"/><path transform="translate(24 24) scale(2)" fill="#fff" d="{glyph}"/></svg>"##
    )
}

/// Writes the icons; returns (package, file).
pub(super) fn icons(dir: &str) -> Vec<(String, std::path::PathBuf)> {
    let dir = Path::new(dir).join("icons");
    let _ = std::fs::create_dir_all(&dir);
    APPS.iter()
        .zip(ICONS)
        .filter_map(|((pkg, ..), icon)| {
            let file = dir.join(format!("{pkg}.svg"));
            std::fs::write(&file, icon_svg(*icon)).ok()?;
            Some((pkg.to_string(), file))
        })
        .collect()
}

pub(super) fn enabled(files: &str) -> bool {
    Path::new(files).join("demo.on").exists()
}

pub(super) fn dir(files: &str) -> String {
    Path::new(files).join("demo").to_string_lossy().into_owned()
}

/// Fills the demo engine with sample apps and bundles.
pub(super) fn seed(e: &mut Engine) {
    e.settings.permissions_seen = true;
    e.settings.patch_sources = vec![
        PatchSource { name: "Morphe".into(), repo: MAIN.into(), enabled: true, channel: Default::default() },
        PatchSource { name: "Extra patches".into(), repo: EXTRA.into(), enabled: true, channel: Default::default() },
    ];
    e.library.bundles = vec![
        InstalledBundle { source: MAIN.into(), version: "1.8.0".into(), file_name: "morphe-1.8.0.mpp".into() },
        InstalledBundle { source: EXTRA.into(), version: "0.4.2".into(), file_name: "extra-0.4.2.mpp".into() },
    ];
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    e.library.apps = APPS
        .iter()
        .enumerate()
        .map(|(i, (pkg, label, version, patches))| {
            let mut app = ManagedApp::new(*pkg, *label);
            app.installed_version = Some(version.to_string());
            app.installed_version_code = Some(1000 + i as u64);
            let mut bundles = BTreeMap::new();
            bundles.insert(MAIN.to_string(), "1.7.2".to_string());
            if i % 2 == 0 {
                bundles.insert(EXTRA.to_string(), "0.4.2".to_string());
            }
            app.patched = Some(PatchedWith {
                source: MAIN.into(),
                bundle_version: "1.7.2".into(),
                patches: (1..=*patches).map(|n| format!("Patch {n}")).collect(),
                bundles,
                patched_at: now - 3600 * (6 + 20 * i as u64),
            });
            app
        })
        .collect();
    e.library.last_check = Some(now - 25 * 60);
    let _ = e.save_settings();
    let _ = e.save_library();
}

pub(super) fn report() -> Report {
    let bundle = |source: &str, installed: &str, latest: &str| BundleStatus {
        source: source.into(),
        installed: Some(installed.into()),
        latest: BundleInfo {
            version: latest.into(),
            download_url: String::new(),
            created_at: None,
            description: None,
            public_key: None,
        },
        update: installed != latest,
    };
    let status = |i: usize| match i {
        0 => AppStatus::AppUpdate { from: "19.44.38".into(), to: "19.47.53".into() },
        1 => AppStatus::PatchUpdate { bundle_from: "1.7.2".into(), bundle_to: "1.8.0".into() },
        _ => AppStatus::UpToDate,
    };
    Report {
        self_update: None,
        bundles: vec![bundle(MAIN, "1.8.0", "1.8.0"), bundle(EXTRA, "0.4.2", "0.5.0")],
        apps: APPS
            .iter()
            .enumerate()
            .map(|(i, (pkg, label, ..))| AppReport {
                package: pkg.to_string(),
                label: label.to_string(),
                play: None,
                status: Some(status(i)),
                error: None,
            })
            .collect(),
        errors: Vec::new(),
    }
}

impl Yamako {
    /// The patch job and background work shown in demo mode.
    pub(super) fn demo_tasks(&mut self) {
        self.job = Some(Job {
            package: "com.example.video".into(),
            label: "Video App".into(),
            version_name: "19.47.53".into(),
            stage: Stage::Patching,
            step: "Applying patches".into(),
            progress: None,
            patches_done: 17,
            patches_failed: 0,
            output: None,
            log: [
                "Downloaded 19.47.53 from Google Play",
                "Signature matches the installed app",
                "Loaded 2 patch bundles",
                "Applying 28 patches",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect(),
            source: Source::Play { version_code: 1547, version_name: "19.47.53".into() },
            failed_patches: Vec::new(),
            skipped: Vec::new(),
            causes: String::new(),
            cancel: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            inputs: Vec::new(),
            perm_diff: None,
            phase: "patch".into(),
            patches_requested: 28,
        });
        self.bg_tasks = vec![BgTask {
            id: "bg:com.example.photo".into(),
            kind: "update".into(),
            label: "Photo App".into(),
            package: "com.example.photo".into(),
            step: "Patching 352.1.0…".into(),
        }];
    }

    /// `yamako://demo/<page>`: open a page for a screenshot.
    pub(super) fn demo_link(&mut self, page: &str) -> bool {
        if !self.demo {
            return false;
        }
        self.confirm = None;
        self.app_menu = None;
        self.stop_typing();
        let (tab, sub) = match page {
            "home" => (Screen::Home, None),
            "discover" => (Screen::Discover, None),
            "settings" => (Screen::Settings, None),
            "tasks" => (Screen::Home, Some(Screen::Tasks)),
            "job" => (Screen::Home, Some(Screen::Job)),
            "updates" => (Screen::Settings, Some(Screen::Updates)),
            "bundles" => (Screen::Settings, Some(Screen::SettingsPage(SettingsPage::Bundles))),
            "signing" => (Screen::Settings, Some(Screen::SettingsPage(SettingsPage::Signing))),
            "about" => (Screen::Settings, Some(Screen::SettingsPage(SettingsPage::About))),
            _ => return false,
        };
        self.switch_tab(tab);
        if let Some(screen) = sub {
            self.go(screen);
        }
        self.nav_dir = 0;
        true
    }
}
