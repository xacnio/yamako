//! User settings, stored as JSON in the app's private files directory.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum InstallMethod {
    /// Android PackageInstaller session; the user confirms each install.
    #[default]
    PackageInstaller,
    /// Silent install through Shizuku.
    Shizuku,
    /// Silent install through `su` (pm install), or a mount when the
    /// original signature must be kept.
    Root,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PlayLogin {
    /// Token from an anonymous-account dispenser (Aurora style).
    #[default]
    Anonymous,
    /// The user's own Google account (AAS token).
    Google,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum UpdateChannel {
    #[default]
    Stable,
    /// Includes GitHub pre-releases.
    Dev,
}

/// What to do when some patches fail to apply.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PatchFailure {
    /// Patch again without the failing patches and install that.
    #[default]
    Skip,
    /// Stop: install nothing.
    Stop,
}

/// What happens to APKs downloaded from Google Play.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ApkCache {
    /// Keep the newest download of each app (re-patching needs no download).
    #[default]
    KeepLatest,
    /// Keep every downloaded version.
    KeepAll,
    /// Delete once the patched app is installed.
    DeleteAfterInstall,
}

/// A patch bundle source: a GitHub repository whose releases carry a bundle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PatchSource {
    pub name: String,
    /// `owner/repo`.
    pub repo: String,
    pub enabled: bool,
    #[serde(default)]
    pub channel: UpdateChannel,
}

/// How a bundle catalog is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CatalogKind {
    /// A ReVanced External Bundles-style API (GraphQL at
    /// `/hasura/v1/graphql`, imports at `/api/v3/bundle`): brosssh, Jman.
    #[default]
    Registry,
    /// A `catalog.json` like morphe-patches.software's.
    SiteJson,
}

/// An index of community patch bundles, browsed on the app page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BundleCatalog {
    pub name: String,
    /// API base (Registry) or the JSON file (SiteJson).
    pub url: String,
    pub kind: CatalogKind,
    pub enabled: bool,
    /// Shipped with Yamako; can be turned off but not removed.
    #[serde(default)]
    pub builtin: bool,
}

pub fn default_sources() -> Vec<PatchSource> {
    let s = |name: &str, repo: &str| PatchSource { name: name.into(), repo: repo.into(), enabled: true, channel: UpdateChannel::Stable };
    vec![s("Morphe", "MorpheApp/morphe-patches"), s("Yamako Patches", "xacnio/yamako-patches")]
}

/// Settings saved before `offered_sources` existed already had Morphe.
fn legacy_offered() -> Vec<String> {
    vec!["MorpheApp/morphe-patches".into()]
}

/// Adds the default bundles a settings file hasn't been offered yet.
pub fn fill_sources(settings: &mut Settings) {
    for d in default_sources() {
        if settings.offered_sources.iter().any(|r| r.eq_ignore_ascii_case(&d.repo)) {
            continue;
        }
        if !settings.patch_sources.iter().any(|s| s.repo.eq_ignore_ascii_case(&d.repo)) {
            settings.patch_sources.push(d.clone());
        }
        settings.offered_sources.push(d.repo);
    }
}

pub fn default_catalogs() -> Vec<BundleCatalog> {
    let c = |name: &str, url: &str, kind| BundleCatalog { name: name.into(), url: url.into(), kind, enabled: true, builtin: true };
    vec![
        c("Morphe Patches", "https://morphe-patches.software/data/catalog.json", CatalogKind::SiteJson),
        c("ReVanced External Bundles", "https://revanced-external-bundles.brosssh.com", CatalogKind::Registry),
        c("Patch Bundle Registry", "https://patch-bundles.api.jmancentral.com", CatalogKind::Registry),
    ]
}

/// An APK store Yamako can download original apps from besides Google Play.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Store {
    /// Google Play (signed in or anonymous).
    GooglePlay,
    /// The developer's own download link (a reviewed list of apps).
    Official,
    ApkMirror,
    ApkPure,
    Uptodown,
    FDroid,
    #[serde(rename = "github")]
    GitHub,
    Appteka,
    Aptoide,
    ApkCube,
}

