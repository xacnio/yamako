//! The Yamako window: Apps / Add / Settings tabs, app detail, patch job.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gpui::{
    canvas, div, prelude::*, px, rgb, AnyElement, Bounds, ClickEvent, Context, FontWeight, Pixels, Point, SharedString, Task, TextRun,
    Window,
};

mod about;
mod demo;
mod gauge;
mod settings;
mod menu;
mod releases;
mod security;
mod stores;
mod pull;
mod tasks;
mod versions;

use settings::SettingsPage;
use security::{permission_diff_card, SecState};

use mp_core::library::Library;
use mp_core::settings::{InstallMethod, PlayLogin, Settings, UpdateChannel};
use mp_core::updates::AppStatus;
use mp_engine::{default_selection, effective_selection, Engine, Installed, Report, Selection, Source};

/// SHA-256 of the signing key, when it exists yet.
fn key_fingerprint(keystore: &str, st: &Settings) -> Option<String> {
    let alias = st.signing_alias.as_deref().unwrap_or(mp_engine::KEY_ALIAS);
    let password = st.signing_password.as_deref().unwrap_or(mp_engine::KEY_PASSWORD);
    let json = platform::signing_key_info(keystore, alias, password)?;
    let v: serde_json::Value = serde_json::from_str(&json).ok()?;
    v["sha256"].as_str().map(str::to_string)
}

/// First and last bytes of a hex fingerprint, like "3f2a9c…b81e".
fn short_sha(sha: &str) -> String {
    if sha.len() > 12 {
        format!("{}…{}", &sha[..6], &sha[sha.len() - 4..])
    } else {
        sha.to_string()
    }
}

/// GitHub page of a patch source (`owner/repo`, or a github.com /
/// raw.githubusercontent.com URL).
fn repo_page(source: &str) -> Option<String> {
    use mp_github::patches::SourceKind;
    match SourceKind::parse(source)? {
        SourceKind::GitHub { owner, repo } => Some(format!("https://github.com/{owner}/{repo}")),
        SourceKind::Url(u) => {
            let rest = u
                .strip_prefix("https://raw.githubusercontent.com/")
                .or_else(|| u.strip_prefix("https://github.com/"))?;
            let mut parts = rest.split('/');
            let (owner, repo) = (parts.next()?, parts.next()?);
            Some(format!("https://github.com/{owner}/{repo}"))
        }
    }
}

/// Round button opening `url` in the browser.
fn link_button(id: impl Into<gpui::ElementId>, icon_name: &'static str, url: String) -> gpui::Stateful<Div> {
    div()
        .id(id)
        .size(px(40.0))
        .flex_none()
        .rounded_full()
        .bg(rgb(SURFACE_HI))
        .flex()
        .items_center()
        .justify_center()
        .child(icon(icon_name, 18.0, TEXT))
        .child(ink(999.0)).on_click(move |_, _, _| platform::open_url(&url))
}

fn has_patch(sel: &Selection, source: &str, name: &str) -> bool {
    sel.iter().any(|(s, n)| s == source && n.iter().any(|n| n == name))
}

/// The app version a patch source provides, when known.
fn source_version(src: &Source) -> Option<String> {
    src.version_name().map(str::to_string)
}
use mp_github::patches::{PatchList, PatchMeta};
use mp_play::AppInfo;

use crate::icons::{self, LocalIcons};
use crate::platform::{self, LocalApp};
use crate::queue::{self, Msg};
use crate::theme::*;

const SELF_PACKAGE: &str = "dev.xacnio.yamako";

#[derive(Debug, Clone, PartialEq, Eq)]
enum Screen {
    Home,
    Discover,
    App(String),
    Job,
    Settings,
    /// Update, network and APK cache settings.
    Updates,
    /// Notifications, battery, install permissions.
    Permissions,
    /// A repository tracked from GitHub Releases.
    Release(String),
    Credits,
    SettingsPage(SettingsPage),
    /// Everything running right now.
    Tasks,
    /// Every version of an app the sources offer.
    Versions(String),
}

impl Screen {
    fn is_tab(&self) -> bool {
        matches!(self, Screen::Home | Screen::Discover | Screen::Settings)
    }
}

/// Tabs of the app page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AppTab {
    Patch,
    Bundles,
    Compare,
    /// This app's automatic update settings.
    Auto,
    /// What the bundles' code can do.
    Security,
}

fn is_official(source: &str) -> bool {
    source.eq_ignore_ascii_case(mp_github::catalog::OFFICIAL_REPO)
}

/// "yesterday", "3 days ago"… from `YYYY-MM-DD…`.
fn ago(iso: &str) -> String {
    fn days(y: i64, m: i64, d: i64) -> i64 {
        let y = if m <= 2 { y - 1 } else { y };
        let era = y.div_euclid(400);
        let yoe = y - era * 400;
        let mp = (m + 9) % 12;
        let doy = (153 * mp + 2) / 5 + d - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        era * 146097 + doe - 719468
    }
    let mut it = iso.get(..10).unwrap_or("").split('-').map(|x| x.parse::<i64>().unwrap_or(0));
    let (y, m, d) = (it.next().unwrap_or(0), it.next().unwrap_or(0), it.next().unwrap_or(0));
    if y == 0 {
        return String::new();
    }
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|t| t.as_secs() as i64 / 86400).unwrap_or(0);
    match now - days(y, m, d) {
        i64::MIN..=0 => "today".into(),
        1 => "yesterday".into(),
        n @ 2..=13 => format!("{n} days ago"),
        n @ 14..=59 => format!("{} weeks ago", n / 7),
        n @ 60..=729 => format!("{} months ago", n / 30),
        n => format!("{} years ago", n / 365),
    }
}

/// Catalog counts for the installed `packages` that have patches, cached
/// for 6 hours; sent to the UI as a "_patchSummary" event.
fn load_patch_summary(packages: Vec<String>, catalogs: Vec<mp_core::settings::BundleCatalog>) {
    use mp_github::catalog::{patched_packages, summaries, PackageSummary};
    use std::collections::BTreeMap;
    let file = platform::cache_dir().map(|d| PathBuf::from(d).join("patch-summary.json"));
    // The cache belongs to one set of enabled catalogs.
    let which: String = catalogs.iter().filter(|c| c.enabled).map(|c| c.url.as_str()).collect::<Vec<_>>().join(" ");
    let cached: Option<(u64, String, BTreeMap<String, PackageSummary>)> = file
        .as_ref()
        .and_then(|f| std::fs::read(f).ok())
        .and_then(|b| serde_json::from_slice(&b).ok())
        .filter(|(_, w, _): &(u64, String, _)| *w == which);
    let send = |data: &BTreeMap<String, PackageSummary>| {
        let mine: BTreeMap<&String, &PackageSummary> = data.iter().filter(|(k, _)| packages.contains(k)).collect();
        queue::push(Msg::Java(serde_json::json!({ "type": "_patchSummary", "data": mine })));
    };
    if let Some((at, _, data)) = &cached {
        send(data);
        if mp_engine::now().saturating_sub(*at) < 6 * 3600 {
            return;
        }
    }
    let result = patched_packages(&catalogs).and_then(|all| {
        let ask: Vec<String> = packages.iter().filter(|p| all.contains(*p)).cloned().collect();
        summaries(&ask, &catalogs)
    });
    match result {
        Ok(data) => {
            if let Some(f) = &file {
                let _ = std::fs::write(f, serde_json::to_vec(&(mp_engine::now(), &which, &data)).unwrap_or_default());
            }
            send(&data);
        }
        Err(e) => log::warn!("patch summary: {e:#}"),
    }
}

/// "5 min ago" for unix seconds.
fn ago_unix(t: u64) -> String {
    let now = mp_engine::now();
    match now.saturating_sub(t) {
        0..=59 => "just now".into(),
        s @ 60..=3599 => format!("{} min ago", s / 60),
        s @ 3600..=86_399 => format!("{} h ago", s / 3600),
        86_400..=172_799 => "yesterday".into(),
        s => format!("{} days ago", s / 86_400),
    }
}

/// What the permissions screen shows.
#[derive(Debug, Clone, Copy, Default)]
struct Perms {
    notifications: bool,
    battery: bool,
    installs: bool,
}

/// A destructive action that needs a confirmation dialog first.
#[derive(Debug, Clone, PartialEq)]
enum Confirm {
    /// Take a managed app off the list.
    RemoveApp(String),
    /// Stop tracking a GitHub repository.
    RemoveRelease(String),
    /// Remove a patch bundle source.
    RemoveSource(String),
    /// Sign the Google account (email) out of Play downloads.
    SignOut(String),
    /// Remove a bundle catalog (URL).
    RemoveCatalog(String),
    /// Patch although the picked bundles have sensitive findings.
    PatchSensitive(String, Source),
    /// Drop the imported signing key and go back to Yamako's own.
    RemoveKey,
}

/// What the keyboard is typing into.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Input {
    Search,
    Bundle,
    /// Address of a bundle catalog to add.
    Catalog,
    ReleaseRepo,
    /// The APK filter on the add form.
    ReleaseFilter,
    /// The APK filter of a tracked repository being edited.
    ReleaseDraft,
    /// A GitHub token, for a higher API limit and private repositories.
    Token,
    SettingsSearch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Play,
    Device,
    /// Apps installed from GitHub releases.
    GitHub,
}

#[derive(Debug, Clone, PartialEq)]
enum Stage {
    Preparing,
    Patching,
    Installing,
    WaitingUser,
    /// Signature conflict: the original app must be uninstalled first.
    Conflict,
    Done,
    Failed(String),
}

struct Job {
    package: String,
    label: String,
    version_name: String,
    stage: Stage,
    step: String,
    progress: Option<(u64, u64)>,
    patches_done: usize,
    patches_failed: usize,
    output: Option<String>,
    log: Vec<String>,
    /// Where the APK came from, to run the job again.
    source: Source,
    /// Patches that failed to apply.
    failed_patches: Vec<String>,
    /// Patches left out automatically because they failed on this version.
    skipped: Vec<String>,
    /// Why they failed: one line per patch that broke (from Java).
    causes: String,
    /// Set by Cancel; the download stops at its next chunk.
    cancel: Arc<std::sync::atomic::AtomicBool>,
    /// APKs that went into the patcher (for the permission comparison).
    inputs: Vec<String>,
    /// Permissions the patched build adds or drops.
    perm_diff: Option<mp_engine::mp_security::PermissionDiff>,
    /// The patcher's current step id ("load", "patch", "write", "sign").
    phase: String,
    /// Patches picked when the job started.
    patches_requested: usize,
}

impl Job {
    /// Patches the patcher is going through (picked minus left out).
    fn patches_total(&self) -> usize {
        self.patches_requested.saturating_sub(self.skipped.len())
    }

    fn cancelled(&self) -> bool {
        self.cancel.load(std::sync::atomic::Ordering::Relaxed)
    }
}

/// Text from the software keyboard, collected by the input callback and
/// applied on the next render.
static TYPED: Mutex<Vec<gpui_mobile::TextEdit>> = Mutex::new(Vec::new());

pub struct Yamako {
    engine: Arc<Mutex<Engine>>,
    settings: Settings,
    library: Library,
    lists: Vec<(String, PatchList)>,
    /// `PatchList::apps()` of each list (slow to compute, so done once per change).
    support: Vec<(String, Vec<mp_github::patches::AppSupport>)>,
    /// Package -> number of dedicated patches over all lists.
    dedicated: HashMap<String, usize>,
    device: platform::DeviceInfo,
    screen: Screen,
    history: Vec<Screen>,
    report: Option<Report>,
    checking: bool,
    busy: Option<String>,
    details: HashMap<String, Result<AppInfo, String>>,
    installed: HashMap<String, Option<Installed>>,
    chosen: HashMap<String, Source>,
    job: Option<Job>,
    /// Work the background update job is doing.
    bg_tasks: Vec<tasks::BgTask>,
    /// Last job notification sent.
    job_notice: RefCell<String>,
    /// Pull-to-refresh distance.
    pull: Option<f32>,
    /// App from a patch link, opened once its bundle is added.
    pending_app: Option<String>,
    /// The Versions screen lists only tested versions.
    versions_tested_only: bool,
    /// Demo mode (ui/demo.rs).
    demo: bool,
    toast: Option<(String, bool, Instant)>,
    shizuku: String,
    perms: Perms,
    root_ok: Option<bool>,
    /// Where the signing keystore lives.
    keystore: String,
    /// SHA-256 of the signing key's certificate; None until the first patch.
    key_sha256: Option<String>,
    importing_key: bool,
    /// Email of the signed-in Play account (None when anonymous).
    play_email: Option<String>,
    /// The Google sign-in page is open or its token is being exchanged.
    signing_in: bool,
    /// Size of downloaded + patched APKs, while the Updates page is open.
    cache_bytes: Option<u64>,
    safe_top: f32,
    safe_bottom: f32,
    // Add tab
    mode: Mode,
    query: String,
    typing: bool,
    input: Input,
    /// Selection (bytes) in the field being typed in.
    edit_sel: (usize, usize),
    /// The text the keyboard's editor holds for that field.
    edit_synced: String,
    /// Where each field's text was last drawn, to place the caret on a tap.
    edit_bounds: Rc<RefCell<HashMap<Input, Bounds<Pixels>>>>,
    /// Bundle source being typed in Settings (`None` = field closed).
    bundle_input: Option<String>,
    /// The add-catalog field (None = closed).
    catalog_input: Option<String>,
    /// GitHub token being typed in Settings.
    token_input: Option<String>,
    settings_query: String,
    /// A catalog address is being checked.
    checking_catalog: bool,
    /// Security scans by bundle key.
    security: HashMap<String, SecState>,
    /// Expanded cards on the Security tab.
    sec_open: HashSet<String>,
    /// Address lists shown in full ("bundle key|part file").
    sec_urls_open: HashSet<String>,
    /// Permission comparison of each app's last patched build (None while
    /// loading or when there is none).
    perm_diffs: HashMap<String, Option<mp_engine::mp_security::PermissionDiff>>,
    /// Builds other APK stores have, per app (`None` while asking).
    store_offers: HashMap<String, Option<stores::StoreOffers>>,
    /// Download-source row being dragged in Settings.
    store_drag: Option<stores::StoreDrag>,
    /// Where each download-source row was drawn last frame.
    store_rows: stores::RowBounds,
    /// App pages whose source list is unfolded.
    app_stores_open: std::collections::HashSet<String>,
    releases: releases::ReleaseView,
    /// A destructive action waiting for the user to confirm it in a dialog.
    confirm: Option<Confirm>,
    /// Patch lists still to be read from bundles, and the one being read.
    list_requests: Vec<serde_json::Value>,
    listing: Option<String>,
    list_failed: HashSet<String>,
    // App page
    app_tab: AppTab,
    catalog: HashMap<String, Result<Vec<mp_github::catalog::CommunityBundle>, String>>,
    expanded: HashSet<String>,
    /// Patch groups ("pkg|source") opened on the app's Patch tab.
    open_groups: HashSet<String>,
    adding: HashSet<String>,
    last_edit: Option<Instant>,
    /// When the text caret last restarted its blink (focus or a keystroke).
    caret_epoch: Instant,
    /// Percent ring of the job screen: shown value and when it was drawn.
    gauge: std::cell::Cell<(f32, Instant)>,
    gauge_epoch: Instant,
    /// Screen transition: when the page on screen last changed, which way
    /// it moves (1 forward, -1 back, 0 fade up), and what it was.
    nav_at: Instant,
    nav_dir: i8,
    nav_dir_shown: i8,
    nav_key: String,
    /// Scroll position of each page, kept while it's in the back stack.
    scrolls: RefCell<HashMap<String, gpui::ScrollHandle>>,
    device_scroll: gpui::UniformListScrollHandle,
    /// The app whose long-press menu is open, since when.
    app_menu: Option<(String, Instant)>,
    /// Navigation bar color last set on the system.
    chrome: Option<u32>,
    /// Redraws at the caret's next on/off switch while typing.
    caret_task: Option<Task<()>>,
    searched_for: String,
    searching: bool,
    results: Option<Result<Vec<AppInfo>, String>>,
    /// Other stores' search results for a query (`None` while searching).
    store_results: Option<(String, Option<Vec<mp_engine::mp_stores::Found>>)>,
    local_apps: Option<Vec<LocalApp>>,
    /// Catalog bundle/patch counts of installed apps that have patches.
    patch_summary: Option<std::collections::BTreeMap<String, mp_github::catalog::PackageSummary>>,
    /// "On this device": only apps with patches.
    device_patched_only: bool,
    loading_local: bool,
    bulk_requested: HashSet<String>,
    local_icons: RefCell<LocalIcons>,
    focus: gpui::FocusHandle,
    _poll: Task<()>,
    _keys: Option<gpui::Subscription>,
}

/// Make sure the bundles are there, then build the patcher request.
fn ready_to_patch(e: &mut Engine, pkg: &str, version: Option<String>, version_name: String, inputs: &[std::path::PathBuf]) -> Msg {
    // The first run may still be fetching them.
    for src in e.enabled_sources() {
        if e.bundle_path(&src.repo).is_none() {
            if let Err(err) = e.update_bundle(&src, |_, _| {}) {
                return Msg::Error(format!("Patches: {err:#}"));
            }
        }
    }
    match e.patch_request(pkg, version.as_deref(), inputs) {
        Ok((request, output)) => Msg::ReadyToPatch { request, output: output.to_string_lossy().into_owned(), version_name },
        Err(err) => Msg::Error(format!("{err:#}")),
    }
}

fn work(engine: &Arc<Mutex<Engine>>, f: impl FnOnce(&mut Engine) -> Msg + Send + 'static) {
    let engine = engine.clone();
    std::thread::spawn(move || {
        let msg = match engine.lock() {
            Ok(mut e) => f(&mut e),
            Err(_) => Msg::Error("internal state poisoned; restart the app".into()),
        };
        queue::push(msg);
    });
}

/// The engine's state as the UI needs it, ready to use: building it (and
/// what each bundle supports) happens on the worker thread, not while drawing.
#[derive(Debug)]
pub struct State {
    settings: Settings,
    library: Library,
    lists: Vec<(String, PatchList)>,
    support: Vec<(String, Vec<mp_github::patches::AppSupport>)>,
    list_requests: Vec<serde_json::Value>,
    account: Option<String>,
}

fn snapshot(e: &Engine) -> Msg {
    let lists: Vec<(String, PatchList)> =
        e.enabled_sources().iter().filter_map(|s| e.patch_list(&s.repo).map(|l| (s.repo.clone(), l))).collect();
    let support = lists.iter().map(|(src, l)| (src.clone(), l.apps())).collect();
    Msg::State(Box::new(State {
        settings: e.settings.clone(),
        library: e.library.clone(),
        lists,
        support,
        list_requests: e.list_requests(),
        account: e.play_account().filter(|(_, dispensed)| !dispensed).map(|(email, _)| email.to_string()),
    }))
}

impl Yamako {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        platform::init();
        let device = platform::device_info();
        let files = platform::files_dir().unwrap_or_else(|| ".".into());
        let cache = platform::cache_dir().map(PathBuf::from).unwrap_or_else(|| PathBuf::from(&files).join("cache"));
        icons::init(cache);
        let locale = if device.locale.is_empty() { "en-US".to_string() } else { device.locale.clone() };
        let demo = demo::enabled(&files);
        let files = if demo { demo::dir(&files) } else { files };
        let demo_icons = if demo { demo::icons(&files) } else { Vec::new() };
        let mut engine = Engine::open(files, &locale);
        if demo {
            demo::seed(&mut engine);
        }
        let settings = engine.settings.clone();
        let play_email = engine.play_account().filter(|(_, dispensed)| !dispensed).map(|(email, _)| email.to_string());
        let library = engine.library.clone();
        let keystore = engine.paths.keystore().to_string_lossy().into_owned();
        let key_sha256 = key_fingerprint(&keystore, &settings);
        let engine = Arc::new(Mutex::new(engine));

        if !demo {
            platform::schedule_checks(settings.check_interval_hours, settings.wifi_only);
        }

