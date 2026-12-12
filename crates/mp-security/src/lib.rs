//! Static security scan of Morphe patch bundles (.mpp): patch code
//! (`classes.dex`) and extensions merged into the app (`extensions/*.mpe`).
//! Reports the APIs each class calls and strings it loads, i.e. what it *can* do.

mod dex;
mod markdown;

pub use markdown::{markdown, utc, BundleReport};

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::Path;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

/// Bump when rules change so stored reports are redone.
pub const ANALYZER_VERSION: u32 = 3;

/// A group of checks the user can turn off.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Check {
    /// Internet access and the servers the code talks to.
    Network,
    /// Accounts, contacts, SMS, location, identifiers, clipboard…
    PersonalData,
    /// Loading code at runtime, shell commands, native libraries.
    CodeLoading,
    /// Android permissions the code names.
    Permissions,
    /// Encryption and encoded strings.
    Crypto,
}

impl Check {
    pub const ALL: [Check; 5] = [Check::Network, Check::PersonalData, Check::CodeLoading, Check::Permissions, Check::Crypto];

    pub fn title(self) -> &'static str {
        match self {
            Check::Network => "Internet & sending data",
            Check::PersonalData => "Personal data access",
            Check::CodeLoading => "Code loading & commands",
            Check::Permissions => "Permissions",
            Check::Crypto => "Encryption & hidden strings",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Info,
    Warning,
    High,
}

/// Where a piece of code runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Runs {
    /// Patch logic: runs in Yamako's patcher while patching.
    Patching,
    /// Extension code merged into the patched app.
    InApp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finding {
    pub check: Check,
    pub severity: Severity,
    /// Stable rule id, e.g. `net.url`.
    pub rule: String,
    pub title: String,
    /// Classes (dotted names) whose code does it; library classes last.
    pub classes: Vec<String>,
    /// How many classes in total (the list is cut short).
    pub class_count: u32,
    /// Only library code (OkHttp, Kotlin, Gson…) does it.
    #[serde(default)]
    pub library_only: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Domain {
    pub host: String,
    /// The full addresses found on this host.
    #[serde(default)]
    pub urls: Vec<String>,
    /// Classes that contain URLs on this host.
    pub classes: Vec<String>,
    #[serde(default)]
    pub library_only: bool,
}

/// One DEX file of the bundle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Part {
    /// Path inside the bundle, e.g. `extensions/instagram.mpe`.
    pub file: String,
    pub runs: Runs,
    pub classes: u32,
    pub findings: Vec<Finding>,
    pub domains: Vec<Domain>,
}

impl Part {
    /// Code that matters for `package`: the patch code, shared/common
    /// extensions and the extension named after the app. The rest belongs
    /// to other apps' patches.
    pub fn relevant_to(&self, package: &str) -> bool {
        if self.runs == Runs::Patching {
            return true;
        }
        let name = self.name().to_lowercase();
        let first = name.split('/').next().unwrap_or_default();
        let generic = ["shared", "all", "common", "core", "base", "extension", "extensions", "integrations", "signature"];
        generic.contains(&first) || package.to_lowercase().split('.').any(|seg| seg == first || (first.len() >= 4 && seg.contains(first)))
    }

    /// Short name: `instagram` for `extensions/instagram.mpe`.
    pub fn name(&self) -> String {
        match self.runs {
            Runs::Patching => "Patch code".into(),
            Runs::InApp => self
                .file
                .trim_start_matches("extensions/")
                .trim_end_matches(".mpe")
                .trim_end_matches(".dex")
                .to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    pub analyzer: u32,
    pub parts: Vec<Part>,
    /// Where the scanned bundle came from (a release asset), for links to
    /// the source code of that exact version.
    #[serde(default)]
    pub download_url: Option<String>,
}

/// Links to a bundle's open source code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceLinks {
    /// `https://github.com/owner/repo` (or the project page elsewhere).
    pub repo: String,
    /// GitHub `owner/repo`, when on GitHub.
    pub github: Option<String>,
    /// Release tag of the scanned bundle.
    pub tag: Option<String>,
}

impl SourceLinks {
    /// From a source (`owner/repo` or a URL) and the bundle's download URL.
    pub fn new(source: &str, page: Option<&str>, download_url: Option<&str>) -> Option<SourceLinks> {
        let from_download = download_url.and_then(|u| {
            let rest = u.strip_prefix("https://github.com/")?;
            let mut it = rest.split('/');
            let (owner, repo) = (it.next()?, it.next()?);
            (it.next()? == "releases" && it.next()? == "download").then(|| (format!("{owner}/{repo}"), it.next().map(str::to_string)))
        });
        let github = if !source.contains("://") && source.split('/').count() == 2 {
            Some(source.to_string())
        } else {
            from_download.as_ref().map(|(r, _)| r.clone())
        };
        let tag = from_download.and_then(|(_, t)| t);
        let repo = match (&github, page) {
            (Some(g), _) => format!("https://github.com/{g}"),
            (None, Some(p)) => p.to_string(),
            (None, None) if source.contains("://") => return None,
            (None, None) => return None,
        };
        Some(SourceLinks { repo, github, tag })
    }

