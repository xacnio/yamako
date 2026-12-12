//! Periodic background check (JobScheduler via `Native.backgroundCheck`):
//! finds updates and, with auto-update on, hands patch jobs to Java, which
//! reports back through `patched` and `installed`.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use mp_core::updates::AppStatus;

use crate::{auto_targets, month_of, now, Engine, Installed, OverBudget, Selection};

#[derive(Debug, Serialize)]
pub struct Notification {
    pub id: i32,
    pub title: String,
    pub text: String,
}

/// A patch + install for Java to run.
#[derive(Debug, Serialize)]
pub struct Job {
    pub package: String,
    pub label: String,
    pub version: String,
    /// Request for PatchJob.run.
    pub request: serde_json::Value,
    pub output: String,
    /// Install method: package_installer / shizuku / root.
    pub method: String,
}

#[derive(Debug, Default, Serialize)]
pub struct Output {
    pub notifications: Vec<Notification>,
    pub jobs: Vec<Job>,
}

/// What a background job is installing, until Android says it's installed.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Pending {
    label: String,
    version: String,
    selection: Selection,
    #[serde(default)]
    skipped: Vec<String>,
    /// `Engine::attempt_key` of this attempt.
    #[serde(default)]
    key: String,
}

fn pending_path(engine: &Engine, package: &str) -> PathBuf {
    engine.paths.root.join("pending").join(format!("{package}.json"))
}

fn open(files_dir: &str) -> Engine {
    Engine::open(files_dir, "en-US")
}

fn notification_id(package: &str) -> i32 {
    100 + (crate::fnv(package) % 100_000) as i32
}

/// Runs the check with the installed versions the library last recorded
/// (the job has no UI context to ask PackageManager through). `metered`:
/// the current network is mobile data. `all`: the user tapped "Update all",
/// so every app with an update is patched whatever the auto-update and
/// network settings say.
pub fn run(files_dir: &str, metered: bool, all: bool) -> Output {
    let mut engine = open(files_dir);
    let recorded: Vec<(String, Option<String>, Option<u64>)> = engine
        .library
        .apps
        .iter()
        .map(|a| (a.package.clone(), a.installed_version.clone(), a.installed_version_code))
        .collect();
    let installed = move |pkg: &str| -> Option<Installed> {
        let (_, name, code) = recorded.iter().find(|(p, _, _)| p == pkg)?;
        Some(Installed {
            version_name: name.clone()?,
            version_code: code.unwrap_or(0),
            signatures: vec![],
            apks: vec![],
        })
    };
    let mut report = engine.check(&installed);
    let mut out = Output::default();

    // New bundles first: they can turn into patch updates.
    if engine.settings.auto_bundle_update {
        let mut updated = false;
        for b in report.bundles.iter().filter(|b| b.update) {
            let Some(src) = engine.enabled_sources().into_iter().find(|s| s.repo == b.source) else { continue };
            match engine.update_bundle(&src, |_, _| {}) {
                Ok(_) => updated = true,
                Err(e) => log::warn!("bundle {}: {e:#}", src.repo),
            }
        }
        if updated {
            report = engine.check(&installed);
        }
    }

    if let Some((_, version)) = &report.self_update {
        out.notifications.push(Notification {
            id: 1,
            title: "Yamako update".into(),
            text: format!("Version {version} is available."),
        });
    }
    for b in report.bundles.iter().filter(|b| b.update && b.installed.is_some()) {
        out.notifications.push(Notification {
            id: 2,
            title: "New patches".into(),
            text: format!("{} {} is available.", b.source, b.latest.version),
        });
    }

    // Versions are tried even when the patches weren't tested with them;
    // an attempt that failed is skipped until the app or a bundle changes.
    let (targets, given_up): (Vec<_>, Vec<_>) = auto_targets(&engine.settings, &engine.library, &report, all)
        .into_iter()
        .partition(|t| {
            all || engine.library.app(&t.package).and_then(|a| a.auto_failed.as_deref())
                != Some(engine.attempt_key(&t.version_name).as_str())
        });
    for t in &given_up {
        log::info!("{} {}: patching failed before, waiting for new patches", t.package, t.version_name);
    }
    for a in &report.apps {
        if targets.iter().chain(&given_up).any(|t| t.package == a.package) {
            continue;
        }
        let text = match &a.status {
            Some(AppStatus::AppUpdate { to, .. }) => format!("{} {to} can be patched now.", a.label),
            Some(AppStatus::PatchUpdate { bundle_to, .. }) => {
                format!("Re-patch {} with patches {bundle_to}.", a.label)
            }
            Some(AppStatus::AppUpdateUnsupported { play, best: Some(best) }) => {
                format!("{} {play} is not supported yet; {best} is.", a.label)
            }
            _ => continue,
        };
        out.notifications.push(Notification { id: notification_id(&a.package), title: "Update available".into(), text });
    }

    let month = month_of(now());
    for t in targets {
        let id = notification_id(&t.package);
        if metered && engine.settings.wifi_only && !all {
            continue; // the job normally doesn't run on mobile data then
        }
        let budget = (metered && !all && engine.settings.mobile_data_limit_mb > 0).then(|| {
            let limit = u64::from(engine.settings.mobile_data_limit_mb) << 20;
            limit.saturating_sub(engine.library.mobile_usage.used(&month))
                .saturating_sub(crate::releases::mobile_bytes(&engine.paths, &month))
        });
        let files = match engine.download_from_play_within(&t.package, t.version_code, budget, |_, _| {}) {
            Ok((files, bytes)) => {
                if metered {
                    engine.library.mobile_usage.add(&month, bytes);
                    let _ = engine.save_library();
                }
                files
            }
            Err(e) => {
                let text = match e.downcast_ref::<OverBudget>() {
                    Some(o) => format!("{} {}: waiting for Wi-Fi ({o}).", t.label, t.version_name),
                    None => format!("{} {}: download failed ({e:#}).", t.label, t.version_name),
                };
                out.notifications.push(Notification { id, title: "Update not installed".into(), text });
                continue;
            }
        };
        let (request, output) = match engine.patch_request(&t.package, Some(&t.version_name), &files) {
            Ok(r) => r,
            Err(e) => {
                out.notifications.push(Notification {
                    id,
                    title: "Update not installed".into(),
                    text: format!("{}: {e:#}", t.label),
                });
                continue;
            }
        };
        let pending = Pending {
            label: t.label.clone(),
            version: t.version_name.clone(),
            selection: engine.selection_for(&t.package, Some(&t.version_name)),
            skipped: Vec::new(),
            key: engine.attempt_key(&t.version_name),
        };
        let path = pending_path(&engine, &t.package);
        let _ = std::fs::create_dir_all(path.parent().unwrap_or(&engine.paths.root));
        if let Err(e) = std::fs::write(&path, serde_json::to_vec(&pending).unwrap_or_default()) {
            log::warn!("pending {}: {e}", t.package);
            continue;
        }
        let method = match engine.settings.install_method {
            mp_core::settings::InstallMethod::PackageInstaller => "package_installer",
            mp_core::settings::InstallMethod::Shizuku => "shizuku",
            mp_core::settings::InstallMethod::Root => "root",
        };
        out.jobs.push(Job {
            package: t.package.clone(),
            label: t.label.clone(),
            version: t.version_name.clone(),
            request,
            output: output.to_string_lossy().into_owned(),
            method: method.into(),
        });
    }
    out
}

