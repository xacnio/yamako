//! Yamako's app logic without UI or Android code: Play sessions, patch
//! bundles, update checks and patcher inputs. Blocking; the UI runs it on
//! background threads. Host-testable.

pub use mp_security;
pub use mp_stores;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

use mp_core::library::{InstalledBundle, Library, ManagedApp};
use mp_core::settings::{PatchSource, PlayLogin, Settings, UpdateChannel};
use mp_core::store::{self, Paths};
use mp_core::updates::{self, AppStatus, SelfUpdate};
use mp_github::patches::{BundleInfo, PatchList, PatchMeta, SourceKind};
use mp_github::{GitHub, Release};
use mp_play::{AppInfo, Device, Play, PlayError, Session};

pub mod background;
pub mod releases;

pub const KEY_ALIAS: &str = "Yamako";
pub const KEY_PASSWORD: &str = "Yamako";

/// Facts about an installed package, as reported by Android.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Installed {
    pub version_name: String,
    pub version_code: u64,
    /// sha256 of the signing certificates.
    pub signatures: Vec<String>,
    /// base.apk + split paths (readable by any app).
    pub apks: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BundleStatus {
    pub source: String,
    pub installed: Option<String>,
    pub latest: BundleInfo,
    pub update: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AppReport {
    pub package: String,
    pub label: String,
    pub play: Option<AppInfo>,
    pub status: Option<AppStatus>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Report {
    pub self_update: Option<(Release, String)>,
    pub bundles: Vec<BundleStatus>,
    pub apps: Vec<AppReport>,
    pub errors: Vec<String>,
}

impl Report {
    pub fn has_updates(&self) -> bool {
        self.self_update.is_some()
            || self.bundles.iter().any(|b| b.update)
            || self.apps.iter().any(|a| a.status.as_ref().is_some_and(AppStatus::needs_repatch))
    }
}

/// A download didn't fit the mobile data budget.
#[derive(Debug)]
pub struct OverBudget {
    pub needed: u64,
    pub left: u64,
}

impl std::fmt::Display for OverBudget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "needs {} MB of mobile data, {} MB left this month",
            self.needed.div_ceil(1 << 20),
            self.left / (1 << 20)
        )
    }
}

impl std::error::Error for OverBudget {}

/// "YYYY-MM" of a Unix time (UTC).
pub fn month_of(secs: u64) -> String {
    // Days to civil date (Howard Hinnant's algorithm).
    let z = (secs / 86_400) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}")
}

/// An app the automatic update should patch and install now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutoTarget {
    pub package: String,
    pub label: String,
    pub version_name: String,
    pub version_code: u64,
    /// Why: "app" (new app version) or "patches" (new patches).
    pub reason: String,
}

/// Which of the report's apps the automatic update acts on, per the global
/// settings and each app's overrides. `all`: the user asked to update
/// everything now. Only Play's latest version can be downloaded, so a patch
/// update is only done when that is still the installed version.
pub fn auto_targets(settings: &Settings, library: &Library, report: &Report, all: bool) -> Vec<AutoTarget> {
    report
        .apps
        .iter()
        .filter_map(|a| {
            let play = a.play.as_ref()?;
            let auto = library.app(&a.package).map(|m| m.auto).unwrap_or_default();
            if !all && !auto.enabled.unwrap_or(settings.auto_repatch) {
                return None;
            }
            let on_app = all || settings.auto_on_app_update;
            let on_patches = all || settings.auto_on_patch_update;
            let tested_only = auto.tested_versions_only.unwrap_or(settings.tested_versions_only);
            let reason = match a.status.as_ref()? {
                AppStatus::AppUpdate { .. } if on_app => "app",
                AppStatus::AppUpdateUnsupported { .. } if on_app && !tested_only => "app",
                AppStatus::PatchUpdate { .. } if on_patches => "patches",
                _ => return None,
            };
            Some(AutoTarget {
                package: a.package.clone(),
                label: a.label.clone(),
                version_name: play.version_name.clone(),
                version_code: play.version_code,
                reason: reason.to_string(),
            })
        })
        .collect()
}

/// Patches selected for an app, per bundle source, in source order.
pub type Selection = Vec<(String, Vec<String>)>;

/// Patch names a fresh app with only universal patches gets.
pub const UNIVERSAL_DEFAULTS: &[&str] = &["Disable Play Store updates"];

/// The default selection for `package` at app `version` (None = unknown),
/// given the enabled sources' patch lists (in order): the default patches
/// of the version's patch set in each bundle with dedicated patches for the
/// app, or (when no bundle has any) a few safe universal ones from the first
/// bundle.
pub fn default_selection(package: &str, version: Option<&str>, lists: &[(String, PatchList)]) -> Selection {
    let dedicated = |l: &PatchList| l.apps().iter().any(|a| a.package == package);
    let any_dedicated = lists.iter().any(|(_, l)| dedicated(l));
    let primary = lists
        .iter()
        .find(|(_, l)| dedicated(l))
        .or_else(|| lists.first())
        .map(|(s, _)| s.clone());
    lists
        .iter()
        .map(|(src, list)| {
            let offered = list.for_version(package, version);
            let chosen = if dedicated(list) {
                offered.iter().filter(|p| p.default).map(|p| p.name.clone()).collect()
            } else if !any_dedicated && primary.as_deref() == Some(src.as_str()) {
                offered
                    .iter()
                    .filter(|p| UNIVERSAL_DEFAULTS.contains(&p.name.as_str()))
                    .map(|p| p.name.clone())
                    .collect()
            } else {
                Vec::new()
            };
            (src.clone(), chosen)
        })
        .collect()
}

/// The selection to patch `package` at `version` with: the defaults, plus
/// what the user switched on or off (for patches this version has).
pub fn effective_selection(
    app: Option<&ManagedApp>,
    package: &str,
    version: Option<&str>,
    lists: &[(String, PatchList)],
) -> Selection {
    let package = app.map(ManagedApp::base).unwrap_or(package);
    let mut sel = default_selection(package, version, lists);
    let Some(app) = app else { return sel };
    for ((src, names), (_, list)) in sel.iter_mut().zip(lists) {
        let Some(toggles) = app.patch_toggles.get(src) else { continue };
        let offered = list.for_version(package, version);
        for (name, on) in toggles {
            if !offered.iter().any(|p| &p.name == name) {
                continue;
            }
            names.retain(|n| n != name);
            if *on {
                names.push(name.clone());
            }
        }
    }
    // A clone always (whatever the toggles say) gets its bundle's clone patch.
    if app.clone_of.is_some() {
        if let Some((src, name)) = clone_patch(package, lists) {
            if let Some((_, names)) = sel.iter_mut().find(|(s, _)| *s == src) {
                if !names.contains(&name) {
                    names.push(name);
                }
            } else {
                sel.push((src, vec![name]));
            }
        }
    }
    sel
}

