//! The apps Yamako manages and what they were last patched with.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PatchedWith {
    /// Patch source repo (`owner/repo`).
    pub source: String,
    pub bundle_version: String,
    /// Names of the patches that were applied.
    pub patches: Vec<String>,
    /// Every bundle used: source -> bundle version.
    #[serde(default)]
    pub bundles: BTreeMap<String, String>,
    /// Unix seconds.
    pub patched_at: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManagedApp {
    pub package: String,
    pub label: String,
    /// Version currently installed on the device (patched build).
    pub installed_version: Option<String>,
    pub installed_version_code: Option<u64>,
    pub patched: Option<PatchedWith>,
    /// Legacy single-bundle selection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_patches: Option<Vec<String>>,
    /// Legacy per-source selection; ignored, since it froze one app
    /// version's defaults.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub selections: BTreeMap<String, Vec<String>>,
    /// What the user switched on/off per bundle source, on top of the
    /// defaults for the version being patched: source -> patch -> on.
    #[serde(default)]
    pub patch_toggles: BTreeMap<String, BTreeMap<String, bool>>,
    /// Patch option values: patch name -> option key -> JSON value.
    #[serde(default)]
    pub options: BTreeMap<String, BTreeMap<String, serde_json::Value>>,
    /// Pin the app to a version: don't offer newer Play versions.
    #[serde(default)]
    pub ignore_app_updates: bool,
    /// Play icon URL, for apps that aren't installed yet.
    #[serde(default)]
    pub icon_url: Option<String>,
    /// Automatic update settings of this app; `None` fields follow the
    /// global settings.
    #[serde(default, skip_serializing_if = "AppAuto::is_default")]
    pub auto: AppAuto,
    /// The automatic update failed to patch this attempt (app version +
    /// bundle versions); it isn't tried again until one of them changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_failed: Option<String>,
    /// For a second copy of an app: the original package it is downloaded
    /// as from Google Play. `package` is then the clone's own package name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clone_of: Option<String>,
    /// Download sources of this app in the preferred order; `None` follows
    /// the global order in Settings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stores: Option<Vec<crate::settings::StoreSetting>>,
}

/// Per-app overrides of the automatic update settings.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppAuto {
    /// Update this app automatically (overrides `Settings::auto_repatch`).
    pub enabled: Option<bool>,
    /// Only versions the patches were tested with.
    pub tested_versions_only: Option<bool>,
    /// What to do when patches fail.
    pub on_patch_failure: Option<crate::settings::PatchFailure>,
}

impl AppAuto {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

impl ManagedApp {
    /// The package Google Play and the patches know this app as.
    pub fn base(&self) -> &str {
        self.clone_of.as_deref().unwrap_or(&self.package)
    }

    pub fn new(package: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            package: package.into(),
            label: label.into(),
            installed_version: None,
            installed_version_code: None,
            patched: None,
            selected_patches: None,
            selections: BTreeMap::new(),
            patch_toggles: BTreeMap::new(),
            options: BTreeMap::new(),
auto: AppAuto::default(),
            auto_failed: None,
            clone_of: None,
            stores: None,
            ignore_app_updates: false,
            icon_url: None,
        }
    }
}

/// Installed patch bundles, one per source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledBundle {
    pub source: String,
    pub version: String,
    pub file_name: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Library {
    pub apps: Vec<ManagedApp>,
    pub bundles: Vec<InstalledBundle>,
    /// Unix seconds of the last finished background check.
    #[serde(default)]
    pub last_check: Option<u64>,
    /// Mobile data automatic updates used this month.
    #[serde(default)]
    pub mobile_usage: MobileUsage,
}

/// Bytes downloaded over mobile data by automatic updates in `month`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MobileUsage {
    /// "YYYY-MM".
    pub month: String,
    pub bytes: u64,
}

impl MobileUsage {
    /// Bytes used in `month` (a new month starts from zero).
    pub fn used(&self, month: &str) -> u64 {
        if self.month == month { self.bytes } else { 0 }
    }

    pub fn add(&mut self, month: &str, bytes: u64) {
        if self.month != month {
            self.month = month.to_string();
            self.bytes = 0;
        }
        self.bytes += bytes;
    }
}

impl Library {
    pub fn app(&self, package: &str) -> Option<&ManagedApp> {
        self.apps.iter().find(|a| a.package == package)
    }
    pub fn app_mut(&mut self, package: &str) -> Option<&mut ManagedApp> {
        self.apps.iter_mut().find(|a| a.package == package)
    }
    pub fn upsert_app(&mut self, app: ManagedApp) {
        match self.app_mut(&app.package) {
            Some(existing) => *existing = app,
            None => self.apps.push(app),
        }
    }
    pub fn bundle(&self, source: &str) -> Option<&InstalledBundle> {
        self.bundles.iter().find(|b| b.source == source)
    }
    pub fn remove_bundle(&mut self, source: &str) {
        self.bundles.retain(|b| b.source != source);
    }
    pub fn set_bundle(&mut self, bundle: InstalledBundle) {
        self.bundles.retain(|b| b.source != bundle.source);
        self.bundles.push(bundle);
    }
}