        // Drain Java/background messages ~7 times a second.
        let poll = cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(150)).await;
            let msgs = queue::drain();
            if this
                .update(cx, |this, cx| {
                    let mut dirty = !msgs.is_empty();
                    for m in msgs {
                        this.handle(m, cx);
                    }
                    dirty |= this.tick();
                    if dirty {
                        cx.notify();
                    }
                })
                .is_err()
            {
                break;
            }
        });

        // Android Back arrives as the "escape" key. It is handled on the root's
        // key-down (see render), where it can be consumed; unconsumed Back
        // leaves the app.
        let keys = cx.observe_keystrokes(|this, ev, _window, cx| match ev.keystroke.key.as_str() {
            "enter" if this.typing => {
                match this.input {
                    Input::Search => this.submit_search(),
                    Input::Bundle => this.submit_bundle(),
                    Input::Catalog => this.submit_catalog(),
                    Input::ReleaseRepo | Input::ReleaseFilter => this.submit_release(),
                    Input::ReleaseDraft => this.save_release_draft(),
                    Input::Token => this.submit_token(),
                    Input::SettingsSearch => this.stop_typing(),
                }
                cx.notify();
            }
            _ => {}
        });

        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let (safe_top, safe_bottom) = safe_area(window);
        let mut this = Self {
            engine,
            settings,
            library,
            lists: Vec::new(),
            support: Vec::new(),
            dedicated: HashMap::new(),
            device,
            screen: Screen::Home,
            history: Vec::new(),
            report: None,
            checking: false,
            busy: None,
            details: HashMap::new(),
            installed: HashMap::new(),
            chosen: HashMap::new(),
            job: None,
            bg_tasks: Vec::new(),
            job_notice: RefCell::new(String::new()),
            pull: None,
            pending_app: None,
            versions_tested_only: false,
            demo,
            toast: None,
            shizuku: platform::shizuku_state(),
            perms: Perms::default(),
            root_ok: None,
            keystore,
            key_sha256,
            importing_key: false,
            play_email,
            signing_in: false,
            cache_bytes: None,
            safe_top,
            safe_bottom,
            mode: Mode::Play,
            store_results: None,
            caret_epoch: Instant::now(),
            gauge: std::cell::Cell::new((0.0, Instant::now())),
            gauge_epoch: Instant::now(),
            nav_at: Instant::now(),
            nav_dir: 0,
            nav_dir_shown: 0,
            nav_key: String::new(),
            scrolls: RefCell::default(),
            device_scroll: gpui::UniformListScrollHandle::new(),
            app_menu: None,
            chrome: None,
            caret_task: None,
            query: String::new(),
            typing: false,
            input: Input::Search,
            edit_sel: (0, 0),
            edit_synced: String::new(),
            edit_bounds: Rc::default(),
            bundle_input: None,
            catalog_input: None,
            token_input: None,
            settings_query: String::new(),
            checking_catalog: false,
            security: HashMap::new(),
            sec_open: HashSet::new(),
            sec_urls_open: HashSet::new(),
            perm_diffs: HashMap::new(),
            store_offers: HashMap::new(),
            store_drag: None,
            store_rows: Default::default(),
            app_stores_open: Default::default(),
            releases: releases::ReleaseView::default(),
            confirm: None,
            list_requests: Vec::new(),
            listing: None,
            list_failed: HashSet::new(),
            app_tab: AppTab::Patch,
            catalog: HashMap::new(),
            expanded: HashSet::new(),
            open_groups: HashSet::new(),
            adding: HashSet::new(),
            last_edit: None,
            searched_for: String::new(),
            searching: false,
            results: None,
            local_apps: None,
            patch_summary: None,
            device_patched_only: true,
            loading_local: false,
            bulk_requested: HashSet::new(),
            local_icons: RefCell::new(LocalIcons::default()),
            focus,
            _poll: poll,
            _keys: Some(keys),
        };
        for (pkg, file) in demo_icons {
            this.local_icons.borrow_mut().set(&pkg, Some(file));
        }
        this.startup();
        if !this.settings.permissions_seen {
            this.refresh_perms();
            this.screen = Screen::Permissions;
            this.save_settings(|s| s.permissions_seen = true);
        }
        this
    }

    // ── Navigation ──────────────────────────────────────────────────────────

    fn go(&mut self, screen: Screen) {
        self.stop_typing();
        if self.screen != screen {
            // A page opened anew starts at the top.
            self.scrolls.borrow_mut().remove(&format!("{screen:?}"));
            self.nav_dir = 1;
            self.history.push(std::mem::replace(&mut self.screen, screen));
        }
    }

    fn scroll_handle(&self) -> gpui::ScrollHandle {
        self.scrolls.borrow_mut().entry(format!("{:?}", self.screen)).or_default().clone()
    }

    fn switch_tab(&mut self, screen: Screen) {
        self.stop_typing();
        self.history.clear();
        if screen == Screen::Discover {
            self.enter_discover();
        }
        if screen == Screen::Settings {
            self.refresh_perms();
        }
        self.screen = screen;
    }

    /// The GitHub page of the Add tab is on screen.
    fn on_github(&self) -> bool {
        (self.screen == Screen::Discover && self.mode == Mode::GitHub) || matches!(self.screen, Screen::Release(_))
    }

    /// Whether Back has somewhere to go inside the app.
    fn can_go_back(&self) -> bool {
        self.confirm.is_some() || self.app_menu.is_some() || self.typing || !self.history.is_empty() || self.screen != Screen::Home
    }

    fn go_back(&mut self) {
        // Back closes an open dialog first.
        if self.confirm.take().is_some() || self.app_menu.take().is_some() {
            return;
        }
        if self.typing {
            self.stop_typing();
            return;
        }
        self.nav_dir = -1;
        if let Some(prev) = self.history.pop() {
            self.screen = prev;
        } else if self.screen != Screen::Home {
            self.screen = Screen::Home;
        }
    }

    fn on_state(&mut self, st: State) {
        let bundles_before = std::mem::take(&mut self.library.bundles);
        self.play_email = st.account;
        self.settings = st.settings;
        self.library = st.library;
        self.lists = st.lists;
        self.support = st.support;
        self.dedicated.clear();
        for a in self.support.iter().flat_map(|(_, apps)| apps) {
            *self.dedicated.entry(a.package.clone()).or_default() += a.patch_count;
        }
        if self.screen == Screen::Discover {
            self.enter_discover();
        }
        self.list_requests = st.list_requests;
        if self.busy.as_deref().is_some_and(|b| b.starts_with("Preparing")) {
            self.busy = None;
        }
        self.maybe_list();
        // A bundle was added or updated: drop reports of added bundles
        // (rereading the stored ones is cheap).
        if self.library.bundles != bundles_before {
            let added: Vec<String> = self.settings.patch_sources.iter().map(|s| s.repo.clone()).collect();
            self.security.retain(|k, st| !added.contains(k) || matches!(st, SecState::Scanning(_)));
        }
        if let Screen::App(p) = self.screen.clone() {
            self.ensure_security(&p);
        }
    }

    /// Offset and opacity of the page while it comes in after a change of
    /// screen, tab or mode: slides from the side when going forward or back,
    /// rises and fades in otherwise.
    fn transition(&mut self, window: &mut Window) -> (f32, f32, f32) {
        const DURATION: f32 = 0.3;
        let key = format!("{:?}|{:?}|{:?}", self.screen, self.app_tab, self.mode);
        if key != self.nav_key {
            let first = self.nav_key.is_empty();
            self.nav_key = key;
            if !first {
                self.nav_at = Instant::now();
            }
            self.nav_dir_shown = self.nav_dir;
            self.nav_dir = 0;
        }
        let t = (self.nav_at.elapsed().as_secs_f32() / DURATION).min(1.0);
        if t >= 1.0 {
            return (0.0, 0.0, 1.0);
        }
        window.request_animation_frame();
        // Ease out: fast start, soft landing.
        let left = (1.0 - t).powi(3);
        let dir = self.nav_dir_shown as f32;
        let fade = 1.0 - left;
        if dir == 0.0 {
            (0.0, 18.0 * left, 0.2 + 0.8 * fade)
        } else {
            (dir * 56.0 * left, 0.0, 0.15 + 0.85 * fade)
        }
    }

    /// Run `f` (usually opening a page) once the tap ripple had a moment to
    /// show, instead of the tapped card vanishing under the finger.
    fn after_ripple(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Self, &mut Context<Self>) + 'static) {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(140)).await;
            let _ = this.update(cx, |this, cx| {
                f(this, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn toast(&mut self, text: impl Into<String>, error: bool) {
        self.toast = Some((text.into(), error, Instant::now()));
    }

    /// Timer work; returns true when a redraw is needed.
    fn tick(&mut self) -> bool {
        let mut dirty = false;
        if self.listing.is_none() && !self.list_requests.is_empty() {
            self.maybe_list();
        }
        if self.toast.as_ref().is_some_and(|t| t.2.elapsed() > Duration::from_secs(5)) {
            self.toast = None;
            dirty = true;
        }
        // Search Play shortly after typing stops.
        let q = self.query.trim().to_string();
        if self.mode == Mode::Play
            && !q.is_empty()
            && q != self.searched_for
            && self.last_edit.is_some_and(|t| t.elapsed() > Duration::from_millis(700))
        {
            self.run_search();
            dirty = true;
        }
        dirty
    }

    // ── Search / add ────────────────────────────────────────────────────────

    fn enter_discover(&mut self) {
        if self.local_apps.is_none() && !self.loading_local {
            self.loading_local = true;
            std::thread::spawn(|| queue::push(Msg::LocalApps(platform::installed_apps())));
        }
        // Icons + titles for apps with dedicated patches.
        let pkgs: Vec<String> = self.support.iter().flat_map(|(_, a)| a).map(|a| a.package.clone()).collect();
        self.ensure_bulk(pkgs);
    }

    fn ensure_bulk(&mut self, pkgs: Vec<String>) {
        let missing: Vec<String> = pkgs
            .into_iter()
            .filter(|p| !self.details.contains_key(p) && self.bulk_requested.insert(p.clone()))
            .collect();
        if missing.is_empty() {
            return;
        }
        work(&self.engine, move |e| match e.bulk_details(&missing) {
            Ok(list) => Msg::Bulk(list),
            Err(err) => {
                log::warn!("bulk details: {err:#}");
                Msg::Redraw
            }
        });
    }

    fn start_typing(&mut self, input: Input) {
        self.typing = true;
        self.caret_epoch = Instant::now();
        self.input = input;
        let text = self.field_text(input);
        self.edit_sel = (text.len(), text.len());
        gpui_mobile::set_text_edit_callback(Some(Box::new(|e| {
            if let Ok(mut v) = TYPED.lock() {
                v.push(e);
            }
        })));
        let keyboard = match input {
            Input::Bundle | Input::Catalog | Input::ReleaseRepo | Input::Token => gpui_mobile::KeyboardType::URL,
            _ => gpui_mobile::KeyboardType::Default,
        };
        gpui_mobile::edit_text(keyboard, &text, text.len(), text.len());
        self.edit_synced = text;
    }

    /// Starts typing with the caret where the field was tapped.
    fn tap_field(&mut self, input: Input, pos: Point<Pixels>, window: &mut Window) {
        if !(self.typing && self.input == input) {
            self.start_typing(input);
        }
        if input == Input::Token {
            return; // shown masked
        }
        let text = self.field_text(input);
        let Some(b) = self.edit_bounds.borrow().get(&input).copied() else { return };
        let i = if text.is_empty() || pos.x >= b.origin.x + b.size.width {
            text.len()
        } else {
            let style = window.text_style();
            let run = TextRun {
                len: text.len(),
                font: style.font(),
                color: style.color,
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let line = window.text_system().shape_line(text.clone().into(), window.rem_size(), &[run], None);
            line.closest_index_for_x(pos.x - b.origin.x)
        };
        self.edit_sel = (i, i);
        self.caret_epoch = Instant::now();
        gpui_mobile::sync_edit_text(&text, i, i);
    }

    /// Arrow and delete keys from a hardware keyboard.
    fn edit_key(&mut self, key: &str, shift: bool) -> bool {
        let input = self.input;
        let mut text = self.field_text(input);
        let floor = |t: &str, mut i: usize| {
            i = i.min(t.len());
            while !t.is_char_boundary(i) {
                i -= 1;
            }
            i
        };
        let (start, end) = (floor(&text, self.edit_sel.0), floor(&text, self.edit_sel.1));
        let (lo, hi) = (start.min(end), start.max(end));
        let prev = |i: usize| text[..i].chars().next_back().map_or(0, |c| i - c.len_utf8());
        let next = |i: usize| text[i..].chars().next().map_or(text.len(), |c| i + c.len_utf8());
        let (s, e) = match key {
            "left" if !shift && lo != hi => (lo, lo),
            "right" if !shift && lo != hi => (hi, hi),
            "left" => (if shift { start } else { prev(end) }, prev(end)),
            "right" => (if shift { start } else { next(end) }, next(end)),
            "home" | "up" => (if shift { start } else { 0 }, 0),
            "end" | "down" => (if shift { start } else { text.len() }, text.len()),
            "backspace" | "delete" => {
                let range = if lo != hi {
                    lo..hi
                } else if key == "backspace" {
                    prev(lo)..lo
                } else {
                    lo..next(lo)
                };
                let at = range.start;
                let before = text.clone();
                text.replace_range(range, "");
                self.set_field_text(input, text.clone());
                self.field_changed(input, &before);
                (at, at)
            }
            _ => return false,
        };
        self.edit_sel = (s, e);
        self.caret_epoch = Instant::now();
        gpui_mobile::sync_edit_text(&text, s, e);
        self.edit_synced = text;
        true
    }

    /// The text of a field.
    fn field_text(&self, input: Input) -> String {
        match input {
            Input::Search => self.query.clone(),
            Input::Bundle => self.bundle_input.clone().unwrap_or_default(),
            Input::Catalog => self.catalog_input.clone().unwrap_or_default(),
            Input::Token => self.token_input.clone().unwrap_or_default(),
            Input::SettingsSearch => self.settings_query.clone(),
            Input::ReleaseRepo | Input::ReleaseFilter | Input::ReleaseDraft => self.release_text(input).clone(),
        }
    }

    fn set_field_text(&mut self, input: Input, text: String) {
        match input {
            Input::Search => self.query = text,
            Input::Bundle => self.bundle_input = Some(text),
            Input::Catalog => self.catalog_input = Some(text),
            Input::Token => self.token_input = Some(text),
            Input::SettingsSearch => self.settings_query = text,
            Input::ReleaseRepo | Input::ReleaseFilter | Input::ReleaseDraft => *self.release_field_mut(input) = text,
        }
    }

    /// A field's text, with the caret (or selection) while typing in it.
    fn edit_view(&self, input: Input, text: &str) -> Div {
        let typing = self.typing && self.input == input;
        let bounds = self.edit_bounds.clone();
        let probe = canvas(
            move |b, _, _| {
                bounds.borrow_mut().insert(input, b);
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();
        let span = |t: &str| div().flex_none().whitespace_nowrap().text_base().text_color(rgb(TEXT)).child(t.to_string());
        let row = div().relative().flex().flex_row().items_center().min_w(px(0.0)).child(probe);
        if !typing {
            return row.child(span(text));
        }
        let floor = |mut i: usize| {
            i = i.min(text.len());
            while !text.is_char_boundary(i) {
                i -= 1;
            }
            i
        };
        let (s, e) = (floor(self.edit_sel.0), floor(self.edit_sel.1));
        row.when(s > 0, |d| d.child(span(&text[..s])))
            .map(|d| if s == e { d.child(self.caret()) } else { d.child(span(&text[s..e]).bg(tint(ACCENT, 0x55))) })
            .when(e < text.len(), |d| d.child(span(&text[e..])))
    }

    /// Blink period half: on this long, then off this long.
    const CARET_BLINK: Duration = Duration::from_millis(530);

    /// The text caret of the field being typed in, blinking.
    fn caret(&self) -> gpui::Div {
        let phase = self.caret_epoch.elapsed().as_millis() / Self::CARET_BLINK.as_millis();
        let on = phase % 2 == 0;
        // Zero width so it doesn't push the text.
        div().relative().w(px(0.0)).h(px(22.0)).child(
            div().absolute().top_0().left(px(-1.0)).w(px(2.0)).h_full().when(on, |d| d.bg(rgb(ACCENT))),
        )
    }

    /// While typing, redraw when the caret next turns on or off.
    fn schedule_caret(&mut self, cx: &mut Context<Self>) {
        if !self.typing {
            self.caret_task = None;
            return;
        }
        let blink = Self::CARET_BLINK.as_millis() as u64;
        let elapsed = self.caret_epoch.elapsed().as_millis() as u64;
        let wait = Duration::from_millis(blink - elapsed % blink + 5);
        self.caret_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |_, cx| cx.notify());
        }));
    }

    fn stop_typing(&mut self) {
        if self.typing {
            self.typing = false;
            gpui_mobile::set_text_edit_callback(None);
            gpui_mobile::hide_keyboard();
        }
    }

    /// Apply keyboard edits collected since the last frame.
    fn apply_typed(&mut self) {
        let edits: Vec<gpui_mobile::TextEdit> = TYPED.lock().map(|mut v| v.drain(..).collect()).unwrap_or_default();
        if !self.typing {
            return;
        }
        let input = self.input;
        for edit in edits {
            match edit {
                gpui_mobile::TextEdit::Changed { text, start, end } => {
                    // Solid while typing; blinking starts again after a pause.
                    self.caret_epoch = Instant::now();
                    self.edit_sel = (start, end);
                    self.edit_synced = text.clone();
                    let clean = text.replace(['\n', '\r'], "");
                    let before = self.field_text(input);
                    if clean != before {
                        self.set_field_text(input, clean);
                        self.field_changed(input, &before);
                    }
                }
                gpui_mobile::TextEdit::Submit => {
                    self.submit_field(input);
                    return;
                }
            }
        }
        // Send text the app changed to the editor.
        let text = self.field_text(input);
        if self.typing && text != self.edit_synced {
            self.edit_sel = (text.len(), text.len());
            gpui_mobile::sync_edit_text(&text, text.len(), text.len());
            self.edit_synced = text;
        }
    }

    fn field_changed(&mut self, input: Input, before: &str) {
        match input {
            Input::Search => {
                if self.query != before {
                    self.last_edit = Some(Instant::now());
                    if self.query.trim().is_empty() {
                        self.results = None;
                        self.searched_for.clear();
                    }
                }
            }
            Input::ReleaseRepo | Input::ReleaseFilter | Input::ReleaseDraft => self.release_text_changed(),
            _ => {}
        }
    }

    /// Enter or the keyboard's action key in a field.
    fn submit_field(&mut self, input: Input) {
        match input {
            Input::Search => self.submit_search(),
            Input::Bundle => self.submit_bundle(),
            Input::Catalog => self.submit_catalog(),
            Input::Token => self.submit_token(),
            Input::SettingsSearch => self.stop_typing(),
            Input::ReleaseDraft => self.save_release_draft(),
            Input::ReleaseRepo | Input::ReleaseFilter => self.submit_release(),
        }
    }

    fn submit_bundle(&mut self) {
        self.stop_typing();
        let Some(text) = self.bundle_input.clone().map(|t| t.trim().to_string()).filter(|t| !t.is_empty()) else {
            return;
        };
        self.busy = Some("Adding patch bundle…".into());
        work(&self.engine, move |e| match e.add_source(&text) {
            Ok(src) => {
                queue::push(snapshot(e));
                queue::push(Msg::Java(serde_json::json!({"type": "_bundleAdded"})));
                Msg::Info(format!("Added {}", src.name))
            }
            Err(err) => Msg::Error(format!("{err:#}")),
        });
    }

    fn submit_token(&mut self) {
        self.stop_typing();
        let Some(token) = self.token_input.take() else { return };
        let token = Some(token.trim().to_string()).filter(|t| !t.is_empty());
        let set = token.is_some();
        self.save_settings(move |s| s.github_token = token);
        self.toast(if set { "GitHub token saved" } else { "GitHub token removed" }, false);
    }

    /// Settings row for the GitHub token, and its field while editing.
    fn token_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let has = self.settings.github_token.as_deref().is_some_and(|t| !t.trim().is_empty());
        let Some(text) = &self.token_input else {
            return row(
                "gh-token",
                "GitHub token",
                if has {
                    "Set: 5000 requests an hour, and your private repositories load"
                } else {
                    "Optional. Raises GitHub's limit of 60 requests an hour, and lets bundles from your private repositories load"
                },
                value_text(if has { "Change" } else { "Add" }),
                cx.listener(|this, _, _, cx| {
                    this.token_input = Some(String::new());
                    this.start_typing(Input::Token);
                    cx.notify();
                }),
            );
        };
        let typing = self.typing && self.input == Input::Token;
        // Never show the token itself.
        let shown = match text.len() {
            0 => String::new(),
            n if n <= 4 => "•".repeat(n),
            n => format!("{}{}", &text[..4], "•".repeat((n - 4).min(24))),
        };
        let field_text: AnyElement = if text.is_empty() && !typing {
            div().flex_1().min_w(px(0.0)).text_base().text_color(rgb(MUTED)).child("ghp_… or github_pat_…").into_any_element()
        } else {
            div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_row()
                .items_center()
                .overflow_hidden()
                .child(div().text_base().text_color(rgb(TEXT)).child(shown))
                .when(typing, |d| d.child(self.caret()))
                .into_any_element()
        };
        div()
            .flex()
            .flex_col()
            .gap_3()
            .py_3()
            .child(div().text_base().text_color(rgb(TEXT)).child("GitHub token"))
            .child(
                div()
                    .id("token-field")
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_3()
                    .h(px(52.0))
                    .px_4()
                    .rounded(px(16.0))
                    .bg(rgb(SURFACE_HI))
                    .when(typing, |d| d.border_2().border_color(rgb(ACCENT)))
                    .child(icon("shield", 20.0, SUBTEXT))
                    .child(field_text)
                    .child(ink(16.0))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.start_typing(Input::Token);
                        cx.notify();
                    })),
            )
            .child(small(
                "A fine-grained token with no permissions is enough (github.com → Settings → Developer settings → Personal access tokens). It stays on this phone and is only sent to api.github.com.",
                MUTED,
            ))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap_2()
                    .child(button("token-cancel", "Cancel", false, cx.listener(|this, _, _, cx| {
                        this.stop_typing();
                        this.token_input = None;
                        cx.notify();
                    })).flex_1())
                    .when(has, |d| {
                        d.child(button("token-remove", "Remove", false, cx.listener(|this, _, _, cx| {
                            this.token_input = Some(String::new());
                            this.submit_token();
                            cx.notify();
                        })).flex_1())
                    })
                    .child(button("token-save", "Save", true, cx.listener(|this, _, _, cx| {
                        this.submit_token();
                        cx.notify();
                    })).flex_1()),
            )
            .into_any_element()
    }

    fn submit_catalog(&mut self) {
        self.stop_typing();
        let Some(text) = self.catalog_input.clone().map(|t| t.trim().to_string()).filter(|t| !t.is_empty()) else {
            return;
        };
        self.checking_catalog = true;
        std::thread::spawn(move || {
            let r = mp_github::catalog::probe(&text).map_err(|e| format!("{e:#}"));
            queue::push(Msg::Java(match r {
                Ok(c) => serde_json::json!({ "type": "_catalogChecked", "catalog": c }),
                Err(e) => serde_json::json!({ "type": "_catalogChecked", "error": e }),
            }));
        });
    }

    /// Catalogs changed: what was loaded from the old set is stale.
    fn catalogs_changed(&mut self, change: impl FnOnce(&mut Vec<mp_core::settings::BundleCatalog>) + Send + 'static) {
        self.save_settings(move |s| change(&mut s.catalogs));
        self.catalog.clear();
        if let Screen::App(pkg) = self.screen.clone() {
            self.load_details(&pkg);
        }
    }

    /// Read the patch list of the next bundle that came without one.
    fn maybe_list(&mut self) {
        let job_active = self.job.as_ref().is_some_and(|j| matches!(j.stage, Stage::Preparing | Stage::Patching));
        if self.listing.is_some() || job_active {
            return;
        }
        let failed = &self.list_failed;
        let Some(req) = self.list_requests.iter().find(|r| !failed.contains(r["source"].as_str().unwrap_or_default())).cloned() else {
            return;
        };
        let src = req["source"].as_str().unwrap_or_default().to_string();
        self.busy = Some("Reading patches…".into());
        self.listing = Some(src);
        platform::start_patcher(&req.to_string());
    }

    fn submit_search(&mut self) {
        self.stop_typing();
        if self.mode == Mode::Play && !self.query.trim().is_empty() {
            self.run_search();
        }
    }

    fn run_search(&mut self) {
        let q = self.query.trim().to_string();
        if q.is_empty() || (q == self.searched_for && self.results.is_some()) {
            return;
        }
        self.searched_for = q.clone();
        let stores = self.enabled_stores_global();
        if stores.contains(&mp_core::settings::Store::GooglePlay) {
            self.searching = true;
            let q = q.clone();
            work(&self.engine, move |e| {
                let r = e.search_play(&q).map_err(|err| format!("{err:#}"));
                Msg::Search(q, r)
            });
        } else {
            self.searching = false;
            self.results = Some(Ok(Vec::new()));
        }
        let searchable: Vec<_> = stores.into_iter().filter(|s| mp_engine::mp_stores::can_search(*s)).collect();
        if searchable.is_empty() {
            self.store_results = None;
            return;
        }
        self.store_results = Some((q.clone(), None));
        std::thread::spawn(move || {
            let handles: Vec<_> = searchable
                .into_iter()
                .map(|s| {
                    let q = q.clone();
                    std::thread::spawn(move || mp_engine::mp_stores::search(s, &q).unwrap_or_else(|e| {
                        log::warn!("{} search: {e:#}", s.name());
                        Vec::new()
                    }))
                })
                .collect();
            let found: Vec<_> = handles.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect();
            queue::push(Msg::Java(serde_json::json!({ "type": "_storeSearch", "query": q, "found": found })));
        });
    }

    fn add_and_open(&mut self, pkg: &str, label: &str, icon_url: Option<String>) {
        if self.library.app(pkg).is_none() {
            let mut app = mp_core::library::ManagedApp::new(pkg, label);
            app.icon_url = icon_url.clone();
            self.library.upsert_app(app);
            let (p, l) = (pkg.to_string(), label.to_string());
            work(&self.engine, move |e| match e.add_app(&p, &l, icon_url) {
                Ok(()) => snapshot(e),
                Err(err) => Msg::Error(format!("{err:#}")),
            });
        }
        self.load_details(pkg);
        self.go(Screen::App(pkg.to_string()));
    }

    // ── Background operations ───────────────────────────────────────────────

    /// First run: fetch missing patch bundles, then check for updates.
    fn startup(&mut self) {
        if self.demo {
            self.report = Some(demo::report());
            self.demo_tasks();
            return;
        }
        self.busy = Some("Preparing patches…".into());
        work(&self.engine, |e| {
            for src in e.enabled_sources() {
                if e.bundle_path(&src.repo).is_none() {
                    if let Err(err) = e.update_bundle(&src, |_, _| {}) {
                        queue::push(Msg::Error(format!("{}: {err:#}", src.repo)));
                    }
                }
            }
            snapshot(e)
        });
        self.check();
    }

    fn check(&mut self) {
        if self.checking || self.demo {
            return;
        }
        self.checking = true;
        work(&self.engine, |e| {
            let report = e.check(&|pkg| platform::package_info(pkg));
            queue::push(snapshot(e));
            Msg::Report(report)
        });
    }

    fn update_bundles(&mut self) {
        self.busy = Some("Updating patches…".into());
        work(&self.engine, |e| {
            for src in e.enabled_sources() {
                if let Err(err) = e.update_bundle(&src, |d, t| {
                    queue::push(Msg::Progress { label: format!("Patches {}", src.name), done: d, total: t })
                }) {
                    return Msg::Error(format!("{}: {err:#}", src.repo));
                }
            }
            queue::push(snapshot(e));
            Msg::Info("Patches updated".into())
        });
    }

    fn load_details(&mut self, pkg: &str) {
        let page = pkg.to_string();
        if !matches!(&self.screen, Screen::App(p) if p == pkg) {
            self.app_tab = AppTab::Patch;
        }
        self.installed.insert(pkg.to_string(), platform::package_info(pkg));
        let pkg = self.base(pkg).to_string();
        let pkg = pkg.as_str();
        if !matches!(self.catalog.get(pkg), Some(Ok(_))) {
            let p = pkg.to_string();
            self.catalog.remove(pkg);
            let catalogs = self.settings.catalogs.clone();
            std::thread::spawn(move || {
                let r = mp_github::catalog::for_package(&p, &catalogs).map_err(|e| format!("{e:#}"));
                queue::push(Msg::Catalog(p, r));
            });
        }
        let pkg = pkg.to_string();
        self.installed.insert(pkg.clone(), platform::package_info(&pkg));
        // Scan the bundles before anyone patches (stored reports are reused).
        self.ensure_security(&pkg);
        self.ensure_store_offers(&page);
        work(&self.engine, move |e| {
            let r = e.app_details(&pkg).map_err(|err| format!("{err:#}"));
            Msg::AppDetails(pkg, r)
        });
    }

    fn save_settings(&mut self, change: impl FnOnce(&mut Settings) + Send + 'static) {
        change(&mut self.settings);
        let new = self.settings.clone();
        platform::schedule_checks(new.check_interval_hours, new.wifi_only);
        work(&self.engine, move |e| {
            e.settings = new;
            match e.save_settings() {
                Ok(()) => snapshot(e),
                Err(err) => Msg::Error(format!("Saving settings: {err:#}")),
            }
        });
    }

    /// Switch a patch on/off. Only differences from the version's defaults
    /// are stored, so a different app version still gets its own defaults.
    fn toggle_patch(&mut self, pkg: &str, source: &str, name: &str) {
        let version = self.target_version(pkg);
        let on = !has_patch(&self.selection(pkg), source, name);
        self.set_patches(pkg, version.as_deref(), &[(source.to_string(), name.to_string(), on)]);
    }

    /// Turns a bundle's patches on, off, or (`None`) back to defaults.
    fn set_group(&mut self, pkg: &str, source: &str, names: &[String], on: Option<bool>) {
        let version = self.target_version(pkg);
        match on {
            Some(on) => {
                let changes: Vec<(String, String, bool)> =
                    names.iter().map(|n| (source.to_string(), n.clone(), on)).collect();
                self.set_patches(pkg, version.as_deref(), &changes);
            }
            None => {
                // Toggles are stored as differences from the defaults.
                if let Some(t) = self.library.app_mut(pkg).and_then(|a| a.patch_toggles.get_mut(source)) {
                    t.retain(|n, _| !names.contains(n));
                }
                self.set_patches(pkg, version.as_deref(), &[]);
            }
        }
    }

    /// Turn the failed patches off and run the job again.
    fn retry_without(&mut self, pkg: &str, source: Source, failed: &[String]) {
        let version = source_version(&source);
        let sel = effective_selection(self.library.app(pkg), pkg, version.as_deref(), &self.lists);
        let changes: Vec<(String, String, bool)> = failed
            .iter()
            .filter_map(|name| sel.iter().find(|(_, n)| n.contains(name)).map(|(s, _)| (s.clone(), name.clone(), false)))
            .collect();
        self.set_patches(pkg, version.as_deref(), &changes);
        self.start_job(pkg, source);
    }

    /// Store patch on/off changes (source, patch, on) as differences from
    /// the defaults of `version`.
    fn set_patches(&mut self, pkg: &str, version: Option<&str>, changes: &[(String, String, bool)]) {
        let defaults = default_selection(self.base(pkg), version, &self.lists);
        let Some(app) = self.library.app_mut(pkg) else { return };
        for (source, name, on) in changes {
            let t = app.patch_toggles.entry(source.clone()).or_default();
            if *on == has_patch(&defaults, source, name) {
                t.remove(name);
            } else {
                t.insert(name.clone(), *on);
            }
        }
        app.patch_toggles.retain(|_, t| !t.is_empty());
        app.selections.clear();
        app.selected_patches = None;
        let toggles = app.patch_toggles.clone();
        let pkg = pkg.to_string();
        work(&self.engine, move |e| {
            if let Some(app) = e.library.app_mut(&pkg) {
                app.patch_toggles = toggles;
                app.selections.clear();
                app.selected_patches = None;
            }
            match e.save_library() {
                Ok(()) => snapshot(e),
                Err(err) => Msg::Error(format!("{err:#}")),
            }
        });
    }

    /// The version the app page would patch (the chosen or first source).
    fn target_version(&self, pkg: &str) -> Option<String> {
        let src = self.chosen.get(pkg).cloned().or_else(|| self.sources_for(pkg).into_iter().next().map(|s| s.0))?;
        source_version(&src)
    }

    fn start_self_update(&mut self) {
        let Some((release, version)) = self.report.as_ref().and_then(|r| r.self_update.clone()) else { return };
        self.busy = Some(format!("Downloading Yamako {version}…"));
        work(&self.engine, move |e| {
            match e.download_self_update(&release, |d, t| {
                queue::push(Msg::Progress { label: "Yamako update".into(), done: d, total: t })
            }) {
                Ok(path) => Msg::SelfUpdateReady(path.to_string_lossy().into_owned()),
                Err(err) => Msg::Error(format!("Self-update: {err:#}")),
            }
        });
    }

    fn install_method(&self) -> &'static str {
        match self.settings.install_method {
            InstallMethod::PackageInstaller => "package_installer",
            InstallMethod::Shizuku => "shizuku",
            InstallMethod::Root => "root",
        }
    }

    // ── Patches of an app ───────────────────────────────────────────────────

    fn dedicated_count(&self, pkg: &str) -> Option<usize> {
        let pkg = self.base(pkg);
        self.dedicated.get(pkg).copied().filter(|n| *n > 0)
    }

    fn selection(&self, pkg: &str) -> Selection {
        let version = self.target_version(pkg);
        effective_selection(self.library.app(pkg), pkg, version.as_deref(), &self.lists)
    }

    /// Per bundle: source, display name, version, offered patches, selected names.
    fn patch_groups(&self, pkg: &str) -> Vec<(String, String, String, Vec<PatchMeta>, BTreeSet<String>)> {
        let sel = self.selection(pkg);
        let version = self.target_version(pkg);
        self.lists
            .iter()
            .map(|(src, list)| {
                let name = self
                    .settings
                    .patch_sources
                    .iter()
                    .find(|s| &s.repo == src)
                    .map(|s| s.name.clone())
                    .unwrap_or_else(|| src.clone());
                let offered: Vec<PatchMeta> = list.for_version(self.base(pkg), version.as_deref()).into_iter().cloned().collect();
                let chosen: BTreeSet<String> = sel
                    .iter()
                    .find(|(s, _)| s == src)
                    .map(|(_, n)| n.iter().cloned().collect())
                    .unwrap_or_default();
                (src.clone(), name, list.version.clone(), offered, chosen)
            })
            .filter(|g| !g.3.is_empty())
            .collect::<Vec<_>>()
            .into_iter()
            .fold(Vec::new(), |mut acc, g| {
                if is_official(&g.0) {
                    acc.insert(0, g);
                } else {
                    acc.push(g);
                }
                acc
            })
    }

    // ── Patch job ───────────────────────────────────────────────────────────

    fn start_job(&mut self, pkg: &str, source: Source) {
        if self.job.as_ref().is_some_and(|j| matches!(j.stage, Stage::Preparing | Stage::Patching | Stage::Installing)) {
            self.toast("A job is already running", true);
            return;
        }
        if self.listing.is_some() {
            self.toast("Still reading a patch bundle, try again in a moment", true);
            return;
        }
        let version = source_version(&source);
        let selection = effective_selection(self.library.app(pkg), pkg, version.as_deref(), &self.lists);
        if selection.iter().all(|(_, n)| n.is_empty()) {
            self.toast("Select at least one patch", true);
            return;
        }
        let label = self.app_label(pkg);
        let version_name = version.clone().unwrap_or_default();
        let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.job = Some(Job {
            package: pkg.to_string(),
            label,
            version_name: version_name.clone(),
            stage: Stage::Preparing,
            step: "Downloading".into(),
            progress: None,
            patches_done: 0,
            patches_failed: 0,
            output: None,
            log: Vec::new(),
            source: source.clone(),
            failed_patches: Vec::new(),
            skipped: Vec::new(),
            causes: String::new(),
            cancel: cancel.clone(),
            inputs: Vec::new(),
            perm_diff: None,
            phase: String::new(),
            patches_requested: selection.iter().map(|(_, n)| n.len()).sum(),
        });
        self.gauge.set((0.0, Instant::now()));
        self.go(Screen::Job);
        let pkg = pkg.to_string();
        // Background tasks run on separate threads: hand over the current
        // patch choices instead of relying on an earlier save having run.
        let toggles = self.library.app(&pkg).map(|a| a.patch_toggles.clone());
        let installed_signer = self.installed_signer(&pkg);
        let verify = self.settings.verify_store_signatures;
        let cancelled = || Msg::Java(serde_json::json!({ "type": "cancelled" }));
        work(&self.engine, move |e| {
            if let (Some(t), Some(app)) = (toggles, e.library.app_mut(&pkg)) {
                app.patch_toggles = t;
            }
            let inputs = match source {
                Source::Play { version_code, .. } => {
                    let progress = |d, t| {
                        queue::push(Msg::Progress { label: "Downloading from Google Play".into(), done: d, total: t })
                    };
                    match e.download_from_play(&pkg, version_code, progress, &cancel) {
                        Ok(files) => {
                            stores::learn_play_signer(e, &pkg, &files);
                            files
                        }
                        Err(_) if cancel.load(std::sync::atomic::Ordering::Relaxed) => return cancelled(),
                        Err(err) => return Msg::Error(format!("Download: {err:#}")),
                    }
                }
                Source::Store { offer } if offer.store.is_web() => {
                    // The browser page downloads it; "webDownload" events go on.
                    let dir = e.store_dir(&offer);
                    let _ = std::fs::create_dir_all(&dir);
                    let name = offer.file_name();
                    let name = name.rsplit_once('.').map(|(n, _)| n.to_string()).unwrap_or(name);
                    platform::web_download(&serde_json::json!({
                        "id": format!("{pkg}-{}", mp_engine::now()),
                        "url": offer.page.clone().unwrap_or_default(),
                        "dir": dir.to_string_lossy(),
                        "name": name,
                        "store": mp_engine::mp_stores::store_id(offer.store),
                        "title": format!("{} · {}", offer.store.name(), offer.version_name),
                        "abis": mp_engine::mp_stores::device_abis(),
                    }));
                    return Msg::Java(serde_json::json!({ "type": "_noop" }));
                }
                Source::Store { offer } => {
                    let label = format!("Downloading from {}", offer.store.name());
                    let progress = |d, t| queue::push(Msg::Progress { label: label.clone(), done: d, total: t });
                    let files = match e.download_from_store(&offer, progress, &cancel) {
                        Ok(files) => files,
                        Err(_) if cancel.load(std::sync::atomic::Ordering::Relaxed) => return cancelled(),
                        Err(err) => return Msg::Error(format!("Download from {}: {err:#}", offer.store.name())),
                    };
                    if let Err(msg) = stores::verify_store_files(e, &pkg, &offer, &files, installed_signer, verify) {
                        return msg;
                    }
                    files
                }
                Source::Installed { apks, .. } => apks.into_iter().map(Into::into).collect(),
                Source::File { path, .. } => vec![path.into()],
            };
            if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                return cancelled();
            }
            ready_to_patch(e, &pkg, version, version_name, &inputs)
        });
    }

    /// A browser-page download finished: check the file, then patch.
    fn continue_store_job(&mut self, offer: mp_engine::mp_stores::Offer, files: Vec<std::path::PathBuf>) {
        let Some(job) = &self.job else { return };
        let pkg = job.package.clone();
        let version = source_version(&job.source);
        let version_name = job.version_name.clone();
        let installed_signer = self.installed_signer(&pkg);
        let verify = self.settings.verify_store_signatures;
        work(&self.engine, move |e| {
            if let Err(msg) = stores::verify_store_files(e, &pkg, &offer, &files, installed_signer, verify) {
                return msg;
            }
            ready_to_patch(e, &pkg, version, version_name, &files)
        });
    }

    fn install_job_output(&mut self) {
        let method = self.install_method();
        let Some(job) = &mut self.job else { return };
        let Some(out) = job.output.clone() else { return };
        if method == "package_installer" && !platform::can_request_installs() {
            platform::open_install_permission_settings();
            job.stage = Stage::WaitingUser;
            job.step = "Allow Yamako to install apps, then tap Install".into();
            return;
        }
        job.stage = Stage::Installing;
        job.step = "Installing".into();
        platform::install(method, &out, &job.package);
    }

    /// Stop the running job: the download (at its next chunk) or the patcher.
    fn cancel_job(&mut self, cx: &mut Context<Self>) {
        let Some(job) = &mut self.job else { return };
        job.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        if job.stage == Stage::Patching {
            platform::cancel_patcher(); // reports back as "cancelled"
        } else {
            self.fail_job("Cancelled".into());
        }
        cx.notify();
    }

    fn fail_job(&mut self, error: String) {
        if let Some(job) = &mut self.job {
            if matches!(&job.stage, Stage::Failed(e) if e == "Cancelled") {
                return; // already shown
            }
            job.log.push(error.clone());
            // Details are in the log; say plainly which patches broke.
            // Java's "most patches failed" message already names the cause.
            let error = if job.failed_patches.is_empty() || error.contains("nothing was installed") {
                error
            } else {
                const SHOWN: usize = 8;
                let n = job.failed_patches.len();
                let mut list = job.failed_patches.iter().take(SHOWN).cloned().collect::<Vec<_>>().join("\n• ");
                if n > SHOWN {
                    list.push_str(&format!("\n• and {} more", n - SHOWN));
                }
                format!(
                    "{} patch{} didn't work on {} {}. The app likely changed in a way the bundle doesn't handle yet (its patches were tested on other versions):\n• {}",
                    n,
                    if n == 1 { "" } else { "es" },
                    job.label,
                    job.version_name,
                    list,
                )
            };
            job.stage = Stage::Failed(error);
        } else {
            self.toast(error, true);
        }
    }

    // ── Message handling ────────────────────────────────────────────────────

    fn handle(&mut self, msg: Msg, _cx: &mut Context<Self>) {
        match msg {
            Msg::Report(r) => {
                self.checking = false;
                for e in &r.errors {
                    log::warn!("check: {e}");
                }
                for a in &r.apps {
                    if let Some(p) = &a.play {
                        self.details.entry(a.package.clone()).or_insert_with(|| Ok(p.clone()));
                    }
                }
                let auto = self.settings.self_update_auto && r.self_update.is_some();
                self.report = Some(r);
                if auto {
                    self.start_self_update();
                }
            }
            Msg::CheckFailed(e) => {
                self.checking = false;
                self.toast(e, true);
            }
            Msg::BundlesReady(_) | Msg::Redraw => {}
            Msg::State(st) => self.on_state(*st),
            Msg::AppDetails(pkg, r) => {
                self.details.insert(pkg, r);
            }
            Msg::Catalog(pkg, r) => {
                self.catalog.insert(pkg.clone(), r);
                if self.app_tab == AppTab::Security && matches!(&self.screen, Screen::App(p) if self.base(p) == pkg) {
                    if let Screen::App(p) = self.screen.clone() {
                        self.ensure_security(&p);
                    }
                }
            }
            Msg::Bulk(list) => {
                for a in list {
                    self.details.insert(a.package.clone(), Ok(a));
                }
            }
            Msg::Search(q, r) => {
                if q == self.searched_for {
                    self.searching = false;
                    if let Ok(list) = &r {
                        for a in list {
                            self.details.entry(a.package.clone()).or_insert_with(|| Ok(a.clone()));
                        }
                    }
                    self.results = Some(r);
                }
            }
            Msg::LocalApps(apps) => {
                self.loading_local = false;
                {
                    let mut icons = self.local_icons.borrow_mut();
                    for a in &apps {
                        icons.set(&a.package, a.icon.clone().map(PathBuf::from));
                    }
                }
                let pkgs: Vec<String> = apps.iter().map(|a| a.package.clone()).collect();
                self.local_apps = Some(apps);
                let catalogs = self.settings.catalogs.clone();
                std::thread::spawn(move || load_patch_summary(pkgs, catalogs));
            }
            Msg::Progress { .. } if self.job.as_ref().is_some_and(|j| j.cancelled()) => {}
            Msg::Progress { label, done, total } => {
                if let Some(job) = self.job.as_mut().filter(|j| j.stage == Stage::Preparing) {
                    job.step = label;
                    job.progress = Some((done, total));
                } else {
                    let pct = if total > 0 { done * 100 / total } else { 0 };
                    self.busy = Some(format!("{label} {pct}%"));
                }
            }
            Msg::ReadyToPatch { request, output, version_name } => {
                if let Some(job) = self.job.as_mut().filter(|j| !j.cancelled()) {
                    job.stage = Stage::Patching;
                    job.step = "Starting patcher".into();
                    job.progress = None;
                    job.output = Some(output);
                    job.version_name = version_name;
                    job.inputs = request["inputs"].as_array().into_iter().flatten().filter_map(|p| p.as_str().map(str::to_string)).collect();
                    job.perm_diff = None;
                    platform::start_patcher(&request.to_string());
                }
            }
            Msg::SelfUpdateReady(path) => {
                self.busy = None;
                platform::install(self.install_method(), &path, SELF_PACKAGE);
            }
            Msg::Error(e) => {
                self.busy = None;
                self.adding.clear();
                if self.job.as_ref().is_some_and(|j| j.stage == Stage::Preparing) {
                    self.fail_job(e);
                } else {
                    self.toast(e, true);
                }
            }
            Msg::Info(i) => {
                self.busy = None;
                self.toast(i, false);
                self.check();
            }
            Msg::Java(v) => self.handle_java(v),
        }
    }

    fn handle_java(&mut self, v: serde_json::Value) {
        let s = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or_default().to_string();
        match s("type").as_str() {
            "releaseAppsChanged" | "releaseAction" | "releaseInstall" => self.release_event(&v),
            "_security" | "_securityProgress" => self.on_security_event(&v),
            "shareFailed" => self.toast(format!("Couldn't share: {}", s("error")), true),
            "_permStored" => {
                let diff = serde_json::from_value(v["diff"].clone()).ok();
                self.perm_diffs.insert(s("package"), diff);
            }
            "_catalogChecked" => {
                self.checking_catalog = false;
                if let Some(e) = v["error"].as_str() {
                    self.toast(e.to_string(), true);
                } else if let Ok(c) = serde_json::from_value::<mp_core::settings::BundleCatalog>(v["catalog"].clone()) {
                    if self.settings.catalogs.iter().any(|x| x.url.eq_ignore_ascii_case(&c.url)) {
                        self.toast(format!("{} is already in the list", c.name), true);
                    } else {
                        self.catalog_input = None;
                        self.toast(format!("Added {}", c.name), false);
                        self.catalogs_changed(move |list| list.push(c));
                    }
                }
            }
            "_bundleAdded" => {
                self.bundle_input = None;
                self.adding.clear();
                // Added from a patch link: go on to the app.
                if let Some(pkg) = self.pending_app.take() {
                    self.switch_tab(Screen::Home);
                    self.load_details(&pkg);
                    self.go(Screen::App(pkg));
                }
            }
            "patches" => {
                let src = s("source");
                let list = v["list"].clone();
                self.listing = None;
                self.busy = None;
                work(&self.engine, move |e| match e.save_generated_list(&src, list) {
                    Ok(()) => snapshot(e),
                    Err(err) => Msg::Error(format!("{src}: {err:#}")),
                });
            }
            "failed" | "cancelled" if self.listing.is_some() && !self.job.as_ref().is_some_and(|j| j.stage == Stage::Patching) => {
                let src = self.listing.take().unwrap_or_default();
                self.busy = None;
                self.list_failed.insert(src.clone());
                self.toast(format!("Couldn't read the patches of {src}: {}", s("error")), true);
                self.maybe_list();
            }
            "step" | "progress" | "patch" | "log" if self.listing.is_some() => {}
            "step" => {
                if let Some(job) = &mut self.job {
                    job.step = s("label");
                    job.phase = s("id");
                    job.progress = None;
                }
            }
            "progress" => {
                if let Some(job) = &mut self.job {
                    job.progress = Some((v["done"].as_u64().unwrap_or(0), v["total"].as_u64().unwrap_or(0)));
                    job.step = format!("Patching: {}", s("task").to_lowercase().replace('_', " "));
                }
            }
            "patch" => {
                if let Some(job) = &mut self.job {
                    match s("state").as_str() {
                        "done" => job.patches_done += 1,
                        "failed" => {
                            job.patches_failed += 1;
                            let name = s("name");
                            if name != "null" && !job.failed_patches.contains(&name) {
                                job.failed_patches.push(name);
                            }
                            job.log.push(format!("✗ {}", s("name")));
                            // First lines of the trace, and its innermost "Caused by".
                            let err = s("error");
                            let mut lines: Vec<&str> = err.lines().take(2).collect();
                            if let Some(cause) = err.lines().filter(|l| l.starts_with("Caused by:")).last() {
                                lines.push(cause);
                            }
                            for l in lines {
                                job.log.push(format!("   {}", l.trim()));
                            }
                        }
                        _ => job.step = format!("Applying {}", s("name")),
                    }
                }
            }
            "log" => {
                if let Some(job) = &mut self.job {
                    job.log.push(s("msg"));
                    if job.log.len() > 200 {
                        job.log.remove(0);
                    }
                }
            }
            "retry" => {
                // Java skips the failed patches and patches again from scratch.
                if let Some(job) = &mut self.job {
                    for n in v["skipped"].as_array().into_iter().flatten().filter_map(|n| n.as_str()) {
                        if !job.skipped.iter().any(|x| x == n) {
                            job.skipped.push(n.to_string());
                        }
                    }
                    job.patches_done = 0;
                    job.patches_failed = 0;
                    job.failed_patches.clear();
                    job.progress = None;
                    job.log.push(format!("Skipping {} patch(es) that don't work on this version, patching again", job.skipped.len()));
                }
            }
            "finished" => {
                if let Some(job) = &mut self.job {
                    job.output = Some(s("output"));
                    job.causes = s("causes");
                    job.failed_patches.clear();
                }
                if self.key_sha256.is_none() {
                    // The first patch creates the keystore.
                    self.key_sha256 = key_fingerprint(&self.keystore, &self.settings);
                }
                self.check_job_permissions();
            }
            "_permDiff" => self.on_perm_diff(&v),
            "_storeOffers" => self.on_store_offers(&v),
            "_storeSearch" => {
                let q = s("query");
                if self.store_results.as_ref().is_some_and(|(sq, _)| *sq == q) {
                    let found = serde_json::from_value(v["found"].clone()).unwrap_or_default();
                    self.store_results = Some((q, Some(found)));
                }
            }
            "webDownload" => self.on_web_download(&v),
            "_jobLog" => {
                if let Some(job) = &mut self.job {
                    job.log.push(s("line"));
                }
            }
            "failed" => self.fail_job(s("error")),
            "cancelled" => self.fail_job("Cancelled".into()),
            "install" => self.on_install(&v),
            "back" => {
                if self.can_go_back() {
                    self.go_back();
                } else {
                    platform::leave_app();
                }
            }
            "shizuku" => self.shizuku = s("state"),
            "root" => self.root_ok = v["ok"].as_bool(),
            // The background job wrote library.json / settings.json.
            "libraryChanged" | "resumed" => {
                if self.on_github() {
                    self.refresh_release_apps();
                }
                if matches!(self.screen, Screen::Permissions | Screen::Settings | Screen::SettingsPage(_)) {
                    self.refresh_perms();
                }
                work(&self.engine, |e| {
                    e.reload_from_disk();
                    snapshot(e)
                });
            }
            // yamako://add/<GitHub link>, from a button on a website.
            "link" => self.open_link(&s("url")),
            "tasks" => self.on_tasks(&v),
            "_openTasks" => self.open_tasks(&s("target")),
            "_openApp" => {
                let pkg = s("package");
                self.load_details(&pkg);
                self.go(Screen::App(pkg));
            }
            "_patchSummary" => {
                self.patch_summary = serde_json::from_value(v["data"].clone()).ok();
            }
            "_cacheSize" => self.cache_bytes = v["bytes"].as_u64(),
            "googleLogin" => {
                if v["cancelled"].as_bool() == Some(true) {
                    self.signing_in = false;
                } else if let Some(e) = v["error"].as_str() {
                    self.signing_in = false;
                    self.toast(e.to_string(), true);
                } else {
                    let (email, token) = (s("email"), s("token"));
                    self.signing_in = true;
                    work(&self.engine, move |e| match e.login_google(&email, &token) {
                        Ok(()) => {
                            queue::push(snapshot(e));
                            Msg::Java(serde_json::json!({ "type": "_signedIn", "email": email }))
                        }
                        Err(err) => Msg::Java(serde_json::json!({
                            "type": "_signedIn", "error": format!("Google sign-in failed: {err:#}"),
                        })),
                    });
                }
            }
            "_signedIn" => {
                self.signing_in = false;
                if let Some(e) = v["error"].as_str() {
                    self.toast(e.to_string(), true);
                } else {
                    self.toast(format!("Signed in as {}. Play downloads use your account now.", s("email")), false);
                }
            }
            "keystoreImported" => {
                self.importing_key = false;
                if v["cancelled"].as_bool() == Some(true) {
                } else if let Some(e) = v["error"].as_str() {
                    self.toast(e.to_string(), true);
                } else {
                    let (alias, password) = (s("alias"), s("password"));
                    self.save_settings(move |st| {
                        st.signing_alias = Some(alias);
                        st.signing_password = Some(password);
                    });
                    self.key_sha256 = v["sha256"].as_str().map(str::to_string);
                    self.toast("Signing key imported. Apps patched with it update over each other.", false);
                }
            }
            _ => {}
        }
    }

    fn on_install(&mut self, v: &serde_json::Value) {
        let pkg = v["package"].as_str().unwrap_or_default().to_string();
        if pkg == SELF_PACKAGE {
            if v["ok"].as_bool() == Some(false) {
                self.toast(format!("Update failed: {}", v["message"].as_str().unwrap_or("")), true);
            }
            return;
        }
        let Some(job) = self.job.as_mut().filter(|j| j.package == pkg) else { return };
        if v["pending"].as_bool() == Some(true) {
            job.stage = Stage::WaitingUser;
            job.step = "Confirm the install in the system dialog".into();
            return;
        }
        if v["ok"].as_bool() == Some(true) {
            job.stage = Stage::Done;
            job.step = "Installed".into();
            let (pkg, version) = (job.package.clone(), job.version_name.clone());
            let skipped = job.skipped.clone();
            let mut patches = effective_selection(
                self.library.app(&pkg),
                &pkg,
                Some(version.as_str()).filter(|v| !v.is_empty()),
                &self.lists,
            );
            for (_, names) in &mut patches {
                names.retain(|n| !skipped.contains(n));
            }
            self.local_icons.borrow_mut().forget(&pkg);
            let installed = platform::package_info(&pkg);
            let code = installed.as_ref().map(|i| i.version_code);
            let version = installed.map(|i| i.version_name).unwrap_or(version);
            work(&self.engine, move |e| match e.record_patched(&pkg, &version, code, patches) {
                Ok(()) => {
                    queue::push(snapshot(e));
                    Msg::Info("Installed".into())
                }
                Err(err) => Msg::Error(format!("{err:#}")),
            });
        } else if v["status"].as_i64() == Some(-2) {
            job.stage = Stage::Conflict;
            job.step = "The installed app is signed with a different key. Uninstall it, then install again. If Morphe patched it, import Morphe's signing key in Settings instead to update it in place.".into();
        } else {
            let m = v["message"].as_str().unwrap_or("Install failed").to_string();
            job.log.push(m.clone());
            job.stage = Stage::Failed(m);
        }
    }

    // ── Helpers for rendering ───────────────────────────────────────────────

    fn app_label(&self, pkg: &str) -> String {
        if let Some(a) = self.library.app(pkg) {
            return a.label.clone();
        }
        if let Some(Ok(d)) = self.details.get(self.base(pkg)) {
            return d.title.clone();
        }
        pkg.to_string()
    }

    fn play_icon_url(&self, pkg: &str) -> Option<String> {
        if let Some(Ok(d)) = self.details.get(self.base(pkg)) {
            if d.icon_url.is_some() {
                return d.icon_url.clone();
            }
        }
        self.library.app(pkg).and_then(|a| a.icon_url.clone())
    }

    /// Best icon for a package: the installed launcher icon, else Play's, else a letter tile.
    fn icon_for(&self, pkg: &str, label: &str, url: Option<&str>) -> IconSrc {
        if let Some(p) = self.local_icons.borrow_mut().get(pkg) {
            return IconSrc::File(p);
        }
        let url = url.map(str::to_string).or_else(|| self.play_icon_url(pkg));
        if let Some(p) = url.as_deref().and_then(icons::remote) {
            return IconSrc::File(p);
        }
        letter_icon(label, pkg)
    }

    /// The Play package of a managed app: the original one for a clone.
    fn base<'a>(&'a self, pkg: &'a str) -> &'a str {
        self.library.app(pkg).and_then(|a| a.clone_of.as_deref()).unwrap_or(pkg)
    }

    fn status_of(&self, pkg: &str) -> Option<AppStatus> {
        self.report.as_ref()?.apps.iter().find(|a| a.package == pkg)?.status.clone()
    }

    // ── Rendering: chrome ───────────────────────────────────────────────────

    fn header(&self, cx: &mut Context<Self>) -> AnyElement {
        match &self.screen {
            Screen::Home => div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .px_4()
                .pt_2()
                .pb_2()
                .child(
                    div()
                        .id("home-search")
                        .flex_1()
                        .min_w(px(0.0))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_3()
                        .h(px(52.0))
                        .pl_4()
                        .pr_4()
                        .rounded_full()
                        .bg(rgb(SURFACE_HI))
                        .child(icon("search", 22.0, SUBTEXT))
                        .child(div().flex_1().min_w(px(0.0)).text_base().text_color(rgb(MUTED)).child("Search apps to patch"))
                        .child(ink(999.0)).on_click(cx.listener(|this, _, _, cx| {
                            this.switch_tab(Screen::Discover);
                            this.start_typing(Input::Search);
                            cx.notify();
                        })),
                )
                .child(self.tasks_button(cx))
                .into_any_element(),
            Screen::Settings => {
                let title_text = "Settings";
                let mut bar = div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .px_5()
                    .pt_2()
                    .h(px(64.0))
                    .child(div().flex_1().min_w(px(0.0)).text_2xl().font_weight(FontWeight::BOLD).child(title_text));
                if self.screen == Screen::Home {
                    bar = bar.child(icon_button(
                        "check",
                        "refresh",
                        if self.checking { ACCENT } else { TEXT },
                        cx.listener(|this, _, _, cx| {
                            this.check();
                            cx.notify();
                        }),
                    ));
                }
                bar.into_any_element()
            }
            Screen::Discover => self.search_header(cx),
            Screen::App(_) | Screen::Job | Screen::Updates | Screen::Permissions | Screen::Release(_) | Screen::Credits | Screen::SettingsPage(_) | Screen::Tasks | Screen::Versions(_) => {
                let title_text = match &self.screen {
                    Screen::Tasks => "Tasks".to_string(),
                    Screen::Versions(_) => "Versions".to_string(),
                    Screen::Job => "Patching".to_string(),
                    Screen::Credits => "Credits".to_string(),
                    Screen::SettingsPage(p) => p.title().to_string(),
                    Screen::Updates => "Updates".to_string(),
                    Screen::Permissions => "Permissions".to_string(),
                    Screen::Release(repo) => self.release_label(repo),
                    _ => String::new(),
                };
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .h(px(56.0))
                    .child(icon_button("back", "back", TEXT, cx.listener(|this, _, _, cx| {
                        this.go_back();
                        cx.notify();
                    })))
                    .child(div().flex_1().min_w(px(0.0)).text_lg().font_weight(FontWeight::SEMIBOLD).child(title_text))
                    .into_any_element()
            }
        }
    }

    fn search_header(&self, cx: &mut Context<Self>) -> AnyElement {
        let placeholder = match self.mode {
            Mode::Play => "Search apps",
            Mode::Device => "Search apps on this device",
            Mode::GitHub => "",
        };
        let text: AnyElement = if self.query.is_empty() && !self.typing {
            div().flex_1().min_w(px(0.0)).text_base().text_color(rgb(MUTED)).child(placeholder).into_any_element()
        } else {
            div()
                .flex_1().min_w(px(0.0))
                .flex()
                .flex_row()
                .items_center()
                .overflow_hidden()
                .child(self.edit_view(Input::Search, &self.query))
                .into_any_element()
        };
        let field = div()
            .id("search")
            .flex()
            .flex_row()
            .items_center()
            .gap_3()
            .h(px(54.0))
            .pl_4()
            .pr_1()
            .rounded_full()
            .bg(rgb(SURFACE_HI))
            .when(self.typing, |d| d.border_2().border_color(rgb(ACCENT)))
            .child(icon("search", 22.0, SUBTEXT))
            .child(text)
            .when(!self.query.is_empty(), |d| {
                d.child(icon_button("clear", "close", SUBTEXT, cx.listener(|this, _, _, cx| {
                    this.query.clear();
                    this.results = None;
                    this.searched_for.clear();
                    this.last_edit = None;
                    cx.stop_propagation();
                    cx.notify();
                })))
            })
            .child(ink(999.0)).on_click(cx.listener(|this, ev: &ClickEvent, window, cx| {
                this.tap_field(Input::Search, ev.position(), window);
                cx.notify();
            }));

        let seg = |id: &'static str, name: &'static str, label: &'static str, m: Mode, cx: &mut Context<Self>| {
            let on = self.mode == m;
            div()
                .id(id)
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .h(px(36.0))
                .px_3()
                .rounded_full()
                .when(on, |d| d.bg(rgb(ACCENT_CONTAINER)))
                .when(!on, |d| d.border_1().border_color(rgb(BORDER)))
                .child(icon(if on { "check" } else { name }, 18.0, if on { ACCENT } else { SUBTEXT }))
                .child(div().text_sm().text_color(rgb(if on { TEXT } else { SUBTEXT })).child(label))
                .child(ink(999.0)).on_click(cx.listener(move |this, _, _, cx| {
                    this.mode = m;
                    if m == Mode::GitHub {
                        this.stop_typing();
                        this.refresh_release_apps();
                    }
                    if m == Mode::Play {
                        this.last_edit = Some(Instant::now() - Duration::from_secs(1));
                    }
                    cx.notify();
                }))
        };
        div()
            .flex()
            .flex_col()
            .gap_3()
            .px_4()
            .pt_3()
            .pb_2()
            // The GitHub page has its own repository field.
            .when(self.mode != Mode::GitHub, |d| d.child(field))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap_2()
                    .child(seg("mode-play", "search", "Stores", Mode::Play, cx))
                    .child(seg("mode-device", "phone", "On device", Mode::Device, cx))
                    .child(seg("mode-github", "github", "GitHub", Mode::GitHub, cx)),
            )
            .into_any_element()
    }

    fn nav_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let item = |id: &'static str, name: &'static str, label: &'static str, target: Screen, cx: &mut Context<Self>| {
            let on = self.screen == target;
            div()
                .id(id)
                .flex_1().min_w(px(0.0))
                .flex()
                .flex_col()
                .items_center()
                .gap_1()
                .pt_3()
                .pb_2()
                .child(
                    div()
                        .w(px(64.0))
                        .h(px(32.0))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(on, |d| d.bg(rgb(ACCENT_CONTAINER)))
                        .child(icon(name, 24.0, if on { ACCENT } else { SUBTEXT })),
                )
                .child(
                    div()
                        .text_xs()
                        .font_weight(if on { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                        .text_color(rgb(if on { TEXT } else { SUBTEXT }))
                        .child(label),
                )
                .child(ink(12.0)).on_click(cx.listener(move |this, _, _, cx| {
                    this.switch_tab(target.clone());
                    cx.notify();
                }))
        };
        let updates = self
            .report
            .as_ref()
            .map(|r| r.apps.iter().filter(|a| matches!(a.status, Some(AppStatus::AppUpdate { .. } | AppStatus::PatchUpdate { .. }))).count())
            .unwrap_or(0);
        div()
            .flex()
            .flex_row()
            .bg(rgb(SURFACE))
            .child(item("tab-apps", "apps", if updates > 0 { "Apps •" } else { "Apps" }, Screen::Home, cx))
            .child(item("tab-add", "add", "Add", Screen::Discover, cx))
            .child(item("tab-settings", "settings", "Settings", Screen::Settings, cx))
            .into_any_element()
    }

    /// One app row: icon, title, subtitle, trailing element.
    fn app_row(
        &self,
        id: SharedString,
        icon_src: IconSrc,
        title_text: String,
        subtitle: AnyElement,
        trailing: Option<AnyElement>,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
    ) -> AnyElement {
        div()
            .id(id)
            .flex()
            .flex_row()
            .items_center()
            .gap_4()
            .px_4()
            .py_3()
            .rounded(px(18.0))
            .child(app_icon(icon_src, 52.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1().min_w(px(0.0))
                    .gap(px(3.0))
                    .overflow_hidden()
                    .child(div().text_base().font_weight(FontWeight::MEDIUM).text_color(rgb(TEXT)).child(title_text))
                    .child(subtitle),
            )
            .children(trailing)
            .child(ink(18.0)).on_click(on_click)
            .into_any_element()
    }

    // ── Rendering: Apps tab ─────────────────────────────────────────────────

    fn render_home(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut col = div().flex().flex_col().gap_5().px_4().pt_1();

        if let Some((_, version)) = self.report.as_ref().and_then(|r| r.self_update.as_ref()) {
            col = col.child(banner(
                "update",
                format!("Yamako {version} is available"),
                format!("You have {}", mp_core::APP_VERSION),
                button("self-update", "Update", true, cx.listener(|this, _, _, cx| {
                    this.start_self_update();
                    cx.notify();
                })),
            ));
        }
        if let Some(job) = self.job.as_ref().filter(|j| !matches!(j.stage, Stage::Done | Stage::Failed(_))) {
            col = col.child(self.home_job_card(job, cx));
        }

        if self.library.apps.is_empty() {
            return col
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap_3()
                        .pt(px(72.0))
                        .px_6()
                        .child(
                            div()
                                .size(px(96.0))
                                .rounded_full()
                                .bg(rgb(ACCENT_CONTAINER))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(icon("apps", 44.0, ACCENT)),
                        )
                        .child(div().text_xl().font_weight(FontWeight::SEMIBOLD).child("No apps yet"))
                        .child(
                            div()
                                .text_sm()
                                .text_color(rgb(SUBTEXT))
                                .text_center()
                                .child("Pick any app from Google Play or from this phone. Yamako downloads it, patches it, signs it and keeps it up to date."),
                        )
                        .child(div().pt_2().child(button("empty-add", "Add an app", true, cx.listener(|this, _, _, cx| {
                            this.switch_tab(Screen::Discover);
                            cx.notify();
                        })))),
                )
                .into_any_element();
        }

        col = col.child(self.update_summary(cx)).child(self.home_apps(cx)).child(self.bundle_strip(cx));
        if let Some(activity) = self.recent_activity(cx) {
            col = col.child(activity);
        }
        if let Some(r) = &self.report {
            for e in &r.errors {
                col = col.child(
                    div()
                        .flex()
                        .flex_row()
                        .gap_2()
                        .px_2()
                        .child(icon("error", 16.0, RED))
                        .child(div().flex_1().min_w(px(0.0)).text_xs().text_color(rgb(RED)).child(e.clone())),
                );
            }
        }
        col.into_any_element()
    }

    /// Section title with an optional action on the right.
    fn home_section(&self, id: &'static str, title_text: String, action: Option<(&'static str, Box<dyn Fn(&mut Self, &mut Context<Self>)>)>, cx: &mut Context<Self>) -> Div {
        let mut d = div()
            .flex()
            .flex_row()
            .items_center()
            .px_1()
            .child(div().flex_1().min_w(px(0.0)).text_lg().font_weight(FontWeight::SEMIBOLD).text_color(rgb(TEXT)).child(title_text));
        if let Some((label, f)) = action {
            d = d.child(
                div()
                    .id(id)
                    .px_3()
                    .py_1()
                    .rounded_full()
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(ACCENT))
                    .child(label)
                    .child(ink(999.0)).on_click(cx.listener(move |this, _, _, cx| {
                        f(this, cx);
                        cx.notify();
                    })),
            );
        }
        d
    }

    /// The patch job running in the foreground.
    fn home_job_card(&self, job: &Job, cx: &mut Context<Self>) -> AnyElement {
        let fraction = gauge::job_target(job, 0.0).0;
        div()
            .id("home-job")
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .rounded(px(24.0))
            .bg(rgb(SURFACE))
            .border_1()
            .border_color(rgb(ACCENT_CONTAINER))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_3()
                    .child(app_icon(self.icon_for(&job.package, &job.label, None), 44.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w(px(0.0))
                            .child(div().text_base().font_weight(FontWeight::MEDIUM).child(format!("{} {}", job.label, job.version_name)))
                            .child(small(job.step.clone(), SUBTEXT)),
                    )
                    .child(icon("chevron", 20.0, SUBTEXT)),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_3()
                    .child(div().flex_1().child(progress_bar(fraction)))
                    .child(small(format!("{}%", (fraction * 100.0).floor() as u32), ACCENT)),
            )
            .child(ink(24.0)).on_click(cx.listener(|this, _, _, cx| {
                this.after_ripple(cx, |this, _| this.go(Screen::Job));
            }))
            .into_any_element()
    }

    /// "N updates ready · Update all", or "All up to date".
    fn update_summary(&self, cx: &mut Context<Self>) -> AnyElement {
        let pending: Vec<&mp_core::library::ManagedApp> = self
            .library
            .apps
            .iter()
            .filter(|a| match self.status_of(&a.package) {
                Some(AppStatus::AppUpdate { .. } | AppStatus::PatchUpdate { .. }) => true,
                // Untested versions are tried too unless the app says otherwise.
                Some(AppStatus::AppUpdateUnsupported { .. }) => {
                    !a.auto.tested_versions_only.unwrap_or(self.settings.tested_versions_only)
                }
                _ => false,
            })
            .collect();
        let checked = if self.checking {
            "Checking for updates…".to_string()
        } else {
            match self.library.last_check {
                Some(t) => format!("Checked {}", ago_unix(t)),
                None => "Not checked yet".to_string(),
            }
        };
        let auto = self.settings.auto_repatch;
        let auto_pill = div()
            .id("auto-pill")
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .px_3()
            .py(px(5.0))
            .rounded_full()
            .bg(tint(if auto { GREEN } else { MUTED }, 0x22))
            .child(icon(if auto { "check" } else { "update" }, 14.0, if auto { GREEN } else { SUBTEXT }))
            .child(small(if auto { "Auto-update on" } else { "Auto-update off" }, if auto { GREEN } else { SUBTEXT }))
            .child(ink(999.0)).on_click(cx.listener(|this, _, _, cx| {
                this.open_updates();
                cx.notify();
            }));

        if pending.is_empty() {
            return div()
                .flex()
                .flex_row()
                .items_center()
                .gap_4()
                .p_5()
                .rounded(px(28.0))
                .bg(rgb(SURFACE))
                .child(
                    div()
                        .size(px(52.0))
                        .flex_none()
                        .rounded_full()
                        .bg(tint(GREEN, 0x26))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon(if self.checking { "refresh" } else { "shield" }, 26.0, GREEN)),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w(px(0.0))
                        .gap_1()
                        .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child("All apps are up to date"))
                        .child(small(checked, SUBTEXT))
                        .child(div().pt_1().flex().flex_row().child(auto_pill)),
                )
                .into_any_element();
        }

        let n = pending.len();
        let names = match n {
            1 => pending[0].label.clone(),
            2 => format!("{} and {}", pending[0].label, pending[1].label),
            _ => format!("{}, {} and {} more", pending[0].label, pending[1].label, n - 2),
        };
        let mut faces = div().flex().flex_row();
        for (i, a) in pending.iter().take(4).enumerate() {
            faces = faces.child(
                div()
                    .when(i > 0, |d| d.ml(px(-10.0)))
                    .p(px(2.0))
                    .rounded(px(14.0))
                    .bg(rgb(ACCENT_CONTAINER))
                    .child(app_icon(self.icon_for(&a.package, &a.label, None), 40.0)),
            );
        }
        let first = pending[0].package.clone();
        let busy = self.job.as_ref().is_some_and(|j| !matches!(j.stage, Stage::Done | Stage::Failed(_)));
        div()
            .flex()
            .flex_col()
            .gap_4()
            .p_5()
            .rounded(px(28.0))
            .bg(rgb(ACCENT_CONTAINER))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w(px(0.0))
                            .gap_1()
                            .child(
                                div()
                                    .text_2xl()
                                    .font_weight(FontWeight::BOLD)
                                    .child(if n == 1 { "1 update ready".to_string() } else { format!("{n} updates ready") }),
                            )
                            .child(div().text_sm().text_color(rgb(SUBTEXT)).child(names)),
                    )
                    .child(faces),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(button("update-all", if n == 1 { "Update" } else { "Update all" }, true, cx.listener(move |this, _, _, cx| {
                        if n == 1 && !busy {
                            this.load_details(&first);
                            this.go(Screen::App(first.clone()));
                        } else {
                            platform::update_all_now();
                            this.toast("Updating in the background. You'll get a notification for each app.", false);
                        }
                        cx.notify();
                    })))
                    .child(div().flex_1())
                    .child(div().flex_col().items_end().child(small(checked, SUBTEXT))),
            )
            .into_any_element()
    }

    /// Two-column grid of the managed apps.
    fn home_apps(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut grid = div().flex().flex_col().gap_3();
        let apps: Vec<_> = self.library.apps.iter().collect();
        for (r, pair) in apps.chunks(2).enumerate() {
            let mut line = div().flex().flex_row().gap_3();
            for (c, app) in pair.iter().enumerate() {
                line = line.child(self.app_card(r * 2 + c, app, cx));
            }
            if pair.len() == 1 {
                line = line.child(div().flex_1().min_w(px(0.0)));
            }
            grid = grid.child(line);
        }
        let patched = self.library.apps.iter().filter(|a| a.patched.is_some()).count();
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(self.home_section(
                "apps-add",
                format!("Your apps · {patched}/{}", self.library.apps.len()),
                Some(("Add", Box::new(|this: &mut Self, _cx: &mut Context<Self>| this.switch_tab(Screen::Discover)))),
                cx,
            ))
            .child(grid)
            .into_any_element()
    }

    fn app_card(&self, i: usize, app: &mp_core::library::ManagedApp, cx: &mut Context<Self>) -> AnyElement {
        let version = app.installed_version.clone();
        let (status, color, filled) = match self.status_of(&app.package) {
            Some(AppStatus::UpToDate) => ("Up to date".to_string(), GREEN, false),
            Some(AppStatus::NotInstalled { .. }) => (if version.is_some() { "Not patched".into() } else { "Ready".into() }, ACCENT, false),
            Some(AppStatus::AppUpdate { to, .. }) => (format!("Update {to}"), ACCENT, true),
            Some(AppStatus::PatchUpdate { .. }) => ("New patches".into(), ACCENT, true),
            Some(AppStatus::AppUpdateUnsupported { play, .. }) => {
                if app.auto.tested_versions_only.unwrap_or(self.settings.tested_versions_only) {
                    ("Waiting".into(), YELLOW, false)
                } else {
                    (format!("Update {play}"), YELLOW, true)
                }
            }
            None => (if app.patched.is_some() { "Patched".into() } else { "Original".into() }, SUBTEXT, false),
        };
        let bundle = app
            .patched
            .as_ref()
            .map(|p| format!("{} {}", p.source.rsplit('/').next().unwrap_or(&p.source), p.bundle_version));
        let pkg = app.package.clone();
        div()
            .id(SharedString::from(format!("app-{i}")))
            .flex_1()
            .min_w(px(0.0))
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .rounded(px(24.0))
            .bg(rgb(SURFACE))
            .when(filled, |d| d.border_1().border_color(tint(ACCENT, 0x60)))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_start()
                    .child(app_icon(self.icon_for(&app.package, &app.label, None), 56.0))
                    .child(div().flex_1())
                    .when(filled, |d| d.child(div().size(px(10.0)).rounded_full().bg(rgb(ACCENT)))),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .overflow_hidden()
                    .child(div().text_base().font_weight(FontWeight::SEMIBOLD).text_color(rgb(TEXT)).truncate().child(app.label.clone()))
                    .child(div().text_xs().text_color(rgb(SUBTEXT)).truncate().child(version.unwrap_or_else(|| "Not installed".into())))
                    .when_some(bundle, |d, b| d.child(div().text_xs().text_color(rgb(MUTED)).truncate().child(b))),
            )
            .child(div().flex().flex_row().child(chip(status, color)))
            .child(self.hold_area(&pkg, cx))
            .child(ink(24.0)).on_click(cx.listener(move |this, _, _, cx| {
                let pkg = pkg.clone();
                this.after_ripple(cx, move |this, _| {
                    this.load_details(&pkg);
                    this.go(Screen::App(pkg));
                });
            }))
            .into_any_element()
    }

    /// The patch bundles and their state, one row each.
    fn bundle_strip(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut strip = div().id("bundle-list").flex().flex_col().rounded(px(24.0)).bg(rgb(SURFACE)).py_1();
        let sources: Vec<_> = self.settings.patch_sources.iter().filter(|s| s.enabled).collect();
        let any_update = self.report.as_ref().is_some_and(|r| r.bundles.iter().any(|b| b.update));
        for (i, src) in sources.iter().enumerate() {
            let installed = self.library.bundles.iter().find(|b| b.source == src.repo).map(|b| b.version.clone());
            let status = self.report.as_ref().and_then(|r| r.bundles.iter().find(|b| b.source == src.repo));
            let (owner, name) = src.repo.split_once('/').unwrap_or(("", &src.repo));
            let apps = self
                .library
                .apps
                .iter()
                .filter(|a| a.patched.as_ref().is_some_and(|p| p.bundles.contains_key(&src.repo) || p.source == src.repo))
                .count();
            let state: AnyElement = match (status, &installed) {
                (Some(b), _) if b.update => chip(format!("{} available", b.latest.version), ACCENT).into_any_element(),
                (_, Some(_)) => chip("Up to date", GREEN).into_any_element(),
                _ => chip("Not downloaded", MUTED).into_any_element(),
            };
            if i > 0 {
                strip = strip.child(div().px_4().child(divider()));
            }
            strip = strip.child(
                div()
                    .id(("bundle-card", i))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_3()
                    .px_4()
                    .py_3()
                    .child(
                        div()
                            .size(px(40.0))
                            .flex_none()
                            .rounded(px(12.0))
                            .bg(rgb(SURFACE_HI))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon("puzzle", 22.0, ACCENT)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w(px(0.0))
                            .overflow_hidden()
                            .gap(px(2.0))
                            .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).text_color(rgb(TEXT)).truncate().child(name.to_string()))
                            .child(div().text_xs().text_color(rgb(MUTED)).truncate().child(format!(
                                "{owner} · {} · {}",
                                installed.clone().unwrap_or_else(|| "—".into()),
                                if apps == 1 { "1 app".to_string() } else { format!("{apps} apps") }
                            ))),
                    )
                    .child(state)
                    .child(ink(12.0)).on_click({
                        let repo = src.repo.clone();
                        cx.listener(move |this, _, _, cx| {
                            let repo = repo.clone();
                            this.after_ripple(cx, move |this, _| {
                                this.switch_tab(Screen::Settings);
                                this.go(Screen::SettingsPage(SettingsPage::Bundles));
                                spotlight(format!("bundle:{repo}"), this.scroll_handle());
                            });
                        })
                    }),
            );
        }
        let action: Option<(&'static str, Box<dyn Fn(&mut Self, &mut Context<Self>)>)> =
            any_update.then(|| ("Update", Box::new(|this: &mut Self, _cx: &mut Context<Self>| this.update_bundles()) as Box<dyn Fn(&mut Self, &mut Context<Self>)>));
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(self.home_section("bundles-update", "Patch bundles".into(), action, cx))
            .child(strip)
            .into_any_element()
    }

    /// Latest patched apps, newest first.
    fn recent_activity(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let mut done: Vec<_> = self.library.apps.iter().filter_map(|a| a.patched.as_ref().map(|p| (a, p))).collect();
        if done.is_empty() {
            return None;
        }
        done.sort_by_key(|(_, p)| std::cmp::Reverse(p.patched_at));
        let mut list = div().flex().flex_col().rounded(px(24.0)).bg(rgb(SURFACE)).py_1();
        for (i, (app, p)) in done.iter().take(5).enumerate() {
            if i > 0 {
                list = list.child(div().px_4().child(divider()));
            }
            let pkg = app.package.clone();
            list = list.child(
                div()
                    .id(("activity", i))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_3()
                    .px_4()
                    .py_3()
                    .child(app_icon(self.icon_for(&app.package, &app.label, None), 36.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w(px(0.0))
                            .overflow_hidden()
                            .child(div().text_sm().text_color(rgb(TEXT)).truncate().child(format!(
                                "{} {}",
                                app.label,
                                app.installed_version.clone().unwrap_or_default()
                            )))
                            .child(div().text_xs().text_color(rgb(SUBTEXT)).truncate().child(format!(
                                "{} patches · {} {}",
                                p.patches.len(),
                                p.source.rsplit('/').next().unwrap_or(&p.source),
                                p.bundle_version
                            ))),
                    )
                    .child(small(ago_unix(p.patched_at), MUTED))
                    .child(ink(12.0)).on_click(cx.listener(move |this, _, _, cx| {
                        let pkg = pkg.clone();
                        this.after_ripple(cx, move |this, _| {
                            this.load_details(&pkg);
                            this.go(Screen::App(pkg));
                        });
                    })),
            );
        }
        Some(
            div()
                .flex()
                .flex_col()
                .gap_3()
                .child(self.home_section("activity-none", "Recent activity".into(), None, cx))
                .child(list)
                .into_any_element(),
        )
    }

    // ── Rendering: Add tab ──────────────────────────────────────────────────

    fn trailing_for(&self, pkg: &str) -> AnyElement {
        if self.library.app(pkg).is_some() {
            icon_chip("check", "Added", GREEN).into_any_element()
        } else if let Some((_, n)) = self.patch_count_of(pkg).or_else(|| self.dedicated_count(pkg).map(|n| (1, n as u32))) {
            chip(format!("{n} patches"), ACCENT).into_any_element()
        } else {
            div()
                .size(px(36.0))
                .flex_none()
                .rounded_full()
                .bg(rgb(SURFACE_HI))
                .flex()
                .items_center()
                .justify_center()
                .child(icon("add", 20.0, ACCENT))
                .into_any_element()
        }
    }

    fn play_row(&self, i: usize, prefix: &str, a: &AppInfo, cx: &mut Context<Self>) -> AnyElement {
        let mut meta = div().flex().flex_row().items_center().gap_2().overflow_hidden();
        if let Some(r) = a.rating.filter(|r| *r > 0.0) {
            meta = meta.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(2.0))
                    .child(icon("star", 13.0, YELLOW))
                    .child(small(rating_text(r), SUBTEXT)),
            );
        }
        if let Some(d) = &a.downloads {
            meta = meta.child(small(d.clone(), SUBTEXT));
        }
        meta = meta.child(div().flex_1().min_w(px(0.0)).overflow_hidden().child(small(a.developer.clone(), MUTED)));
        let (pkg, label, url) = (a.package.clone(), a.title.clone(), a.icon_url.clone());
        self.app_row(
            SharedString::from(format!("{prefix}-{i}")),
            self.icon_for(&a.package, &a.title, a.icon_url.as_deref()),
            a.title.clone(),
            meta.into_any_element(),
            Some(self.trailing_for(&a.package)),
            cx.listener(move |this, _, _, cx| {
                let (pkg, label, url) = (pkg.clone(), label.clone(), url.clone());
                this.after_ripple(cx, move |this, _| this.add_and_open(&pkg, &label, url));
            }),
        )
    }

    fn render_discover(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.mode == Mode::GitHub {
            return self.render_releases(cx);
        }
        let mut col = div().flex().flex_col().gap_1().px_2();
        let q = self.query.trim().to_lowercase();
        match self.mode {
            Mode::Play if !q.is_empty() => col = self.search_results(col, &q, cx),
            Mode::Play => {
                col = col.child(div().px_2().child(section("Apps with dedicated patches")));
                if self.lists.is_empty() {
                    col = col.child(hint("Patches are still downloading…"));
                }
                for (src, apps) in &self.support {
                    for (i, app) in apps.iter().enumerate() {
                        let info = match self.details.get(&app.package) {
                            Some(Ok(d)) => d.clone(),
                            _ => AppInfo {
                                package: app.package.clone(),
                                title: app.name.clone(),
                                developer: app.package.clone(),
                                version_code: 0,
                                version_name: String::new(),
                                icon_url: None,
                                changes_html: None,
                                offer_type: 0,
                                free: true,
                                cert_hashes: Vec::new(),
                                rating: None,
                                downloads: None,
                            },
                        };
                        col = col.child(self.play_row(i, &format!("rec-{src}"), &info, cx));
                    }
                }
                col = col.child(
                    div()
                        .m_2()
                        .p_4()
                        .rounded(px(20.0))
                        .bg(rgb(SURFACE))
                        .flex()
                        .flex_row()
                        .gap_3()
                        .child(icon("puzzle", 22.0, ACCENT))
                        .child(
                            div()
                                .flex_1().min_w(px(0.0))
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(title("Any other app works too"))
                                .child(sub("Search above: Google Play and the other stores you turned on in Settings › Download sources. Apps without dedicated patches get the universal ones: spoof signature, disable Play updates, override certificate pinning, change installer, clone app.")),
                        ),
                );
            }
            Mode::Device => match &self.local_apps {
                None => col = col.child(hint("Loading installed apps…")),
                // Rendered by `render_device_list` (virtualized).
                Some(_) => {}
            },
            Mode::GitHub => {}
        }
        col.into_any_element()
    }

    /// (bundles, patches) known for an installed app: the catalog's counts,
    /// else the enabled bundles' own.
    fn patch_count_of(&self, pkg: &str) -> Option<(u32, u32)> {
        if let Some(s) = self.patch_summary.as_ref().and_then(|m| m.get(pkg)) {
            return Some((s.bundles, s.patches));
        }
        // Cheap (a map lookup): this runs per row per frame.
        let n = *self.dedicated.get(pkg)?;
        (n > 0).then_some((1, n as u32))
    }

    /// Indexes into `local_apps` matching the search.
    fn device_matches(&self) -> Vec<usize> {
        let q = self.query.trim().to_lowercase();
        self.local_apps
            .as_ref()
            .map(|apps| {
                apps.iter()
                    .enumerate()
                    .filter(|(_, a)| q.is_empty() || a.label.to_lowercase().contains(&q) || a.package.contains(&q))
                    .filter(|(_, a)| !self.device_patched_only || self.patch_count_of(&a.package).is_some())
                    .map(|(i, _)| i)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The installed apps as a virtualized list: only rows on screen are built.
    fn render_device_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let shown = std::rc::Rc::new(self.device_matches());
        let count = shown.len();
        let rows = shown.clone();
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .child({
                let total = self.local_apps.as_ref().map_or(0, |a| a.len());
                let with = self.local_apps.as_ref().map_or(0, |a| a.iter().filter(|a| self.patch_count_of(&a.package).is_some()).count());
                let filter = |id: &'static str, label: String, on: bool, value: bool, cx: &mut Context<Self>| {
                    div()
                        .id(id)
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_1()
                        .h(px(34.0))
                        .px_3()
                        .rounded_full()
                        .when(on, |d| d.bg(rgb(ACCENT_CONTAINER)))
                        .when(!on, |d| d.border_1().border_color(rgb(BORDER)))
                        .when(on, |d| d.child(icon("check", 16.0, ACCENT)))
                        .child(div().text_sm().text_color(rgb(if on { TEXT } else { SUBTEXT })).child(label))
                        .child(ink(999.0)).on_click(cx.listener(move |this, _, _, cx| {
                            this.device_patched_only = value;
                            cx.notify();
                        }))
                };
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .px_4()
                    .pb_2()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap_2()
                            .child(filter("dev-patched", format!("With patches · {with}"), self.device_patched_only, true, cx))
                            .child(filter("dev-all", format!("All · {total}"), !self.device_patched_only, false, cx)),
                    )
                    .when(self.patch_summary.is_none(), |d| d.child(small("Checking the Morphe bundle catalog…", MUTED)))
                    .when(count == 0 && self.device_patched_only && self.patch_summary.is_some(), |d| {
                        d.child(small("None of these apps has patches yet. Universal patches work on any app: see All.", MUTED))
                    })
            })
            .child(
                lock_axis(gpui::uniform_list(
                    "device-apps",
                    count,
                    cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                        let Some(apps) = this.local_apps.as_ref() else { return Vec::new() };
                        range
                            .filter_map(|n| {
                                let i = *rows.get(n)?;
                                let a = apps.get(i)?;
                                let (pkg, label) = (a.package.clone(), a.label.clone());
                                let counts = match this.patch_count_of(&a.package) {
                                    Some((b, _)) => format!(" · {b} bundle{}", if b == 1 { "" } else { "s" }),
                                    None => String::new(),
                                };
                                let line = format!("{}{}{}", a.version_name, if a.split { " · split APK" } else { "" }, counts);
                                Some(
                                    div()
                                        .px_2()
                                        .child(this.app_row(
                                            SharedString::from(format!("loc-{i}")),
                                            a.icon.clone().map(|p| IconSrc::File(p.into())).unwrap_or_else(|| letter_icon(&a.label, &a.package)),
                                            a.label.clone(),
                                            small(line, SUBTEXT).into_any_element(),
                                            Some(this.trailing_for(&a.package)),
                                            cx.listener(move |this, _, _, cx| {
                                                let (pkg, label) = (pkg.clone(), label.clone());
                                                this.after_ripple(cx, move |this, _| this.add_and_open(&pkg, &label, None));
                                            }),
                                        ))
                                        .into_any_element(),
                                )
                            })
                            .collect()
                    }),
                )
                .track_scroll(&self.device_scroll)
                .flex_1()
                .pb_6()),
            )
            .into_any_element()
    }

    // ── Rendering: app detail ───────────────────────────────────────────────

    /// Version sources offered for an app, best first.
    fn sources_for(&self, pkg: &str) -> Vec<(Source, String, u32)> {
        let page = pkg;
        let play_on = self.enabled_stores(page).contains(&mp_core::settings::Store::GooglePlay);
        // A clone is made from the original app's APK.
        let pkg = self.base(pkg);
        let mut out = Vec::new();
        let judge = self.version_verdict(pkg);
        let versions = &judge.versions;
        let verdict = |v: &str| judge.of(v);

        if let Some(Ok(play)) = self.details.get(self.base(pkg)).filter(|_| play_on) {
            let (note, color) = verdict(&play.version_name);
            out.push((
                Source::Play { version_code: play.version_code, version_name: play.version_name.clone() },
                format!("Latest on Google Play{note}"),
                color,
            ));
            let mut offered: Vec<String> = vec![play.version_name.clone()];
            for v in versions {
                if offered.contains(&v.version) {
                    continue;
                }
                if let Some(code) = v.version_codes.iter().max() {
                    offered.push(v.version.clone());
                    out.push((
                        Source::Play { version_code: *code, version_name: v.version.clone() },
                        format!("Google Play · {}", if v.experimental { "experimental support" } else { "tested with the patches" }),
                        if v.experimental { ACCENT } else { GREEN },
                    ));
                }
            }
        }
        if let Some(Some(inst)) = self.installed.get(pkg) {
            let patched = self.library.app(pkg).is_some_and(|a| a.patched.is_some());
            if !patched {
                let (note, color) = verdict(&inst.version_name);
                out.push((
                    Source::Installed { apks: inst.apks.clone(), version_name: inst.version_name.clone() },
                    format!("Installed on this phone{note}"),
                    color,
                ));
            }
        }
        let tested: Vec<String> = versions.iter().map(|v| v.version.clone()).collect();
        out.extend(self.store_sources(page, &tested, &verdict, false));
        // Tested versions first, then the user's source order.
        let rank = |src: &Source| match src {
            Source::Play { .. } => self.store_rank(page, mp_core::settings::Store::GooglePlay),
            Source::Store { offer } => self.store_rank(page, offer.store),
            Source::Installed { .. } | Source::File { .. } => 0,
        };
        out.sort_by_key(|(src, _, c)| (if *c == GREEN { 0 } else if *c == ACCENT { 1 } else { 2 }, rank(src)));
        out
    }

    fn is_added(&self, b: &mp_github::catalog::CommunityBundle) -> bool {
        let input = b.source_input();
        self.settings.patch_sources.iter().any(|s| s.repo.eq_ignore_ascii_case(&input))
    }

    /// Unique patch names for `pkg` across Morphe's bundle and the catalog,
    /// with the bundles that have each.
    fn compare_rows(&self, pkg: &str) -> Vec<(String, Option<String>, Vec<(String, bool)>)> {
        let mut rows: Vec<(String, Option<String>, Vec<(String, bool)>)> = Vec::new();
        let mut add = |name: &str, desc: Option<String>, bundle: String, added: bool| {
            match rows.iter_mut().find(|r| r.0.eq_ignore_ascii_case(name)) {
                Some(r) => {
                    if !r.2.iter().any(|b| b.0 == bundle) {
                        r.2.push((bundle, added));
                    }
                    if r.1.is_none() {
                        r.1 = desc;
                    }
                }
                None => rows.push((name.to_string(), desc, vec![(bundle, added)])),
            }
        };
        if let Some((_, l)) = self.lists.iter().find(|(s, _)| is_official(s)) {
            for p in l.for_package(self.base(pkg)).filter(|p| p.compatible_packages.is_some()) {
                add(&p.name, p.description.clone(), "Morphe".into(), true);
            }
        }
        if let Some(Ok(list)) = self.catalog.get(self.base(pkg)) {
            for b in list.iter().filter(|b| !b.is_official()) {
                let added = self.is_added(b);
                for p in &b.patches {
                    add(&p.name, p.description.clone(), b.repo.clone(), added);
                }
            }
        }
        rows.sort_by(|a, b| b.2.len().cmp(&a.2.len()).then(a.0.to_lowercase().cmp(&b.0.to_lowercase())));
        rows
    }

    fn render_app(&self, pkg: &str, cx: &mut Context<Self>) -> AnyElement {
        let details = self.details.get(self.base(pkg));
        let label = self.app_label(pkg);
        let developer = match details {
            Some(Ok(d)) => d.developer.clone(),
            _ => String::new(),
        };
        let catalog = self.catalog.get(self.base(pkg));
        let community: Vec<&mp_github::catalog::CommunityBundle> = match catalog {
            Some(Ok(list)) => list.iter().filter(|b| !b.is_official()).collect(),
            _ => Vec::new(),
        };
        let morphe_has = self
            .lists
            .iter()
            .find(|(s, _)| is_official(s))
            .is_some_and(|(_, l)| l.for_package(self.base(pkg)).any(|p| p.compatible_packages.is_some()));
        let bundle_count = community.len() + morphe_has as usize;
        let unique = self.compare_rows(pkg).len();
        let last = community.iter().filter_map(|b| b.released_at.clone()).max().map(|d| ago(&d));

        let mut col = div().flex().flex_col().gap_4().px_4();
        // Hero
        col = col.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_4()
                .child(app_icon(self.icon_for(pkg, &label, None), 72.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w(px(0.0))
                        .gap_1()
                        .child(div().text_xl().font_weight(FontWeight::BOLD).child(label.clone()))
                        .child(small(pkg.to_string(), MUTED))
                        .when(!developer.is_empty(), |d| d.child(small(developer, ACCENT))),
                ),
        );
        if let Some(Ok(d)) = details {
            let mut chips = div().flex().flex_row().flex_wrap().gap_2();
            if let Some(r) = d.rating.filter(|r| *r > 0.0) {
                chips = chips.child(icon_chip("star", rating_text(r), YELLOW));
            }
            if let Some(dl) = &d.downloads {
                chips = chips.child(icon_chip("download", dl.clone(), SUBTEXT));
            }
            chips = chips.child(icon_chip("play", d.version_name.clone(), GREEN));
            col = col.child(chips);
        }
        if let Some(app) = self.library.app(pkg) {
            col = col.child(self.installed_panel(app, cx));
        }
        // Stats
        let loading = catalog.is_none();
        col = col.child(
            div()
                .flex()
                .flex_row()
                .rounded(px(20.0))
                .bg(rgb(SURFACE))
                .py_3()
                .child(fact("bundles", if loading { "…".into() } else { bundle_count.to_string() }))
                .child(div().w(px(1.0)).bg(rgb(BORDER)))
                .child(fact("unique patches", if loading { "…".into() } else { unique.to_string() }))
                .child(div().w(px(1.0)).bg(rgb(BORDER)))
                .child(fact("last update", last.unwrap_or_else(|| "—".into()))),
        );
        // Tabs: equal width so all of them fit on the screen.
        let tab = |id: &'static str, text: String, t: AppTab, dot: Option<u32>, cx: &mut Context<Self>| {
            let on = self.app_tab == t;
            div()
                .id(id)
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(6.0))
                .pt_1()
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_1()
                        .child(
                            div()
                                .text_sm()
                                .whitespace_nowrap()
                                .font_weight(if on { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                                .text_color(rgb(if on { TEXT } else { SUBTEXT }))
                                .child(text),
                        )
                        .when_some(dot, |d, c| d.child(div().size(px(7.0)).flex_none().rounded_full().bg(rgb(c)))),
                )
                .child(div().h(px(3.0)).w_full().rounded_full().bg(rgb(if on { ACCENT } else { BG })))
                .child(ink(999.0)).on_click(cx.listener(move |this, _, _, cx| {
                    this.app_tab = t;
                    if t == AppTab::Security {
                        if let Screen::App(p) = this.screen.clone() {
                            this.ensure_security(&p);
                        }
                    }
                    cx.notify();
                }))
        };
        col = col.child(
            div()
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .child(tab("tab-patch", "Patch".into(), AppTab::Patch, None, cx))
                        .child(tab(
                            "tab-bundles",
                            if loading { "Bundles".into() } else { format!("Bundles {}", community.len()) },
                            AppTab::Bundles,
                            None,
                            cx,
                        ))
                        .child(tab("tab-compare", "Compare".into(), AppTab::Compare, None, cx))
                        .child(tab("tab-auto", "Updates".into(), AppTab::Auto, None, cx))
                        .when(self.settings.security.enabled, |d| {
                            let dot = self.security_dot(pkg);
                            d.child(tab("tab-security", "Security".into(), AppTab::Security, dot, cx))
                        }),
                )
                .child(divider()),
        );
        let body = match self.app_tab {
            AppTab::Patch => self.render_patch_tab(pkg, cx),
            AppTab::Bundles => self.render_bundles_tab(pkg, &community, cx),
            AppTab::Compare => self.render_compare_tab(pkg),
            AppTab::Auto => self.render_auto_tab(pkg, cx),
            AppTab::Security => self.render_security_tab(pkg, cx),
        };
        div().flex().flex_col().gap_3().child(col).child(body).into_any_element()
    }

    /// Change a managed app here and in the engine, then save the library.
    fn update_app(&mut self, pkg: &str, f: impl Fn(&mut mp_core::library::ManagedApp) + Send + 'static) {
        let Some(app) = self.library.app_mut(pkg) else { return };
        f(app);
        let pkg = pkg.to_string();
        work(&self.engine, move |e| {
            if let Some(app) = e.library.app_mut(&pkg) {
                f(app);
            }
            match e.save_library() {
                Ok(()) => snapshot(e),
                Err(err) => Msg::Error(format!("{err:#}")),
            }
        });
    }

    /// The app's own automatic update settings.
    fn render_auto_tab(&self, pkg: &str, cx: &mut Context<Self>) -> AnyElement {
        use mp_core::settings::PatchFailure;
        let Some(app) = self.library.app(pkg) else {
            return div().px_4().child(hint("Add the app to set how it updates.")).into_any_element();
        };
        let st = &self.settings;
        let auto = app.auto;
        let on_off = |b: bool| if b { "On" } else { "Off" };
        let failure = |f: PatchFailure| match f {
            PatchFailure::Skip => "Skip failing patches",
            PatchFailure::Stop => "Don't install",
        };
        let value = |own: Option<String>, global: String| match own {
            Some(v) => value_text(v),
            None => value_text(format!("Default ({global})")),
        };
        let group = || div().flex().flex_col().px_4().py_1().rounded(px(24.0)).bg(rgb(SURFACE));
        let enabled = auto.enabled.unwrap_or(st.auto_repatch);

        let mut col = div().flex().flex_col().gap_1().px_4();
        col = col.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_3()
                .p_4()
                .mb_2()
                .rounded(px(24.0))
                .bg(tint(if enabled { GREEN } else { MUTED }, 0x1c))
                .child(icon(if enabled { "update" } else { "info" }, 22.0, if enabled { GREEN } else { SUBTEXT }))
                .child(div().flex_1().min_w(px(0.0)).text_sm().text_color(rgb(TEXT)).child(if enabled {
                    format!("{} is patched and installed automatically when an update comes out.", app.label)
                } else {
                    format!("You get a notification when {} has an update; nothing is installed by itself.", app.label)
                })),
        );

        let p = pkg.to_string();
        let p2 = p.clone();
        let p3 = p.clone();
        let p4 = p.clone();
        col = col.child(section("Automatic updates")).child(
            group()
                .child(row(
                    "app-auto",
                    "Update automatically",
                    "Patch and install updates of this app in the background",
                    value(auto.enabled.map(|b| on_off(b).to_string()), on_off(st.auto_repatch).to_string()),
                    cx.listener(move |this, _, _, cx| {
                        // Default → On → Off → Default
                        this.update_app(&p, |a| {
                            a.auto.enabled = match a.auto.enabled {
                                None => Some(true),
                                Some(true) => Some(false),
                                Some(false) => None,
                            }
                        });
                        cx.notify();
                    }),
                ))
                .child(divider())
                .child(row(
                    "app-tested",
                    "Only tested versions",
                    "Wait for versions the patches were tested with",
                    value(auto.tested_versions_only.map(|b| on_off(b).to_string()), on_off(st.tested_versions_only).to_string()),
                    cx.listener(move |this, _, _, cx| {
                        this.update_app(&p2, |a| {
                            a.auto.tested_versions_only = match a.auto.tested_versions_only {
                                None => Some(true),
                                Some(true) => Some(false),
                                Some(false) => None,
                            }
                        });
                        cx.notify();
                    }),
                ))
                .child(divider())
                .child(row(
                    "app-failure",
                    "If patches fail",
                    "Also used when you patch by hand",
                    value(auto.on_patch_failure.map(|f| failure(f).to_string()), failure(st.on_patch_failure).to_string()),
                    cx.listener(move |this, _, _, cx| {
                        this.update_app(&p3, |a| {
                            a.auto.on_patch_failure = match a.auto.on_patch_failure {
                                None => Some(PatchFailure::Skip),
                                Some(PatchFailure::Skip) => Some(PatchFailure::Stop),
                                Some(PatchFailure::Stop) => None,
                            }
                        });
                        cx.notify();
                    }),
                )),
        );
        col = col.child(section("Version")).child(
            group().child(row(
                "app-pin",
                "Stay on this version",
                "Ignore new versions on Google Play; still re-patch when new patches come out",
                switch(app.ignore_app_updates),
                cx.listener(move |this, _, _, cx| {
                    this.update_app(&p4, |a| a.ignore_app_updates = !a.ignore_app_updates);
                    cx.notify();
                }),
            )),
        );
        col = col.child(
            div()
                .id("app-global-updates")
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .px_2()
                .py_3()
                .child(icon("settings", 18.0, ACCENT))
                .child(div().text_sm().text_color(rgb(ACCENT)).child("Default update settings for all apps"))
                .child(ink(12.0)).on_click(cx.listener(|this, _, _, cx| {
                    this.open_updates();
                    cx.notify();
                })),
        );
        col.into_any_element()
    }

    /// What is on the phone: installed version, what it was patched with,
    /// what Play has; and making a copy of the app.
    fn installed_panel(&self, app: &mp_core::library::ManagedApp, cx: &mut Context<Self>) -> AnyElement {
        let line = |icon_name: &'static str, color: u32, head: &'static str, text: String| {
            div()
                .flex()
                .flex_row()
                .items_start()
                .gap_3()
                .child(div().pt(px(2.0)).child(icon(icon_name, 18.0, color)))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w(px(0.0))
                        .child(div().text_xs().text_color(rgb(MUTED)).child(head))
                        .child(div().text_sm().text_color(rgb(TEXT)).child(text)),
                )
        };
        let status: Option<AnyElement> = match self.status_of(&app.package) {
            Some(AppStatus::UpToDate) => Some(chip("Up to date", GREEN).into_any_element()),
            Some(AppStatus::AppUpdate { to, .. }) => Some(chip(format!("Update to {to}"), ACCENT).into_any_element()),
            Some(AppStatus::PatchUpdate { bundle_to, .. }) => Some(chip(format!("New patches {bundle_to}"), ACCENT).into_any_element()),
            Some(AppStatus::AppUpdateUnsupported { play, .. }) => Some(chip(format!("Play has {play}"), YELLOW).into_any_element()),
            Some(AppStatus::NotInstalled { .. }) => Some(chip(if app.installed_version.is_some() { "Not patched" } else { "Not installed" }, ACCENT).into_any_element()),
            None => None,
        };
        let mut col = div()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .rounded(px(24.0))
            .bg(rgb(SURFACE))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().min_w(px(0.0)).text_base().font_weight(FontWeight::SEMIBOLD).child("On this phone"))
                    .children(status),
            );
        col = col.child(match &app.installed_version {
            Some(v) => line("phone", GREEN, "Installed version", v.clone()),
            None => line("phone", MUTED, "Installed version", "Not installed".into()),
        });
        col = col.child(match (&app.patched, &app.installed_version) {
            (Some(p), Some(_)) => {
                let mut bundles: Vec<String> = p
                    .bundles
                    .iter()
                    .map(|(src, v)| format!("{} {v}", src.rsplit('/').next().unwrap_or(src)))
                    .collect();
                if bundles.is_empty() {
                    bundles.push(format!("{} {}", p.source.rsplit('/').next().unwrap_or(&p.source), p.bundle_version));
                }
                line(
                    "puzzle",
                    ACCENT,
                    "Patched with",
                    format!("{} · {} patches · {}", bundles.join(" + "), p.patches.len(), ago_unix(p.patched_at)),
                )
            }
            (_, Some(_)) => line("puzzle", YELLOW, "Patched with", "Nothing: this is the original app".into()),
            _ => line("puzzle", MUTED, "Patched with", "—".into()),
        });
        if let Some(Ok(d)) = self.details.get(app.base()) {
            col = col.child(line("play", SUBTEXT, "Google Play", d.version_name.clone()));
        }
        if let Some(base) = &app.clone_of {
            let original = self.library.app(base).map(|a| a.label.clone()).unwrap_or_else(|| base.clone());
            col = col.child(line("apps", ACCENT, "Copy", format!("Copy of {original}, installed as {}", app.package)));
        } else {
            let pkg = app.package.clone();
            col = col.child(
                div()
                    .id("make-copy")
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .pt_1()
                    .child(icon("add", 18.0, ACCENT))
                    .child(div().text_sm().font_weight(FontWeight::MEDIUM).text_color(rgb(ACCENT)).child("Install a second copy"))
                    .child(ink(12.0)).on_click(cx.listener(move |this, _, _, cx| {
                        this.make_clone(&pkg);
                        cx.notify();
                    })),
            );
        }
        col.into_any_element()
    }

    fn make_clone(&mut self, base: &str) {
        let base = base.to_string();
        work(&self.engine, move |e| match e.add_clone(&base) {
            Ok(pkg) => {
                queue::push(snapshot(e));
                queue::push(Msg::Java(serde_json::json!({ "type": "_openApp", "package": pkg })));
                Msg::Info("Copy added. Patch & install it to get it on the phone.".into())
            }
            Err(err) => Msg::Error(format!("{err:#}")),
        });
    }

    /// Release / repo dates and the newest app version a bundle supports,
    /// against what Google Play has.
    fn bundle_facts(&self, b: &mp_github::catalog::CommunityBundle, play: &Option<String>) -> AnyElement {
        use mp_core::version::is_newer;
        let line = |icon_name: &'static str, color: u32, text: String| {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .child(icon(icon_name, 16.0, color))
                .child(div().flex_1().min_w(px(0.0)).text_xs().text_color(rgb(SUBTEXT)).child(text))
        };
        let mut col = div().flex().flex_col().gap(px(6.0)).p_3().rounded(px(16.0)).bg(rgb(SURFACE_HI));

        let versions = b.versions();
        let (color, text) = match (versions.first(), play) {
            (None, _) if b.any_version() => (GREEN, "Works on any app version".to_string()),
            (None, _) => (SUBTEXT, "No version info".to_string()),
            (Some(newest), Some(play)) if newest == play || is_newer(newest, play) => {
                (GREEN, format!("Supports {newest}, the latest on Google Play"))
            }
            (Some(newest), Some(play)) => (YELLOW, format!("Tested up to {newest} · Google Play has {play}")),
            (Some(newest), None) => (ACCENT, format!("Tested up to {newest}")),
        };
        col = col.child(line("shield", color, text));
        if versions.len() > 1 {
            let shown: Vec<&str> = versions.iter().take(4).map(String::as_str).collect();
            let more = versions.len().saturating_sub(shown.len());
            col = col.child(line(
                "info",
                MUTED,
                format!("{} versions: {}{}", versions.len(), shown.join(", "), if more > 0 { format!(" +{more}") } else { String::new() }),
            ));
        }
        let mut dates = Vec::new();
        if let Some(d) = &b.released_at {
            dates.push(format!("Released {}", ago(d)));
        }
        if let Some(d) = &b.pushed_at {
            dates.push(format!("repo updated {}", ago(d)));
        }
        if !dates.is_empty() {
            col = col.child(line("update", MUTED, dates.join(" · ")));
        }
        col.into_any_element()
    }

    fn render_bundles_tab(&self, pkg: &str, community: &[&mp_github::catalog::CommunityBundle], cx: &mut Context<Self>) -> AnyElement {
        let mut col = div().flex().flex_col().gap_3().px_4();
        match self.catalog.get(self.base(pkg)) {
            None => return col.child(hint("Loading community bundles…")).into_any_element(),
            Some(Err(e)) => {
                let p = pkg.to_string();
                return col
                    .child(hint(format!("Couldn't load bundles: {e}")))
                    .child(button("catalog-retry", "Retry", false, cx.listener(move |this, _, _, cx| {
                        this.catalog.remove(&p);
                        this.load_details(&p);
                        cx.notify();
                    })))
                    .into_any_element();
            }
            Some(Ok(_)) => {}
        }
        if community.is_empty() {
            return col.child(hint("No community bundles for this app yet")).into_any_element();
        }
        let play_version = match self.details.get(self.base(pkg)) {
            Some(Ok(d)) if !d.version_name.is_empty() => Some(d.version_name.clone()),
            _ => None,
        };
        for (i, b) in community.iter().enumerate() {
            let added = self.is_added(b);
            let adding = self.adding.contains(&b.source_url);
            let open = self.expanded.contains(&b.source_url);
            let avatar = b
                .avatar_url
                .as_deref()
                .and_then(icons::remote)
                .map(IconSrc::File)
                .unwrap_or_else(|| letter_icon(&b.repo, &b.source_url));
            let mut meta = div().flex().flex_row().flex_wrap().items_center().gap_2();
            meta = meta.child(small(b.owner.clone(), SUBTEXT)).child(small(format!(
                "· {} patch{}",
                b.patch_count(),
                if b.patch_count() == 1 { "" } else { "es" }
            ), SUBTEXT));
            let action: AnyElement = if added {
                icon_chip("check", "Added", GREEN).into_any_element()
            } else if adding {
                chip("Adding…", ACCENT).into_any_element()
            } else {
                let bb = (*b).clone();
                button(("bundle-add", i), "Add", true, cx.listener(move |this, _, _, cx| {
                    this.adding.insert(bb.source_url.clone());
                    let (input, name, dev) = (bb.source_input(), bb.repo.clone(), bb.prerelease);
                    work(&this.engine, move |e| match e.add_source_named(&input, Some(name), dev) {
                        Ok(src) => {
                            queue::push(snapshot(e));
                            queue::push(Msg::Java(serde_json::json!({"type": "_bundleAdded"})));
                            Msg::Info(format!("Added {}", src.name))
                        }
                        Err(err) => Msg::Error(format!("{err:#}")),
                    });
                    cx.notify();
                }))
                .h(px(40.0))
                .into_any_element()
            };
            let url = b.source_url.clone();
            let mut card = div()
                .flex()
                .flex_col()
                .gap_3()
                .p_4()
                .rounded(px(24.0))
                .bg(rgb(SURFACE))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_3()
                        .child(app_icon(avatar, 44.0))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w(px(0.0))
                                .gap(px(3.0))
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap_2()
                                        .child(div().text_base().font_weight(FontWeight::SEMIBOLD).text_color(rgb(TEXT)).child(b.repo.clone()))
                                        .child(icon("star", 14.0, YELLOW))
                                        .child(small(b.stars.to_string(), SUBTEXT)),
                                )
                                .child(meta),
                        ),
                )
                .when_some(b.repo_description.clone().filter(|d| !d.trim().is_empty()), |d, desc| d.child(small(desc, MUTED)))
                .child(self.bundle_facts(b, &play_version))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child(chip(
                            if b.version.is_empty() {
                                "Latest release".to_string()
                            } else {
                                format!("{} {}", if b.prerelease { "Pre-release" } else { "Stable" }, b.version)
                            },
                            if b.prerelease { YELLOW } else { ACCENT },
                        ))
                        .child(div().flex_1())
                        .child(action)
                        .child(link_button(("bundle-page", i), if b.is_github() { "github" } else { "open" }, b.page_url()))
                        .child(
                            div()
                                .id(("bundle-expand", i))
                                .size(px(40.0))
                                .flex_none()
                                .rounded_full()
                                .bg(rgb(SURFACE_HI))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(icon(if open { "close" } else { "chevron" }, 20.0, SUBTEXT))
                                .child(ink(999.0)).on_click(cx.listener(move |this, _, _, cx| {
                                    if !this.expanded.remove(&url) {
                                        this.expanded.insert(url.clone());
                                    }
                                    cx.notify();
                                })),
                        ),
                );
            if open {
                let mut list = div().flex().flex_col().gap_2().pt_1();
                if b.patches.is_empty() {
                    list = list.child(small(
                        format!("This catalog lists {} patch{} for the app without names. Add the bundle to see them.", b.patch_count(), if b.patch_count() == 1 { "" } else { "es" }),
                        SUBTEXT,
                    ));
                }
                for p in &b.patches {
                    list = list.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(div().text_sm().font_weight(FontWeight::MEDIUM).text_color(rgb(TEXT)).child(p.name.clone()))
                            .when_some(p.description.clone(), |d, desc| d.child(small(desc, SUBTEXT)))
                            .child(small(
                                match p.versions.len() {
                                    0 => "Any version".to_string(),
                                    1..=3 => p.versions.join(", "),
                                    n => format!("{}, … ({n} versions)", p.versions[n - 2..].join(", ")),
                                },
                                MUTED,
                            )),
                    );
                }
                card = card.child(divider()).child(list);
            }
            col = col.child(card);
        }
        let names: Vec<&str> = self.settings.catalogs.iter().filter(|c| c.enabled).map(|c| c.name.as_str()).collect();
        col = col.child(small(
            format!("From the bundle catalogs {} (change them in Settings). Community bundles are not reviewed by Morphe.", names.join(", ")),
            MUTED,
        ));
        col.into_any_element()
    }

    fn render_compare_tab(&self, pkg: &str) -> AnyElement {
        let mut col = div().flex().flex_col().gap_2().px_4();
        if self.catalog.get(self.base(pkg)).is_none() {
            return col.child(hint("Loading…")).into_any_element();
        }
        let rows = self.compare_rows(pkg);
        if rows.is_empty() {
            return col.child(hint("Nothing to compare yet")).into_any_element();
        }
        col = col.child(small(format!("{} patches across bundles · most common first", rows.len()), SUBTEXT));
        let mut card = div().flex().flex_col().rounded(px(20.0)).bg(rgb(SURFACE)).py_1();
        for (i, (name, desc, bundles)) in rows.iter().take(200).enumerate() {
            if i > 0 {
                card = card.child(div().px_4().child(divider()));
            }
            let mut tags = div().flex().flex_row().flex_wrap().gap_1();
            for (b, added) in bundles {
                tags = tags.child(chip(b.clone(), if *added { ACCENT } else { MUTED }));
            }
            card = card.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .px_4()
                    .py_3()
                    .child(div().text_sm().font_weight(FontWeight::MEDIUM).text_color(rgb(TEXT)).child(name.clone()))
                    .when_some(desc.clone(), |d, desc| d.child(small(desc, SUBTEXT)))
                    .child(tags),
            );
        }
        col.child(card).into_any_element()
    }

    fn render_patch_tab(&self, pkg: &str, cx: &mut Context<Self>) -> AnyElement {
        let mut col = div().flex().flex_col().gap_3().px_4();
        if let Some(card) = self.patch_security_card(pkg, cx) {
            col = col.child(card);
        }
        let groups = self.patch_groups(pkg);
        let dedicated = self.dedicated_count(pkg).is_some();
        let total_on: usize = groups.iter().map(|g| g.4.len()).sum();
        let total: usize = groups.iter().map(|g| g.3.len()).sum();

        // Version choice
        let mut sources = self.sources_for(pkg);
        let chosen = self.chosen.get(pkg).cloned().or_else(|| sources.first().map(|s| s.0.clone()));
        if let Some(c) = chosen.as_ref().filter(|c| !sources.iter().any(|s| &s.0 == *c)) {
            let (note, color) = self.version_verdict(pkg).of(c.version_name().unwrap_or_default());
            sources.insert(0, (c.clone(), format!("{}{note}", self.source_label(pkg, c)), color));
        }
        col = col.child(section("Version"));
        if sources.is_empty() {
            col = col.child(hint(if self.enabled_stores(pkg).contains(&mp_core::settings::Store::GooglePlay) {
                "Waiting for Google Play…"
            } else {
                "Looking for versions…"
            }));
        }
        let mut versions = div().flex().flex_col().rounded(px(20.0)).bg(rgb(SURFACE)).py_1();
        for (i, (src, note, color)) in sources.iter().enumerate() {
            let version = match src {
                Source::File { path, .. } => path.clone(),
                other => other.version_name().unwrap_or_default().to_string(),
            };
            let selected = chosen.as_ref() == Some(src);
            let (p, s) = (pkg.to_string(), src.clone());
            let src_icon = match src {
                Source::Play { .. } => "play",
                Source::Store { .. } => "download",
                _ => "phone",
            };
            versions = versions.child(
                div()
                    .id(("src", i))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_3()
                    .px_4()
                    .py_3()
                    .child(radio(selected))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1().min_w(px(0.0))
                            .gap(px(2.0))
                            .child(title(version))
                            .child(small(note.clone(), *color)),
                    )
                    .child(icon(src_icon, 20.0, SUBTEXT))
                    .child(ink(12.0)).on_click(cx.listener(move |this, _, _, cx| {
                        this.chosen.insert(p.clone(), s.clone());
                        cx.notify();
                    })),
            );
        }
        if !sources.is_empty() {
            let p = pkg.to_string();
            versions = versions.child(
                div()
                    .id("all-versions")
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_3()
                    .px_4()
                    .py_3()
                    .border_t_1()
                    .border_color(rgb(BORDER))
                    .child(icon("history", 22.0, ACCENT))
                    .child(div().flex_1().min_w(px(0.0)).text_sm().font_weight(FontWeight::MEDIUM).text_color(rgb(ACCENT)).child("All versions"))
                    .child(icon("chevron", 20.0, SUBTEXT))
                    .child(ink(12.0))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let p = p.clone();
                        this.after_ripple(cx, move |this, _| this.go(Screen::Versions(p)));
                    })),
            );
            col = col.child(versions);
        }
        if let Some(h) = self.store_hint(pkg) {
            col = col.child(hint(h));
        }
        if self.library.app(pkg).is_some() {
            col = col.child(self.app_stores_card(pkg, cx));
        }
        if sources.iter().any(|(_, _, c)| *c == YELLOW) {
            col = col.child(
                div()
                    .flex()
                    .flex_row()
                    .gap_3()
                    .p_3()
                    .rounded(px(16.0))
                    .bg(tint(YELLOW, 0x1c))
                    .child(icon("info", 18.0, YELLOW))
                    .child(div().flex_1().min_w(px(0.0)).text_xs().text_color(rgb(TEXT)).child(
                        "Bundles list the app versions their patches were tested on. Other versions usually work, but a patch can fail if the app changed. Google Play only offers its newest version; older ones need their version code, which these bundles don't publish.",
                    )),
            );
        }

        // Patches: Morphe's own first, then user-added bundles.
        col = col.child(section(format!("Patches · {total_on} of {total} on")));
        if groups.is_empty() {
            col = col.child(hint(if self.listing.is_some() || self.lists.is_empty() {
                "Patches are still loading…"
            } else {
                "No patches for this app in your bundles"
            }));
        }
        for (gi, (src, name, version, offered, chosen)) in groups.iter().enumerate() {
            let key = format!("{pkg}|{src}");
            let open = self.open_groups.contains(&key);
            let mut patch_card = div().flex().flex_col().rounded(px(20.0)).bg(rgb(SURFACE)).py_1();
            patch_card = patch_card.child(
                div()
                    .id(SharedString::from(format!("group-{gi}")))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px_4()
                    .py_3()
                    .child(ink(12.0)).on_click(cx.listener(move |this, _, _, cx| {
                        if !this.open_groups.remove(&key) {
                            this.open_groups.insert(key.clone());
                        }
                        cx.notify();
                    }))
                    .child(icon(if is_official(src) { "shield" } else { "puzzle" }, 16.0, ACCENT))
                    .child(div().flex_1().min_w(px(0.0)).text_sm().font_weight(FontWeight::SEMIBOLD).text_color(rgb(TEXT)).child(
                        if is_official(src) { format!("Morphe patches · {version}") } else { format!("From {name} · {version}") },
                    ))
                    .child(chip(format!("{} / {}", chosen.len(), offered.len()), if chosen.is_empty() { MUTED } else { ACCENT }))
                    .child(icon(if open { "expand_less" } else { "expand_more" }, 22.0, SUBTEXT)),
            );
            if !open {
                // Closed: a one-line summary of what's on.
                let on: Vec<&str> = offered.iter().filter(|p| chosen.contains(&p.name)).map(|p| p.name.as_str()).collect();
                let summary = match on.len() {
                    0 => "Nothing selected · tap to choose".to_string(),
                    n if n == offered.len() => "All patches on · tap to change".to_string(),
                    _ => {
                        let shown: Vec<&str> = on.iter().take(3).copied().collect();
                        let more = on.len().saturating_sub(shown.len());
                        if more > 0 { format!("{} and {more} more", shown.join(", ")) } else { shown.join(", ") }
                    }
                };
                patch_card = patch_card.child(div().px_4().pb_3().child(small(summary, SUBTEXT)));
                col = col.child(patch_card);
                continue;
            }
            let names: Vec<String> = offered.iter().map(|p| p.name.clone()).collect();
            let mut bulk = div().flex().flex_row().flex_wrap().gap_2().px_4().pb_2();
            for (j, (label, on)) in [("Select all", Some(true)), ("Defaults", None), ("Select none", Some(false))].into_iter().enumerate() {
                let (pkg2, src2, names2) = (pkg.to_string(), src.clone(), names.clone());
                bulk = bulk.child(
                    div()
                        .id(SharedString::from(format!("bulk-{gi}-{j}")))
                        .px_3()
                        .py(px(6.0))
                        .rounded(px(999.0))
                        .border_1()
                        .border_color(rgb(BORDER))
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(ACCENT))
                        .child(label)
                        .child(ink(999.0))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.set_group(&pkg2, &src2, &names2, on);
                            cx.notify();
                        })),
                );
            }
            patch_card = patch_card.child(bulk);
            for (i, p) in offered.iter().enumerate() {
                let on = chosen.contains(&p.name);
                let (pname, pkg2, src2) = (p.name.clone(), pkg.to_string(), src.clone());
                patch_card = patch_card.child(
                    div()
                        .id(SharedString::from(format!("patch-{gi}-{i}")))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_3()
                        .px_4()
                        .py_3()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w(px(0.0))
                                .gap(px(2.0))
                                .child(div().text_sm().font_weight(FontWeight::MEDIUM).text_color(rgb(TEXT)).child(p.name.clone()))
                                .when_some(p.description.clone(), |d, desc| d.child(small(desc, SUBTEXT))),
                        )
                        .child(switch(on))
                        .child(ink(12.0)).on_click(cx.listener(move |this, _, _, cx| {
                            this.toggle_patch(&pkg2, &src2, &pname);
                            cx.notify();
                        })),
                );
            }
            col = col.child(patch_card);
        }

        let community = match self.catalog.get(self.base(pkg)) {
            Some(Ok(list)) => list.iter().filter(|b| !b.is_official()).count(),
            _ => 0,
        };
        if community > 0 {
            col = col.child(
                div()
                    .id("more-bundles")
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_3()
                    .p_4()
                    .rounded(px(20.0))
                    .border_1()
                    .border_color(rgb(BORDER))
                    .child(icon("puzzle", 20.0, ACCENT))
                    .child(div().flex_1().min_w(px(0.0)).text_sm().text_color(rgb(TEXT)).child(format!(
                        "{community} community bundle{} for this app",
                        if community == 1 { "" } else { "s" }
                    )))
                    .child(icon("chevron", 20.0, SUBTEXT))
                    .child(ink(20.0)).on_click(cx.listener(|this, _, _, cx| {
                        this.app_tab = AppTab::Bundles;
                        cx.notify();
                    })),
            );
        }
        if !dedicated && groups.is_empty() && !self.lists.is_empty() {
            col = col.child(hint("No patches for this app in your bundles"));
        }

        col.into_any_element()
    }

    /// The confirmation sheet: slides up from the bottom over a dimmed
    /// screen, with what is affected, what happens, and full-width buttons.
    fn confirm_dialog(&self, confirm: Confirm, cx: &mut Context<Self>) -> AnyElement {
        let (art, title_text, body) = match &confirm {
            Confirm::RemoveApp(pkg) => {
                let label = self.library.app(pkg).map_or(pkg.clone(), |a| a.label.clone());
                (
                    app_icon(self.icon_for(pkg, &label, None), 56.0),
                    format!("Remove {label}?"),
                    "Yamako stops patching and updating it. The app itself stays on your phone.".to_string(),
                )
            }
            Confirm::RemoveRelease(repo) => {
                let label = self.release_label(repo);
                let pkg = self.release_package(repo).unwrap_or_default();
                (
                    app_icon(self.icon_for(&pkg, &label, None), 56.0),
                    format!("Stop tracking {label}?"),
                    format!("Yamako stops checking {repo} for new releases. The app itself stays on your phone."),
                )
            }
            Confirm::RemoveSource(repo) => (
                div()
                    .size(px(56.0))
                    .rounded(px(16.0))
                    .bg(rgb(SURFACE_HI))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon("puzzle", 28.0, ACCENT))
                    .into_any_element(),
                "Remove this patch bundle?".to_string(),
                format!("{repo} and its patches won't be used any more. Apps you already patched stay installed."),
            ),
            Confirm::RemoveCatalog(url) => (
                div()
                    .size(px(56.0))
                    .rounded(px(16.0))
                    .bg(rgb(SURFACE_HI))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon("apps", 28.0, ACCENT))
                    .into_any_element(),
                format!("Remove {}?", self.settings.catalogs.iter().find(|c| &c.url == url).map_or("this catalog", |c| c.name.as_str())),
                "Its bundles won't be suggested on app pages any more. Bundles you added stay.".to_string(),
            ),
            Confirm::PatchSensitive(pkg, _) => {
                let label = self.app_label(pkg);
                let found = self.sensitive_findings(pkg);
                let mut lines: Vec<String> = found.iter().take(4).map(|(b, f)| format!("• {f} ({b})")).collect();
                if found.len() > 4 {
                    lines.push(format!("+{} more on the Security tab", found.len() - 4));
                }
                (
                    app_icon(self.icon_for(pkg, &label, None), 56.0),
                    format!("Patch {label}?"),
                    format!(
                        "The bundles you picked contain code that can:\n{}\n\nThat's what the code is able to do, not proof it misuses it. Turn off patches you don't trust, or go on if this is expected.",
                        lines.join("\n")
                    ),
                )
            }
            Confirm::RemoveKey => (
                div()
                    .size(px(56.0))
                    .rounded(px(16.0))
                    .bg(rgb(SURFACE_HI))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon("person", 28.0, ACCENT))
                    .into_any_element(),
                "Remove the imported key?".to_string(),
                "Yamako signs with its own key again. Apps patched with the imported key won't update over the next build: uninstall them first.".to_string(),
            ),
            Confirm::SignOut(email) => (
                div()
                    .size(px(56.0))
                    .rounded_full()
                    .bg(rgb(SURFACE_HI))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon("person", 28.0, ACCENT))
                    .into_any_element(),
                "Sign out of Google?".to_string(),
                format!("{email} is removed from Yamako. Play downloads go back to the shared anonymous account."),
            ),
        };
        let (ok_icon, ok_label) = match &confirm {
            Confirm::SignOut(_) => ("close", "Sign out"),
            Confirm::PatchSensitive(..) => ("shield", "Patch anyway"),
            _ => ("delete", "Remove"),
        };
        let sheet = div()
            .id("confirm-sheet")
            .w_full()
            .flex()
            .flex_col()
            .items_center()
            .gap_4()
            .px_6()
            .pt_3()
            .pb(px(self.safe_bottom + 20.0))
            .rounded_t(px(28.0))
            .bg(rgb(SURFACE))
            // Taps on the sheet don't close it.
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(div().w(px(36.0)).h(px(4.0)).rounded_full().bg(rgb(SURFACE_TOP)))
            .child(div().pt_2().child(art))
            .child(
                div()
                    .text_xl()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(TEXT))
                    .text_center()
                    .child(title_text),
            )
            .child(div().text_sm().text_color(rgb(SUBTEXT)).text_center().child(body))
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .pt_2()
                    .child(
                        div()
                            .id("confirm-ok")
                            .w_full()
                            .h(px(52.0))
                            .rounded_full()
                            .bg(rgb(RED))
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_center()
                            .gap_2()
                            .child(icon(ok_icon, 20.0, 0x2a0a0a))
                            .child(
                                div()
                                    .text_base()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(0x2a0a0a))
                                    .child(ok_label),
                            )
                            .child(ink(999.0)).on_click(cx.listener(move |this, _, _, cx| {
                                this.confirm = None;
                                this.run_confirmed(confirm.clone());
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .id("confirm-cancel")
                            .w_full()
                            .h(px(52.0))
                            .rounded_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_base()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(TEXT))
                            .child("Cancel")
                            .child(ink(999.0)).on_click(cx.listener(|this, _, _, cx| {
                                this.confirm = None;
                                cx.notify();
                            })),
                    ),
            );
        div()
            .id("confirm-scrim")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .bg(tint(0x000000, 0xa0))
            // Nothing under the sheet gets taps or scrolls.
            .occlude()
            .flex()
            .flex_col()
            .justify_end()
            .on_click(cx.listener(|this, _, _, cx| {
                this.confirm = None;
                cx.notify();
            }))
            .child(sheet)
            .into_any_element()
    }

    fn run_confirmed(&mut self, confirm: Confirm) {
        match confirm {
            Confirm::RemoveApp(pkg) => {
                self.library.apps.retain(|a| a.package != pkg);
                work(&self.engine, move |e| match e.remove_app(&pkg) {
                    Ok(()) => snapshot(e),
                    Err(err) => Msg::Error(format!("{err:#}")),
                });
                if matches!(self.screen, Screen::App(_)) {
                    self.go_back();
                }
            }
            Confirm::RemoveRelease(repo) => {
                self.release_remove(repo);
                if matches!(self.screen, Screen::Release(_)) {
                    self.go_back();
                }
            }
            Confirm::RemoveCatalog(url) => self.catalogs_changed(move |list| list.retain(|c| c.url != url)),
            Confirm::PatchSensitive(pkg, src) => self.start_job(&pkg, src),
            Confirm::SignOut(_) => {
                self.play_email = None;
                self.settings.play_login = PlayLogin::Anonymous;
                work(&self.engine, |e| match e.sign_out() {
                    Ok(()) => {
                        queue::push(snapshot(e));
                        Msg::Info("Signed out. Using the anonymous account.".into())
                    }
                    Err(err) => Msg::Error(format!("{err:#}")),
                });
            }
            Confirm::RemoveKey => self.remove_imported_key(),
            Confirm::RemoveSource(repo) => {
                self.settings.patch_sources.retain(|s| s.repo != repo);
                self.lists.retain(|(s, _)| s != &repo);
                work(&self.engine, move |e| match e.remove_source(&repo) {
                    Ok(()) => snapshot(e),
                    Err(err) => Msg::Error(format!("{err:#}")),
                });
            }
        }
    }

    /// Sticky bottom bar of the app page.
    fn app_action_bar(&self, pkg: &str, cx: &mut Context<Self>) -> AnyElement {
        let sources = self.sources_for(pkg);
        let chosen = self.chosen.get(pkg).cloned().or_else(|| sources.first().map(|s| s.0.clone()));
        let none_selected = self.selection(pkg).iter().all(|(_, n)| n.is_empty());
        let mut bar = div().flex().flex_row().items_center().gap_2().px_3().py_3().bg(rgb(SURFACE));
        if self.installed.get(pkg).is_some_and(|i| i.is_some()) {
            let p = pkg.to_string();
            bar = bar.child(bar_tile("open", "open", "Open", TEXT, move |_, _, _| { platform::launch(&p); }));
        }
        if self.library.app(pkg).is_some() {
            let p = pkg.to_string();
            bar = bar.child(bar_tile(
                "remove",
                "delete",
                "Remove",
                TEXT,
                cx.listener(move |this, _, _, cx| {
                    this.confirm = Some(Confirm::RemoveApp(p.clone()));
                    cx.notify();
                }),
            ));
        }
        match chosen {
            Some(src) => {
                let version = match &src {
                    Source::File { .. } => String::new(),
                    other => other.version_name().unwrap_or_default().to_string(),
                };
                let p = pkg.to_string();
                let label = if none_selected { "Select a patch".to_string() } else { format!("Patch & install {version}") };
                bar = bar.child(
                    button("patch", label, !none_selected, cx.listener(move |this, _, _, cx| {
                        if this.sensitive_findings(&p).is_empty() {
                            this.start_job(&p, src.clone());
                        } else {
                            this.confirm = Some(Confirm::PatchSensitive(p.clone(), src.clone()));
                        }
                        cx.notify();
                    }))
                    .flex_1().min_w(px(0.0))
                    .h(px(52.0)),
                );
            }
            None => {
                bar = bar.child(div().flex_1().min_w(px(0.0)).h(px(52.0)).flex().items_center().justify_center().child(small("Loading versions…", SUBTEXT)));
            }
        }
        bar.into_any_element()
    }

    // ── Rendering: job ──────────────────────────────────────────────────────

    fn render_job(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut col = div().flex().flex_col().gap_4().px_4();
        let Some(job) = &self.job else {
            return col.child(hint("Nothing running")).into_any_element();
        };
        col = col.child(
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap_2()
                .pt_4()
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_3()
                        .child(app_icon(self.icon_for(&job.package, &job.label, None), 44.0))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .child(div().text_lg().font_weight(FontWeight::BOLD).child(job.label.clone()))
                                .child(small(job.version_name.clone(), SUBTEXT)),
                        ),
                )
                .child(div().pt_4().child(self.job_gauge(job)))
                .child(small(self.job_detail(job), SUBTEXT)),
        );

        // Steps
        let current = match &job.stage {
            Stage::Preparing => 0,
            Stage::Patching => 1,
            Stage::Installing | Stage::WaitingUser | Stage::Conflict => 2,
            Stage::Done => 3,
            Stage::Failed(_) => usize::MAX,
        };
        let failed_at = if matches!(job.stage, Stage::Failed(_)) {
            Some(if job.output.is_some() && job.patches_done > 0 { 2 } else if job.patches_done > 0 || job.progress.is_none() { 1 } else { 0 })
        } else {
            None
        };
        let mut steps = div().flex().flex_col().gap_1().p_4().rounded(px(24.0)).bg(rgb(SURFACE));
        for (i, name) in ["Download", "Patch & sign", "Install"].iter().enumerate() {
            let (dot, color): (AnyElement, u32) = if failed_at == Some(i) {
                (step_dot("close", RED), RED)
            } else if i < current && current != usize::MAX || failed_at.is_some_and(|f| i < f) {
                (step_dot("check", GREEN), TEXT)
            } else if i == current {
                (step_dot_active(), TEXT)
            } else {
                (step_dot_idle(), MUTED)
            };
            let mut body = div().flex().flex_col().flex_1().min_w(px(0.0)).gap_1().child(
                div().text_base().font_weight(FontWeight::MEDIUM).text_color(rgb(color)).child(*name),
            );
            if i == current {
                body = body.child(small(job.step.clone(), SUBTEXT));
            }
            steps = steps.child(div().flex().flex_row().gap_3().py_2().child(dot).child(body));
        }
        col = col.child(steps);

        match &job.stage {
            Stage::Failed(e) => {
                col = col.child(
                    div()
                        .flex()
                        .flex_row()
                        .gap_3()
                        .p_4()
                        .rounded(px(20.0))
                        .bg(tint(RED, 0x20))
                        .child(icon("error", 20.0, RED))
                        .child(div().flex_1().min_w(px(0.0)).text_sm().text_color(rgb(TEXT)).child(e.clone())),
                )
            }
            Stage::Done => {
                col = col.child(
                    div()
                        .flex()
                        .flex_row()
                        .gap_3()
                        .p_4()
                        .rounded(px(20.0))
                        .bg(tint(GREEN, 0x20))
                        .child(icon("check", 20.0, GREEN))
                        .child(div().flex_1().min_w(px(0.0)).text_sm().text_color(rgb(TEXT)).child("Patched and installed")),
                )
            }
            _ => {}
        }
        // Patches left out on the way, whatever happened after.
        if !job.skipped.is_empty() && !matches!(job.stage, Stage::Failed(_)) {
            col = col.child(
                div()
                    .flex()
                    .flex_row()
                    .gap_3()
                    .p_4()
                    .rounded(px(20.0))
                    .bg(tint(YELLOW, 0x1c))
                    .child(icon("info", 20.0, YELLOW))
                    .child(div().flex_1().min_w(px(0.0)).text_sm().text_color(rgb(TEXT)).child({
                        const SHOWN: usize = 8;
                        let n = job.skipped.len();
                        let mut list = job.skipped.iter().take(SHOWN).cloned().collect::<Vec<_>>().join("\n• ");
                        if n > SHOWN {
                            list.push_str(&format!("\n• and {} more", n - SHOWN));
                        }
                        let why = if job.causes.is_empty() { String::new() } else { format!("\n\nWhy: {}", job.causes) };
                        format!(
                            "Skipped {} patch{} that {} work on {} {} yet:\n• {}{}",
                            n,
                            if n == 1 { "" } else { "es" },
                            if n == 1 { "doesn't" } else { "don't" },
                            job.label,
                            job.version_name,
                            list,
                            why,
                        )
                    })),
            );
        }
        match &job.stage {
            Stage::Conflict | Stage::WaitingUser => {
                col = col.child(
                    div()
                        .flex()
                        .flex_row()
                        .gap_3()
                        .p_4()
                        .rounded(px(20.0))
                        .bg(tint(YELLOW, 0x20))
                        .child(icon("info", 20.0, YELLOW))
                        .child(div().flex_1().min_w(px(0.0)).text_sm().text_color(rgb(TEXT)).child(job.step.clone())),
                )
            }
            _ => {}
        }

        if let Some(diff) = job.perm_diff.as_ref().filter(|_| self.settings.security.enabled && self.settings.security.permissions) {
            col = col.child(permission_diff_card(diff, "This build"));
        }

        let mut actions = div().flex().flex_row().gap_2();
        match &job.stage {
            Stage::Preparing | Stage::Patching => {
                actions = actions.child(button("cancel", "Cancel", false, cx.listener(|this, _, _, cx| this.cancel_job(cx))).flex_1().min_w(px(0.0)));
            }
            Stage::WaitingUser => {
                actions = actions.child(button("install", "Install", true, cx.listener(|this, _, _, cx| {
                    this.install_job_output();
                    cx.notify();
                })).flex_1().min_w(px(0.0)));
            }
            Stage::Conflict => {
                let p = job.package.clone();
                actions = actions
                    .child(button("uninstall", "Uninstall original", false, move |_, _, _| platform::uninstall(&p)).flex_1().min_w(px(0.0)))
                    .child(button("install", "Install", true, cx.listener(|this, _, _, cx| {
                        this.install_job_output();
                        cx.notify();
                    })).flex_1().min_w(px(0.0)));
            }
            Stage::Done => {
                let p = job.package.clone();
                actions = actions.child(button("open", "Open app", true, move |_, _, _| {
                    platform::launch(&p);
                }).flex_1().min_w(px(0.0)));
            }
            Stage::Failed(_) if !job.failed_patches.is_empty() => {
                let (p, src, names) = (job.package.clone(), job.source.clone(), job.failed_patches.clone());
                let label = if names.len() == 1 { "Patch again without it" } else { "Patch again without these" };
                actions = actions.child(button("retry-without", label, true, cx.listener(move |this, _, _, cx| {
                    this.retry_without(&p, src.clone(), &names);
                    cx.notify();
                })).flex_1().min_w(px(0.0)));
            }
            Stage::Failed(_) => {
                if job.output.is_some() && job.patches_done > 0 {
                    actions = actions.child(button("install", "Retry install", false, cx.listener(|this, _, _, cx| {
                        this.install_job_output();
                        cx.notify();
                    })).flex_1().min_w(px(0.0)));
                }
            }
            Stage::Installing => {}
        }
        col = col.child(actions);

        if !job.log.is_empty() {
            col = col.child(section("Log"));
            let mut log = div().flex().flex_col().gap_1().p_4().rounded(px(20.0)).bg(rgb(SURFACE));
            for line in job.log.iter().rev().take(40) {
                log = log.child(small(line.clone(), SUBTEXT));
            }
            col = col.child(log);
        }
        col.into_any_element()
    }

    // ── Rendering: patch bundles ────────────────────────────────────────────

    fn bundle_card(&self, i: usize, src: &mp_core::settings::PatchSource, cx: &mut Context<Self>) -> AnyElement {
        let installed = self.library.bundle(&src.repo).map(|b| b.version.clone());
        let list = self.lists.iter().find(|(r, _)| r == &src.repo).map(|(_, l)| l);
        let (status, status_color) = if !src.enabled {
            ("Disabled".to_string(), MUTED)
        } else if self.listing.as_deref() == Some(src.repo.as_str()) {
            ("Reading patches…".to_string(), ACCENT)
        } else if self.list_failed.contains(&src.repo) {
            ("Couldn't read this bundle".to_string(), RED)
        } else {
            match (&installed, list) {
                (Some(v), Some(l)) => {
                    let apps = self.support.iter().find(|(s, _)| *s == src.repo).map_or(0, |(_, a)| a.len());
                    let universal = l.patches.iter().filter(|p| p.compatible_packages.is_none()).count();
                    (format!("v{v} · {} patches · {apps} apps · {universal} universal", l.patches.len()), SUBTEXT)
                }
                (Some(v), None) => (format!("v{v} · reading patches…"), SUBTEXT),
                (None, _) => ("Not downloaded yet".to_string(), YELLOW),
            }
        };
        let is_github = matches!(mp_github::patches::SourceKind::parse(&src.repo), Some(mp_github::patches::SourceKind::GitHub { .. }));
        let channel = if src.channel == UpdateChannel::Dev { "Dev" } else { "Stable" };
        let (repo_toggle, repo_remove) = (src.repo.clone(), src.repo.clone());
        let enabled = src.enabled;

        let mut actions = div().flex().flex_row().items_center().gap_2().pt_1();
        if is_github {
            actions = actions.child(
                div()
                    .id(("bundle-channel", i))
                    .child(icon_chip("update", channel, ACCENT))
                    .child(ink(12.0)).on_click(cx.listener(move |this, _, _, cx| {
                        this.save_settings(move |s| {
                            if let Some(x) = s.patch_sources.get_mut(i) {
                                x.channel = if x.channel == UpdateChannel::Dev { UpdateChannel::Stable } else { UpdateChannel::Dev };
                            }
                        });
                        this.toast("Channel changed; tap \"Update all bundles now\" to switch", false);
                        cx.notify();
                    })),
            );
        }
        if let Some(page) = repo_page(&src.repo) {
            actions = actions.child(link_button(("bundle-github", i), "github", page).size(px(34.0)));
        }
        actions = actions.child(div().flex_1()).child(
            div()
                .id(("bundle-remove", i))
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
                .px_3()
                .py(px(6.0))
                .rounded_full()
                .child(icon("delete", 18.0, SUBTEXT))
                .child(ink(999.0)).on_click(cx.listener(move |this, _, _, cx| {
                    this.confirm = Some(Confirm::RemoveSource(repo_remove.clone()));
                    cx.notify();
                })),
        );

        div()
            .relative()
            .flex()
            .flex_col()
            .gap_2()
            .p_4()
            .mb_2()
            .rounded(px(24.0))
            .bg(rgb(SURFACE))
            .children(spot(&format!("bundle:{}", src.repo), 24.0, 0.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .size(px(44.0))
                            .flex_none()
                            .rounded(px(14.0))
                            .bg(rgb(if enabled { ACCENT_CONTAINER } else { SURFACE_HI }))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon("puzzle", 22.0, if enabled { ACCENT } else { MUTED })),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w(px(0.0))
                            .gap(px(2.0))
                            .child(div().text_base().font_weight(FontWeight::SEMIBOLD).text_color(rgb(TEXT)).child(src.name.clone()))
                            .child(small(src.repo.clone(), MUTED))
                            .child(small(status, status_color)),
                    )
                    .child(div().id(("bundle-enable", i)).child(switch(enabled)).child(ink(12.0)).on_click(cx.listener(move |this, _, _, cx| {
                        let r = repo_toggle.clone();
                        let now_on = !enabled;
                        this.save_settings(move |s| {
                            if let Some(x) = s.patch_sources.iter_mut().find(|x| x.repo == r) {
                                x.enabled = now_on;
                            }
                        });
                        if now_on {
                            let r = repo_toggle.clone();
                            work(&this.engine, move |e| {
                                if let Some(src) = e.settings.patch_sources.iter().find(|x| x.repo == r).cloned() {
                                    if e.bundle_path(&src.repo).is_none() {
                                        if let Err(err) = e.update_bundle(&src, |_, _| {}) {
                                            return Msg::Error(format!("{}: {err:#}", src.repo));
                                        }
                                    }
                                }
                                snapshot(e)
                            });
                        }
                        cx.notify();
                    }))),
            )
            .child(actions)
            .into_any_element()
    }

    /// Bundle catalogs: on/off, remove the ones the user added, add more.
    fn catalogs_card(&self, cx: &mut Context<Self>) -> AnyElement {
        use mp_core::settings::CatalogKind;
        let mut list = div().flex().flex_col().px_4().py_1().rounded(px(24.0)).bg(rgb(SURFACE));
        for (i, c) in self.settings.catalogs.iter().enumerate() {
            if i > 0 {
                list = list.child(divider());
            }
            let host = c.url.split("://").nth(1).unwrap_or(&c.url).to_string();
            let kind = match c.kind {
                CatalogKind::Registry => "Registry API",
                CatalogKind::SiteJson => "catalog.json",
            };
            let (url_toggle, on) = (c.url.clone(), c.enabled);
            let mut trailing = div().flex().flex_row().items_center().gap_3();
            if !c.builtin {
                let url_remove = c.url.clone();
                trailing = trailing.child(
                    div()
                        .id(("catalog-remove", i))
                        .size(px(36.0))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon("delete", 20.0, SUBTEXT))
                        .child(ink(999.0)).on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.confirm = Some(Confirm::RemoveCatalog(url_remove.clone()));
                            cx.notify();
                        })),
                );
            }
            trailing = trailing.child(switch(on));
            list = list.child(row(("catalog", i), c.name.clone(), format!("{host} · {kind}"), trailing, cx.listener(move |this, _, _, cx| {
                let url = url_toggle.clone();
                this.catalogs_changed(move |list| {
                    if let Some(c) = list.iter_mut().find(|c| c.url == url) {
                        c.enabled = !on;
                    }
                });
                cx.notify();
            })));
        }
        if self.settings.catalogs.iter().all(|c| !c.enabled) {
            list = list.child(divider()).child(small("All catalogs are off: app pages show no community bundles.", YELLOW));
        }

        // Add a catalog.
        list = list.child(divider());
        let Some(text) = &self.catalog_input else {
            return list
                .child(row("catalog-add", "Add catalog", "A registry API or catalog.json; checked before it's added", icon("add", 22.0, ACCENT), cx.listener(|this, _, _, cx| {
                    this.catalog_input = Some(String::new());
                    this.start_typing(Input::Catalog);
                    cx.notify();
                })))
                .into_any_element();
        };
        let typing = self.typing && self.input == Input::Catalog;
        let field_text: AnyElement = if text.is_empty() && !typing {
            div().flex_1().min_w(px(0.0)).text_base().text_color(rgb(MUTED)).child("https://…").into_any_element()
        } else {
            div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_row()
                .items_center()
                .overflow_hidden()
                .child(self.edit_view(Input::Catalog, text))
                .into_any_element()
        };
        list.child(
            div()
                .flex()
                .flex_col()
                .gap_3()
                .py_3()
                .child(
                    div()
                        .id("catalog-field")
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_3()
                        .h(px(52.0))
                        .px_4()
                        .rounded(px(16.0))
                        .bg(rgb(SURFACE_HI))
                        .when(typing, |d| d.border_2().border_color(rgb(ACCENT)))
                        .child(icon("apps", 20.0, SUBTEXT))
                        .child(field_text)
                        .child(ink(16.0)).on_click(cx.listener(|this, ev: &ClickEvent, window, cx| {
                            this.tap_field(Input::Catalog, ev.position(), window);
                            cx.notify();
                        })),
                )
                .child(small(
                    "Compatible: registry APIs like revanced-external-bundles.brosssh.com or patch-bundles.api.jmancentral.com, and catalog.json files like morphe-patches.software's (the site address is enough).",
                    MUTED,
                ))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .gap_2()
                        .child(button("catalog-cancel", "Cancel", false, cx.listener(|this, _, _, cx| {
                            this.stop_typing();
                            this.catalog_input = None;
                            cx.notify();
                        })).flex_1())
                        .child(button("catalog-submit", if self.checking_catalog { "Checking…" } else { "Add" }, true, cx.listener(|this, _, _, cx| {
                            if !this.checking_catalog {
                                this.submit_catalog();
                            }
                            cx.notify();
                        })).flex_1()),
                ),
        )
        .into_any_element()
    }

    fn add_bundle_card(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(text) = &self.bundle_input else {
            return div()
                .id("bundle-add")
                .relative()
                .children(spot("Add patch bundle", 24.0, 0.0))
                .flex()
                .flex_row()
                .items_center()
                .gap_3()
                .p_4()
                .rounded(px(24.0))
                .border_1()
                .border_color(rgb(BORDER))
                .child(icon("add", 22.0, ACCENT))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w(px(0.0))
                        .child(div().text_base().text_color(rgb(TEXT)).child("Add patch bundle"))
                        .child(small("GitHub repo (owner/repo), github.com link, or bundle URL", SUBTEXT)),
                )
                .child(ink(24.0)).on_click(cx.listener(|this, _, _, cx| {
                    this.bundle_input = Some(String::new());
                    this.start_typing(Input::Bundle);
                    cx.notify();
                }))
                .into_any_element();
        };
        let typing = self.typing && self.input == Input::Bundle;
        let field_text: AnyElement = if text.is_empty() && !typing {
            div().flex_1().min_w(px(0.0)).text_base().text_color(rgb(MUTED)).child("owner/repo or https://…").into_any_element()
        } else {
            div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_row()
                .items_center()
                .overflow_hidden()
                .child(self.edit_view(Input::Bundle, text))
                .into_any_element()
        };
        div()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .rounded(px(24.0))
            .bg(rgb(SURFACE))
            .child(div().text_base().font_weight(FontWeight::SEMIBOLD).child("Add patch bundle"))
            .child(
                div()
                    .id("bundle-field")
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_3()
                    .h(px(52.0))
                    .px_4()
                    .rounded(px(16.0))
                    .bg(rgb(SURFACE_HI))
                    .when(typing, |d| d.border_2().border_color(rgb(ACCENT)))
                    .child(icon("puzzle", 20.0, SUBTEXT))
                    .child(field_text)
                    .child(ink(16.0)).on_click(cx.listener(|this, ev: &ClickEvent, window, cx| {
                        this.tap_field(Input::Bundle, ev.position(), window);
                        cx.notify();
                    })),
            )
            .child(small(
                "Examples: MorpheApp/morphe-patches · https://github.com/owner/repo · https://example.com/patches-bundle.json · a direct .mpp link",
                MUTED,
            ))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap_2()
                    .child(button("bundle-cancel", "Cancel", false, cx.listener(|this, _, _, cx| {
                        this.stop_typing();
                        this.bundle_input = None;
                        cx.notify();
                    })).flex_1())
                    .child(button("bundle-submit", "Add", true, cx.listener(|this, _, _, cx| {
                        this.submit_bundle();
                        cx.notify();
                    })).flex_1()),
            )
            .into_any_element()
    }

    // ── Rendering: settings ─────────────────────────────────────────────────

    // ── Permissions ─────────────────────────────────────────────────────────

    fn refresh_perms(&mut self) {
        self.perms = Perms {
            notifications: platform::notifications_allowed(),
            battery: platform::ignoring_battery_optimizations(),
            installs: platform::can_request_installs(),
        };
        self.shizuku = platform::shizuku_state();
    }

    fn open_permissions(&mut self) {
        self.refresh_perms();
        self.go(Screen::Permissions);
    }

    fn render_permissions(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.perms;
        let card = |id: &'static str,
                    icon_name: &'static str,
                    name: &'static str,
                    desc: String,
                    state: Option<bool>,
                    action: &'static str,
                    f: fn(&mut Self),
                    cx: &mut Context<Self>| {
            let granted = state == Some(true);
            let trailing: AnyElement = if granted {
                icon_chip("check", "Allowed", GREEN).into_any_element()
            } else {
                button(id, action, state == Some(false), cx.listener(move |this, _, _, cx| {
                    f(this);
                    this.refresh_perms();
                    cx.notify();
                }))
                .into_any_element()
            };
            div()
                .flex()
                .flex_col()
                .gap_3()
                .p_4()
                .rounded(px(24.0))
                .bg(rgb(SURFACE))
                .when(state == Some(false), |d| d.border_1().border_color(tint(ACCENT, 0x50)))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_3()
                        .child(
                            div()
                                .size(px(44.0))
                                .flex_none()
                                .rounded(px(14.0))
                                .bg(tint(if granted { GREEN } else { ACCENT }, 0x24))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(icon(icon_name, 22.0, if granted { GREEN } else { ACCENT })),
                        )
                        .child(div().flex_1().min_w(px(0.0)).text_base().font_weight(FontWeight::SEMIBOLD).child(name))
                        .child(trailing),
                )
                .child(div().text_sm().text_color(rgb(SUBTEXT)).child(desc))
        };

        let shizuku_state = match self.shizuku.as_str() {
            "ready" => Some(true),
            "no_permission" => Some(false),
            _ => None,
        };
        let shizuku_desc = match self.shizuku.as_str() {
            "ready" => "Installs and updates silently, without a confirmation dialog.".to_string(),
            "no_permission" => "Shizuku is running. Allow Yamako to use it to install silently.".to_string(),
            _ => "Optional. Start Shizuku to install and update apps without a confirmation dialog.".to_string(),
        };
        let missing = [p.notifications, p.battery, p.installs].iter().filter(|x| !**x).count();

        let mut col = div()
            .flex()
            .flex_col()
            .gap_3()
            .px_4()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .px_1()
                    .pb_2()
                    .child(div().text_2xl().font_weight(FontWeight::BOLD).child("Let Yamako work in the background"))
                    .child(div().text_sm().text_color(rgb(SUBTEXT)).child(
                        "Updates are checked, patched and installed while you're away. These permissions keep that working.",
                    )),
            )
            .child(card(
                "perm-notif",
                "info",
                "Notifications",
                "Tells you when updates are ready, installed or need you.".into(),
                Some(p.notifications),
                "Allow",
                |_| platform::request_notifications(),
                cx,
            ))
            .child(card(
                "perm-battery",
                "shield",
                "No battery restrictions",
                "Stops Android from delaying or killing background updates. On Samsung, also set Battery to \"Unrestricted\" in the app's settings.".into(),
                Some(p.battery),
                "Allow",
                |_| platform::request_ignore_battery_optimizations(),
                cx,
            ))
            .child(card(
                "perm-install",
                "download",
                "Install apps",
                "Needed to install patched apps and Yamako updates with the system installer.".into(),
                Some(p.installs),
                "Allow",
                |_| platform::open_install_permission_settings(),
                cx,
            ))
            .child(card("perm-shizuku", "phone", "Shizuku", shizuku_desc, shizuku_state, "Allow", |_| platform::request_shizuku(), cx));

        col = col.child(
            div()
                .id("perm-app-settings")
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .px_2()
                .py_2()
                .child(icon("settings", 18.0, ACCENT))
                .child(div().text_sm().text_color(rgb(ACCENT)).child("Open the app's system settings"))
                .child(ink(12.0)).on_click(cx.listener(|_, _, _, cx| {
                    platform::open_app_settings();
                    cx.notify();
                })),
        );
        col = col.child(
            div().pt_2().flex().flex_col().child(button(
                "perm-done",
                if missing == 0 { "Done" } else { "Continue" },
                missing == 0,
                cx.listener(|this, _, _, cx| {
                    if this.history.is_empty() {
                        this.switch_tab(Screen::Home);
                    } else {
                        this.go_back();
                    }
                    cx.notify();
                }),
            )),
        );
        col.into_any_element()
    }

    fn open_updates(&mut self) {
        self.cache_bytes = None;
        self.refresh_perms();
        self.go(Screen::Updates);
        work(&self.engine, |e| Msg::Java(serde_json::json!({ "type": "_cacheSize", "bytes": e.cache_size() })));
    }

    fn render_updates(&self, cx: &mut Context<Self>) -> AnyElement {
        use mp_core::settings::{ApkCache, PatchFailure};
        let st = &self.settings;
        let mut col = div().flex().flex_col().gap_1().px_4();
        let group = || div().flex().flex_col().px_4().py_1().rounded(px(24.0)).bg(rgb(SURFACE));
        let note = |text: &'static str| div().pb_3().child(small(text, SUBTEXT));

        if !self.perms.notifications {
            col = col.child(div().pt_3().child(
                div()
                    .id("notif-warn")
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_3()
                    .p_4()
                    .rounded(px(20.0))
                    .bg(tint(YELLOW, 0x1c))
                    .child(icon("info", 20.0, YELLOW))
                    .child(div().flex_1().min_w(px(0.0)).text_sm().text_color(rgb(TEXT)).child(
                        "Notifications are off, so you won't hear about updates, and installs that need your OK can't ask.",
                    ))
                    .child(chip("Allow", ACCENT))
                    .child(ink(20.0)).on_click(cx.listener(|_, _, _, cx| {
                        platform::request_notifications();
                        cx.notify();
                    })),
            ));
        }

        // Checking
        let interval = match st.check_interval_hours {
            0 => "Off".to_string(),
            h => format!("Every {h} h"),
        };
        col = col.child(section("Checking")).child(
            group()
                .child(row("interval", "Check in the background", "For new app versions, patches and Yamako", value_text(interval), cx.listener(|this, _, _, cx| {
                    this.save_settings(|s| {
                        s.check_interval_hours = match s.check_interval_hours {
                            0 => 6,
                            6 => 12,
                            12 => 24,
                            _ => 0,
                        }
                    });
                    cx.notify();
                })))
                .child(divider())
                .child(row("app-check", "New app versions", "Ask Google Play for the managed apps", switch(st.app_update_check), cx.listener(|this, _, _, cx| {
                    this.save_settings(|s| s.app_update_check = !s.app_update_check);
                    cx.notify();
                })))
                .child(divider())
                .child(row("patch-check", "New patches", "Check the patch bundles", switch(st.patch_update_check), cx.listener(|this, _, _, cx| {
                    this.save_settings(|s| s.patch_update_check = !s.patch_update_check);
                    cx.notify();
                })))
                .child(divider())
                .child(row("bundle-auto", "Download new patches", "Keep the patch bundles up to date by themselves", switch(st.auto_bundle_update), cx.listener(|this, _, _, cx| {
                    this.save_settings(|s| s.auto_bundle_update = !s.auto_bundle_update);
                    cx.notify();
                }))),
        );

        // Automatic updates
        let silent = matches!(st.install_method, InstallMethod::Shizuku | InstallMethod::Root);
        let mut auto = group().child(row(
            "auto",
            "Update apps automatically",
            if silent { "Patch and install in the background, silently" } else { "Patch in the background; you tap a notification to install (silent with Shizuku or root)" },
            switch(st.auto_repatch),
            cx.listener(|this, _, _, cx| {
                this.save_settings(|s| s.auto_repatch = !s.auto_repatch);
                if this.settings.auto_repatch && !platform::notifications_allowed() {
                    platform::request_notifications();
                }
                cx.notify();
            }),
        ));
        if st.auto_repatch {
            auto = auto
                .child(divider())
                .child(row("auto-app", "When the app has a new version", "", switch(st.auto_on_app_update), cx.listener(|this, _, _, cx| {
                    this.save_settings(|s| s.auto_on_app_update = !s.auto_on_app_update);
                    cx.notify();
                })))
                .child(divider())
                .child(row("auto-patches", "When new patches are out", "Re-patch the installed version", switch(st.auto_on_patch_update), cx.listener(|this, _, _, cx| {
                    this.save_settings(|s| s.auto_on_patch_update = !s.auto_on_patch_update);
                    cx.notify();
                })));
        }
        auto = auto.child(divider()).child(row("run-now", "Run now", "Check and update right away", value_text("Run"), cx.listener(|this, _, _, cx| {
            platform::run_updates_now();
            this.toast("Checking in the background; results arrive as notifications", false);
            cx.notify();
        })));
        col = col.child(section("Automatic updates")).child(auto);

        // Versions & patches
        let failure = match st.on_patch_failure {
            PatchFailure::Skip => "Skip them",
            PatchFailure::Stop => "Stop",
        };
        col = col.child(section("Versions and patches")).child(
            group()
                .child(row(
                    "tested",
                    "Only tested versions",
                    "Update automatically only to app versions the patches were tested on",
                    switch(st.tested_versions_only),
                    cx.listener(|this, _, _, cx| {
                        this.save_settings(|s| s.tested_versions_only = !s.tested_versions_only);
                        cx.notify();
                    }),
                ))
                .child(divider())
                .child(row(
                    "failure",
                    "When patches fail",
                    if st.on_patch_failure == PatchFailure::Skip {
                        "Patch again without them and install the rest"
                    } else {
                        "Install nothing; you decide what to turn off"
                    },
                    value_text(failure),
                    cx.listener(|this, _, _, cx| {
                        this.save_settings(|s| {
                            s.on_patch_failure = match s.on_patch_failure {
                                PatchFailure::Skip => PatchFailure::Stop,
                                PatchFailure::Stop => PatchFailure::Skip,
                            }
                        });
                        cx.notify();
                    }),
                ))
                .child(note("Google Play only offers its newest version. With \"Only tested versions\" on, an app waits until its bundle has been tested on that version.")),
        );

        // Network
        let month = mp_engine::month_of(mp_engine::now());
        let used = self.library.mobile_usage.used(&month);
        let limit = match st.mobile_data_limit_mb {
            0 => "No limit".to_string(),
            mb if mb >= 1024 => format!("{} GB", mb / 1024),
            mb => format!("{mb} MB"),
        };
        let mut net = group().child(row(
            "mobile",
            "Use mobile data",
            "For background checks and automatic updates",
            switch(!st.wifi_only),
            cx.listener(|this, _, _, cx| {
                this.save_settings(|s| s.wifi_only = !s.wifi_only);
                cx.notify();
            }),
        ));
        if !st.wifi_only {
            net = net.child(divider()).child(row(
                "limit",
                "Monthly limit",
                format!("{} used this month by automatic updates", human_bytes(used)),
                value_text(limit),
                cx.listener(|this, _, _, cx| {
                    this.save_settings(|s| {
                        s.mobile_data_limit_mb = match s.mobile_data_limit_mb {
                            0 => 250,
                            250 => 500,
                            500 => 1024,
                            1024 => 2048,
                            2048 => 5120,
                            _ => 0,
                        }
                    });
                    cx.notify();
                }),
            ));
            net = net.child(note("An update that doesn't fit what's left of the limit waits for Wi-Fi. Downloads you start yourself don't count."));
        }
        let net = net.child(divider()).child(self.token_settings(cx));
        col = col.child(section("Network")).child(net);

        // Downloaded APKs
        let (cache_label, cache_desc) = match st.apk_cache {
            ApkCache::KeepLatest => ("Keep newest", "Re-patching the same version needs no download; older ones are deleted"),
            ApkCache::KeepAll => ("Keep all", "Every downloaded version stays until you clear it"),
            ApkCache::DeleteAfterInstall => ("Delete", "Deleted after installing; re-patching downloads again"),
        };
        let size = match self.cache_bytes {
            Some(b) => human_bytes(b),
            None => "…".to_string(),
        };
        col = col.child(section("Downloaded APKs")).child(
            group()
                .child(row("cache", "After installing", cache_desc, value_text(cache_label), cx.listener(|this, _, _, cx| {
                    this.save_settings(|s| {
                        s.apk_cache = match s.apk_cache {
                            ApkCache::KeepLatest => ApkCache::KeepAll,
                            ApkCache::KeepAll => ApkCache::DeleteAfterInstall,
                            ApkCache::DeleteAfterInstall => ApkCache::KeepLatest,
                        }
                    });
                    cx.notify();
                })))
                .child(divider())
                .child(row("clear", "Clear downloaded APKs", format!("{size} in use"), value_text("Clear"), cx.listener(|this, _, _, cx| {
                    if this.job.as_ref().is_some_and(|j| matches!(j.stage, Stage::Preparing | Stage::Patching | Stage::Installing)) {
                        this.toast("Wait until the patch job is done", true);
                    } else {
                        work(&this.engine, |e| {
                            e.clear_cache();
                            Msg::Java(serde_json::json!({ "type": "_cacheSize", "bytes": e.cache_size() }))
                        });
                        this.toast("Cleared", false);
                    }
                    cx.notify();
                }))),
        );
        col.into_any_element()
    }
}