/// The patch that installs `package` under another package name: one made
/// for the app (e.g. piko's "Clone") before a universal one ("Clone app").
/// Returns (source, patch name).
pub fn clone_patch(package: &str, lists: &[(String, PatchList)]) -> Option<(String, String)> {
    let is_clone = |p: &PatchMeta| {
        p.name.to_lowercase().split(|c: char| !c.is_alphanumeric()).any(|w| w == "clone")
            && p.options.iter().any(|o| o.key == "packageName")
    };
    let dedicated = lists.iter().find_map(|(src, l)| {
        l.patches
            .iter()
            .find(|p| is_clone(p) && p.compatible_packages.as_ref().is_some_and(|c| c.iter().any(|c| c.package_name == package)))
            .map(|p| (src.clone(), p.name.clone()))
    });
    dedicated.or_else(|| {
        lists.iter().find_map(|(src, l)| {
            l.patches
                .iter()
                .find(|p| is_clone(p) && p.compatible_packages.as_ref().is_none_or(|c| c.is_empty()))
                .map(|p| (src.clone(), p.name.clone()))
        })
    })
}

/// The tested version each source's patch set for `version` is built
/// around (see `PatchList::anchor_version`).
pub fn anchor_versions(package: &str, version: Option<&str>, lists: &[(String, PatchList)]) -> BTreeMap<String, String> {
    let Some(v) = version else { return BTreeMap::new() };
    lists
        .iter()
        .filter_map(|(src, l)| l.anchor_version(package, v).map(|a| (src.clone(), a)))
        .collect()
}

/// Short, stable file-name stem for a source id.
fn fnv(s: &str) -> u64 {
    s.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3))
}

/// Where the APK(s) to patch come from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Source {
    /// Download `version_code` from Play.
    Play { version_code: u64, version_name: String },
    /// The APK(s) of the app already installed on the device.
    Installed { apks: Vec<String>, version_name: String },
    /// A file the user picked (.apk / .apks / .apkm / .xapk).
    File { path: String, version_name: Option<String> },
    /// A build from another APK store.
    Store { offer: mp_stores::Offer },
}

impl Source {
    /// The app version, when known.
    pub fn version_name(&self) -> Option<&str> {
        match self {
            Source::Play { version_name, .. } | Source::Installed { version_name, .. } => Some(version_name.as_str()),
            Source::File { version_name, .. } => version_name.as_deref(),
            Source::Store { offer } => Some(offer.version_name.as_str()),
        }
        .filter(|v| !v.is_empty())
    }
}

/// Builds of `package` in `stores`, asked in parallel; each store's own
/// list newest first, stores in the given order. Errors are per store.
pub fn store_offers(
    stores: &[mp_stores::Store],
    package: &str,
    wanted: &[mp_stores::Wanted],
) -> Vec<(mp_stores::Store, Result<Vec<mp_stores::Offer>, String>)> {
    let handles: Vec<_> = stores
        .iter()
        .map(|&store| {
            let (p, w) = (package.to_string(), wanted.to_vec());
            (store, std::thread::spawn(move || mp_stores::offers(store, &p, &w).map_err(|e| format!("{e:#}"))))
        })
        .collect();
    handles
        .into_iter()
        .map(|(store, h)| (store, h.join().unwrap_or_else(|_| Err("crashed".into()))))
        .collect()
}

/// The signing certificates (sha256) an app's original APKs carry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KnownSigner {
    pub signatures: Vec<String>,
    /// Where they were learned: "Google Play" or "installed app".
    pub from: String,
    pub at: u64,
}

pub struct Engine {
    pub paths: Paths,
    pub settings: Settings,
    pub library: Library,
    pub gh: GitHub,
    /// BCP 47 locale for Play.
    pub locale: String,
    session: Option<Session>,
}

impl Engine {
    pub fn open(files_dir: impl Into<PathBuf>, locale: &str) -> Engine {
        let paths = Paths::new(files_dir);
        mp_github::set_cache_dir(paths.root.join("cache").join("github"));
        let mut settings: Settings = store::load_or_default(&paths.settings());
        mp_core::settings::fill_stores(&mut settings.stores);
        mp_core::settings::fill_sources(&mut settings);
        let library: Library = store::load_or_default(&paths.library());
        let session = std::fs::read(paths.play_auth()).ok().and_then(|b| serde_json::from_slice(&b).ok());
        let gh = GitHub::new(settings.github_token.clone());
        Engine { paths, settings, library, gh, locale: locale.to_string(), session }
    }

    pub fn save_settings(&mut self) -> Result<()> {
        self.gh = GitHub::new(self.settings.github_token.clone());
        store::save(&self.paths.settings(), &self.settings)
    }

    /// Re-read library.json (and settings), e.g. after the background job
    /// changed them while this engine was open.
    pub fn reload_from_disk(&mut self) {
        self.library = store::load_or_default(&self.paths.library());
        self.settings = store::load_or_default(&self.paths.settings());
        mp_core::settings::fill_stores(&mut self.settings.stores);
    }

    pub fn save_library(&self) -> Result<()> {
        store::save(&self.paths.library(), &self.library)
    }

    // ── Play ────────────────────────────────────────────────────────────────

    pub fn play_account(&self) -> Option<(&str, bool)> {
        self.session.as_ref().map(|s| (s.email.as_str(), s.dispensed))
    }

    fn store_session(&mut self, s: Session) -> Result<()> {
        store::save(&self.paths.play_auth(), &s)?;
        self.session = Some(s);
        Ok(())
    }

    pub fn logout(&mut self) {
        self.session = None;
        let _ = std::fs::remove_file(self.paths.play_auth());
    }

