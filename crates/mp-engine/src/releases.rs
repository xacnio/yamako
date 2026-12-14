//! APKs distributed directly through GitHub Releases.

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{bail, ensure, Context, Result};
use mp_core::library::{Library, MobileUsage};
use mp_core::settings::{InstallMethod, Settings};
use mp_core::store::{self, Paths};
use mp_github::{Asset, GitHub};
use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize)]
pub struct Request {
    repo: String,
    #[serde(default)]
    filter: String,
    abis: Vec<String>,
    #[serde(default)]
    tracked_repos: Vec<String>,
    known_asset: Option<String>,
    /// The APK installed last in automatic mode: later releases look for one
    /// named like it first, so automatic mode doesn't drift to another build.
    #[serde(default)]
    locked_asset: Option<String>,
    download: bool,
    metered: bool,
    automatic: bool,
}

#[derive(Debug, Serialize)]
pub struct Candidate {
    repo: String,
    tag: String,
    asset: String,
    key: String,
    current: bool,
    path: Option<std::path::PathBuf>,
    method: InstallMethod,
    /// Every APK of the release, so the user can see and change the pick.
    choices: Vec<Choice>,
    /// Whether the pick came from the user's choice rather than automatically.
    chosen: bool,
    /// The filter automatic mode is locked to (from the installed APK's
    /// name), when this release has an APK that fits it.
    locked: Option<String>,
    /// Something the user should check: the pick was a close call, or the
    /// locked build is missing from this release.
    warning: Option<String>,
}

/// An automatic or filtered pick, and what's worth telling the user about it.
#[derive(Debug)]
struct Pick {
    asset: Asset,
    locked: Option<String>,
    warning: Option<String>,
}

fn repo_name(input: &str) -> Result<String> {
    let input = input.trim().split(['?', '#']).next().unwrap_or_default();
    let lower = input.to_ascii_lowercase();
    let cut = ["https://www.github.com/", "http://www.github.com/", "https://github.com/", "http://github.com/", "www.github.com/", "github.com/"]
        .iter()
        .find(|p| lower.starts_with(*p))
        .map_or(0, |p| p.len());
    ensure!(
        cut > 0 || !lower.contains("://"),
        "Only GitHub repositories are supported."
    );
    let path = input[cut..].trim_end_matches('/');
    let mut parts = path.split('/');
    let owner = parts.next().unwrap_or_default();
    let repo = parts.next().unwrap_or_default().trim_end_matches(".git");
    let valid = |part: &str| {
        !part.is_empty()
            && part != "."
            && part != ".."
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    };
    // Anything under the repository (releases, a tag, the code tree) is fine.
    ensure!(
        valid(owner) && valid(repo),
        "Enter a GitHub repository link (github.com/owner/repo)."
    );
    Ok(format!("{owner}/{repo}").to_ascii_lowercase())
}