impl Store {
    pub const ALL: [Store; 10] = [
        Store::GooglePlay,
        Store::Official,
        Store::ApkMirror,
        Store::ApkPure,
        Store::Uptodown,
        Store::FDroid,
        Store::GitHub,
        Store::Appteka,
        Store::Aptoide,
        Store::ApkCube,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Store::GooglePlay => "Google Play",
            Store::Official => "Developer's site",
            Store::ApkMirror => "APKMirror",
            Store::ApkPure => "APKPure",
            Store::Uptodown => "Uptodown",
            Store::FDroid => "F-Droid",
            Store::GitHub => "GitHub releases",
            Store::Appteka => "Appteka",
            Store::Aptoide => "Aptoide",
            Store::ApkCube => "APKCube",
        }
    }

    /// One line about who publishes the files.
    pub fn about(self) -> &'static str {
        match self {
            Store::GooglePlay => "Newest version, or the versions the patches were tested on",
            Store::Official => "Direct links from the developer (Proton, Telegram, Viber…)",
            Store::ApkMirror => "Checked Play builds; opens in a browser page because of Cloudflare",
            Store::ApkPure => "Mirror of Play builds; large apps come as XAPK split bundles",
            Store::Uptodown => "Mirror of Play builds with a long version history",
            Store::FDroid => "Open-source apps built and signed by F-Droid",
            Store::GitHub => "Release APKs of repositories that name the app; anyone can publish",
            Store::Appteka => "User uploads: check the signature",
            Store::Aptoide => "User-run stores: only files Aptoide rates trusted are used",
            Store::ApkCube => "Opens APKCube in a browser page; you tap its download button",
        }
    }

    /// Downloads in a browser page (Cloudflare or a button to press).
    pub fn is_web(self) -> bool {
        matches!(self, Store::ApkMirror | Store::ApkCube)
    }

    fn on_by_default(self) -> bool {
        matches!(self, Store::GooglePlay | Store::Official | Store::ApkMirror | Store::ApkPure | Store::Uptodown | Store::FDroid)
    }
}

/// A store and whether it's offered on app pages, in the user's order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoreSetting {
    pub store: Store,
    pub enabled: bool,
}

pub fn default_stores() -> Vec<StoreSetting> {
    let mut v = Vec::new();
    fill_stores(&mut v);
    v
}

/// Add stores newer than the saved settings, with their defaults. Google
/// Play, older than this list, goes first.
pub fn fill_stores(v: &mut Vec<StoreSetting>) {
    for store in Store::ALL {
        if !v.iter().any(|s| s.store == store) {
            let s = StoreSetting { store, enabled: store.on_by_default() };
            if store == Store::GooglePlay {
                v.insert(0, s);
            } else {
                v.push(s);
            }
        }
    }
}

/// The Security tab and which of its checks are shown.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SecuritySettings {
    /// Show the Security tab on app pages.
    pub enabled: bool,
    pub network: bool,
    pub personal_data: bool,
    pub code_loading: bool,
    pub permissions: bool,
    pub crypto: bool,
    /// Also report what bundled libraries (OkHttp, Kotlin…) can do.
    pub libraries: bool,
}

