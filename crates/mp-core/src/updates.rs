//! Update decisions: pure functions over already-fetched facts, so they are
//! easy to test and the network code stays elsewhere.

use serde::{Deserialize, Serialize};

use crate::library::ManagedApp;
use crate::version::{is_newer, Version};

/// What a patch bundle says about one target package.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Compatibility {
    pub package: String,
    /// Versions the patches were tested against; `None` = any version.
    pub versions: Option<Vec<String>>,
}

impl Compatibility {
    pub fn supports(&self, version: &str) -> bool {
        match &self.versions {
            None => true,
            Some(vs) => vs.iter().any(|v| v == version),
        }
    }

    /// Newest version the patches support, if they name any.
    pub fn newest_supported(&self) -> Option<&str> {
        self.versions
            .as_ref()?
            .iter()
            .max_by(|a, b| Version::parse(a).cmp(&Version::parse(b)))
            .map(String::as_str)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SelfUpdate {
    UpToDate,
    Available { version: String, notes: Option<String> },
}

pub fn self_update(current: &str, latest_tag: &str, notes: Option<String>) -> SelfUpdate {
    if is_newer(latest_tag, current) {
        SelfUpdate::Available {
            version: latest_tag.trim_start_matches(['v', 'V']).to_string(),
            notes,
        }
    } else {
        SelfUpdate::UpToDate
    }
}

/// `Some(latest)` when the source has a newer bundle than the installed one.
pub fn bundle_update(installed: Option<&str>, latest: &str) -> Option<String> {
    match installed {
        None => Some(latest.to_string()),
        Some(cur) if is_newer(latest, cur) => Some(latest.to_string()),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AppStatus {
    /// Installed build is current for both the app and the patches.
    UpToDate,
    /// Not installed (or not patched) yet; `target` is what we'd install.
    NotInstalled { target: String },
    /// Play has a newer version the patches support: re-patch with it.
    AppUpdate { from: String, to: String },
    /// Play has a newer version, but the patches don't support it yet.
    /// `best` is the newest supported version newer than installed, if any.
    AppUpdateUnsupported { play: String, best: Option<String> },
    /// Same app version, but a newer patch bundle is installed.
    PatchUpdate { bundle_from: String, bundle_to: String },
}

impl AppStatus {
    /// Whether acting on this status means building and installing again.
    pub fn needs_repatch(&self) -> bool {
        matches!(
            self,
            AppStatus::NotInstalled { .. }
                | AppStatus::AppUpdate { .. }
                | AppStatus::PatchUpdate { .. }
        ) || matches!(self, AppStatus::AppUpdateUnsupported { best: Some(_), .. })
    }
}

/// Decide what to do for one managed app.
///
/// - `play_latest`: latest version name Play offers for this device.
/// - `compat`: the installed bundle's compatibility for this package.
/// - `bundle_version`: the installed bundle's version (from the same source).
pub fn app_status(
    app: &ManagedApp,
    play_latest: &str,
    compat: &Compatibility,
    bundle_version: &str,
) -> AppStatus {
    // An installed original (never patched by us) still needs patching.
    let Some(installed) = app.installed_version.as_deref().filter(|_| app.patched.is_some()) else {
        let target = if compat.supports(play_latest) {
            play_latest.to_string()
        } else {
            compat.newest_supported().unwrap_or(play_latest).to_string()
        };
        return AppStatus::NotInstalled { target };
    };

    if !app.ignore_app_updates && is_newer(play_latest, installed) {
        if compat.supports(play_latest) {
            return AppStatus::AppUpdate {
                from: installed.to_string(),
                to: play_latest.to_string(),
            };
        }
        let best = compat
            .newest_supported()
            .filter(|v| is_newer(v, installed))
            .map(str::to_string);
        return AppStatus::AppUpdateUnsupported { play: play_latest.to_string(), best };
    }

    if let Some(patched) = &app.patched {
        if is_newer(bundle_version, &patched.bundle_version) {
            return AppStatus::PatchUpdate {
                bundle_from: patched.bundle_version.clone(),
                bundle_to: bundle_version.to_string(),
            };
        }
    }
    AppStatus::UpToDate
}

#[cfg(test)]
mod original_tests {
    use super::*;

    #[test]
    fn installed_original_is_not_up_to_date() {
        let mut a = ManagedApp::new("com.x", "X");
        a.installed_version = Some("1.0".into());
        let c = Compatibility { package: "com.x".into(), versions: None };
        assert_eq!(app_status(&a, "1.0", &c, "2.5.0"), AppStatus::NotInstalled { target: "1.0".into() });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::PatchedWith;

    fn yt(installed: Option<&str>, bundle: &str) -> ManagedApp {
        let mut a = ManagedApp::new("com.google.android.youtube", "YouTube");
        a.installed_version = installed.map(str::to_string);
        a.patched = installed.map(|_| PatchedWith {
            source: "MorpheApp/morphe-patches".into(),
            bundle_version: bundle.into(),
            patches: vec![],
            bundles: Default::default(),
            patched_at: 0,
        });
        a
    }

    fn compat(vs: &[&str]) -> Compatibility {
        Compatibility {
            package: "com.google.android.youtube".into(),
            versions: Some(vs.iter().map(|s| s.to_string()).collect()),
        }
    }

    #[test]
    fn not_installed_prefers_supported_version() {
        let s = app_status(&yt(None, ""), "20.50.1", &compat(&["20.40.45", "20.44.38"]), "1.0.0");
        assert_eq!(s, AppStatus::NotInstalled { target: "20.44.38".into() });
    }

    #[test]
    fn supported_app_update() {
        let s = app_status(&yt(Some("20.40.45"), "1.0.0"), "20.44.38", &compat(&["20.40.45", "20.44.38"]), "1.0.0");
        assert_eq!(s, AppStatus::AppUpdate { from: "20.40.45".into(), to: "20.44.38".into() });
    }

    #[test]
    fn unsupported_app_update_offers_best() {
        let s = app_status(&yt(Some("20.40.45"), "1.0.0"), "20.50.1", &compat(&["20.40.45", "20.44.38"]), "1.0.0");
        assert_eq!(s, AppStatus::AppUpdateUnsupported { play: "20.50.1".into(), best: Some("20.44.38".into()) });
        assert!(s.needs_repatch());
    }

    #[test]
    fn patch_update() {
        let s = app_status(&yt(Some("20.44.38"), "1.0.0"), "20.44.38", &compat(&["20.44.38"]), "1.1.0");
        assert_eq!(s, AppStatus::PatchUpdate { bundle_from: "1.0.0".into(), bundle_to: "1.1.0".into() });
    }

    #[test]
    fn up_to_date() {
        let s = app_status(&yt(Some("20.44.38"), "1.1.0"), "20.44.38", &compat(&["20.44.38"]), "1.1.0");
        assert_eq!(s, AppStatus::UpToDate);
        assert!(!s.needs_repatch());
    }
}