/// How an APK of a release looks to this phone: its rank (lower is better),
/// or why it can't be used here.
fn rank(asset: &Asset, abis: &[String], repo: &str) -> std::result::Result<(i32, usize, bool, usize), String> {
    const ARCHITECTURES: &[(&str, &[&str])] = &[
        ("arm64-v8a", &["arm64-v8a", "arm64", "aarch64", "v8a"]),
        ("armeabi-v7a", &["armeabi-v7a", "armv7a", "armv7", "arm32", "v7a"]),
        ("x86_64", &["x86-64", "x64", "amd64"]),
        ("armeabi", &["armeabi"]),
        ("x86", &["x86", "i686", "i386"]),
        ("riscv64", &["riscv64"]),
    ];
    // Variant words and how much they count against a build.
    const PENALTIES: &[(&[&str], i32)] = &[
        (&["debug", "dbg"], 20),
        (&["unsigned", "unaligned"], 30),
        (&["tv", "androidtv", "leanback"], 15),
        (&["wear", "wearos", "watch"], 15),
        (&["test", "tests", "sample", "demo", "benchmark"], 12),
        (&["nightly", "canary", "snapshot", "alpha", "beta", "preview", "dev", "rc"], 4),
        (&["release", "phone", "mobile"], -1),
    ];
    let filename = asset.name.to_ascii_lowercase();
    let Some(stem) = filename.strip_suffix(".apk") else {
        return Err("Not an APK".into());
    };
    let words: Vec<&str> = stem
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let parts = format!("-{}-", stem.replace(['.', '_', ' '], "-"));
    let contains = |part: &str| parts.contains(&format!("-{part}-"));
    let abi = ARCHITECTURES
        .iter()
        .find(|(_, labels)| labels.iter().any(|label| contains(label)));
    let abi_rank = match abi {
        Some((abi, _)) => match abis.iter().position(|a| a == abi) {
            Some(index) => index * 2,
            None if abis.is_empty() => 1,
            None => return Err(format!("For {abi} phones")),
        },
        None => 1, // universal; a native build for the primary ABI is a bit smaller
    };
    let penalty: i32 = PENALTIES
        .iter()
        .filter(|(labels, _)| labels.iter().any(|l| words.contains(l)))
        .map(|(_, p)| *p)
        .sum();
    let repo = repo.rsplit('/').next().unwrap_or_default().to_ascii_lowercase();
    let name_match = !repo
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| w.len() > 2)
        .any(|w| stem.contains(w));
    Ok((penalty, abi_rank, name_match, asset.name.len()))
}

/// A file name with its version numbers blurred, so a choice made on
/// `app-v1.2-arm64.apk` still finds `app-v1.3-arm64.apk` next time.
fn shape(name: &str) -> String {
    let name = name.to_ascii_lowercase();
    let (stem, apk) = match name.strip_suffix(".apk") {
        Some(stem) => (stem, ".apk"),
        None => (name.as_str(), ""),
    };
    let mut out = String::new();
    let mut number = false;
    for c in stem.chars() {
        if c.is_ascii_digit() || (number && c == '.') {
            if !number {
                out.push('#');
            }
            number = true;
        } else {
            number = false;
            out.push(c);
        }
    }
    out + apk
}

/// Whether `pattern` uses the filter syntax: `*` any text, `#` a version
/// number (digits and dots), `?` one character. Without these a filter is an
/// older one: a file name or a part of one.
pub fn is_pattern(pattern: &str) -> bool {
    pattern.contains(['*', '#', '?'])
}

/// Matches a whole file name against a filter pattern, ignoring case.
pub fn matches(pattern: &str, name: &str) -> bool {
    fn go(p: &[char], n: &[char]) -> bool {
        match p.first() {
            None => n.is_empty(),
            Some('*') => (0..=n.len()).any(|i| go(&p[1..], &n[i..])),
            Some('#') => {
                // A version starts with a digit and runs on in digits and dots.
                if !n.first().is_some_and(char::is_ascii_digit) {
                    return false;
                }
                let run = n.iter().take_while(|c| c.is_ascii_digit() || **c == '.').count();
                (1..=run).rev().any(|i| go(&p[1..], &n[i..]))
            }
            Some('?') => !n.is_empty() && go(&p[1..], &n[1..]),
            Some(c) => n.first() == Some(c) && go(&p[1..], &n[1..]),
        }
    }
    let p: Vec<char> = pattern.trim().to_lowercase().chars().collect();
    let n: Vec<char> = name.to_lowercase().chars().collect();
    go(&p, &n)
}