// ── Small pieces ────────────────────────────────────────────────────────────

fn hint(text: impl Into<SharedString>) -> Div {
    div().px_4().py_6().flex().justify_center().text_sm().text_color(rgb(SUBTEXT)).child(text.into())
}

use gpui::Div;

fn banner(icon_name: &str, head: String, body: String, action: impl IntoElement) -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap_3()
        .p_4()
        .rounded(px(24.0))
        .bg(rgb(ACCENT_CONTAINER))
        .child(icon(icon_name, 26.0, ACCENT))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1().min_w(px(0.0))
                .gap(px(2.0))
                .child(div().text_base().font_weight(FontWeight::SEMIBOLD).child(head))
                .child(small(body, SUBTEXT)),
        )
        .child(action)
}

fn fact(name: &str, value: String) -> Div {
    div()
        .flex_1().min_w(px(0.0))
        .flex()
        .flex_col()
        .items_center()
        .gap_1()
        .px_1()
        .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).text_color(rgb(TEXT)).child(value))
        .child(small(name.to_string(), MUTED))
}

fn radio(on: bool) -> Div {
    div()
        .size(px(22.0))
        .flex_none()
        .rounded_full()
        .border_2()
        .border_color(rgb(if on { ACCENT } else { MUTED }))
        .flex()
        .items_center()
        .justify_center()
        .when(on, |d| d.child(div().size(px(10.0)).rounded_full().bg(rgb(ACCENT))))
}