    /// The code at the scanned version (or the default branch).
    pub fn code(&self) -> String {
        match &self.tag {
            Some(t) if self.github.is_some() => format!("{}/tree/{t}", self.repo),
            _ => self.repo.clone(),
        }
    }

    pub fn release(&self) -> Option<String> {
        self.tag.as_ref().filter(|_| self.github.is_some()).map(|t| format!("{}/releases/tag/{t}", self.repo))
    }

    /// GitHub code search for a class (dotted name) inside the repository.
    pub fn class_search(&self, class: &str) -> Option<String> {
        let gh = self.github.as_ref()?;
        let simple = class.rsplit('.').next().unwrap_or(class).split('$').next().unwrap_or(class);
        let q: String = format!("repo:{gh} {simple}")
            .bytes()
            .map(|b| match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' => (b as char).to_string(),
                b' ' => "+".into(),
                _ => format!("%{b:02X}"),
            })
            .collect();
        Some(format!("https://github.com/search?q={q}&type=code"))
    }
}

impl Report {
    /// Worst severity among the enabled checks (library-only findings count
    /// as info).
    pub fn worst(&self, enabled: impl Fn(Check) -> bool, include_libraries: bool) -> Option<Severity> {
        self.parts
            .iter()
            .flat_map(|p| &p.findings)
            .filter(|f| enabled(f.check) && (include_libraries || !f.library_only))
            .map(|f| f.effective_severity())
            .max()
    }
}

impl Finding {
    pub fn effective_severity(&self) -> Severity {
        if self.library_only {
            Severity::Info
        } else {
            self.severity
        }
    }
}

// ── Rules ───────────────────────────────────────────────────────────────

/// Method rule: class descriptor (prefix when it ends with '/') and method
/// names (empty = any method).
struct Call {
    class: &'static str,
    methods: &'static [&'static str],
    check: Check,
    severity: Severity,
    rule: &'static str,
    title: &'static str,
}

