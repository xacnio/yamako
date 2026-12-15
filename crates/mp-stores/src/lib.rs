//! Original APKs from sources other than Google Play: developers' own
//! links, APKMirror, APKPure, Uptodown, F-Droid, GitHub releases, Appteka,
//! Aptoide and APKCube. Each lists the versions it has for a package
//! ([`offers`]) and [`download`] fetches one of them. APKMirror and APKCube
//! need a browser page (Cloudflare / a button), so their offers only carry
//! the page to open (`page`) and the app downloads them in a WebView.
//!
//! The store APIs follow GeneralZyonix/morphe-download-helper (MIT), which
//! reads the same endpoints the stores' own Android apps use.
//!
//! These files come from mirrors, not from the app's developer: callers must
//! check the signing certificate before patching (see the engine).

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

pub use mp_core::settings::Store;

/// One downloadable build of an app in a store.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Offer {
    pub store: Store,
    pub package: String,
    pub version_name: String,
    #[serde(default)]
    pub version_code: Option<u64>,
    /// An XAPK/APKS bundle of split APKs rather than one APK.
    #[serde(default)]
    pub split: bool,
    #[serde(default)]
    pub size: Option<u64>,
    /// Direct file URL; Uptodown's is signed and short-lived, so it is
    /// fetched at download time from `app_id` + `file_id` instead.
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub sha256: Option<String>,
    #[serde(default)]
    pub app_id: Option<String>,
    #[serde(default)]
    pub file_id: Option<u64>,
    /// Other files of the same version (Uptodown lists one per CPU
    /// variant); tried in turn when a file doesn't fit this phone.
    #[serde(default)]
    pub alternates: Vec<u64>,
    /// Who uploaded it (an Aptoide store, a GitHub repository).
    #[serde(default)]
    pub publisher: Option<String>,
    /// Browser page to start from, for stores that need one.
    #[serde(default)]
    pub page: Option<String>,
}

/// A version the caller is after (tested by the patches, or Play's newest),
/// with its version code when known.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Wanted {
    pub version: String,
    pub code: Option<u64>,
}

fn offer(store: Store, package: &str, version: impl Into<String>) -> Offer {
    Offer {
        store,
        package: package.into(),
        version_name: version.into(),
        version_code: None,
        split: false,
        size: None,
        url: None,
        sha256: None,
        app_id: None,
        file_id: None,
        alternates: vec![],
        publisher: None,
        page: None,
    }
}

impl Offer {
    pub fn file_name(&self) -> String {
        let v: String = self
            .version_name
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' { c } else { '_' })
            .collect();
        format!("{}-{}-{v}.{}", self.package, store_id(self.store), if self.split { "xapk" } else { "apk" })
    }
}

pub fn store_id(store: Store) -> &'static str {
    match store {
        Store::GooglePlay => "play",
        Store::Official => "official",
        Store::ApkMirror => "apkmirror",
        Store::ApkPure => "apkpure",
        Store::Uptodown => "uptodown",
        Store::FDroid => "fdroid",
        Store::GitHub => "github",
        Store::Appteka => "appteka",
        Store::Aptoide => "aptoide",
        Store::ApkCube => "apkcube",
    }
}

/// Builds `store` has for `package`, newest first. A store that doesn't
/// carry the app returns an empty list, not an error. `wanted` are the
/// versions to look for where a store can't list its versions.
pub fn offers(store: Store, package: &str, wanted: &[Wanted]) -> Result<Vec<Offer>> {
    let out = match store {
        // Play is asked by the engine with the user's session.
        Store::GooglePlay => Ok(vec![]),
        Store::Official => official::offers(package),
        Store::ApkMirror => apkmirror::offers(package, wanted),
        Store::ApkPure => apkpure::offers(package),
        Store::Uptodown => uptodown::offers(package),
        Store::FDroid => fdroid::offers(package),
        Store::GitHub => github::offers(package),
        Store::Appteka => appteka::offers(package),
        Store::Aptoide => aptoide::offers(package),
        Store::ApkCube => Ok(apkcube::offers(package, wanted)),
    }
    .with_context(|| format!("{} ({package})", store.name()))?;
    let mut merged: Vec<Offer> = Vec::new();
    for o in out.into_iter().filter(|o| !o.version_name.is_empty()) {
        match merged.iter_mut().find(|m| m.version_name == o.version_name && m.split == o.split && m.publisher == o.publisher) {
            Some(m) => m.alternates.extend(o.file_id),
            None => merged.push(o),
        }
    }
    Ok(merged)
}

/// Same version, ignoring a leading `v` and spaces.
pub fn same_version(a: &str, b: &str) -> bool {
    fn norm(s: &str) -> String {
        s.trim().trim_start_matches(['v', 'V']).replace(' ', "")
    }
    norm(a).eq_ignore_ascii_case(&norm(b))
}

/// Download `offer` into `dir`. `progress(done, total)` is called as bytes
/// arrive; setting `cancel` stops at the next chunk.
pub fn download(offer: &Offer, dir: &Path, mut progress: impl FnMut(u64, u64), cancel: &AtomicBool) -> Result<PathBuf> {
    let mut variants = vec![offer.clone()];
    variants.extend(offer.alternates.iter().map(|&id| Offer { file_id: Some(id), alternates: vec![], ..offer.clone() }));
    let mut last = None;
    for v in &variants {
        match download_one(v, dir, &mut progress, cancel) {
            Ok(path) => match abi_problem(&path) {
                None => return Ok(path),
                Some(why) => {
                    let _ = std::fs::remove_file(&path);
                    last = Some(anyhow::anyhow!("{} file {why}", offer.store.name()));
                }
            },
            Err(e) if cancel.load(Ordering::Relaxed) => return Err(e),
            Err(e) => last = Some(e),
        }
    }
    Err(last.unwrap_or_else(|| anyhow::anyhow!("nothing to download")))
}