/// The filter that finds `name` again in later releases: each version number
/// in it (a run of digits and dots standing on its own, as in `-1.2.3-` or
/// `_v12.apk`) becomes `#`; digits inside a word such as `arm64` stay.
pub fn rule_for(name: &str) -> String {
    let chars: Vec<char> = name.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    // CPU names carry digits of their own ("x86_64" is no version 64).
    const ABIS: &[&str] = &["x86_64", "x86-64", "arm64-v8a", "armeabi-v7a"];
    while i < chars.len() {
        let rest: String = chars[i..].iter().collect::<String>().to_ascii_lowercase();
        if let Some(abi) = ABIS.iter().find(|abi| rest.starts_with(**abi)) {
            out.extend(&chars[i..i + abi.len()]);
            i += abi.len();
            continue;
        }
        let c = chars[i];
        let before = if i == 0 { None } else { Some(chars[i - 1]) };
        // "v1.2" counts as standing alone when the v starts the word.
        let after_v = matches!(before, Some('v' | 'V')) && (i < 2 || !chars[i - 2].is_ascii_alphanumeric());
        let starts = c.is_ascii_digit() && (before.is_none_or(|b| !b.is_ascii_alphanumeric()) || after_v);
        if starts {
            let mut end = i;
            while end < chars.len() && (chars[end].is_ascii_digit() || chars[end] == '.') {
                end += 1;
            }
            // A trailing dot belongs to the extension.
            while end > i + 1 && chars[end - 1] == '.' {
                end -= 1;
            }
            let ends = end >= chars.len() || !chars[end].is_ascii_alphanumeric();
            if ends {
                out.push('#');
                i = end;
                continue;
            }
        }
        out.push(c);
        i += 1;
    }
    out
}

/// What a filter does to a release's APKs: which file names it matches, and
/// which one would be installed. `usable` says which run on this phone.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Preview {
    pub matched: Vec<bool>,
    pub pick: Option<usize>,
}

pub fn preview(names: &[(&str, bool)], filter: &str, repo: &str) -> Preview {
    let assets: Vec<Asset> = names
        .iter()
        .map(|(name, _)| Asset { name: (*name).into(), size: 0, browser_download_url: String::new(), digest: None, content_type: None, url: None })
        .collect();
    let filter = filter.trim();
    let matched: Vec<bool> = names
        .iter()
        .map(|(name, _)| {
            if filter.is_empty() {
                true
            } else if is_pattern(filter) {
                matches(filter, name)
            } else {
                shape(name) == shape(filter) || name.to_ascii_lowercase().contains(&filter.to_ascii_lowercase())
            }
        })
        .collect();
    // Only APKs that run here count; the phone's ABIs are already in `usable`.
    let usable: Vec<Asset> = assets
        .iter()
        .zip(names)
        .filter(|(_, (_, usable))| *usable)
        .map(|(a, _)| a.clone())
        .collect();
    let pick = apk(&usable, filter, &[], repo)
        .ok()
        .and_then(|a| names.iter().position(|(name, _)| *name == a.name));
    Preview { matched, pick }
}

/// Picks the APK for this phone from a release's assets: an APK for the
/// phone's ABI (or a universal one), never another ABI, and the "normal"
/// build over debug / TV / Wear / test / beta variants. `choice` is the APK
/// the user picked before (or an older filename filter) and wins when the
/// release still has it.
fn apk(assets: &[Asset], choice: &str, abis: &[String], repo: &str) -> Result<Asset> {
    select(assets, choice, None, abis, repo).map(|pick| pick.asset)
}

/// Yamako's own update: the APK for the ABI this build runs on.
pub(crate) fn self_update_apk(assets: &[Asset], repo: &str) -> Option<Asset> {
    let abi = match std::env::consts::ARCH {
        "aarch64" => "arm64-v8a",
        "arm" => "armeabi-v7a",
        "x86" => "x86",
        _ => "x86_64",
    };
    apk(assets, "", &[abi.to_string()], repo).ok()
}

/// Build flavors the ranking can't tell apart by itself: different builds of
/// one app, where only the user knows which one they want.
const FLAVORS: &[&str] = &[
    "foss", "fdroid", "libre", "gplay", "play", "playstore", "google", "gms", "nogms", "hms", "huawei",
    "amazon", "full", "lite", "mini", "minimal", "standard", "pro", "free", "online", "offline",
];