const fn call(class: &'static str, methods: &'static [&'static str], check: Check, severity: Severity, rule: &'static str, title: &'static str) -> Call {
    Call { class, methods, check, severity, rule, title }
}

use Check::*;
use Severity::*;

const CALLS: &[Call] = &[
    // Network
    call("Ljava/net/URL;", &["openConnection", "openStream"], Network, Info, "net.url", "Opens internet connections (URL)"),
    call("Ljava/net/HttpURLConnection;", &[], Network, Info, "net.http", "Makes HTTP requests"),
    call("Ljavax/net/ssl/HttpsURLConnection;", &[], Network, Info, "net.http", "Makes HTTP requests"),
    call("Lokhttp3/", &["newCall", "execute", "enqueue", "newWebSocket"], Network, Info, "net.okhttp", "Makes HTTP requests (OkHttp)"),
    call("Lorg/chromium/net/", &["newUrlRequestBuilder"], Network, Info, "net.cronet", "Makes HTTP requests (Cronet)"),
    call("Ljava/net/Socket;", &["<init>", "connect"], Network, Warning, "net.socket", "Opens raw network sockets"),
    call("Ljava/net/DatagramSocket;", &["<init>", "send"], Network, Warning, "net.udp", "Sends UDP packets"),
    call("Landroid/webkit/WebView;", &["loadUrl", "postUrl", "addJavascriptInterface"], Network, Info, "net.webview", "Loads web pages in a WebView"),
    call("Landroid/app/DownloadManager;", &["enqueue"], Network, Info, "net.download", "Downloads files"),
    // Personal data
    call("Landroid/accounts/AccountManager;", &["getAccounts", "getAccountsByType", "getAuthToken", "peekAuthToken", "getPassword", "blockingGetAuthToken"], PersonalData, High, "data.accounts", "Reads accounts or their tokens"),
    call("Landroid/telephony/TelephonyManager;", &["getDeviceId", "getImei", "getMeid", "getLine1Number", "getSubscriberId", "getSimSerialNumber"], PersonalData, High, "data.phone_ids", "Reads phone number or IMEI/SIM identifiers"),
    call("Landroid/telephony/SmsManager;", &["sendTextMessage", "sendMultipartTextMessage", "sendDataMessage"], PersonalData, High, "data.sms_send", "Sends SMS messages"),
    call("Landroid/location/LocationManager;", &["getLastKnownLocation", "requestLocationUpdates", "getCurrentLocation", "requestSingleUpdate"], PersonalData, High, "data.location", "Reads your location"),
    call("Lcom/google/android/gms/location/FusedLocationProviderClient;", &[], PersonalData, High, "data.location", "Reads your location"),
    call("Landroid/content/ClipboardManager;", &["getPrimaryClip", "getText"], PersonalData, Warning, "data.clipboard", "Reads the clipboard"),
    call("Landroid/webkit/CookieManager;", &["getCookie"], PersonalData, Warning, "data.cookies", "Reads web login cookies"),
    call("Landroid/content/pm/PackageManager;", &["getInstalledPackages", "getInstalledApplications"], PersonalData, Warning, "data.apps", "Lists the apps installed on the phone"),
    call("Landroid/media/AudioRecord;", &["<init>", "startRecording"], PersonalData, High, "data.mic", "Records audio"),
    call("Landroid/media/MediaRecorder;", &["setAudioSource", "setVideoSource"], PersonalData, High, "data.mic", "Records audio or video"),
    call("Landroid/hardware/camera2/CameraManager;", &["openCamera"], PersonalData, High, "data.camera", "Opens the camera"),
    call("Landroid/hardware/Camera;", &["open"], PersonalData, High, "data.camera", "Opens the camera"),
    call("Landroid/provider/ContactsContract", &[], PersonalData, High, "data.contacts", "Reads contacts"),
    call("Landroid/provider/CallLog", &[], PersonalData, High, "data.calls", "Reads the call log"),
    call("Landroid/provider/Telephony", &[], PersonalData, High, "data.sms", "Reads SMS messages"),
    call("Landroid/accessibilityservice/AccessibilityService;", &[], PersonalData, High, "data.accessibility", "Uses accessibility (can read the screen)"),
    call("Landroid/media/projection/MediaProjectionManager;", &["createScreenCaptureIntent", "getMediaProjection"], PersonalData, High, "data.screen", "Captures the screen"),
    // Code loading
    call("Ldalvik/system/DexClassLoader;", &["<init>"], CodeLoading, High, "code.dex", "Loads code at runtime (DexClassLoader)"),
    call("Ldalvik/system/InMemoryDexClassLoader;", &["<init>"], CodeLoading, High, "code.dex", "Loads code at runtime from memory"),
    call("Ldalvik/system/PathClassLoader;", &["<init>"], CodeLoading, Warning, "code.dex", "Loads code from another file"),
    call("Ljava/lang/Runtime;", &["exec"], CodeLoading, High, "code.exec", "Runs shell commands"),
    call("Ljava/lang/ProcessBuilder;", &["<init>", "start"], CodeLoading, High, "code.exec", "Runs shell commands"),
    call("Ljava/lang/System;", &["load", "loadLibrary"], CodeLoading, Warning, "code.native", "Loads native libraries"),
    call("Landroid/content/pm/PackageInstaller;", &["createSession"], CodeLoading, High, "code.install", "Installs other apps"),
    // Crypto
    call("Ljavax/crypto/Cipher;", &["getInstance", "doFinal"], Crypto, Info, "crypto.cipher", "Encrypts or decrypts data"),
    call("Landroid/util/Base64;", &["decode"], Crypto, Info, "crypto.base64", "Decodes Base64 data"),
    call("Ljava/util/Base64$Decoder;", &["decode"], Crypto, Info, "crypto.base64", "Decodes Base64 data"),
];

/// String rules: prefix of a loaded string.
const STRINGS: &[(&str, Check, Severity, &str, &str)] = &[
    ("content://sms", PersonalData, High, "data.sms", "Reads SMS messages"),
    ("content://mms", PersonalData, High, "data.sms", "Reads SMS messages"),
    ("content://call_log", PersonalData, High, "data.calls", "Reads the call log"),
    ("content://contacts", PersonalData, High, "data.contacts", "Reads contacts"),
    ("content://com.android.contacts", PersonalData, High, "data.contacts", "Reads contacts"),
    ("android_id", PersonalData, Warning, "data.android_id", "Reads the device ID (ANDROID_ID)"),
    ("/system/bin/su", CodeLoading, High, "code.root", "Looks for or uses root (su)"),
    ("/system/xbin/su", CodeLoading, High, "code.root", "Looks for or uses root (su)"),
];

const HIGH_PERMISSIONS: &[&str] = &[
    "READ_SMS", "RECEIVE_SMS", "SEND_SMS", "RECEIVE_MMS", "READ_CONTACTS", "WRITE_CONTACTS", "READ_CALL_LOG", "WRITE_CALL_LOG",
    "PROCESS_OUTGOING_CALLS", "CALL_PHONE", "ACCESS_FINE_LOCATION", "ACCESS_COARSE_LOCATION", "ACCESS_BACKGROUND_LOCATION",
    "RECORD_AUDIO", "CAMERA", "BODY_SENSORS", "GET_ACCOUNTS", "MANAGE_EXTERNAL_STORAGE", "REQUEST_INSTALL_PACKAGES",
    "INSTALL_PACKAGES", "DELETE_PACKAGES", "BIND_ACCESSIBILITY_SERVICE", "BIND_NOTIFICATION_LISTENER_SERVICE",
    "BIND_DEVICE_ADMIN", "READ_PRIVILEGED_PHONE_STATE",
];
const WARNING_PERMISSIONS: &[&str] = &[
    "READ_PHONE_STATE", "READ_PHONE_NUMBERS", "QUERY_ALL_PACKAGES", "SYSTEM_ALERT_WINDOW", "READ_EXTERNAL_STORAGE",
    "WRITE_EXTERNAL_STORAGE", "READ_MEDIA_IMAGES", "READ_MEDIA_VIDEO", "READ_MEDIA_AUDIO", "PACKAGE_USAGE_STATS",
    "WRITE_SETTINGS", "WRITE_SECURE_SETTINGS", "USE_CREDENTIALS", "MANAGE_ACCOUNTS", "AUTHENTICATE_ACCOUNTS",
];

/// Third-party code bundled into patches; its findings are shown apart.
const LIBRARIES: &[&str] = &[
    "Lkotlin/", "Lkotlinx/", "Lokhttp3/", "Lokio/", "Lcom/google/gson/", "Lretrofit2/", "Landroidx/", "Lcom/google/protobuf/",
    "Lorg/jetbrains/", "Lj$/", "Lcom/google/common/", "Lorg/json/", "Lcom/squareup/", "Lio/reactivex/", "Lcom/fasterxml/",
    "Lorg/intellij/", "Lcom/google/errorprone/", "Ljavax/annotation/", "Lorg/checkerframework/", "Lcoil/", "Lcom/bumptech/",
    "Lorg/lsposed/", "Lorg/jsoup/", "Lcom/google/android/exoplayer2/",
];

/// Hosts that every Android app mentions (XML namespaces, specs).
const NOISE_HOSTS: &[&str] = &["schemas.android.com", "www.w3.org", "xml.org", "ns.adobe.com", "xmlpull.org", "www.apache.org", "json-schema.org"];

/// Libraries copied into a patch's own package ("shaded"), e.g.
/// `app/morphe/extension/x/internal/media3/…`.
const SHADED: &[&str] = &[
    "media3/", "google/common/", "google/gson/", "okhttp3/", "okio/", "kotlin/", "kotlinx/", "androidx/", "exoplayer2/", "squareup/",
    "jsoup/", "protobuf/", "reactivex/",
];

fn is_library(class: &str) -> bool {
    LIBRARIES.iter().any(|p| class.starts_with(p))
        || ["/internal/", "/shaded/", "/thirdparty/", "/third_party/", "/libs/"]
            .iter()
            .filter_map(|marker| class.find(marker).map(|i| &class[i + marker.len()..]))
            .any(|rest| SHADED.iter().any(|lib| rest.starts_with(lib)))
}

fn dotted(class: &str) -> String {
    class.trim_start_matches('L').trim_end_matches(';').replace('/', ".")
}

fn host_of(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://")).or_else(|| url.strip_prefix("wss://")).or_else(|| url.strip_prefix("ws://"))?;
    let host = rest.split(['/', '?', '#', ':']).next()?.to_ascii_lowercase();
    let valid = host.contains('.') && host.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-') && !host.starts_with('.');
    (valid && !host.contains("..")).then_some(host)
}

/// Collects hits per rule: rule -> (check, severity, title, app classes, library classes).
#[derive(Default)]
struct Hits {
    rules: BTreeMap<String, (Check, Severity, String, BTreeSet<String>, BTreeSet<String>)>,
    domains: BTreeMap<String, (BTreeSet<String>, BTreeSet<String>, BTreeSet<String>)>,
}

impl Hits {
    fn add(&mut self, rule: &str, check: Check, severity: Severity, title: &str, class: &str) {
        let e = self.rules.entry(rule.to_string()).or_insert_with(|| (check, severity, title.to_string(), BTreeSet::new(), BTreeSet::new()));
        e.1 = e.1.max(severity);
        if is_library(class) { &mut e.4 } else { &mut e.3 }.insert(dotted(class));
    }

    fn finish(self, file: String, runs: Runs, classes: u32) -> Part {
        const SHOWN: usize = 6;
        let mut findings: Vec<Finding> = self
            .rules
            .into_iter()
            .map(|(rule, (check, severity, title, app, lib))| {
                let class_count = (app.len() + lib.len()) as u32;
                let library_only = app.is_empty();
                let classes = app.into_iter().chain(lib).take(SHOWN).collect();
                Finding { check, severity, rule, title, classes, class_count, library_only }
            })
            .collect();
        findings.sort_by(|a, b| b.effective_severity().cmp(&a.effective_severity()).then(a.check.cmp(&b.check)).then(a.title.cmp(&b.title)));
        let domains = self
            .domains
            .into_iter()
            .map(|(host, (app, lib, urls))| {
                let library_only = app.is_empty();
                Domain { host, urls: urls.into_iter().take(50).collect(), classes: app.into_iter().chain(lib).take(SHOWN).collect(), library_only }
            })
            .collect();
        Part { file, runs, classes, findings, domains }
    }
}

/// Scan one DEX file.
pub fn scan_dex(bytes: &[u8], file: &str, runs: Runs) -> Result<Part> {
    let dex = dex::Dex::parse(bytes).with_context(|| file.to_string())?;
    let mut hits = Hits::default();
    let mut method_cache: BTreeMap<u32, Option<(String, String)>> = BTreeMap::new();
    let classes = dex.classes();
    for c in &classes {
        for &m in &c.calls {
            let Some((class, name)) = method_cache.entry(m).or_insert_with(|| dex.method(m)).clone() else { continue };
            for r in CALLS {
                let class_ok = if r.class.ends_with('/') || !r.class.ends_with(';') { class.starts_with(r.class) } else { class == r.class };
                if class_ok && (r.methods.is_empty() || r.methods.contains(&name.as_str())) {
                    hits.add(r.rule, r.check, r.severity, r.title, &c.class);
                }
            }
        }
        for &s in &c.strings {
            let Some(text) = dex.string(s) else { continue };
            if let Some(host) = host_of(&text) {
                if !NOISE_HOSTS.iter().any(|n| host == *n || host.ends_with(&format!(".{n}"))) {
                    let e = hits.domains.entry(host).or_default();
                    if is_library(&c.class) { &mut e.1 } else { &mut e.0 }.insert(dotted(&c.class));
                    e.2.insert(text.trim().chars().take(300).collect());
                }
            }
            if let Some(perm) = text.strip_prefix("android.permission.") {
                let severity = if HIGH_PERMISSIONS.contains(&perm) {
                    High
                } else if WARNING_PERMISSIONS.contains(&perm) {
                    Warning
                } else {
                    Info
                };
                hits.add(&format!("perm.{perm}"), Permissions, severity, &format!("Names permission {perm}"), &c.class);
            }
            for (prefix, check, severity, rule, title) in STRINGS {
                if text.starts_with(prefix) {
                    hits.add(rule, *check, *severity, title, &c.class);
                }
            }
        }
    }
    let n = classes.len() as u32;
    Ok(hits.finish(file.to_string(), runs, n))
}

/// Scan every DEX in a bundle.
pub fn scan_bundle(path: &Path) -> Result<Report> {
    scan_bundle_with(path, |_, _| {})
}

/// [`scan_bundle`], reporting `progress(done, total)` in bytes of code read.
pub fn scan_bundle_with(path: &Path, mut progress: impl FnMut(u64, u64)) -> Result<Report> {
    let file = std::fs::File::open(path).with_context(|| format!("open {}", path.display()))?;
    let mut zip = zip::ZipArchive::new(file).context("bundle is not a zip file")?;
    // The code files first, to know how much there is to read.
    let mut code = Vec::new();
    for i in 0..zip.len() {
        let entry = zip.by_index_raw(i)?;
        let name = entry.name().to_string();
        let runs = if name.starts_with("extensions/") && (name.ends_with(".mpe") || name.ends_with(".dex")) {
            Runs::InApp
        } else if name.ends_with(".dex") && !name.contains('/') {
            Runs::Patching
        } else {
            continue;
        };
        code.push((i, name, runs, entry.size()));
    }
    let total: u64 = code.iter().map(|c| c.3).sum::<u64>().max(1);
    let mut done = 0u64;
    progress(0, total);
    let mut parts = Vec::new();
    for (i, name, runs, size) in code {
        done += size;
        let mut entry = zip.by_index(i)?;
        let mut bytes = Vec::with_capacity(entry.size() as usize);
        entry.read_to_end(&mut bytes)?;
        drop(entry);
        if bytes.starts_with(b"dex\n") {
            match scan_dex(&bytes, &name, runs) {
                Ok(part) => parts.push(part),
                Err(e) => log::warn!("security scan {name}: {e:#}"),
            }
        }
        progress(done, total);
    }
    // Patch code first, then extensions by name.
    parts.sort_by(|a, b| (a.runs == Runs::InApp).cmp(&(b.runs == Runs::InApp)).then(a.file.cmp(&b.file)));
    Ok(Report { analyzer: ANALYZER_VERSION, parts, download_url: None })
}

// ── Permissions before/after patching ───────────────────────────────────

/// Severity of an Android permission (full name or the part after
/// `android.permission.`).
pub fn permission_severity(name: &str) -> Severity {
    let short = name.strip_prefix("android.permission.").unwrap_or(name);
    if HIGH_PERMISSIONS.contains(&short) {
        High
    } else if WARNING_PERMISSIONS.contains(&short) {
        Warning
    } else {
        Info
    }
}

/// What a patched build asks for compared to the original APK.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermissionDiff {
    /// Version of the app that was patched.
    pub version: String,
    /// Unix seconds.
    pub at: u64,
    /// New permissions, most sensitive first.
    pub added: Vec<String>,
    pub removed: Vec<String>,
}