/// CPU types this build of Yamako runs on, best first: the phone runs them too.
pub fn device_abis() -> &'static [&'static str] {
    // The phone's own list: newer ones run 64-bit code only.
    static ABIS: std::sync::OnceLock<&'static [&'static str]> = std::sync::OnceLock::new();
    ABIS.get_or_init(|| system_abis().unwrap_or_else(built_abis))
}

fn system_abis() -> Option<&'static [&'static str]> {
    if !cfg!(target_os = "android") {
        return None;
    }
    let out = std::process::Command::new("/system/bin/getprop").arg("ro.product.cpu.abilist").output().ok()?;
    let list: Vec<&'static str> = String::from_utf8_lossy(&out.stdout)
        .trim()
        .split(',')
        .map(str::trim)
        .filter(|a| !a.is_empty())
        .map(|a| &*Box::leak(a.to_string().into_boxed_str()))
        .collect();
    (!list.is_empty()).then(|| &*Box::leak(list.into_boxed_slice()))
}

fn built_abis() -> &'static [&'static str] {
    if cfg!(target_arch = "aarch64") {
        &["arm64-v8a", "armeabi-v7a", "armeabi"]
    } else if cfg!(target_arch = "arm") {
        &["armeabi-v7a", "armeabi"]
    } else if cfg!(target_arch = "x86_64") {
        &["x86_64", "x86", "arm64-v8a", "armeabi-v7a"]
    } else {
        &["x86", "armeabi-v7a"]
    }
}

/// Why a download can't run here: it has native code, none for this CPU.
fn abi_problem(path: &Path) -> Option<String> {
    let names = zip_names(path).ok()?;
    if path.extension().is_some_and(|e| e != "apk") {
        // A bundle: its per-CPU splits are named like config.arm64_v8a.apk.
        let abis: std::collections::BTreeSet<String> = names
            .iter()
            .filter_map(|n| {
                let a = n.rsplit('/').next()?.strip_suffix(".apk")?.rsplit("config.").next()?.replace('_', "-");
                ["arm64-v8a", "armeabi-v7a", "armeabi", "x86_64", "x86"].contains(&a.as_str()).then_some(a)
            })
            .collect();
        if abis.is_empty() || device_abis().iter().any(|a| abis.contains(*a)) {
            return None;
        }
        return Some(format!("is built for {} only", abis.into_iter().collect::<Vec<_>>().join(", ")));
    }
    let abis: std::collections::BTreeSet<&str> =
        names.iter().filter_map(|n| n.strip_prefix("lib/")?.split('/').next()).filter(|a| !a.is_empty()).collect();
    if abis.is_empty() || device_abis().iter().any(|a| abis.contains(a)) {
        return None;
    }
    Some(format!("is built for {} only", abis.into_iter().collect::<Vec<_>>().join(", ")))
}

/// Entry names from a zip's central directory.
fn zip_names(path: &Path) -> Result<Vec<String>> {
    use std::io::{Seek, SeekFrom};
    let mut f = std::fs::File::open(path)?;
    let len = f.metadata()?.len();
    let tail = len.min(66_000);
    f.seek(SeekFrom::Start(len - tail))?;
    let mut buf = vec![0u8; tail as usize];
    f.read_exact(&mut buf)?;
    let eocd = buf.windows(4).rposition(|w| w == [0x50, 0x4b, 0x05, 0x06]).context("not a zip")?;
    let le32 = |b: &[u8], i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]) as u64;
    let le16 = |b: &[u8], i: usize| u16::from_le_bytes([b[i], b[i + 1]]) as usize;
    let (size, offset) = (le32(&buf, eocd + 12), le32(&buf, eocd + 16));
    f.seek(SeekFrom::Start(offset))?;
    let mut cd = vec![0u8; size as usize];
    f.read_exact(&mut cd)?;
    let (mut i, mut out) = (0, Vec::new());
    while i + 46 <= cd.len() && cd[i..i + 4] == [0x50, 0x4b, 0x01, 0x02] {
        let (n, x, c) = (le16(&cd, i + 28), le16(&cd, i + 30), le16(&cd, i + 32));
        out.push(String::from_utf8_lossy(cd.get(i + 46..i + 46 + n).context("bad zip")?).into_owned());
        i += 46 + n + x + c;
    }
    Ok(out)
}