fn step_dot(name: &str, color: u32) -> AnyElement {
    div()
        .size(px(28.0))
        .flex_none()
        .rounded_full()
        .bg(tint(color, 0x30))
        .flex()
        .items_center()
        .justify_center()
        .child(icon(name, 18.0, color))
        .into_any_element()
}

fn step_dot_active() -> AnyElement {
    div()
        .size(px(28.0))
        .flex_none()
        .rounded_full()
        .border_2()
        .border_color(rgb(ACCENT))
        .flex()
        .items_center()
        .justify_center()
        .child(div().size(px(12.0)).rounded_full().bg(rgb(ACCENT)))
        .into_any_element()
}

fn step_dot_idle() -> AnyElement {
    div().size(px(28.0)).flex_none().rounded_full().border_2().border_color(rgb(SURFACE_TOP)).into_any_element()
}

fn safe_area(_window: &Window) -> (f32, f32) {
    #[cfg(target_os = "android")]
    {
        if let Some(platform) = gpui_mobile::android::jni::platform() {
            if let Some(win) = platform.primary_window() {
                let i = win.safe_area_insets_logical();
                return (i.top, i.bottom);
            }
        }
    }
    (0.0, 0.0)
}

impl Render for Yamako {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.safe_top == 0.0 {
            let (t, b) = safe_area(window);
            self.safe_top = t;
            self.safe_bottom = b;
        }
        self.apply_typed();
        self.schedule_caret(cx);
        if matches!(self.screen, Screen::Job) {
            if let Some(job) = &self.job {
                let moving = (gauge::job_target(job, self.gauge.get().0).0 - self.gauge.get().0).abs() > 0.0005;
                if moving || matches!(job.stage, Stage::Preparing | Stage::Patching | Stage::Installing) {
                    window.request_animation_frame();
                }
            }
        }
        if !self.focus.is_focused(window) {
            window.focus(&self.focus, cx);
        }
        let (shift, rise, fade) = self.transition(window);
        let tab = self.screen.is_tab();
        // A JNI call: only when the bar color actually changes.
        let nav_color = if tab || matches!(self.screen, Screen::App(_)) { SURFACE } else { BG };
        if self.chrome != Some(nav_color) {
            self.chrome = Some(nav_color);
            gpui_mobile::set_system_chrome(&gpui_mobile::SystemChromeStyle {
                status_bar_color: Some(BG),
                status_bar_style: gpui_mobile::StatusBarContentStyle::Light,
                navigation_bar_color: Some(nav_color),
            });
        }