fn select(assets: &[Asset], choice: &str, locked: Option<&str>, abis: &[String], repo: &str) -> Result<Pick> {
    let choice = choice.trim();
    let plain = |asset: Asset| Pick { asset, locked: None, warning: None };
    if !choice.is_empty() {
        return pick_filtered(assets, choice, abis, repo).map(plain);
    }
    let mut ranked: Vec<_> = assets
        .iter()
        .filter_map(|a| rank(a, abis, repo).ok().map(|r| (r, a)))
        .collect();
    ranked.sort_by_key(|(r, _)| *r);
    let Some(&(best, top)) = ranked.first() else {
        bail!("No APK in this release runs on this phone.");
    };
    if let Some(name) = locked.filter(|name| !name.trim().is_empty()) {
        let rule = rule_for(name.trim());
        if let Some((_, asset)) = ranked.iter().find(|(_, a)| matches(&rule, &a.name) || a.name.eq_ignore_ascii_case(name.trim())) {
            return Ok(Pick { asset: (*asset).clone(), locked: Some(rule), warning: None });
        }
        return Ok(Pick {
            asset: top.clone(),
            locked: None,
            warning: Some(format!(
                "This release has no APK named like the one installed ({rule}). Picked {} automatically: check it, or change the APK.",
                top.name
            )),
        });
    }
    // A tie on everything that matters (variant words, CPU) is a guess.
    let close: Vec<&str> = ranked
        .iter()
        .filter(|(r, _)| (r.0, r.1) == (best.0, best.1))
        .map(|(_, a)| a.name.as_str())
        .collect();
    let warning = (close.len() > 1).then(|| {
        let flavors: Vec<&str> = close
            .iter()
            .flat_map(|name| words(name))
            .filter(|w| FLAVORS.contains(&w.as_str()))
            .map(|w| FLAVORS.iter().find(|f| **f == w).copied().unwrap_or_default())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        let kinds = if flavors.is_empty() { String::new() } else { format!(" ({})", flavors.join(", ")) };
        format!(
            "Several APKs fit this phone equally{kinds}: {}. Picked {}: if it's the wrong one, change the APK.",
            close.join(", "),
            top.name
        )
    });
    Ok(Pick { asset: top.clone(), locked: None, warning })
}

fn words(name: &str) -> Vec<String> {
    name.to_ascii_lowercase()
        .trim_end_matches(".apk")
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect()
}

fn pick_filtered(assets: &[Asset], choice: &str, abis: &[String], repo: &str) -> Result<Asset> {
    let best = |wanted: &dyn Fn(&Asset) -> bool| {
        assets
            .iter()
            .filter(|a| wanted(a))
            .filter_map(|a| rank(a, abis, repo).ok().map(|r| (r, a)))
            .min_by_key(|(r, _)| *r)
            .map(|(_, a)| a.clone())
    };
    if is_pattern(choice) {
        return best(&|a| matches(choice, &a.name))
            .with_context(|| format!("No APK in this release matches your filter \"{choice}\"."));
    }
    let wanted = shape(choice);
    let lower = choice.to_ascii_lowercase();
    best(&|a| shape(&a.name) == wanted)
        .or_else(|| best(&|a| a.name.to_ascii_lowercase().contains(&lower)))
        .with_context(|| format!("This release has no APK like your choice \"{choice}\"."))
}

#[derive(Debug, Serialize)]
pub struct Choice {
    name: String,
    size: u64,
    /// Why it won't run on this phone, if it won't.
    problem: Option<String>,
}

fn choices(assets: &[Asset], abis: &[String], repo: &str) -> Vec<Choice> {
    assets
        .iter()
        .filter(|a| a.name.to_ascii_lowercase().ends_with(".apk"))
        .map(|a| Choice {
            name: a.name.clone(),
            size: a.size,
            problem: rank(a, abis, repo).err(),
        })
        .collect()
}

fn usage_path(paths: &Paths) -> std::path::PathBuf {
    paths.root.join("release-mobile-usage.json")
}

pub(crate) fn mobile_bytes(paths: &Paths, month: &str) -> u64 {
    store::load_or_default::<MobileUsage>(&usage_path(paths)).used(month)
}