fn download_one(offer: &Offer, dir: &Path, progress: &mut impl FnMut(u64, u64), cancel: &AtomicBool) -> Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let dest = dir.join(offer.file_name());
    // Finished files are renamed from .part, so one that's there is whole.
    if let Ok(m) = std::fs::metadata(&dest) {
        if offer.size.is_none_or(|size| m.len() == size) {
            return Ok(dest);
        }
    }
    let (url, sha256) = match offer.store {
        Store::Uptodown => {
            let (url, sha) = uptodown::download_url(offer)?;
            (url, sha.or_else(|| offer.sha256.clone()))
        }
        Store::Aptoide => (aptoide::download_url(offer)?, None),
        Store::Appteka => (appteka::download_url(offer)?, None),
        s if s.is_web() => bail!("{} downloads in a browser page", s.name()),
        _ => (offer.url.clone().context("no download link")?, offer.sha256.clone()),
    };
    let tmp = dest.with_extension("part");
    let ua = match offer.store {
        Store::ApkPure => apkpure::UA,
        Store::GitHub => "Yamako",
        Store::Uptodown => uptodown::CLIENT_UA,
        _ => USER_AGENT,
    };
    let mut resp = agent(600).get(&url).header("User-Agent", ua).call().with_context(|| format!("download from {}", offer.store.name()))?;
    let total = resp
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse().ok())
        .or(offer.size)
        .unwrap_or(0);
    let mut reader = resp.body_mut().with_config().limit(u64::MAX).reader();
    let mut file = std::fs::File::create(&tmp)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut done = 0u64;
    loop {
        if cancel.load(Ordering::Relaxed) {
            drop(file);
            let _ = std::fs::remove_file(&tmp);
            bail!("cancelled");
        }
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n])?;
        hasher.update(&buf[..n]);
        done += n as u64;
        progress(done, total);
    }
    file.flush()?;
    drop(file);
    if done == 0 {
        let _ = std::fs::remove_file(&tmp);
        bail!("{} sent an empty file", offer.store.name());
    }
    if let Some(expected) = sha256.filter(|s| !s.is_empty()) {
        let actual = hex::encode(hasher.finalize());
        if !actual.eq_ignore_ascii_case(&expected) {
            let _ = std::fs::remove_file(&tmp);
            bail!("{} file is damaged (sha256 {actual}, expected {expected})", offer.store.name());
        }
    }
    let mut magic = [0u8; 2];
    std::fs::File::open(&tmp)?.read_exact(&mut magic)?;
    if &magic != b"PK" {
        let _ = std::fs::remove_file(&tmp);
        bail!("{} didn't send an APK (maybe a web page or a captcha)", offer.store.name());
    }
    std::fs::rename(&tmp, &dest)?;
    Ok(dest)
}

const USER_AGENT: &str = "Mozilla/5.0 (Linux; Android 14) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Mobile Safari/537.36";

fn agent(timeout_secs: u64) -> ureq::Agent {
    ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(timeout_secs))).build().into()
}

/// GET returning JSON; `None` on 404.
fn get_json(url: &str, headers: &[(&str, &str)]) -> Result<Option<Value>> {
    let mut req = agent(30).get(url).header("Accept", "application/json");
    if !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("user-agent")) {
        req = req.header("User-Agent", USER_AGENT);
    }
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    match req.call() {
        Ok(mut r) => Ok(Some(r.body_mut().read_json()?)),
        Err(ureq::Error::StatusCode(404)) => Ok(None),
        Err(e) => Err(e).with_context(|| format!("GET {url}")),
    }
}

fn num(v: &Value) -> Option<u64> {
    v.as_u64().or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
}