        let content = match self.screen.clone() {
            Screen::Home => self.render_home(cx),
            Screen::Discover => self.render_discover(cx),
            Screen::App(pkg) => self.render_app(&pkg, cx),
            Screen::Job => self.render_job(cx),
            Screen::Settings => self.render_settings(cx),
            Screen::Updates => self.render_updates(cx),
            Screen::Permissions => self.render_permissions(cx),
            Screen::Credits => self.render_credits(),
            Screen::SettingsPage(p) => self.render_settings_page(p, cx),
            Screen::Release(repo) => self.render_release(&repo, cx),
            Screen::Tasks => self.render_tasks(cx),
            Screen::Versions(pkg) => self.render_versions(&pkg, cx),
        };
        self.sync_job_notice();

        let mut root = div()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, _, cx| {
                if this.typing && this.edit_key(&ev.keystroke.key, ev.keystroke.modifiers.shift) {
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                if ev.keystroke.key == "escape" && this.can_go_back() {
                    this.go_back();
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .child(div().h(px(self.safe_top)))
            .child(self.header(cx));
        if let Some(b) = &self.busy {
            root = root.child(
                div()
                    .mx_4()
                    .mb_2()
                    .px_3()
                    .py_2()
                    .rounded_full()
                    .bg(rgb(SURFACE_HI))
                    .flex()
                    .flex_row()
                    .gap_2()
                    .items_center()
                    .child(icon("download", 16.0, ACCENT))
                    .child(small(b.clone(), TEXT)),
            );
        }
        let device_list = self.screen == Screen::Discover && self.mode == Mode::Device && self.local_apps.is_some();
        root = if device_list {
            root.child(div().flex_1().min_h(px(0.0)).flex().flex_col().relative().top(px(rise)).opacity(fade).child(self.render_device_list(cx)))
        } else {
            let pull = self.pull_indicator(window);
            root.child(
                div()
                    .flex_1()
                    .min_h(px(0.0))
                    .relative()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .id(SharedString::from(format!("scroll-{:?}", self.screen)))
                            .relative()
                            .left(px(shift))
                            .top(px(rise))
                            .opacity(fade)
                            .flex_1().min_w(px(0.0))
                            .overflow_y_scroll()
                            // A sideways swipe must not scroll the page.
                            .restrict_scroll_to_axis()
                            .track_scroll(&self.scroll_handle())
                            .on_scroll(cx.listener(|this, ev: &gpui::ScrollEvent, _, cx| this.on_pull(ev, cx)))
                            .child(content)
                            .child(div().h(px(24.0))),
                    )
                    .children(pull),
            )
        };
        if let Some((text, error, _)) = self.toast.clone() {
            root = root.child(
                div()
                    .id("toast")
                    .mx_4()
                    .mb_2()
                    .px_4()
                    .py_3()
                    .rounded(px(16.0))
                    .bg(rgb(SURFACE_TOP))
                    .flex()
                    .flex_row()
                    .gap_3()
                    .items_center()
                    .child(icon(if error { "error" } else { "check" }, 18.0, if error { RED } else { GREEN }))
                    .child(div().flex_1().min_w(px(0.0)).text_sm().text_color(rgb(TEXT)).child(text))
                    .child(ink(16.0)).on_click(cx.listener(|this, _, _, cx| {
                        this.toast = None;
                        cx.notify();
                    })),
            );
        }
        if tab {
            root = root.child(self.nav_bar(cx));
        } else if let Screen::App(pkg) = self.screen.clone() {
            if self.app_tab == AppTab::Patch {
                root = root.child(self.app_action_bar(&pkg, cx));
            }
        } else if let Screen::Release(repo) = self.screen.clone() {
            root = root.child(self.release_action_bar(&repo, cx));
        }
        let bottom = if tab || matches!(self.screen, Screen::App(_) | Screen::Release(_)) { SURFACE } else { BG };
        let root = root.child(div().h(px(self.safe_bottom)).bg(rgb(bottom)));
        let root = match self.confirm.clone() {
            Some(confirm) => root.child(self.confirm_dialog(confirm, cx)),
            None => match self.app_menu.clone() {
                Some((pkg, since)) => root.child(self.app_menu_sheet(&pkg, since, window, cx)),
                None => root,
            },
        };
        root
    }
}