    /// Finish a Google login with the `oauth_token` cookie from the web flow.
    pub fn login_google(&mut self, email: &str, oauth_token: &str) -> Result<()> {
        let s = Session::google(email, oauth_token, Device::default_profile(), &self.locale)?;
        self.settings.play_login = PlayLogin::Google;
        self.save_settings()?;
        self.store_session(s)
    }

    /// Forget the Google account and go back to anonymous downloads.
    pub fn sign_out(&mut self) -> Result<()> {
        self.logout();
        self.settings.play_login = PlayLogin::Anonymous;
        self.save_settings()
    }

    pub fn login_anonymous(&mut self) -> Result<()> {
        let s = Session::anonymous(&self.settings.dispenser_url, Device::default_profile(), &self.locale)?;
        self.store_session(s)
    }

    /// Run `f` with a Play client, logging in (or re-logging in an expired
    /// anonymous session) as needed. The session is persisted afterwards
    /// since the bearer token may have been refreshed.
    pub fn with_play<T>(&mut self, mut f: impl FnMut(&mut Play) -> Result<T>) -> Result<T> {
        for attempt in 0..2 {
            if self.session.is_none() {
                match self.settings.play_login {
                    PlayLogin::Anonymous => self.login_anonymous()?,
                    PlayLogin::Google => bail!("Sign in to your Google account in Settings"),
                }
            }
            let mut play = Play::new(self.session.take().expect("session"));
            let result = f(&mut play);
            let session = play.session;
            let unauthorized = matches!(
                result.as_ref().err().and_then(|e| e.downcast_ref::<PlayError>()),
                Some(PlayError::Unauthorized)
            );
            if unauthorized && session.dispensed && attempt == 0 {
                log::info!("anonymous Play session expired; getting a new one");
                self.logout();
                continue;
            }
            self.store_session(session)?;
            return result;
        }
        unreachable!()
    }

    pub fn app_details(&mut self, package: &str) -> Result<AppInfo> {
        self.with_play(|p| p.details(package))
    }

    /// Search Google Play.
    pub fn search_play(&mut self, query: &str) -> Result<Vec<AppInfo>> {
        self.with_play(|p| p.search(query))
    }

    /// Play details for many packages at once.
    pub fn bulk_details(&mut self, packages: &[String]) -> Result<Vec<AppInfo>> {
        self.with_play(|p| p.bulk_details(packages))
    }