fn text(v: &Value) -> Option<String> {
    v.as_str().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

mod apkpure {
    use super::*;

    pub const UA: &str = "APKPure/3.20.0 (Android 14)";

    pub fn offers(package: &str) -> Result<Vec<Offer>> {
        let url = format!("https://tapi.pureapk.com/v3/get_app_his_version?package_name={package}&hl=en");
        // Only a one-item list picks the CPU; otherwise it serves 32-bit ARM.
        let device = format!(r#"{{"device_info":{{"abis":["{}"],"os_ver":"34"}}}}"#, device_abis()[0]);
        let Some(root) = get_json(
            &url,
            &[("User-Agent", UA), ("Ual-Access-Businessid", "projecta"), ("Ual-Access-ProjectA", &device)],
        )?
        else {
            return Ok(vec![]);
        };
        let list = root["version_list"].as_array().cloned().unwrap_or_default();
        Ok(list
            .iter()
            .filter(|v| v["package_name"].as_str().is_none_or(|p| p == package))
            .filter_map(|v| {
                let asset = &v["asset"];
                let url = text(&asset["url"])?;
                let kind = asset["type"].as_str().unwrap_or("APK");
                Some(Offer {
                    store: Store::ApkPure,
                    package: package.into(),
                    version_name: text(&v["version_name"])?,
                    version_code: num(&v["version_code"]),
                    split: kind.eq_ignore_ascii_case("xapk") || kind.eq_ignore_ascii_case("apks"),
                    size: num(&asset["size"]),
                    url: Some(url),
                    sha256: None,
                    app_id: None,
                    file_id: None,
                    alternates: vec![],
                    publisher: None,
                    page: None,
                })
            })
            .collect())
    }
}

mod fdroid {
    use super::*;

    pub fn offers(package: &str) -> Result<Vec<Offer>> {
        let Some(root) = get_json(&format!("https://f-droid.org/api/v1/packages/{package}"), &[])? else {
            return Ok(vec![]);
        };
        Ok(root["packages"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|p| {
                let code = num(&p["versionCode"])?;
                Some(Offer {
                    store: Store::FDroid,
                    package: package.into(),
                    version_name: text(&p["versionName"])?,
                    version_code: Some(code),
                    split: false,
                    size: None,
                    url: Some(format!("https://f-droid.org/repo/{package}_{code}.apk")),
                    sha256: None,
                    app_id: None,
                    file_id: None,
                    alternates: vec![],
                    publisher: None,
                    page: None,
                })
            })
            .collect())
    }
}

mod aptoide {
    use super::*;

    pub fn offers(package: &str) -> Result<Vec<Offer>> {
        let url = format!("https://ws75.aptoide.com/api/7/listAppVersions?package_name={package}&limit=50");
        let Some(root) = get_json(&url, &[])? else { return Ok(vec![]) };
        let mut out: Vec<Offer> = root["list"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|a| a["package"].as_str() == Some(package))
            // Aptoide stores are run by anyone: only take files its malware
            // check rates trusted.
            .filter(|a| a["file"]["malware"]["rank"].as_str() == Some("TRUSTED"))
            .filter(|a| {
                let cpus = a["file"]["hardware"]["cpus"].as_array().cloned().unwrap_or_default();
                cpus.is_empty() || cpus.iter().any(|c| c.as_str().is_some_and(|c| device_abis().contains(&c)))
            })
            .filter_map(|a| {
                let f = &a["file"];
                Some(Offer {
                    store: Store::Aptoide,
                    package: package.into(),
                    version_name: text(&f["vername"])?,
                    version_code: num(&f["vercode"]),
                    split: false,
                    size: num(&f["filesize"]),
                    url: None,
                    sha256: None,
                    app_id: Some(num(&a["id"])?.to_string()),
                    file_id: None,
                    alternates: vec![],
                    publisher: text(&a["store"]["name"]),
                    page: None,
                })
            })
            .collect();
        out.sort_by(|a, b| b.version_code.cmp(&a.version_code));
        Ok(out)
    }

    pub fn download_url(offer: &Offer) -> Result<String> {
        let id = offer.app_id.as_deref().context("no Aptoide app id")?;
        let v = get_json(&format!("https://ws75.aptoide.com/api/7/app/getMeta?app_id={id}"), &[])?.context("Aptoide file is gone")?;
        let f = &v["data"]["file"];
        if f["malware"]["rank"].as_str() != Some("TRUSTED") {
            bail!("Aptoide no longer rates this file trusted");
        }
        text(&f["path"]).or_else(|| text(&f["path_alt"])).context("Aptoide sent no download link")
    }
}

mod uptodown {
    use super::*;

    const API: &str = "https://www.uptodown.app/eapi";
    pub const CLIENT_UA: &str = "Dalvik/2.1.0 (Linux; U; Android 16; Pixel 8 Pro Build/BP4A.260205.001)";
    const CLIENT_VERSION: &str = "739";
    /// The Uptodown app's request-signing key.
    const HMAC_KEY: &[u8] = b"MDGMXUMdvHJBG/vjdFgmqX6LUdy7ecfwvYNd0gyfOCs=";
    /// Version pages (20 each) read when listing.
    const PAGES: u32 = 3;

    static TOKEN: Mutex<Option<(String, u64)>> = Mutex::new(None);

    fn now() -> u64 {
        SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
    }

    fn token(force: bool) -> Result<String> {
        let mut slot = TOKEN.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((t, exp)) = slot.as_ref() {
            if !force && now() + 60 < *exp {
                return Ok(t.clone());
            }
        }
        let ts = now().to_string();
        let seed = format!("{:?}{}", SystemTime::now(), std::process::id());
        let identifier = hex::encode(&Sha256::digest(seed.as_bytes())[..8]);
        let hmac = hex::encode(hmac_sha256(HMAC_KEY, ts.as_bytes()));
        let url = format!("{API}/auth/token?identifier={identifier}");
        let mut resp = agent(30)
            .post(&url)
            .header("User-Agent", CLIENT_UA)
            .header("Identificador", "Uptodown_Android")
            .header("Identificador-Version", CLIENT_VERSION)
            .send_form([("identifier", identifier.as_str()), ("id_plataforma", "13"), ("lang", "en"), ("unixtime", ts.as_str()), ("hmac", hmac.as_str())])
            .context("Uptodown sign-in")?;
        let v: Value = resp.body_mut().read_json()?;
        let t = text(&v["token"]).context("Uptodown sent no token")?;
        let exp = jwt_exp(&t).unwrap_or(now() + 30 * 60);
        *slot = Some((t.clone(), exp));
        Ok(t)
    }

    fn jwt_exp(jwt: &str) -> Option<u64> {
        let payload = jwt.split('.').nth(1)?;
        let bytes = base64url(payload)?;
        serde_json::from_slice::<Value>(&bytes).ok()?["exp"].as_u64()
    }

    fn base64url(s: &str) -> Option<Vec<u8>> {
        let mut out = Vec::new();
        let (mut acc, mut bits) = (0u32, 0u32);
        for c in s.bytes().filter(|&c| c != b'=') {
            let v = match c {
                b'A'..=b'Z' => c - b'A',
                b'a'..=b'z' => c - b'a' + 26,
                b'0'..=b'9' => c - b'0' + 52,
                b'-' | b'+' => 62,
                b'_' | b'/' => 63,
                _ => return None,
            } as u32;
            acc = (acc << 6) | v;
            bits += 6;
            if bits >= 8 {
                bits -= 8;
                out.push((acc >> bits) as u8);
            }
        }
        Some(out)
    }

    /// API call with a fresh token on 401. `None` on 404.
    fn api(path: &str) -> Result<Option<Value>> {
        for attempt in 0..2 {
            let auth = format!("Bearer {}", token(attempt > 0)?);
            let headers = [
                ("User-Agent", CLIENT_UA),
                ("Identificador", "Uptodown_Android"),
                ("Identificador-Version", CLIENT_VERSION),
                ("Authorization", auth.as_str()),
            ];
            match get_json(&format!("{API}{path}"), &headers) {
                Err(e) if attempt == 0 && matches!(e.downcast_ref::<ureq::Error>(), Some(ureq::Error::StatusCode(401))) => continue,
                r => return r,
            }
        }
        unreachable!()
    }

    pub fn offers(package: &str) -> Result<Vec<Offer>> {
        let Some(lookup) = api(&format!("/apps/byPackagename/{package}"))? else { return Ok(vec![]) };
        let Some(app_id) = lookup["data"]["appID"].as_u64().map(|i| i.to_string()).or_else(|| text(&lookup["data"]["appID"])) else {
            return Ok(vec![]);
        };
        let detail = api(&format!("/v3/apps/{app_id}/device/0?countryIsoCode=US"))?.context("Uptodown has no details")?;
        let found = text(&detail["data"]["packagename"]);
        if found.as_deref().is_some_and(|p| p != package) {
            return Ok(vec![]);
        }
        let share = text(&detail["data"]["urlShare"]).context("Uptodown has no app page")?;
        let base = share.trim_end_matches('/');
        let mut out = Vec::new();
        for page in 1..=PAGES {
            let Ok(Some(v)) = get_json(&format!("{base}/apps/{app_id}/versions/{page}"), &[]) else { break };
            let items = v["data"].as_array().cloned().unwrap_or_default();
            if items.is_empty() {
                break;
            }
            out.extend(items.iter().filter_map(|it| {
                let kind = it["kindFile"].as_str().unwrap_or("apk").to_ascii_lowercase();
                Some(Offer {
                    store: Store::Uptodown,
                    package: package.into(),
                    version_name: text(&it["version"])?,
                    version_code: None,
                    split: matches!(kind.as_str(), "xapk" | "apks" | "apkm"),
                    size: None,
                    url: None,
                    sha256: None,
                    app_id: Some(app_id.clone()),
                    file_id: Some(num(&it["fileID"]).filter(|&f| f > 0)?),
                    alternates: vec![],
                    publisher: None,
                    page: None,
                })
            }));
        }
        Ok(out)
    }

    pub fn download_url(offer: &Offer) -> Result<(String, Option<String>)> {
        let (app, file) = (offer.app_id.as_deref().context("no Uptodown app id")?, offer.file_id.context("no Uptodown file id")?);
        let v = api(&format!("/apps/{app}/file/{file}/downloadUrl?update=0"))?.context("Uptodown file is gone")?;
        let url = text(&v["data"]["downloadURL"]).context("Uptodown sent no download link")?;
        Ok((url, text(&v["data"]["sha256"])))
    }
}

/// An app a store's search found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Found {
    pub store: Store,
    pub package: String,
    pub title: String,
    #[serde(default)]
    pub developer: Option<String>,
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default)]
    pub version: Option<String>,
}