impl Default for SecuritySettings {
    fn default() -> Self {
        Self { enabled: true, network: true, personal_data: true, code_loading: true, permissions: true, crypto: true, libraries: false }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub install_method: InstallMethod,
    pub play_login: PlayLogin,
    /// Anonymous dispenser endpoint, editable in case the default goes away.
    pub dispenser_url: String,

    /// Yamako's own update source (`owner/repo`).
    pub self_update_repo: String,
    pub self_update_channel: UpdateChannel,
    /// Check for Yamako updates on start and periodically.
    pub self_update_check: bool,
    /// Download and start installing Yamako updates without asking.
    pub self_update_auto: bool,

    pub patch_sources: Vec<PatchSource>,
    /// Default bundles already added once; one the user removed stays removed.
    #[serde(default = "legacy_offered")]
    pub offered_sources: Vec<String>,
    /// Community bundle indexes shown on app pages.
    pub catalogs: Vec<BundleCatalog>,
    pub security: SecuritySettings,
    /// APK stores besides Google Play, in the order they're offered.
    pub stores: Vec<StoreSetting>,
    /// Stop when a store's APK isn't signed like the original app.
    pub verify_store_signatures: bool,
    /// Check patch bundles for updates.
    pub patch_update_check: bool,
    /// Check Play for newer versions of patched apps.
    pub app_update_check: bool,
    /// Re-patch and install in the background when an update is found
    /// (silent only with Shizuku/Root, otherwise one tap on a notification).
    pub auto_repatch: bool,
    /// Auto-update when Play has a newer app version.
    pub auto_on_app_update: bool,
    /// Auto-update when new patches are out for the installed version.
    pub auto_on_patch_update: bool,
    /// Only update to app versions the patches were tested on.
    pub tested_versions_only: bool,
    /// Download new patch bundles in the background.
    pub auto_bundle_update: bool,
    /// The first-run permissions screen was shown.
    pub permissions_seen: bool,
    /// What to do when patches fail (manual and automatic patching).
    pub on_patch_failure: PatchFailure,
    /// Monthly mobile-data budget for automatic downloads, in MB; 0 = none.
    pub mobile_data_limit_mb: u32,
    pub apk_cache: ApkCache,
    /// Background check interval.
    pub check_interval_hours: u32,
    /// Only download over unmetered networks in the background.
    pub wifi_only: bool,

    /// Optional GitHub token: a higher API limit, and private repositories.
    pub github_token: Option<String>,

    /// Credentials of an imported signing keystore (e.g. Morphe Manager's);
    /// `None` = Yamako's own key.
    pub signing_alias: Option<String>,
    pub signing_password: Option<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            install_method: InstallMethod::default(),
            play_login: PlayLogin::default(),
            dispenser_url: crate::DEFAULT_DISPENSER_URL.to_string(),
            self_update_repo: crate::SELF_REPO.to_string(),
            self_update_channel: UpdateChannel::Stable,
            self_update_check: true,
            self_update_auto: false,
            patch_sources: default_sources(),
            offered_sources: default_sources().into_iter().map(|s| s.repo).collect(),
            catalogs: default_catalogs(),
            security: SecuritySettings::default(),
            stores: default_stores(),
            verify_store_signatures: true,
            patch_update_check: true,
            app_update_check: true,
            auto_repatch: false,
            auto_on_app_update: true,
            auto_on_patch_update: true,
            tested_versions_only: false,
            auto_bundle_update: true,
            permissions_seen: false,
            on_patch_failure: PatchFailure::Skip,
            mobile_data_limit_mb: 0,
            apk_cache: ApkCache::KeepLatest,
            check_interval_hours: 12,
            wifi_only: true,
            github_token: None,
            signing_alias: None,
            signing_password: None,
        }
    }
}

#[cfg(test)]
mod source_tests {
    use super::*;

    #[test]
    fn offers_new_default_bundles_once() {
        let old: Settings = serde_json::from_str(r#"{"patch_sources":[]}"#).unwrap();
        let mut s = old;
        fill_sources(&mut s);
        let repos: Vec<&str> = s.patch_sources.iter().map(|p| p.repo.as_str()).collect();
        assert_eq!(repos, ["xacnio/yamako-patches"]);
        s.patch_sources.clear();
        fill_sources(&mut s);
        assert!(s.patch_sources.is_empty());
        let mut new = Settings::default();
        fill_sources(&mut new);
        assert_eq!(new.patch_sources.len(), 2);
    }
}