impl PermissionDiff {
    /// `packages`: the app's own package names (original and, for clones,
    /// the new one); permissions they define are left out, since a renamed
    /// package renames them too.
    pub fn new(version: &str, at: u64, before: &[String], after: &[String], packages: &[&str]) -> PermissionDiff {
        let own = |p: &String| packages.iter().any(|pkg| p.starts_with(&format!("{pkg}."))) || p.ends_with(".DYNAMIC_RECEIVER_NOT_EXPORTED_PERMISSION");
        let b: BTreeSet<&String> = before.iter().filter(|p| !own(p)).collect();
        let a: BTreeSet<&String> = after.iter().filter(|p| !own(p)).collect();
        let mut added: Vec<String> = a.difference(&b).map(|s| s.to_string()).collect();
        added.sort_by(|x, y| permission_severity(y).cmp(&permission_severity(x)).then(x.cmp(y)));
        let removed = b.difference(&a).map(|s| s.to_string()).collect();
        PermissionDiff { version: version.to_string(), at, added, removed }
    }

    /// The most sensitive new permission's severity.
    pub fn worst(&self) -> Option<Severity> {
        self.added.iter().map(|p| permission_severity(p)).max()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_links() {
        let l = SourceLinks::new("crimera/piko", None, Some("https://github.com/crimera/piko/releases/download/v3.12.0/patches-3.12.0.mpp")).unwrap();
        assert_eq!(l.code(), "https://github.com/crimera/piko/tree/v3.12.0");
        assert_eq!(l.release().as_deref(), Some("https://github.com/crimera/piko/releases/tag/v3.12.0"));
        assert_eq!(
            l.class_search("app.morphe.extension.x.Foo$Bar").as_deref(),
            Some("https://github.com/search?q=repo%3Acrimera%2Fpiko+Foo&type=code")
        );
        let none = SourceLinks::new("https://example.com/b.mpp", None, None);
        assert!(none.is_none());
        let page = SourceLinks::new("https://reg/api?x", Some("https://codeberg.org/a/b"), None).unwrap();
        assert_eq!(page.code(), "https://codeberg.org/a/b");
        assert!(page.class_search("a.B").is_none());
    }

    #[test]
    fn permission_diff() {
        let v = |x: &[&str]| x.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let before = v(&["android.permission.INTERNET", "com.app.DYNAMIC_RECEIVER_NOT_EXPORTED_PERMISSION", "com.app.permission.C2D"]);
        let after = v(&[
            "android.permission.INTERNET",
            "android.permission.POST_NOTIFICATIONS",
            "android.permission.READ_SMS",
            "com.app.clone.DYNAMIC_RECEIVER_NOT_EXPORTED_PERMISSION",
            "com.app.clone.permission.C2D",
        ]);
        let d = PermissionDiff::new("1.0", 0, &before, &after, &["com.app", "com.app.clone"]);
        assert_eq!(d.added, v(&["android.permission.READ_SMS", "android.permission.POST_NOTIFICATIONS"]));
        assert!(d.removed.is_empty());
        assert_eq!(d.worst(), Some(Severity::High));
    }

    #[test]
    fn hosts() {
        assert_eq!(host_of("https://api.example.com/v1?x").as_deref(), Some("api.example.com"));
        assert_eq!(host_of("http://Foo.org:8080").as_deref(), Some("foo.org"));
        assert_eq!(host_of("https://%s/x"), None);
        assert_eq!(host_of("hello"), None);
    }

    /// Run against a real bundle: `MPP=path cargo test -p mp-security -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn real_bundle() {
        let path = std::env::var("MPP").expect("MPP");
        let t = std::time::Instant::now();
        let mut r = scan_bundle(Path::new(&path)).unwrap();
        r.download_url = Some("https://github.com/crimera/piko/releases/download/v3.12.0/patches-3.12.0.mpp".into());
        println!("scanned in {:?}", t.elapsed());
        for p in &r.parts {
            println!("== {} ({:?}, {} classes)", p.file, p.runs, p.classes);
            for f in &p.findings {
                println!("  [{:?}{}] {} ({} classes) {:?}", f.severity, if f.library_only { " lib" } else { "" }, f.title, f.class_count, &f.classes[..f.classes.len().min(3)]);
            }
            let d: Vec<_> = p.domains.iter().filter(|d| !d.library_only).map(|d| d.host.as_str()).collect();
            println!("  domains: {d:?}");
        }
        if let Ok(md) = std::env::var("MD") {
            let selected = vec!["Hide ads".to_string()];
            let b = [BundleReport { name: "piko", source: "crimera/piko", version: Some("3.12.0"), added: true, selected: &selected, report: Some(&r), page: None }];
            std::fs::write(md, markdown("Instagram", "com.instagram.android", Some("457.0.0.55.73"), &b, None, 1_796_600_000)).unwrap();
        }
    }
}