/// Stores whose search Yamako can use.
pub fn can_search(store: Store) -> bool {
    matches!(store, Store::ApkPure | Store::FDroid | Store::Aptoide)
}

/// Apps matching `query` in `store` (empty for stores without a search).
pub fn search(store: Store, query: &str) -> Result<Vec<Found>> {
    let q: String = query
        .trim()
        .bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-_.".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect();
    if q.is_empty() {
        return Ok(vec![]);
    }
    let found = |package: String, title: String| Found { store, package, title, developer: None, icon: None, version: None };
    let mut out: Vec<Found> = match store {
        Store::ApkPure => {
            let url = format!("https://tapi.pureapk.com/v3/search_query_new?hl=en&key={q}&page=1&search_type=active_search");
            let Some(v) = get_json(
                &url,
                &[("User-Agent", apkpure::UA), ("Ual-Access-Businessid", "projecta"), ("Ual-Access-ProjectA", r#"{"device_info":{"os_ver":"34"}}"#)],
            )?
            else {
                return Ok(vec![]);
            };
            let mut out = Vec::new();
            for block in v["data"]["data"].as_array().into_iter().flatten() {
                for item in block["data"].as_array().into_iter().flatten() {
                    let a = &item["app_info"];
                    let (Some(p), Some(t)) = (text(&a["package_name"]), text(&a["title"])) else { continue };
                    let mut f = found(p, t);
                    f.developer = text(&a["developer"]);
                    f.icon = text(&a["icon"]["thumbnail"]["url"]).or_else(|| text(&a["icon_url"]));
                    f.version = text(&a["version_name"]);
                    out.push(f);
                }
            }
            out
        }
        Store::FDroid => {
            let Some(v) = get_json(&format!("https://search.f-droid.org/api/search_apps?q={q}"), &[])? else { return Ok(vec![]) };
            v["apps"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|a| {
                    let url = text(&a["url"])?;
                    let pkg = url.trim_end_matches('/').rsplit('/').next()?.to_string();
                    let mut f = found(pkg, text(&a["name"])?);
                    f.developer = text(&a["summary"]);
                    f.icon = text(&a["icon"]);
                    Some(f)
                })
                .collect()
        }
        Store::Aptoide => {
            let Some(v) = get_json(&format!("https://ws75.aptoide.com/api/7/apps/search?query={q}&limit=15"), &[])? else {
                return Ok(vec![]);
            };
            v["datalist"]["list"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|a| a["file"]["malware"]["rank"].as_str() == Some("TRUSTED"))
                .filter_map(|a| {
                    let mut f = found(text(&a["package"])?, text(&a["name"])?);
                    f.developer = text(&a["developer"]["name"]).or_else(|| text(&a["store"]["name"]));
                    f.icon = text(&a["icon"]);
                    f.version = text(&a["file"]["vername"]);
                    Some(f)
                })
                .collect()
        }
        _ => vec![],
    };
    let mut seen = std::collections::HashSet::new();
    out.retain(|f| f.package.contains('.') && seen.insert(f.package.clone()));
    out.truncate(15);
    Ok(out)
}

/// Follow redirects by hand from `url` while they stay on `stay_on`, and
/// return where they lead (`None` when they end on `stay_on`).
fn follow(url: &str, ua: &str, stay_on: &str) -> Result<Option<String>> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(20)))
        .max_redirects(0)
        .http_status_as_error(false)
        .build()
        .into();
    let mut url = url.to_string();
    for _ in 0..6 {
        let resp = agent.head(&url).header("User-Agent", ua).call()?;
        let Some(loc) = resp.headers().get("location").and_then(|l| l.to_str().ok()) else {
            return Ok((host(&url) != stay_on).then_some(url));
        };
        url = if loc.starts_with("http") { loc.to_string() } else { format!("https://{stay_on}{loc}") };
        if host(&url) != stay_on {
            return Ok(Some(url));
        }
    }
    Ok(None)
}