pub fn prepare(root: &Path, request: Request) -> Result<Candidate> {
    let repo = repo_name(&request.repo)?;
    ensure!(
        !request.tracked_repos.contains(&repo),
        "This repository is already tracked"
    );
    let (owner, name) = repo.split_once('/').context("Missing repository")?;
    let paths = Paths::new(root.to_path_buf());
    mp_github::set_cache_dir(paths.root.join("cache").join("github"));
    let settings: Settings = store::load_or_default(&paths.settings());
    let github = GitHub::new(settings.github_token);
    // The newest stable release with an APK for this phone (some releases
    // only carry source code); a pre-release only when there is no stable one.
    let releases = github.releases(owner, name, 20).context("Read the GitHub releases")?;
    ensure!(!releases.is_empty(), "This repository has no releases.");
    let pick = |pre: bool| {
        releases
            .iter()
            .filter(|r| !r.draft && r.prerelease == pre)
            .find_map(|r| {
                select(&r.assets, &request.filter, request.locked_asset.as_deref(), &request.abis, &repo)
                    .ok()
                    .map(|p| (r.clone(), p))
            })
    };
    let (release, picked) = pick(false).or_else(|| pick(true)).context(
        "None of the recent releases has an APK that runs on this phone.",
    )?;
    let Pick { asset, locked, warning } = picked;
    let key = format!(
        "{}\n{}\n{}\n{}\n{}",
        release.tag_name,
        asset.name,
        asset.size,
        asset.browser_download_url,
        asset.digest.as_deref().unwrap_or_default()
    );
    let current = request.known_asset.as_ref() == Some(&key);
    let repo_for_choices = repo.clone();
    let mut candidate = Candidate {
        repo,
        tag: release.tag_name,
        asset: asset.name.clone(),
        key,
        current,
        path: None,
        method: settings.install_method,
        choices: choices(&release.assets, &request.abis, &repo_for_choices),
        chosen: !request.filter.trim().is_empty(),
        locked,
        warning,
    };
    if current || !request.download || (request.automatic && request.metered && settings.wifi_only)
    {
        return Ok(candidate);
    }

    let month = crate::month_of(crate::now());
    let mut usage: MobileUsage = store::load_or_default(&usage_path(&paths));
    if request.automatic && request.metered && settings.mobile_data_limit_mb > 0 {
        let library: Library = store::load_or_default(&paths.library());
        let used = library
            .mobile_usage
            .used(&month)
            .saturating_add(usage.used(&month));
        let available = (u64::from(settings.mobile_data_limit_mb) << 20).saturating_sub(used);
        ensure!(
            asset.size <= available,
            "Waiting for Wi-Fi (mobile data limit)."
        );
    }

    static DOWNLOAD_ID: AtomicU64 = AtomicU64::new(0);
    let dir = paths.root.join("release-downloads");
    std::fs::create_dir_all(&dir)?;
    let id = DOWNLOAD_ID.fetch_add(1, Ordering::Relaxed);
    let path = dir.join(format!("{}-{}-{id}.apk", crate::now(), std::process::id()));
    if let Err(error) = github.download(&asset, &path, |_, _| {}) {
        let _ = std::fs::remove_file(path.with_extension("part"));
        return Err(error);
    }
    let received = std::fs::metadata(&path)?.len();
    if request.metered {
        usage.add(&month, received);
        if let Err(error) = store::save(&usage_path(&paths), &usage) {
            log::warn!("Release mobile usage: {error:#}");
        }
    }
    if received != asset.size {
        let _ = std::fs::remove_file(&path);
        bail!("APK download size did not match the release asset");
    }
    candidate.path = Some(path);
    Ok(candidate)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asset(name: &str) -> Asset {
        Asset {
            name: name.into(),
            size: 10,
            browser_download_url: String::new(),
            digest: None,
            content_type: None,
            url: None,
        }
    }

    #[test]
    fn validates_github_sources() {
        assert_eq!(repo_name("https://github.com/Example/Project/releases/").unwrap(), "example/project");
        assert_eq!(repo_name("https://github.com/Example/Project/releases/latest?foo=bar").unwrap(), "example/project");
        assert_eq!(repo_name("github.com/Example/Project/releases/tag/v1").unwrap(), "example/project");
        assert_eq!(repo_name("https://www.github.com/Example/Project.git").unwrap(), "example/project");
        assert_eq!(repo_name("Example/Project").unwrap(), "example/project");
        assert!(repo_name("https://gitlab.com/Example/Project").is_err());
        assert!(repo_name("owner/..").is_err());
    }

    #[test]
    fn self_update_takes_this_abi() {
        let names = ["yamako-0.2.0-universal.apk", "yamako-0.2.0-arm64-v8a.apk", "yamako-0.2.0-armeabi-v7a.apk", "yamako-0.2.0-x86_64.apk"];
        let assets: Vec<Asset> = names.iter().map(|n| asset(n)).collect();
        let want = if cfg!(target_arch = "aarch64") { "yamako-0.2.0-arm64-v8a.apk" } else { "yamako-0.2.0-x86_64.apk" };
        assert_eq!(self_update_apk(&assets, "xacnio/yamako").unwrap().name, want);
        assert_eq!(self_update_apk(&[asset("yamako-0.1.0.apk")], "xacnio/yamako").unwrap().name, "yamako-0.1.0.apk");
    }

    #[test]
    fn chooses_native_or_universal_and_never_a_different_abi() {
        let arm = vec!["arm64-v8a".into(), "armeabi-v7a".into()];
        let native = asset("app_arm64-v8a.apk");
        let universal = asset("app-universal.apk");
        let incompatible = asset("app_x86_64.apk");
        assert_eq!(apk(&[universal.clone(), native.clone(), incompatible.clone()], "", &arm, "o/app").unwrap(), native);
        assert_eq!(apk(&[universal.clone(), incompatible.clone()], "", &arm, "o/app").unwrap(), universal);
        assert!(apk(&[incompatible], "", &arm, "o/app").is_err());
    }

    #[test]
    fn picks_the_normal_build_without_asking() {
        let arm = vec!["arm64-v8a".into()];
        let pick = |names: &[&str]| apk(&names.iter().map(|n| asset(n)).collect::<Vec<_>>(), "", &arm, "owner/Cool-App").unwrap().name;
        assert_eq!(pick(&["cool-app-tv.apk", "cool-app.apk", "cool-app-debug.apk"]), "cool-app.apk");
        assert_eq!(pick(&["wear.apk", "CoolApp-v1.2-arm64-v8a-release.apk", "CoolApp-v1.2-armeabi-v7a-release.apk"]), "CoolApp-v1.2-arm64-v8a-release.apk");
        assert_eq!(pick(&["other.apk", "cool-app-1.0.apk"]), "cool-app-1.0.apk");
        assert_eq!(pick(&["app-beta.apk", "app.apk"]), "app.apk");
    }

    #[test]
    fn remembers_the_users_choice_across_versions() {
        let arm = vec!["arm64-v8a".into()];
        let next = [asset("app-v1.3.0.apk"), asset("app-tv-v1.3.0.apk"), asset("app-x86-v1.3.0.apk")];
        assert_eq!(apk(&next, "app-tv-v1.2.apk", &arm, "o/app").unwrap().name, "app-tv-v1.3.0.apk");
        assert_eq!(apk(&next, "tv", &arm, "o/app").unwrap().name, "app-tv-v1.3.0.apk");
        assert!(apk(&next, "wear-v1.2.apk", &arm, "o/app").is_err());
        assert_eq!(shape("App-v1.2.3-arm64-v8a.apk"), "app-v#-arm#-v#a.apk");
        // A filter pattern from the pick finds the same build in the next release.
        assert_eq!(rule_for("App-v1.2.3-arm64-v8a.apk"), "App-v#-arm64-v8a.apk");
        assert_eq!(rule_for("app_12.apk"), "app_#.apk");
        assert_eq!(rule_for("cool-app-tv-2024.05.1.apk"), "cool-app-tv-#.apk");
        assert_eq!(rule_for("beta1-app.apk"), "beta1-app.apk");
        assert_eq!(apk(&next, "app-tv-v#.apk", &arm, "o/app").unwrap().name, "app-tv-v1.3.0.apk");
        assert_eq!(apk(&next, "app-v#.apk", &arm, "o/app").unwrap().name, "app-v1.3.0.apk");
        assert!(apk(&next, "app-x86-v#.apk", &arm, "o/app").is_err());
        assert!(matches("*-tv-*", "App-TV-v1.apk"));
        assert!(!matches("app-#.apk", "app-tv.apk"));
        let shown = preview(&[("app-v1.3.0.apk", true), ("app-tv-v1.3.0.apk", true), ("app-x86-v1.3.0.apk", false)], "app-*", "o/app");
        assert_eq!(shown.matched, vec![true, true, true]);
        assert_eq!(shown.pick, Some(0));
        let listed = choices(&next, &arm, "o/app");
        assert_eq!(listed.len(), 3);
        assert!(listed[2].problem.is_some() && listed[0].problem.is_none());
    }

    #[test]
    fn filters_follow_version_numbers_in_names() {
        // Version numbers become #, digits inside words stay.
        assert_eq!(rule_for("app-v1.2.3-arm64-v8a.apk"), "app-v#-arm64-v8a.apk");
        assert_eq!(rule_for("Cool_App_12.apk"), "Cool_App_#.apk");
        assert_eq!(rule_for("x86_64-release.apk"), "x86_64-release.apk");
        // The rule from this release finds the same build in the next one.
        let rule = rule_for("app-v1.2.3-arm64-v8a.apk");
        assert!(matches(&rule, "app-v1.10.0-arm64-v8a.apk"));
        assert!(!matches(&rule, "app-v1.10.0-armeabi-v7a.apk"));
        assert!(!matches(&rule, "app-tv-v1.10.0-arm64-v8a.apk"));
        // Hand-written filters.
        assert!(matches("*-tv-*.apk", "app-tv-v2.0.apk"));
        assert!(matches("APP-#.apk", "app-2.0.1.apk"));
        assert!(!matches("app-#.apk", "app-beta.apk"));

        let arm = vec!["arm64-v8a".into()];
        let next = [
            asset("app-v1.10.0-arm64-v8a.apk"),
            asset("app-v1.10.0-armeabi-v7a.apk"),
            asset("app-tv-v1.10.0-arm64-v8a.apk"),
        ];
        assert_eq!(apk(&next, &rule, &arm, "o/app").unwrap().name, "app-v1.10.0-arm64-v8a.apk");
        assert_eq!(apk(&next, "*-tv-*", &arm, "o/app").unwrap().name, "app-tv-v1.10.0-arm64-v8a.apk");
        assert!(apk(&next, "*-wear-*", &arm, "o/app").is_err());
    }

    #[test]
    fn automatic_mode_stays_on_the_installed_build_and_flags_guesses() {
        let arm = vec!["arm64-v8a".into()];
        let release = [asset("app-foss-v2.0.apk"), asset("app-gplay-v2.0.apk")];
        // Without a lock this is a guess, and says so.
        let guess = select(&release, "", None, &arm, "o/app").unwrap();
        assert!(guess.warning.as_deref().unwrap().contains("foss, gplay"));
        // Locked to the installed build, it finds the same flavor next time.
        let next = [asset("app-gplay-v2.1.apk"), asset("app-foss-v2.1.apk")];
        let locked = select(&next, "", Some("app-gplay-v2.0.apk"), &arm, "o/app").unwrap();
        assert_eq!(locked.asset.name, "app-gplay-v2.1.apk");
        assert_eq!(locked.locked.as_deref(), Some("app-gplay-v#.apk"));
        assert!(locked.warning.is_none());
        // When the installed build disappears, it falls back and warns.
        let renamed = [asset("app-v3.0.apk")];
        let fallback = select(&renamed, "", Some("app-gplay-v2.0.apk"), &arm, "o/app").unwrap();
        assert_eq!(fallback.asset.name, "app-v3.0.apk");
        assert!(fallback.locked.is_none() && fallback.warning.is_some());
        // A clear winner needs no warning.
        let clear = [asset("app-v1.apk"), asset("app-v1-debug.apk")];
        assert!(select(&clear, "", None, &arm, "o/app").unwrap().warning.is_none());
    }
}