/// A background patch job finished; `skipped` patches were left out.
pub fn patched(files_dir: &str, package: &str, skipped: Vec<String>) {
    let engine = open(files_dir);
    let path = pending_path(&engine, package);
    let Ok(mut p) = std::fs::read(&path).map_err(|_| ()).and_then(|b| serde_json::from_slice::<Pending>(&b).map_err(|_| ())) else {
        return;
    };
    p.skipped = skipped;
    let _ = std::fs::write(&path, serde_json::to_vec(&p).unwrap_or_default());
}

/// A background job's patch failed: forget it. Returns the notification.
pub fn failed(files_dir: &str, package: &str, error: &str) -> Option<Notification> {
    let mut engine = open(files_dir);
    let path = pending_path(&engine, package);
    let p: Pending = serde_json::from_slice(&std::fs::read(&path).ok()?).ok()?;
    let _ = std::fs::remove_file(&path);
    log::info!("background patch of {package} {} failed: {error}", p.version);
    if !p.key.is_empty() {
        if let Some(app) = engine.library.app_mut(package) {
            app.auto_failed = Some(p.key.clone());
            let _ = engine.save_library();
        }
    }
    let first = error.lines().next().unwrap_or(error);
    Some(Notification {
        id: notification_id(package),
        title: format!("{} {} not updated", p.label, p.version),
        text: format!("Patching failed: {first}. It's tried again when new patches come out."),
    })
}

/// Android finished installing `package` (any install, also from the UI;
/// only background jobs left a pending record). Returns the notification.
pub fn installed(files_dir: &str, package: &str, ok: bool, version_name: &str, version_code: u64) -> Option<Notification> {
    let mut engine = open(files_dir);
    let path = pending_path(&engine, package);
    let p: Pending = serde_json::from_slice(&std::fs::read(&path).ok()?).ok()?;
    let _ = std::fs::remove_file(&path);
    log::info!("background install of {package}: ok={ok} version={version_name} ({version_code})");
    let id = notification_id(package);
    if !ok {
        return Some(Notification {
            id,
            title: format!("{} {} not updated", p.label, p.version),
            text: "Installing failed. Open Yamako to try again.".into(),
        });
    }
    let mut used = p.selection;
    for (_, names) in &mut used {
        names.retain(|n| !p.skipped.contains(n));
    }
    let version = if version_name.is_empty() { p.version.clone() } else { version_name.to_string() };
    if let Err(e) = engine.record_patched(package, &version, Some(version_code).filter(|c| *c > 0), used) {
        log::warn!("record {package}: {e:#}");
    } else {
        log::info!("recorded {package} {version}");
    }
    let skipped = match p.skipped.len() {
        0 => String::new(),
        1 => format!(" 1 patch didn't work on this version: {}.", p.skipped[0]),
        n => format!(" {n} patches didn't work on this version: {}.", p.skipped.join(", ")),
    };
    Some(Notification { id, title: format!("{} updated", p.label), text: format!("Patched and installed {version}.{skipped}") })
}