fn host(url: &str) -> &str {
    url.split("://").nth(1).unwrap_or(url).split(['/', '?', '#']).next().unwrap_or("")
}

mod apkmirror {
    use super::*;

    /// Versions to ask Morphe's resolver for, besides "newest".
    const MAX_WANTED: usize = 3;

    /// Morphe's resolver (the one Morphe Manager's download dialog uses)
    /// turns `package~version~abi` into the exact APKMirror build page.
    fn resolve(package: &str, version: &str) -> Result<Option<String>> {
        let abi = device_abis()[0];
        let url = format!("https://api.morphe.software/v2/web-search/{package}~{version}~{abi}");
        let Some(found) = follow(&url, "Morphe-Manager/1.0", "api.morphe.software")? else { return Ok(None) };
        Ok((host(&found) == "www.apkmirror.com" && found.contains("/apk/")).then_some(found))
    }

    /// `…/instagram-457-0-0-55-73-release/…` → `457.0.0.55.73`.
    pub(super) fn version_from_url(url: &str) -> Option<String> {
        let seg = url.split('/').find(|s| s.ends_with("-release"))?;
        let parts: Vec<&str> = seg.trim_end_matches("-release").split('-').collect();
        let tail: Vec<&str> = parts.iter().rev().take_while(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit())).copied().collect();
        (tail.len() >= 2).then(|| tail.into_iter().rev().collect::<Vec<_>>().join("."))
    }

    pub fn offers(package: &str, wanted: &[Wanted]) -> Result<Vec<Offer>> {
        let mut asks: Vec<String> = wanted.iter().take(MAX_WANTED).map(|w| w.version.clone()).collect();
        asks.push("any".into());
        let handles: Vec<_> = asks
            .into_iter()
            .map(|v| {
                let p = package.to_string();
                std::thread::spawn(move || (v.clone(), resolve(&p, &v)))
            })
            .collect();
        let mut out: Vec<Offer> = Vec::new();
        let mut last_err = None;
        for h in handles {
            let Ok((asked, r)) = h.join() else { continue };
            let page = match r {
                Ok(Some(p)) => p,
                Ok(None) => continue,
                Err(e) => {
                    last_err = Some(e);
                    continue;
                }
            };
            let from_url = version_from_url(&page);
            let version = match (&asked[..], from_url) {
                ("any", Some(v)) => v,
                ("any", None) => continue,
                // Keep the exact name when the page is that version.
                (a, Some(v)) if same_digits(a, &v) => a.to_string(),
                (_, Some(_)) => continue,
                (a, None) => a.to_string(),
            };
            if out.iter().any(|o| same_version(&o.version_name, &version)) {
                continue;
            }
            let mut o = offer(Store::ApkMirror, package, version);
            o.version_code = wanted.iter().find(|w| same_version(&w.version, &o.version_name)).and_then(|w| w.code);
            o.page = Some(page);
            out.push(o);
        }
        if out.is_empty() {
            if let Some(e) = last_err {
                return Err(e);
            }
        }
        Ok(out)
    }

    fn same_digits(a: &str, b: &str) -> bool {
        let d = |s: &str| s.chars().filter(|c| c.is_ascii_digit()).collect::<String>();
        d(a) == d(b)
    }
}

mod apkcube {
    use super::*;

    /// APKCube's downloader takes the package, a build number and a CPU in
    /// the URL; the page then needs a tap, so it opens in the browser.
    pub fn offers(package: &str, wanted: &[Wanted]) -> Vec<Offer> {
        let abi = match device_abis()[0] {
            a @ ("arm64-v8a" | "armeabi-v7a") => a,
            _ => "universal",
        };
        wanted
            .iter()
            .filter_map(|w| {
                let code = w.code?;
                let mut o = offer(Store::ApkCube, package, w.version.clone());
                o.version_code = Some(code);
                o.page = Some(format!(
                    "https://apkcube.com/apk-downloader?url={package}&target=version&vc={code}&arch={abi}&langs=standard&dpi=all"
                ));
                Some(o)
            })
            .collect()
    }
}

mod appteka {
    use super::*;

    const API: &str = "https://appteka.store/api/1/app/info";

    fn info(query: &str) -> Result<Option<Value>> {
        Ok(get_json(&format!("{API}?{query}&locale=en"), &[])?.map(|v| v["result"].clone()).filter(|r| r.is_object()))
    }

    pub fn offers(package: &str) -> Result<Vec<Offer>> {
        let Some(r) = info(&format!("package={package}"))? else { return Ok(vec![]) };
        if r["info"]["package"].as_str() != Some(package) {
            return Ok(vec![]);
        }
        let mut out = Vec::new();
        let make = |v: &Value| -> Option<Offer> {
            let mut o = offer(Store::Appteka, package, text(&v["ver_name"])?);
            o.version_code = num(&v["ver_code"]).filter(|&c| c > 0 && c < i32::MAX as u64);
            o.app_id = text(&v["app_id"]);
            o.size = num(&v["size"]);
            o.app_id.is_some().then_some(o)
        };
        out.extend(make(&r["info"]));
        out.extend(r["versions"].as_array().into_iter().flatten().filter_map(make));
        out.sort_by(|a, b| mp_core::version::Version::parse(&b.version_name).cmp(&mp_core::version::Version::parse(&a.version_name)));
        Ok(out)
    }