    pub fn download_from_play(
        &mut self,
        package: &str,
        version_code: u64,
        mut progress: impl FnMut(u64, u64),
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Result<Vec<PathBuf>> {
        let base = self.base_of(package);
        let package = base.as_str();
        let offer = self.app_details(package).map(|i| i.offer_type).unwrap_or(1);
        let delivery = self.with_play(|p| p.delivery(package, version_code, offer))?;
        let dir = self.paths.downloads().join(format!("{package}-{}", delivery.version_code));
        mp_play::download_cancellable(&delivery, &dir, &mut progress, cancel)
    }

    // ── Patch bundles ───────────────────────────────────────────────────────

    pub fn enabled_sources(&self) -> Vec<PatchSource> {
        self.settings.patch_sources.iter().filter(|s| s.enabled).cloned().collect()
    }

    /// Patch lists of the enabled sources that have one, in source order.
    pub fn enabled_lists(&self) -> Vec<(String, PatchList)> {
        self.enabled_sources()
            .into_iter()
            .filter_map(|s| self.patch_list(&s.repo).map(|l| (s.repo, l)))
            .collect()
    }

    fn kind(src: &PatchSource) -> Result<SourceKind> {
        SourceKind::parse(&src.repo).with_context(|| format!("invalid patch source: {}", src.repo))
    }

    pub fn bundle_status(&self, src: &PatchSource) -> Result<BundleStatus> {
        let latest = match Self::kind(src)? {
            SourceKind::GitHub { owner, repo } => self.gh.bundle_info(&owner, &repo, src.channel == UpdateChannel::Dev)?,
            SourceKind::Url(url) => self.gh.bundle_info_url(&url)?,
        };
        let installed = self.library.bundle(&src.repo).map(|b| b.version.clone());
        let update = updates::bundle_update(installed.as_deref(), &latest.version).is_some();
        Ok(BundleStatus { source: src.repo.clone(), installed, latest, update })
    }

    fn bundle_stem(source: &str) -> String {
        if source.contains("://") {
            format!("url_{:016x}", fnv(source))
        } else {
            source.replace('/', "_")
        }
    }

    pub fn bundle_path(&self, source: &str) -> Option<PathBuf> {
        let b = self.library.bundle(source)?;
        let p = self.paths.bundles().join(&b.file_name);
        p.exists().then_some(p)
    }

    /// Download the newest bundle of a source and its patch list.
    pub fn update_bundle(&mut self, src: &PatchSource, progress: impl FnMut(u64, u64)) -> Result<PathBuf> {
        let status = self.bundle_status(src)?;
        let kind = Self::kind(src)?;
        let dir = self.paths.bundles();
        std::fs::create_dir_all(&dir)?;
        let stem = format!("{}-{}", Self::bundle_stem(&src.repo), status.latest.version);
        let file = dir.join(format!("{stem}.mpp"));
        if !file.exists() {
            self.gh.download_url(&status.latest.download_url, &file, progress)?;
        }
        // patches-list.json when the repo publishes one; otherwise the list
        // is read from the bundle itself on device (see `list_requests`).
        let list = match &kind {
            SourceKind::GitHub { owner, repo } => self
                .gh
                .patch_list(owner, repo, &status.latest.version, src.channel == UpdateChannel::Dev)
                .map_err(|e| log::info!("{}: no patches-list.json ({e:#})", src.repo))
                .ok(),
            SourceKind::Url(_) => None,
        };
        if let Some(list) = list {
            store::save(&dir.join(format!("{stem}.json")), &list)?;
        }
        store::save(&dir.join(format!("{stem}.info.json")), &status.latest)?;

        // Drop older files of this source.
        let prefix = format!("{}-", Self::bundle_stem(&src.repo));
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for e in entries.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                if name.starts_with(&prefix) && !name.starts_with(&stem) {
                    let p = e.path();
                    // .mpp files were made read-only for DexClassLoader.
                    if let Ok(meta) = p.metadata() {
                        let mut perm = meta.permissions();
                        #[allow(clippy::permissions_set_readonly_false)]
                        perm.set_readonly(false);
                        let _ = std::fs::set_permissions(&p, perm);
                    }
                    let _ = std::fs::remove_file(p);
                }
            }
        }
        self.library.set_bundle(InstalledBundle {
            source: src.repo.clone(),
            version: status.latest.version.clone(),
            file_name: format!("{stem}.mpp"),
        });
        self.save_library()?;
        Ok(file)
    }

    /// Security scan of an added bundle, stored next to it.
    pub fn security_report(&self, source: &str) -> Result<mp_security::Report> {
        self.security_report_with(source, |_| {})
    }

    /// [`Self::security_report`], reporting `progress(percent)` while it scans.
    pub fn security_report_with(&self, source: &str, mut progress: impl FnMut(u8)) -> Result<mp_security::Report> {
        let path = self.bundle_path(source).context("bundle not downloaded yet")?;
        let stored = path.with_extension("security.json");
        if let Ok(r) = serde_json::from_slice::<mp_security::Report>(&std::fs::read(&stored).unwrap_or_default()) {
            if r.analyzer == mp_security::ANALYZER_VERSION {
                return Ok(r);
            }
        }
        let mut report = mp_security::scan_bundle_with(&path, |d, t| progress(pct(d, t, 0, 100)))?;
        // The release it came from, for links to that version's source.
        report.download_url = std::fs::read(path.with_extension("info.json"))
            .ok()
            .and_then(|b| serde_json::from_slice::<BundleInfo>(&b).ok())
            .map(|i| i.download_url);
        store::save(&stored, &report)?;
        Ok(report)
    }

    /// Download the newest bundle of a source that isn't added, scan it and
    /// keep only the report. Returns (version, report).
    /// Runs without the engine: clone `gh` and `paths` and call this off the
    /// engine lock (it downloads a whole bundle).
    pub fn scan_community(
        gh: &GitHub,
        paths: &Paths,
        input: &str,
        prerelease: bool,
        mut progress: impl FnMut(u8),
    ) -> Result<(String, mp_security::Report)> {
        let src = PatchSource {
            name: input.to_string(),
            repo: input.to_string(),
            enabled: false,
            channel: if prerelease { UpdateChannel::Dev } else { UpdateChannel::Stable },
        };
        let latest = match Self::kind(&src)? {
            SourceKind::GitHub { owner, repo } => gh.bundle_info(&owner, &repo, prerelease)?,
            SourceKind::Url(url) => gh.bundle_info_url(&url)?,
        };
        let dir = paths.security();
        std::fs::create_dir_all(&dir)?;
        let stem = format!("{}-{}", Self::bundle_stem(input), latest.version);
        let stored = dir.join(format!("{stem}.json"));
        if let Ok(r) = serde_json::from_slice::<mp_security::Report>(&std::fs::read(&stored).unwrap_or_default()) {
            if r.analyzer == mp_security::ANALYZER_VERSION {
                return Ok((latest.version, r));
            }
        }
        let tmp = dir.join(format!("{stem}.mpp"));
        let result = gh
            .download_url(&latest.download_url, &tmp, |d, t| progress(pct(d, t, 0, 85)))
            .and_then(|_| mp_security::scan_bundle_with(&tmp, |d, t| progress(pct(d, t, 85, 100))));
        let _ = std::fs::remove_file(&tmp);
        let mut report = result?;
        report.download_url = Some(latest.download_url.clone());
        store::save(&stored, &report)?;
        Ok((latest.version, report))
    }

    /// Permissions the last patched build of `package` added or dropped.
    pub fn save_permission_diff(&self, package: &str, diff: &mp_security::PermissionDiff) -> Result<()> {
        std::fs::create_dir_all(self.paths.security())?;
        store::save(&self.paths.security().join(format!("{package}.permissions.json")), diff)
    }

    pub fn permission_diff(&self, package: &str) -> Option<mp_security::PermissionDiff> {
        let bytes = std::fs::read(self.paths.security().join(format!("{package}.permissions.json"))).ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    /// A stored community report, without network.
    pub fn stored_community_report(&self, input: &str) -> Option<(String, mp_security::Report)> {
        let prefix = format!("{}-", Self::bundle_stem(input));
        let mut found: Vec<(String, PathBuf)> = std::fs::read_dir(self.paths.security())
            .ok()?
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                let version = name.strip_prefix(&prefix)?.strip_suffix(".json")?.to_string();
                Some((version, e.path()))
            })
            .collect();
        found.sort_by(|a, b| mp_core::version::Version::parse(&b.0).cmp(&mp_core::version::Version::parse(&a.0)));
        found.into_iter().find_map(|(v, p)| {
            let r: mp_security::Report = serde_json::from_slice(&std::fs::read(p).ok()?).ok()?;
            (r.analyzer == mp_security::ANALYZER_VERSION).then_some((v, r))
        })
    }

    pub fn patch_list(&self, source: &str) -> Option<PatchList> {
        let b = self.library.bundle(source)?;
        let json = self.paths.bundles().join(b.file_name.replace(".mpp", ".json"));
        std::fs::read(json).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok())
    }

    /// Requests for the patcher service to list the patches of bundles that
    /// came without a `patches-list.json`.
    pub fn list_requests(&self) -> Vec<serde_json::Value> {
        self.enabled_sources()
            .into_iter()
            .filter(|s| self.patch_list(&s.repo).is_none())
            .filter_map(|s| {
                let path = self.bundle_path(&s.repo)?;
                let version = self.library.bundle(&s.repo)?.version.clone();
                Some(serde_json::json!({
                    "op": "list",
                    "source": s.repo,
                    "version": version,
                    "bundle": path,
                    "publicKey": self.bundle_public_key(&s.repo),
                }))
            })
            .collect()
    }

    /// Store a patch list the patcher read from a bundle.
    pub fn save_generated_list(&mut self, source: &str, list: serde_json::Value) -> Result<()> {
        let b = self.library.bundle(source).context("bundle not installed")?;
        let mut list: PatchList = serde_json::from_value(list).context("patch list from bundle")?;
        list.version = b.version.clone();
        let path = self.paths.bundles().join(b.file_name.replace(".mpp", ".json"));
        store::save(&path, &list)
    }

    /// Add a patch source from what the user typed (repo, URL) and download it.
    pub fn add_source(&mut self, input: &str) -> Result<PatchSource> {
        self.add_source_named(input, None, false)
    }

    /// Like `add_source`, with a display name and channel (catalog bundles
    /// that only have pre-releases need the dev channel).
    pub fn add_source_named(&mut self, input: &str, name: Option<String>, dev: bool) -> Result<PatchSource> {
        let kind = SourceKind::parse(input)
            .context("enter a GitHub repo (owner/repo), a github.com link, or a bundle URL (.json / .mpp)")?;
        let id = kind.id();
        if self.settings.patch_sources.iter().any(|s| s.repo.eq_ignore_ascii_case(&id)) {
            bail!("{id} is already added");
        }
        let channel = if dev { UpdateChannel::Dev } else { UpdateChannel::Stable };
        let src = PatchSource { name: name.unwrap_or_else(|| kind.default_name()), repo: id, enabled: true, channel };
        self.bundle_status(&src).context("could not find a patch bundle there")?;
        self.settings.patch_sources.push(src.clone());
        self.save_settings()?;
        self.update_bundle(&src, |_, _| {})?;
        Ok(src)
    }

    /// Forget a patch source and delete its files.
    pub fn remove_source(&mut self, repo: &str) -> Result<()> {
        self.settings.patch_sources.retain(|s| s.repo != repo);
        let prefix = format!("{}-", Self::bundle_stem(repo));
        if let Ok(entries) = std::fs::read_dir(self.paths.bundles()) {
            for e in entries.flatten() {
                if e.file_name().to_string_lossy().starts_with(&prefix) {
                    let p = e.path();
                    if let Ok(meta) = p.metadata() {
                        let mut perm = meta.permissions();
                        #[allow(clippy::permissions_set_readonly_false)]
                        perm.set_readonly(false);
                        let _ = std::fs::set_permissions(&p, perm);
                    }
                    let _ = std::fs::remove_file(p);
                }
            }
        }
        self.library.remove_bundle(repo);
        for app in &mut self.library.apps {
            app.selections.remove(repo);
            app.patch_toggles.remove(repo);
        }
        self.save_settings()?;
        self.save_library()
    }

    pub fn bundle_public_key(&self, source: &str) -> Option<String> {
        let b = self.library.bundle(source)?;
        let p = self.paths.bundles().join(b.file_name.replace(".mpp", ".info.json"));
        let info: BundleInfo = serde_json::from_slice(&std::fs::read(p).ok()?).ok()?;
        info.public_key
    }

    /// The source whose bundle has dedicated patches for `package`.
    pub fn dedicated_source_for(&self, package: &str) -> Option<PatchSource> {
        self.enabled_sources().into_iter().find(|s| {
            self.patch_list(&s.repo)
                .is_some_and(|l| l.apps().iter().any(|a| a.package == package))
        })
    }

    /// The source to patch `package` with: the one with dedicated patches,
    /// otherwise the first enabled source (its universal patches work on
    /// any app).
    pub fn source_for(&self, package: &str) -> Option<PatchSource> {
        self.dedicated_source_for(package).or_else(|| self.enabled_sources().into_iter().next())
    }

    // ── Update check ────────────────────────────────────────────────────────

    pub fn check_self_update(&self) -> Result<Option<(Release, String)>> {
        let (owner, repo) = mp_github::parse_repo(&self.settings.self_update_repo).context("invalid update repository")?;
        let rel = match self.gh.latest(&owner, &repo, self.settings.self_update_channel == UpdateChannel::Dev) {
            Ok(r) => r,
            // No release published yet (or no repo): nothing to update to.
            Err(e) if format!("{e:#}").contains("404") || format!("{e:#}").contains("no releases") => return Ok(None),
            Err(e) => return Err(e),
        };
        match updates::self_update(mp_core::APP_VERSION, &rel.tag_name, rel.body.clone()) {
            SelfUpdate::Available { version, .. } if releases::self_update_apk(&rel.assets, &self.settings.self_update_repo).is_some() => {
                Ok(Some((rel, version)))
            }
            _ => Ok(None),
        }
    }

    /// Everything the home screen and the background job need to know.
    /// `installed` reports what Android says is installed for a package.
    pub fn check(&mut self, installed: &dyn Fn(&str) -> Option<Installed>) -> Report {
        let mut report = Report::default();

        if self.settings.self_update_check {
            match self.check_self_update() {
                Ok(u) => report.self_update = u,
                // Not worth an error on the home screen (GitHub rate limits,
                // a private repo): it's retried on the next check.
                Err(e) => log::warn!("Yamako update check: {e:#}"),
            }
        }

        if self.settings.patch_update_check {
            for src in self.enabled_sources() {
                match self.bundle_status(&src) {
                    Ok(s) => report.bundles.push(s),
                    Err(e) => report.errors.push(format!("{}: {e:#}", src.repo)),
                }
            }
        }

        for app in &mut self.library.apps {
            if let Some(i) = installed(&app.package) {
                app.installed_version = Some(i.version_name);
                app.installed_version_code = Some(i.version_code);
            } else {
                app.installed_version = None;
                app.installed_version_code = None;
            }
        }
        let _ = self.save_library();

        let mut packages: Vec<String> = self.library.apps.iter().map(|a| a.base().to_string()).collect();
        packages.sort();
        packages.dedup();
        let play: BTreeMap<String, AppInfo> = if self.settings.app_update_check && !packages.is_empty() {
            match self.with_play(|p| p.bulk_details(&packages)) {
                Ok(list) => list.into_iter().map(|a| (a.package.clone(), a)).collect(),
                Err(e) => {
                    report.errors.push(format!("Play: {e:#}"));
                    BTreeMap::new()
                }
            }
        } else {
            BTreeMap::new()
        };

        let lists = self.enabled_lists();
        for app in self.library.apps.clone() {
            let base = app.base().to_string();
            let info = play.get(&base).cloned();
            let dedicated = lists.iter().find(|(_, l)| l.apps().iter().any(|a| a.package == base));
            let compat = dedicated
                .map(|(_, l)| l.compatibility(&base))
                .unwrap_or_else(|| updates::Compatibility { package: base.clone(), versions: None });
            let primary = app
                .patched
                .as_ref()
                .map(|p| p.source.clone())
                .or_else(|| dedicated.map(|(s, _)| s.clone()))
                .or_else(|| lists.first().map(|(s, _)| s.clone()));
            let bundle_version = primary
                .as_deref()
                .and_then(|s| self.library.bundle(s))
                .map(|b| b.version.clone())
                .unwrap_or_default();
            let mut status = info
                .as_ref()
                .filter(|_| !lists.is_empty())
                .map(|info| updates::app_status(&app, &info.version_name, &compat, &bundle_version));
            // Newer versions of the other bundles used last time also call for a repatch.
            if let (Some(AppStatus::UpToDate), Some(p)) = (&status, &app.patched) {
                for (src, used) in &p.bundles {
                    if let Some(b) = self.library.bundle(src) {
                        if mp_core::version::is_newer(&b.version, used) {
                            status = Some(AppStatus::PatchUpdate { bundle_from: used.clone(), bundle_to: b.version.clone() });
                            break;
                        }
                    }
                }
            }
            report.apps.push(AppReport {
                package: app.package.clone(),
                label: app.label.clone(),
                play: info,
                status,
                error: lists.is_empty().then(|| "no patch bundle downloaded yet".to_string()),
            });
        }

        self.library.last_check = Some(now());
        let _ = self.save_library();
        report
    }

    // ── Patching ────────────────────────────────────────────────────────────

    pub fn add_app(&mut self, package: &str, label: &str, icon_url: Option<String>) -> Result<()> {
        match self.library.app_mut(package) {
            Some(app) => {
                if icon_url.is_some() {
                    app.icon_url = icon_url;
                }
            }
            None => {
                let mut app = ManagedApp::new(package, label);
                app.icon_url = icon_url;
                self.library.upsert_app(app);
            }
        }
        self.save_library()
    }

    /// The Play package of a managed app (its original for a clone).
    pub fn base_of(&self, package: &str) -> String {
        self.library.app(package).map(|a| a.base().to_string()).unwrap_or_else(|| package.to_string())
    }

    /// A free package name for the next copy of `base`: `<base>.clone2`, ….
    pub fn next_clone_package(&self, base: &str) -> (String, u32) {
        let mut n = 2;
        loop {
            let pkg = format!("{base}.clone{n}");
            if self.library.app(&pkg).is_none() {
                return (pkg, n);
            }
            n += 1;
        }
    }

    /// Add a second (third, …) copy of `base`, installed as its own app.
    /// Returns the clone's package name.
    pub fn add_clone(&mut self, base: &str) -> Result<String> {
        let original = self.library.app(base).cloned().context("add the app first")?;
        if original.clone_of.is_some() {
            bail!("make the copy from the original app");
        }
        if clone_patch(base, &self.enabled_lists()).is_none() {
            bail!("none of the enabled bundles has a clone patch for this app (Morphe's \"Clone app\" works for any app)");
        }
        let (package, n) = self.next_clone_package(base);
        let mut app = ManagedApp::new(&package, format!("{} {n}", original.label));
        app.clone_of = Some(base.to_string());
        app.icon_url = original.icon_url.clone();
        app.patch_toggles = original.patch_toggles.clone();
        app.options = original.options.clone();
        app.auto = original.auto;
        self.library.upsert_app(app);
        self.save_library()?;
        Ok(package)
    }

    pub fn remove_app(&mut self, package: &str) -> Result<()> {
        self.library.apps.retain(|a| a.package != package);
        self.save_library()
    }

    /// Version code to ask Play for, given a wanted version name.
    pub fn resolve_version_code(&self, package: &str, version_name: &str, play_latest: &AppInfo, installed: Option<&Installed>) -> Option<u64> {
        if play_latest.version_name == version_name {
            return Some(play_latest.version_code);
        }
        if let Some(i) = installed.filter(|i| i.version_name == version_name) {
            return Some(i.version_code);
        }
        let base = self.base_of(package);
        let src = self.source_for(&base)?;
        let list = self.patch_list(&src.repo)?;
        list.apps()
            .into_iter()
            .find(|a| a.package == base)?
            .versions
            .into_iter()
            .find(|v| v.version == version_name)?
            .version_codes
            .into_iter()
            .max()
    }

    /// Alias of the key patched APKs are signed with.
    pub fn signing_alias(&self) -> &str {
        self.settings.signing_alias.as_deref().unwrap_or(KEY_ALIAS)
    }

    pub fn signing_password(&self) -> &str {
        self.settings.signing_password.as_deref().unwrap_or(KEY_PASSWORD)
    }

    /// The selection to patch `package` at `version` with right now.
    pub fn selection_for(&self, package: &str, version: Option<&str>) -> Selection {
        effective_selection(self.library.app(package), package, version, &self.enabled_lists())
    }

    /// JSON request for the Java patcher service (PatchJob.run).
    pub fn patch_request(&self, package: &str, version: Option<&str>, inputs: &[PathBuf]) -> Result<(serde_json::Value, PathBuf)> {
        if self.enabled_sources().is_empty() {
            bail!("no patch bundle is enabled");
        }
        let base = self.base_of(package);
        let anchors = anchor_versions(&base, version, &self.enabled_lists());
        let mut bundles = Vec::new();
        for (src, names) in self.selection_for(package, version) {
            if names.is_empty() {
                continue;
            }
            let path = self.bundle_path(&src).with_context(|| format!("{src}: bundle not downloaded yet"))?;
            bundles.push(serde_json::json!({
                "source": src,
                "path": path,
                "publicKey": self.bundle_public_key(&src),
                "patches": names,
                // Picks between same-named patches of different patch sets.
                "targetVersion": anchors.get(&src),
            }));
        }
        if bundles.is_empty() {
            bail!("select at least one patch");
        }
        let app = self.library.app(package);
        let output = self.paths.output().join(format!("{package}-patched.apk"));
        let mut options = app.map(|a| a.options.clone()).unwrap_or_default();
        // A clone: tell the clone patch its package name (and label).
        if let Some(app) = app.filter(|a| a.clone_of.is_some()) {
            let lists = self.enabled_lists();
            if let Some((src, name)) = clone_patch(&base, &lists) {
                let meta = lists.iter().find(|(s, _)| *s == src).and_then(|(_, l)| l.patches.iter().find(|p| p.name == name));
                let o = options.entry(name.clone()).or_default();
                o.insert("packageName".into(), serde_json::json!(app.package));
                if meta.is_some_and(|m| m.options.iter().any(|x| x.key == "appName")) {
                    o.insert("appName".into(), serde_json::json!(app.label));
                }
            }
        }
        let req = serde_json::json!({
            "op": "run",
            // Patches are matched against the original package.
            "package": base,
            "bundles": bundles,
            "inputs": inputs,
            "options": options,
            "workDir": self.paths.work(),
            "output": output,
            "keystore": self.paths.keystore(),
            "onFailure": match app.and_then(|a| a.auto.on_patch_failure).unwrap_or(self.settings.on_patch_failure) {
                mp_core::settings::PatchFailure::Skip => "skip",
                mp_core::settings::PatchFailure::Stop => "stop",
            },
            "keyAlias": self.signing_alias(),
            "keyPassword": self.signing_password(),
        });
        Ok((req, output))
    }

    /// Identifies an automatic update attempt: the app version and the
    /// versions of the enabled bundles. A failed attempt isn't repeated
    /// until this changes.
    pub fn attempt_key(&self, version_name: &str) -> String {
        let mut key = version_name.to_string();
        for s in self.enabled_sources() {
            let v = self.library.bundle(&s.repo).map(|b| b.version.as_str()).unwrap_or("-");
            key.push_str(&format!("|{}={v}", s.repo));
        }
        key
    }

    /// Record a successful install of a patched build made with `used`.
    pub fn record_patched(&mut self, package: &str, version_name: &str, version_code: Option<u64>, used: Selection) -> Result<()> {
        let used: Selection = used.into_iter().filter(|(_, n)| !n.is_empty()).collect();
        let bundles: BTreeMap<String, String> = used
            .iter()
            .filter_map(|(s, _)| self.library.bundle(s).map(|b| (s.clone(), b.version.clone())))
            .collect();
        let primary = used.first().map(|(s, _)| s.clone()).unwrap_or_default();
        let bundle_version = bundles.get(&primary).cloned().unwrap_or_default();
        let app = self.library.app_mut(package).context("unknown app")?;
        app.installed_version = Some(version_name.to_string());
        app.installed_version_code = version_code;
        app.auto_failed = None;
        app.patched = Some(mp_core::library::PatchedWith {
            source: primary,
            bundle_version,
            patches: used.iter().flat_map(|(_, n)| n.iter().cloned()).collect(),
            bundles,
            patched_at: now(),
        });
        self.save_library()?;
        self.prune_downloads(package, version_code);
        Ok(())
    }

    // ── APK cache ───────────────────────────────────────────────────────────

    /// Download a build from another store into the download cache.
    pub fn download_from_store(
        &self,
        offer: &mp_stores::Offer,
        progress: impl FnMut(u64, u64),
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Result<Vec<PathBuf>> {
        Ok(vec![mp_stores::download(offer, &self.store_dir(offer), progress, cancel)?])
    }

    /// Download folder for a store build.
    pub fn store_dir(&self, offer: &mp_stores::Offer) -> PathBuf {
        let base = self.base_of(&offer.package);
        match offer.version_code {
            Some(code) => self.paths.downloads().join(format!("{base}-{code}")),
            None => self.paths.downloads().join(format!("{base}-v{:x}", fnv(&offer.version_name))),
        }
    }

    fn signer_path(&self, package: &str) -> PathBuf {
        self.paths.security().join(format!("{}.signer.json", self.base_of(package)))
    }

    /// Remember how the original app is signed, to check other stores' files.
    pub fn save_signer(&self, package: &str, signer: &KnownSigner) -> Result<()> {
        std::fs::create_dir_all(self.paths.security())?;
        Ok(std::fs::write(self.signer_path(package), serde_json::to_vec_pretty(signer)?)?)
    }

    pub fn known_signer(&self, package: &str) -> Option<KnownSigner> {
        serde_json::from_slice(&std::fs::read(self.signer_path(package)).ok()?).ok()
    }

    /// Download folders of `package`: (path, version code).
    fn download_dirs(&self, package: &str) -> Vec<(PathBuf, Option<u64>)> {
        let prefix = format!("{package}-");
        std::fs::read_dir(self.paths.downloads())
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                let code = name.strip_prefix(&prefix)?.parse::<u64>().ok();
                e.path().is_dir().then(|| (e.path(), code))
            })
            .collect()
    }

    /// Apply the APK cache setting after `package` got installed at
    /// `installed_code`.
    pub fn prune_downloads(&self, package: &str, installed_code: Option<u64>) {
        use mp_core::settings::ApkCache;
        for (dir, code) in self.download_dirs(&self.base_of(package)) {
            let keep = match self.settings.apk_cache {
                ApkCache::KeepAll => true,
                ApkCache::DeleteAfterInstall => false,
                // Keep what's installed; drop older downloads.
                ApkCache::KeepLatest => installed_code.is_none() || code == installed_code,
            };
            if !keep {
                let _ = std::fs::remove_dir_all(dir);
            }
        }
        if self.settings.apk_cache == ApkCache::DeleteAfterInstall {
            let _ = std::fs::remove_file(self.paths.output().join(format!("{package}-patched.apk")));
        }
    }

    /// Bytes used by downloaded and patched APKs.
    pub fn cache_size(&self) -> u64 {
        fn size(p: &Path) -> u64 {
            match std::fs::metadata(p) {
                Ok(m) if m.is_dir() => std::fs::read_dir(p)
                    .into_iter()
                    .flatten()
                    .flatten()
                    .map(|e| size(&e.path()))
                    .sum(),
                Ok(m) => m.len(),
                Err(_) => 0,
            }
        }
        size(&self.paths.downloads()) + size(&self.paths.output())
    }

    pub fn clear_cache(&self) {
        let _ = std::fs::remove_dir_all(self.paths.downloads());
        let _ = std::fs::remove_dir_all(self.paths.output());
    }

    /// Download `version_code` from Play, refusing when the part not cached
    /// yet is larger than `budget` bytes. Returns the files and the bytes
    /// actually downloaded.
    pub fn download_from_play_within(
        &mut self,
        package: &str,
        version_code: u64,
        budget: Option<u64>,
        mut progress: impl FnMut(u64, u64),
    ) -> Result<(Vec<PathBuf>, u64)> {
        let base = self.base_of(package);
        let package = base.as_str();
        let offer = self.app_details(package).map(|i| i.offer_type).unwrap_or(1);
        let delivery = self.with_play(|p| p.delivery(package, version_code, offer))?;
        let dir = self.paths.downloads().join(format!("{package}-{}", delivery.version_code));
        let needed: u64 = delivery
            .files
            .iter()
            .filter(|f| std::fs::metadata(dir.join(&f.name)).map(|m| m.len() != f.size).unwrap_or(true))
            .map(|f| f.size)
            .sum();
        if let Some(b) = budget {
            if needed > b {
                bail!(OverBudget { needed, left: b });
            }
        }
        let files = mp_play::download(&delivery, &dir, &mut progress)?;
        Ok((files, needed))
    }

    /// Download Yamako's own update APK.
    pub fn download_self_update(&self, release: &Release, progress: impl FnMut(u64, u64)) -> Result<PathBuf> {
        let asset = releases::self_update_apk(&release.assets, &self.settings.self_update_repo).context("release has no APK for this phone")?;
        let dir = self.paths.downloads();
        std::fs::create_dir_all(&dir)?;
        let dest = dir.join(format!("yamako-{}.apk", release.version()));
        self.gh.download(&asset, &dest, progress)?;
        Ok(dest)
    }
}