    pub fn download_url(offer: &Offer) -> Result<String> {
        let id = offer.app_id.as_deref().context("no Appteka id")?;
        let r = info(&format!("app_id={id}"))?.context("Appteka file is gone")?;
        if r["info"]["package"].as_str() != Some(offer.package.as_str()) {
            bail!("Appteka sent a different app");
        }
        let link = text(&r["link"]).context("Appteka sent no download link")?.replace("&amp;", "&");
        if host(&link) != "appteka.store" || !link.contains("/download/") {
            bail!("Appteka sent an unexpected link");
        }
        Ok(link)
    }
}

mod official {
    use super::*;

    /// morphe-download-helper's reviewed list of apps their developers
    /// publish themselves, with the hosts allowed to serve them.
    const INDEX: &str = "https://raw.githubusercontent.com/GeneralZyonix/morphe-download-helper/main/docs/data/official-apps.json";

    static CACHE: Mutex<Option<(u64, Value)>> = Mutex::new(None);

    fn index() -> Result<Value> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let mut slot = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, v)) = slot.as_ref() {
            if now < at + 6 * 3600 {
                return Ok(v.clone());
            }
        }
        let v = get_json(INDEX, &[])?.context("list of official downloads is gone")?;
        *slot = Some((now, v.clone()));
        Ok(v)
    }

    pub fn offers(package: &str) -> Result<Vec<Offer>> {
        let idx = index()?;
        let entry = &idx["apps"][package];
        if !entry.is_object() || entry["kind"].as_str() != Some("direct") {
            return Ok(vec![]);
        }
        let allowed: Vec<&str> = idx["allowedHosts"].as_array().into_iter().flatten().filter_map(|h| h.as_str()).collect();
        let variants = entry["variants"].as_array().cloned().unwrap_or_default();
        let pick = device_abis().iter().find_map(|abi| variants.iter().find(|v| v["abi"].as_str() == Some(abi)));
        let (url, name, code) = match pick {
            Some(v) => (text(&v["url"]), text(&v["latestVersionName"]).or_else(|| text(&entry["latestVersionName"])), num(&v["latestVersionCode"])),
            None => (text(&entry["url"]), text(&entry["latestVersionName"]), num(&entry["latestVersionCode"])),
        };
        let (Some(url), Some(name)) = (url, name) else { return Ok(vec![]) };
        let h = host(&url);
        if !url.starts_with("https://") || !allowed.iter().any(|a| h == *a || h.ends_with(&format!(".{a}"))) {
            bail!("official link for {package} is on an unexpected host ({h})");
        }
        let mut o = offer(Store::Official, package, name);
        o.version_code = code;
        o.url = Some(url);
        o.publisher = text(&entry["name"]);
        Ok(vec![o])
    }
}

mod github {
    use super::*;

    const API: &str = "https://api.github.com";
    const MAX_REPOS: usize = 3;

    fn gh(url: &str) -> Result<Option<Value>> {
        get_json(url, &[("User-Agent", "Yamako"), ("Accept", "application/vnd.github+json")])
    }

    /// How well an asset name fits this phone's CPU (higher is better).
    fn abi_score(name: &str) -> i32 {
        let n = name.to_ascii_lowercase();
        let arm64 = n.contains("arm64") || n.contains("aarch64") || n.contains("armv8");
        let arm32 = !arm64 && (n.contains("armv7") || n.contains("armeabi"));
        let x86_64 = n.contains("x86_64") || n.contains("x64");
        let x86 = !x86_64 && n.contains("x86");
        let mut score = if n.contains("universal") { 2 } else if !(arm64 || arm32 || x86 || x86_64) { 1 } else { -1 };
        for (i, abi) in device_abis().iter().enumerate() {
            let hit = match *abi {
                "arm64-v8a" => arm64,
                "armeabi-v7a" | "armeabi" => arm32,
                "x86_64" => x86_64,
                "x86" => x86,
                _ => false,
            };
            if hit {
                score = score.max(5 - i as i32);
            }
        }
        score
    }

    /// The word that names the app in its package: `org.schabi.newpipe` →
    /// `newpipe`, `com.instagram.android` → `instagram`.
    pub(super) fn app_word(package: &str) -> Option<String> {
        const GENERIC: [&str; 8] = ["android", "app", "apps", "mobile", "client", "release", "free", "lite"];
        package.split('.').rev().find(|w| w.len() > 2 && !GENERIC.contains(w)).map(str::to_ascii_lowercase)
    }

    fn search(q: &str) -> Vec<Value> {
        let q = q.replace(' ', "+").replace('"', "%22");
        gh(&format!("{API}/search/repositories?q={q}&sort=stars&order=desc&per_page=5"))
            .ok()
            .flatten()
            .and_then(|v| v["items"].as_array().cloned())
            .unwrap_or_default()
    }

    pub fn offers(package: &str) -> Result<Vec<Offer>> {
        let Some(word) = app_word(package) else { return Ok(vec![]) };
        // Repositories that mention the package or are named after the app;
        // only those whose name or APK names carry the app's word are kept.
        let mut items = search(&format!("\"{package}\" in:readme"));
        items.extend(search(&format!("{word} in:name")));
        let mut repos: Vec<String> = Vec::new();
        for r in items.iter().filter(|r| r["archived"].as_bool() != Some(true)) {
            if let Some(name) = text(&r["full_name"]) {
                if !repos.contains(&name) {
                    repos.push(name);
                }
            }
        }
        let mut out = Vec::new();
        for repo in repos.into_iter().take(MAX_REPOS * 2) {
            if out.len() >= 6 {
                break;
            }
            let repo_has_word = repo.to_ascii_lowercase().split('/').nth(1).is_some_and(|n| n.contains(&word));
            let Ok(Some(releases)) = gh(&format!("{API}/repos/{repo}/releases?per_page=10")) else { continue };
            for rel in releases.as_array().into_iter().flatten().filter(|r| r["draft"].as_bool() != Some(true)) {
                let Some(tag) = text(&rel["tag_name"]) else { continue };
                let best = rel["assets"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|a| a["name"].as_str().is_some_and(|n| n.to_ascii_lowercase().ends_with(".apk")))
                    .filter(|a| a["name"].as_str().is_some_and(|n| abi_score(n) >= 0))
                    .filter(|a| repo_has_word || a["name"].as_str().is_some_and(|n| n.to_ascii_lowercase().contains(&word)))
                    .max_by_key(|a| abi_score(a["name"].as_str().unwrap_or("")));
                let Some(asset) = best else { continue };
                let mut o = offer(Store::GitHub, package, tag.trim_start_matches(['v', 'V']).to_string());
                o.url = text(&asset["browser_download_url"]).filter(|u| u.starts_with("https://"));
                o.size = num(&asset["size"]);
                o.sha256 = text(&asset["digest"]).and_then(|d| d.strip_prefix("sha256:").map(str::to_string));
                o.publisher = Some(repo.clone());
                if o.url.is_some() {
                    out.push(o);
                }
            }
        }
        Ok(out)
    }
}

/// HMAC-SHA256 (RFC 2104).
fn hmac_sha256(key: &[u8], msg: &[u8]) -> [u8; 32] {
    let mut k = [0u8; 64];
    if key.len() > 64 {
        k[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let pad = |b: u8| k.iter().map(|x| x ^ b).collect::<Vec<u8>>();
    let inner = Sha256::new().chain_update(pad(0x36)).chain_update(msg).finalize();
    Sha256::new().chain_update(pad(0x5c)).chain_update(inner).finalize().into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hmac_rfc4231() {
        assert_eq!(
            hex::encode(hmac_sha256(b"Jefe", b"what do ya want for nothing?")),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }

    #[test]
    fn apkmirror_version() {
        assert_eq!(
            apkmirror::version_from_url("https://www.apkmirror.com/apk/instagram/instagram-instagram/instagram-457-0-0-55-73-release/instagram-457-0-0-55-73-3-android-apk-download/").as_deref(),
            Some("457.0.0.55.73")
        );
    }

    #[test]
    fn versions() {
        assert!(same_version("v1.2.3", "1.2.3"));
        assert!(!same_version("1.2.3", "1.2.4"));
    }

    /// Hits the real stores: `cargo test -p mp-stores -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn live() {
        let wanted = [Wanted { version: "457.0.0.55.73".into(), code: Some(386000000) }];
        for store in Store::ALL {
            let o = offers(store, "com.instagram.android", &wanted).unwrap_or_else(|e| panic!("{}: {e:#}", store.name()));
            println!("{}: {} builds, newest {:?}", store.name(), o.len(), o.first().map(|o| (&o.version_name, o.version_code, o.split)));
        }
        let f = offers(Store::FDroid, "org.schabi.newpipe", &[]).unwrap();
        println!("F-Droid NewPipe: {:?}", f.first());
        let a = offers(Store::Aptoide, "com.instagram.android", &[]).unwrap();
        println!("Aptoide url: {:?}", a.first().map(aptoide::download_url));
        let u = offers(Store::Uptodown, "org.schabi.newpipe", &[]).unwrap();
        println!("Uptodown NewPipe url: {:?}", uptodown::download_url(&u[0]).map(|x| x.0.len()));
        println!("Official Viber: {:?}", offers(Store::Official, "com.viber.voip", &[]).map(|o| o.first().map(|o| (o.version_name.clone(), o.url.clone()))));
        println!("Appteka Telegram: {:?}", offers(Store::Appteka, "org.telegram.messenger", &[]).map(|o| o.len()));
        let t = offers(Store::Appteka, "org.telegram.messenger", &[]).unwrap();
        println!("Appteka link: {:?}", appteka::download_url(&t[0]));
        println!("GitHub NewPipe: {:?}", offers(Store::GitHub, "org.schabi.newpipe", &[]).map(|o| o.iter().take(2).map(|o| (o.version_name.clone(), o.publisher.clone())).collect::<Vec<_>>()));
        for store in [Store::ApkPure, Store::FDroid, Store::Aptoide] {
            let f = search(store, "new pipe").unwrap();
            println!("search {}: {:?}", store.name(), f.iter().take(3).map(|f| (&f.package, &f.title, f.icon.is_some())).collect::<Vec<_>>());
        }
        let dir = std::env::temp_dir().join("mp-stores-test");
        let path = download(&u[0], &dir, |_, _| {}, &AtomicBool::new(false)).unwrap();
        println!("downloaded {} ({} bytes), libs {:?}", path.display(), std::fs::metadata(&path).unwrap().len(),
            zip_names(&path).unwrap().iter().filter(|n| n.starts_with("lib/")).take(3).collect::<Vec<_>>());
        let _ = std::fs::remove_dir_all(dir);
    }
}