/// `done / total` mapped onto `from..=to` percent.
fn pct(done: u64, total: u64, from: u8, to: u8) -> u8 {
    let f = if total == 0 { 0.0 } else { (done as f64 / total as f64).min(1.0) };
    from + ((to - from) as f64 * f) as u8
}

pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Remove everything under `dir` that patching left behind.
pub fn clean_dir(dir: &Path) {
    let _ = std::fs::remove_dir_all(dir);
}

#[cfg(test)]
mod month_tests {
    #[test]
    fn months() {
        assert_eq!(super::month_of(0), "1970-01");
        assert_eq!(super::month_of(1_796_996_000), "2026-12");
        assert_eq!(super::month_of(951_782_400), "2000-02-29".get(..7).unwrap());
    }
}

#[cfg(test)]
mod selection_tests {
    use super::*;

    fn list(json: &str) -> PatchList {
        serde_json::from_str(json).unwrap()
    }

    fn lists() -> Vec<(String, PatchList)> {
        vec![
            (
                "a/main".into(),
                list(r#"{"version":"1","patches":[
                    {"name":"Ads","default":true,"compatiblePackages":[{"packageName":"yt"}]},
                    {"name":"Extra","default":false,"compatiblePackages":[{"packageName":"yt"}]},
                    {"name":"Disable Play Store updates","default":false,"compatiblePackages":null}]}"#),
            ),
            (
                "b/extra".into(),
                list(r#"{"version":"2","patches":[
                    {"name":"Theme","default":true,"compatiblePackages":null}]}"#),
            ),
        ]
    }

    #[test]
    fn defaults_dedicated_and_universal() {
        let l = lists();
        // Dedicated app: bundle defaults; other bundle untouched.
        let sel = effective_selection(None, "yt", None, &l);
        assert_eq!(sel, vec![("a/main".into(), vec!["Ads".into()]), ("b/extra".into(), vec![])]);
        // Any other app: safe universal default from the first bundle only.
        let sel = effective_selection(None, "other", None, &l);
        assert_eq!(
            sel,
            vec![("a/main".into(), vec!["Disable Play Store updates".into()]), ("b/extra".into(), vec![])]
        );
    }

    #[test]
    fn clone_gets_clone_patch() {
        let l = vec![
            (
                "a/main".into(),
                list(r#"{"version":"1","patches":[
                    {"name":"Ads","default":true,"compatiblePackages":[{"packageName":"ig"}]},
                    {"name":"Clone app","default":false,"compatiblePackages":[],"options":[{"key":"packageName"}]}]}"#),
            ),
            (
                "b/piko".into(),
                list(r#"{"version":"2","patches":[
                    {"name":"Clone","default":false,"compatiblePackages":[{"packageName":"ig"}],"options":[{"key":"packageName"},{"key":"appName"}]}]}"#),
            ),
        ];
        // The app's own clone patch wins over the universal one.
        assert_eq!(clone_patch("ig", &l), Some(("b/piko".into(), "Clone".into())));
        assert_eq!(clone_patch("other", &l), Some(("a/main".into(), "Clone app".into())));

        let mut app = ManagedApp::new("ig.clone2", "IG 2");
        app.clone_of = Some("ig".into());
        // Even switched off, a clone keeps it; defaults come from the original.
        app.patch_toggles.entry("b/piko".into()).or_default().insert("Clone".into(), false);
        let sel = effective_selection(Some(&app), "ig.clone2", None, &l);
        assert_eq!(sel, vec![("a/main".into(), vec!["Ads".into()]), ("b/piko".into(), vec!["Clone".into()])]);
        // The original doesn't get it.
        let sel = effective_selection(None, "ig", None, &l);
        assert_eq!(sel, vec![("a/main".into(), vec!["Ads".into()]), ("b/piko".into(), vec![])]);
    }

    #[test]
    fn toggles_on_top_of_defaults() {
        let l = lists();
        let mut app = ManagedApp::new("yt", "YouTube");
        // Frozen legacy selections are ignored.
        app.selections.insert("a/main".into(), vec!["Extra".into()]);
        assert_eq!(effective_selection(Some(&app), "yt", None, &l)[0].1, vec!["Ads".to_string()]);
        app.patch_toggles.entry("a/main".into()).or_default().insert("Ads".into(), false);
        app.patch_toggles.entry("a/main".into()).or_default().insert("Extra".into(), true);
        app.patch_toggles.entry("b/extra".into()).or_default().insert("Theme".into(), true);
        app.patch_toggles.entry("b/extra".into()).or_default().insert("Gone".into(), true);
        let sel = effective_selection(Some(&app), "yt", None, &l);
        // Unknown names are dropped.
        assert_eq!(sel, vec![("a/main".into(), vec!["Extra".into()]), ("b/extra".into(), vec!["Theme".into()])]);
    }
}
