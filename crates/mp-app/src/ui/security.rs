//! Security tab of the app page: what each bundle's code can do.

use super::*;
use mp_engine::mp_security::{self as sec, permission_severity, BundleReport, Check, Finding, Part, PermissionDiff, Report as SecReport, Runs, Severity, SourceLinks};

/// Chip text for a running scan. Community scans download first (0–85 %).
fn scan_label(p: Option<u8>, community: bool) -> String {
    match p {
        Some(p) if community && p < 85 => format!("Downloading {p}%"),
        Some(p) => format!("Scanning {p}%"),
        None => "Scanning…".into(),
    }
}

/// Permissions a patched build added (and dropped) compared to the original.
pub(super) fn permission_diff_card(diff: &PermissionDiff, title: &str) -> AnyElement {
    let worst = diff.worst();
    let (head, color) = match worst {
        Some(Severity::High) => ("Asks for sensitive new permissions", RED),
        Some(Severity::Warning) => ("Asks for new permissions worth a look", YELLOW),
        Some(Severity::Info) => ("Adds harmless permissions", GREEN),
        None => ("No new permissions", GREEN),
    };
    let mut col = div()
        .flex()
        .flex_col()
        .gap_2()
        .p_4()
        .rounded(px(24.0))
        .bg(rgb(SURFACE))
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .child(icon("shield", 20.0, color))
                .child(div().flex_1().min_w(px(0.0)).text_base().font_weight(FontWeight::SEMIBOLD).text_color(rgb(TEXT)).child(head)),
        )
        .child(small(format!("{title} (v{}) compared to the original APK", diff.version), MUTED));
    for p in &diff.added {
        let c = match permission_severity(p) {
            Severity::High => RED,
            Severity::Warning => YELLOW,
            Severity::Info => MUTED,
        };
        col = col.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .child(div().size(px(8.0)).flex_none().rounded_full().bg(rgb(c)))
                .child(div().text_sm().text_color(rgb(TEXT)).child(format!("+ {}", p.strip_prefix("android.permission.").unwrap_or(p)))),
        );
    }
    if !diff.removed.is_empty() {
        let names: Vec<&str> = diff.removed.iter().map(|p| p.strip_prefix("android.permission.").unwrap_or(p)).collect();
        col = col.child(small(format!("Removed: {}", names.join(", ")), SUBTEXT));
    }
    col.into_any_element()
}

/// Scan state of one bundle (key: patch source repo, or the community
/// bundle's source input).
#[derive(Clone)]
pub(super) enum SecState {
    /// Looking for a stored report.
    Looking,
    /// Community bundle with no report yet.
    NotScanned,
    /// Downloading (percent) / scanning.
    Scanning(Option<u8>),
    Done { version: Option<String>, report: SecReport },
    Failed(String),
}

/// A bundle shown on the Security tab.
struct Target {
    key: String,
    name: String,
    owner: Option<String>,
    added: bool,
    prerelease: bool,
    avatar: Option<String>,
    /// Project page (for sources that aren't GitHub `owner/repo`).
    page: Option<String>,
}

impl Yamako {
    fn check_on(&self, check: Check) -> bool {
        let s = &self.settings.security;
        match check {
            Check::Network => s.network,
            Check::PersonalData => s.personal_data,
            Check::CodeLoading => s.code_loading,
            Check::Permissions => s.permissions,
            Check::Crypto => s.crypto,
        }
    }

    fn shown(&self, f: &Finding) -> bool {
        self.check_on(f.check) && (self.settings.security.libraries || !f.library_only)
    }

    /// Added bundles with patches for the app (universal ones count: they
    /// are what apps without dedicated patches get), then community ones.
    fn security_targets(&self, pkg: &str) -> Vec<Target> {
        let base = self.base(pkg);
        let mut out = Vec::new();
        for (src, list) in &self.lists {
            if list.for_package(base).next().is_some() {
                let name = self.settings.patch_sources.iter().find(|s| &s.repo == src).map_or(src.clone(), |s| s.name.clone());
                out.push(Target { key: src.clone(), name, owner: None, added: true, prerelease: false, avatar: None, page: None });
            }
        }
        if let Some(Ok(list)) = self.catalog.get(base) {
            for b in list.iter().filter(|b| !self.is_added(b)) {
                out.push(Target {
                    key: b.source_input(),
                    name: b.repo.clone(),
                    owner: Some(b.owner.clone()),
                    added: false,
                    prerelease: b.prerelease,
                    avatar: b.avatar_url.clone(),
                    page: Some(b.page_url()),
                });
            }
        }
        out
    }

    /// Load reports that are local: scan added bundles, find stored
    /// community reports.
    pub(super) fn ensure_security(&mut self, pkg: &str) {
        if !self.settings.security.enabled {
            return;
        }
        if !self.perm_diffs.contains_key(pkg) {
            self.perm_diffs.insert(pkg.to_string(), None);
            let p = pkg.to_string();
            work(&self.engine, move |e| {
                let diff = e.permission_diff(&p);
                Msg::Java(serde_json::json!({ "type": "_permStored", "package": p, "diff": diff }))
            });
        }
        for t in self.security_targets(pkg) {
            if self.security.contains_key(&t.key) {
                continue;
            }
            let key = t.key.clone();
            if t.added {
                self.security.insert(key.clone(), SecState::Scanning(None));
                work(&self.engine, move |e| {
                    let mut last = 0u8;
                    let progress_key = key.clone();
                    let result = e.security_report_with(&key, |pct| {
                        if pct != last {
                            last = pct;
                            queue::push(Msg::Java(serde_json::json!({ "type": "_securityProgress", "key": progress_key, "pct": pct })));
                        }
                    });
                    Msg::Java(match result {
                        Ok(r) => serde_json::json!({ "type": "_security", "key": key, "report": r }),
                        Err(err) => serde_json::json!({ "type": "_security", "key": key, "error": format!("{err:#}") }),
                    })
                });
            } else {
                self.security.insert(key.clone(), SecState::Looking);
                work(&self.engine, move |e| {
                    Msg::Java(match e.stored_community_report(&key) {
                        Some((version, r)) => serde_json::json!({ "type": "_security", "key": key, "version": version, "report": r }),
                        None => serde_json::json!({ "type": "_security", "key": key, "none": true }),
                    })
                });
            }
        }
    }

    /// Download a community bundle and scan it (off the engine lock).
    fn scan_community(&mut self, key: String, prerelease: bool) {
        self.security.insert(key.clone(), SecState::Scanning(Some(0)));
        let engine = self.engine.clone();
        std::thread::spawn(move || {
            let Some((gh, paths)) = engine.lock().ok().map(|e| (e.gh.clone(), e.paths.clone())) else { return };
            let mut last = 0u8;
            let progress_key = key.clone();
            let result = Engine::scan_community(&gh, &paths, &key, prerelease, |pct| {
                if pct != last {
                    last = pct;
                    queue::push(Msg::Java(serde_json::json!({ "type": "_securityProgress", "key": progress_key, "pct": pct })));
                }
            });
            queue::push(Msg::Java(match result {
                Ok((version, r)) => serde_json::json!({ "type": "_security", "key": key, "version": version, "report": r }),
                Err(err) => serde_json::json!({ "type": "_security", "key": key, "error": format!("{err:#}") }),
            }));
        });
    }

    /// Patching finished: compare permissions before installing, and stop
    /// for a look when the build asks for sensitive new ones.
    pub(super) fn check_job_permissions(&mut self) {
        let sec = &self.settings.security;
        let Some(job) = &mut self.job else { return };
        if !(sec.enabled && sec.permissions) || job.inputs.is_empty() {
            self.install_job_output();
            return;
        }
        let Some(output) = job.output.clone() else { return };
        job.step = "Checking permissions".into();
        let (inputs, version, pkg) = (job.inputs.clone(), job.version_name.clone(), job.package.clone());
        let base = self.base(&pkg).to_string();
        std::thread::spawn(move || {
            let mut before = Vec::new();
            for path in &inputs {
                if let Some((_, perms)) = platform::apk_permissions(path) {
                    before.extend(perms);
                }
            }
            let event = match platform::apk_permissions(&output) {
                Some((out_pkg, after)) if !before.is_empty() => {
                    let diff = PermissionDiff::new(&version, mp_engine::now(), &before, &after, &[&base, &pkg, &out_pkg]);
                    serde_json::json!({ "type": "_permDiff", "package": pkg, "diff": diff })
                }
                _ => serde_json::json!({ "type": "_permDiff", "package": pkg }),
            };
            queue::push(Msg::Java(event));
        });
    }

    pub(super) fn on_perm_diff(&mut self, v: &serde_json::Value) {
        let pkg = v["package"].as_str().unwrap_or_default().to_string();
        let diff = serde_json::from_value::<PermissionDiff>(v["diff"].clone()).ok();
        if let Some(d) = diff.clone() {
            let p = pkg.clone();
            self.perm_diffs.insert(p.clone(), Some(d.clone()));
            work(&self.engine, move |e| match e.save_permission_diff(&p, &d) {
                Ok(()) => Msg::Java(serde_json::json!({ "type": "_noop" })),
                Err(err) => Msg::Error(format!("Saving permission check: {err:#}")),
            });
        }
        let Some(job) = self.job.as_mut().filter(|j| j.package == pkg && j.stage == Stage::Patching) else { return };
        match diff {
            None => {
                job.log.push("Couldn't compare permissions with the original APK".into());
                self.install_job_output();
            }
            Some(d) => {
                let sensitive: Vec<&str> = d
                    .added
                    .iter()
                    .filter(|p| permission_severity(p) == Severity::High)
                    .map(|p| p.strip_prefix("android.permission.").unwrap_or(p))
                    .collect();
                if sensitive.is_empty() {
                    job.perm_diff = Some(d);
                    self.install_job_output();
                } else {
                    job.step = format!(
                        "This build asks for sensitive permissions the original doesn't: {}. Check the patches you picked, then tap Install if that's expected.",
                        sensitive.join(", ")
                    );
                    job.stage = Stage::WaitingUser;
                    job.perm_diff = Some(d);
                }
            }
        }
    }

    pub(super) fn on_security_event(&mut self, v: &serde_json::Value) {
        let key = v["key"].as_str().unwrap_or_default().to_string();
        match v["type"].as_str() {
            Some("_securityProgress") => {
                if let Some(SecState::Scanning(p)) = self.security.get_mut(&key) {
                    *p = v["pct"].as_u64().map(|x| x as u8);
                }
            }
            _ => {
                let state = if v["none"].as_bool() == Some(true) {
                    SecState::NotScanned
                } else if let Some(e) = v["error"].as_str() {
                    SecState::Failed(e.to_string())
                } else {
                    match serde_json::from_value::<SecReport>(v["report"].clone()) {
                        Ok(report) => SecState::Done { version: v["version"].as_str().map(str::to_string), report },
                        Err(e) => SecState::Failed(format!("bad report: {e}")),
                    }
                };
                self.security.insert(key, state);
            }
        }
    }

    fn relevant(pkg: &str, part: &Part) -> bool {
        part.relevant_to(pkg)
    }

    fn verdict(&self, pkg: &str, report: &SecReport) -> Option<Severity> {
        report
            .parts
            .iter()
            .filter(|p| Self::relevant(pkg, p))
            .flat_map(|p| &p.findings)
            .filter(|f| self.shown(f))
            .map(|f| f.effective_severity())
            .max()
    }

    /// Bundles with patches selected for the next patch run.
    fn selected_sources(&self, pkg: &str) -> Vec<(String, String)> {
        self.selection(pkg)
            .into_iter()
            .filter(|(_, names)| !names.is_empty())
            .map(|(src, _)| {
                let name = self.settings.patch_sources.iter().find(|s| s.repo == src).map_or(src.clone(), |s| s.name.clone());
                (src, name)
            })
            .collect()
    }

    /// Sensitive findings (bundle name, finding title) in the bundles the
    /// next patch run uses.
    pub(super) fn sensitive_findings(&self, pkg: &str) -> Vec<(String, String)> {
        if !self.settings.security.enabled {
            return Vec::new();
        }
        let mut out: Vec<(String, String)> = Vec::new();
        for (src, name) in self.selected_sources(pkg) {
            let Some(SecState::Done { report, .. }) = self.security.get(&src) else { continue };
            for p in report.parts.iter().filter(|p| Self::relevant(pkg, p)) {
                for f in p.findings.iter().filter(|f| self.shown(f) && f.effective_severity() == Severity::High) {
                    if !out.iter().any(|(b, t)| *b == name && *t == f.title) {
                        out.push((name.clone(), f.title.clone()));
                    }
                }
            }
        }
        out
    }

    /// Dot on the Security tab: red/yellow when the picked bundles have
    /// sensitive or noteworthy findings.
    pub(super) fn security_dot(&self, pkg: &str) -> Option<u32> {
        let worst = self
            .selected_sources(pkg)
            .iter()
            .filter_map(|(src, _)| match self.security.get(src) {
                Some(SecState::Done { report, .. }) => self.verdict(pkg, report),
                _ => None,
            })
            .max();
        match worst {
            Some(Severity::High) => Some(RED),
            Some(Severity::Warning) => Some(YELLOW),
            _ => None,
        }
    }

    /// Security summary on the Patch tab, for the bundles about to be used.
    pub(super) fn patch_security_card(&self, pkg: &str, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.settings.security.enabled {
            return None;
        }
        let selected = self.selected_sources(pkg);
        if selected.is_empty() {
            return None;
        }
        let mut worst: Option<Severity> = None;
        let mut pending = false;
        // Overall progress of the pending scans, as (sum of percents, count).
        let mut prog = (0u32, 0u32);
        let mut rows = div().flex().flex_col().gap_2();
        for (src, name) in &selected {
            let chip_el: AnyElement = match self.security.get(src) {
                Some(SecState::Done { report, .. }) => {
                    let v = self.verdict(pkg, report);
                    worst = worst.max(v);
                    match v {
                        Some(Severity::High) => chip("Sensitive access", RED),
                        Some(Severity::Warning) => chip("Worth a look", YELLOW),
                        _ => chip("Nothing risky", GREEN),
                    }
                    .into_any_element()
                }
                Some(SecState::Scanning(p)) => {
                    pending = true;
                    prog = (prog.0 + p.unwrap_or(0) as u32, prog.1 + 1);
                    chip(scan_label(*p, false), ACCENT).into_any_element()
                }
                Some(SecState::Looking) => {
                    pending = true;
                    prog.1 += 1;
                    chip("Scanning…", ACCENT).into_any_element()
                }
                // No scan was started: only wait while the patch lists load.
                None if self.listing.is_some() || self.lists.is_empty() => {
                    pending = true;
                    chip("Scanning…", ACCENT).into_any_element()
                }
                _ => chip("Not scanned", MUTED).into_any_element(),
            };
            rows = rows.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().min_w(px(0.0)).text_sm().text_color(rgb(TEXT)).child(name.clone()))
                    .child(chip_el),
            );
        }
        let sensitive = self.sensitive_findings(pkg);
        let (title, color, text) = match worst {
            _ if pending => ("Checking the patches", ACCENT, "Reading the code of the bundles you picked…".to_string()),
            Some(Severity::High) => (
                "Check before patching",
                RED,
                "The bundles you picked contain code that can reach sensitive data or features:".to_string(),
            ),
            Some(Severity::Warning) => ("Some things worth a look", YELLOW, "Nothing highly sensitive, but some access is worth knowing about.".to_string()),
            _ => ("No risky access found", GREEN, "The code of the bundles you picked doesn't reach sensitive data.".to_string()),
        };
        let mut card = div()
            .id("patch-security")
            .flex()
            .flex_col()
            .gap_2()
            .p_4()
            .rounded(px(20.0))
            .bg(tint(color, 0x1c))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(icon("shield", 20.0, color))
                    .child(div().flex_1().min_w(px(0.0)).text_base().font_weight(FontWeight::SEMIBOLD).text_color(rgb(TEXT)).child(title))
                    .child(small("Details", ACCENT)),
            )
            .child(small(text, SUBTEXT));
        if pending && prog.1 > 0 {
            let done = prog.0 as f32 / (prog.1 as f32 * 100.0);
            card = card.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_3()
                    .child(div().flex_1().child(progress_bar(done)))
                    .child(small(format!("{}%", (done * 100.0).round() as u32), ACCENT)),
            );
        }
        for (bundle, f) in sensitive.iter().take(5) {
            card = card.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(div().size(px(8.0)).flex_none().rounded_full().bg(rgb(RED)))
                    .child(div().flex_1().min_w(px(0.0)).text_sm().text_color(rgb(TEXT)).child(format!("{f} ({bundle})"))),
            );
        }
        if sensitive.len() > 5 {
            card = card.child(small(format!("+{} more", sensitive.len() - 5), SUBTEXT));
        }
        let card = card.child(divider()).child(rows).child(ink(12.0)).on_click(cx.listener(|this, _, _, cx| {
            this.app_tab = AppTab::Security;
            if let Screen::App(p) = this.screen.clone() {
                this.ensure_security(&p);
                for (src, _) in this.selected_sources(&p) {
                    this.sec_open.insert(src);
                }
            }
            cx.notify();
        }));
        Some(card.into_any_element())
    }

    /// Write a Markdown report of every bundle for `pkg` and open the share
    /// sheet (e.g. to ask an AI assistant whether it looks safe).
    fn share_security_report(&mut self, pkg: &str) {
        let targets = self.security_targets(pkg);
        let selection = self.selection(pkg);
        let versions: Vec<Option<String>> = targets
            .iter()
            .map(|t| match self.security.get(&t.key) {
                Some(SecState::Done { version: Some(v), .. }) => Some(v.clone()),
                _ => self.library.bundle(&t.key).map(|b| b.version.clone()),
            })
            .collect();
        let selected: Vec<Vec<String>> = targets
            .iter()
            .map(|t| selection.iter().find(|(s, _)| *s == t.key).map(|(_, n)| n.clone()).unwrap_or_default())
            .collect();
        let bundles: Vec<BundleReport> = targets
            .iter()
            .enumerate()
            .map(|(i, t)| BundleReport {
                name: &t.name,
                source: &t.key,
                version: versions[i].as_deref(),
                added: t.added,
                selected: &selected[i],
                report: match self.security.get(&t.key) {
                    Some(SecState::Done { report, .. }) => Some(report),
                    _ => None,
                },
                page: t.page.as_deref(),
            })
            .collect();
        if bundles.iter().all(|b| b.report.is_none()) {
            self.toast("Nothing scanned yet: scan a bundle first", true);
            return;
        }
        let label = self.app_label(pkg);
        let version = self.target_version(pkg);
        let perms = self.perm_diffs.get(pkg).cloned().flatten();
        let text = sec::markdown(&label, self.base(pkg), version.as_deref(), &bundles, perms.as_ref(), mp_engine::now());
        let dir = platform::cache_dir().map(PathBuf::from).unwrap_or_else(|| PathBuf::from(".")).join("reports");
        let _ = std::fs::create_dir_all(&dir);
        let day = sec::utc(mp_engine::now()).chars().take(10).collect::<String>();
        let file = dir.join(format!("yamako-security-{}-{day}.md", self.base(pkg)));
        match std::fs::write(&file, text) {
            Ok(()) => platform::share_file(&file.to_string_lossy(), "text/plain", &format!("Yamako security report: {label}")),
            Err(e) => self.toast(format!("Couldn't write the report: {e}"), true),
        }
    }

    pub(super) fn render_security_tab(&self, pkg: &str, cx: &mut Context<Self>) -> AnyElement {
        let mut col = div().flex().flex_col().gap_3().px_4();
        col = col.child(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .p_4()
                .rounded(px(24.0))
                .bg(rgb(SURFACE))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child(icon("shield", 20.0, ACCENT))
                        .child(div().text_base().font_weight(FontWeight::SEMIBOLD).text_color(rgb(TEXT)).child("What the patches can do")),
                )
                .child(small(
                    "Yamako reads each bundle's code and lists what it is able to do: talk to servers, read personal data, load code, name permissions. It can't see what the code really does when it runs, so treat findings as things to check, not proof.",
                    SUBTEXT,
                ))
                .child(small("The bundles are open source: tap a finding to find its code on GitHub. Choose which checks to show in Settings → Security.", MUTED))
                .child(
                    div()
                        .pt_1()
                        .child(
                            button("sec-share", "Share report", false, {
                                let p = pkg.to_string();
                                cx.listener(move |this, _, _, cx| {
                                    this.share_security_report(&p);
                                    cx.notify();
                                })
                            })
                            .h(px(44.0)),
                        )
                        .child(small(
                            "A Markdown file with every finding and address, written so you can hand it to ChatGPT or a person and ask whether it looks safe.",
                            MUTED,
                        )),
                ),
        );
        if self.settings.security.permissions {
            if let Some(Some(diff)) = self.perm_diffs.get(pkg) {
                col = col.child(permission_diff_card(diff, "Your last patched build"));
            }
        }
        let targets = self.security_targets(pkg);
        if targets.is_empty() {
            let loading = self.catalog.get(self.base(pkg)).is_none();
            return col
                .child(hint(if loading { "Loading bundles…" } else { "No bundles with patches for this app" }))
                .into_any_element();
        }
        for (i, t) in targets.iter().enumerate() {
            col = col.child(self.security_card(i, pkg, t, cx));
        }
        col.into_any_element()
    }

    fn security_card(&self, i: usize, pkg: &str, t: &Target, cx: &mut Context<Self>) -> AnyElement {
        let state = self.security.get(&t.key).cloned().unwrap_or(SecState::Looking);
        let open = self.sec_open.contains(&t.key);
        let avatar = t
            .avatar
            .as_deref()
            .and_then(icons::remote)
            .map(IconSrc::File)
            .unwrap_or_else(|| letter_icon(&t.name, &t.key));
        let (verdict, line): (AnyElement, String) = match &state {
            SecState::Looking => (chip("…", MUTED).into_any_element(), String::new()),
            SecState::NotScanned => {
                let (key, pre) = (t.key.clone(), t.prerelease);
                (
                    button(("sec-scan", i), "Scan", true, cx.listener(move |this, _, _, cx| {
                        this.scan_community(key.clone(), pre);
                        cx.notify();
                    }))
                    .h(px(36.0))
                    .into_any_element(),
                    "Not scanned yet. Scanning downloads the bundle once.".into(),
                )
            }
            SecState::Scanning(p) => (
                chip(scan_label(*p, !t.added), ACCENT).into_any_element(),
                String::new(),
            ),
            SecState::Failed(e) => {
                let key = t.key.clone();
                let (added, pre) = (t.added, t.prerelease);
                (
                    button(("sec-retry", i), "Retry", false, cx.listener(move |this, _, _, cx| {
                        this.security.remove(&key);
                        if added {
                            if let Screen::App(p) = this.screen.clone() {
                                this.ensure_security(&p);
                            }
                        } else {
                            this.scan_community(key.clone(), pre);
                        }
                        cx.notify();
                    }))
                    .h(px(36.0))
                    .into_any_element(),
                    format!("Scan failed: {e}"),
                )
            }
            SecState::Done { report, version } => {
                let (text, color) = match self.verdict(pkg, report) {
                    Some(Severity::High) => ("Sensitive access", RED),
                    Some(Severity::Warning) => ("Worth a look", YELLOW),
                    _ => ("Nothing risky", GREEN),
                };
                let mut counts = [0usize; 3];
                for f in report.parts.iter().filter(|p| Self::relevant(pkg, p)).flat_map(|p| &p.findings).filter(|f| self.shown(f)) {
                    counts[f.effective_severity() as usize] += 1;
                }
                let mut bits = Vec::new();
                if counts[2] > 0 {
                    bits.push(format!("{} sensitive", counts[2]));
                }
                if counts[1] > 0 {
                    bits.push(format!("{} to review", counts[1]));
                }
                if counts[0] > 0 {
                    bits.push(format!("{} info", counts[0]));
                }
                if bits.is_empty() {
                    bits.push("No findings in the enabled checks".into());
                }
                if let Some(v) = version {
                    bits.push(v.clone());
                }
                (chip(text, color).into_any_element(), bits.join(" · "))
            }
        };
        let key_toggle = t.key.clone();
        let done = matches!(state, SecState::Done { .. });
        let mut card = div().flex().flex_col().gap_3().p_4().rounded(px(24.0)).bg(rgb(SURFACE)).child(
            div()
                .id(("sec-head", i))
                .flex()
                .flex_row()
                .items_center()
                .gap_3()
                .child(app_icon(avatar, 40.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w(px(0.0))
                        .gap(px(2.0))
                        .child(div().text_base().font_weight(FontWeight::SEMIBOLD).text_color(rgb(TEXT)).child(t.name.clone()))
                        .child(small(
                            match (&t.owner, t.added) {
                                (_, true) => "Added bundle".to_string(),
                                (Some(o), false) => format!("{o} · community"),
                                (None, false) => "Community".to_string(),
                            },
                            MUTED,
                        )),
                )
                .child(verdict)
                .when(done, |d| d.child(icon(if open { "expand_less" } else { "expand_more" }, 22.0, SUBTEXT)))
                .child(ink(12.0)).on_click(cx.listener(move |this, _, _, cx| {
                    if !this.sec_open.remove(&key_toggle) {
                        this.sec_open.insert(key_toggle.clone());
                    }
                    cx.notify();
                })),
        );
        if !line.is_empty() {
            card = card.child(small(line, SUBTEXT));
        }
        let download = match &state {
            SecState::Done { report, .. } => report.download_url.clone(),
            _ => None,
        };
        let links = SourceLinks::new(&t.key, t.page.as_deref(), download.as_deref());
        if let Some(l) = &links {
            let url = l.code();
            card = card.child(
                div()
                    .id(("sec-source", i))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(icon("github", 16.0, ACCENT))
                    .child(div().text_sm().font_weight(FontWeight::MEDIUM).text_color(rgb(ACCENT)).child(match &l.tag {
                        Some(tag) => format!("Source code ({tag})"),
                        None => "Source code".to_string(),
                    }))
                    .child(icon("open", 14.0, ACCENT))
                    .child(ink(12.0)).on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        platform::open_url(&url);
                    }),
            );
        }
        if let (true, SecState::Done { report, .. }) = (open, &state) {
            let (mine, other): (Vec<&Part>, Vec<&Part>) = report.parts.iter().partition(|p| Self::relevant(pkg, p));
            for p in mine {
                card = card.child(divider()).child(self.part_view(&t.key, p, links.as_ref(), cx));
            }
            if !other.is_empty() {
                card = card
                    .child(divider())
                    .child(small(format!("Code for other apps in this bundle ({}); it isn't added to this app's build if its patches aren't used.", other.len()), MUTED));
                for p in other {
                    card = card.child(self.part_view(&t.key, p, links.as_ref(), cx));
                }
            }
        }
        card.into_any_element()
    }

    fn part_view(&self, key: &str, p: &Part, links: Option<&SourceLinks>, cx: &mut Context<Self>) -> AnyElement {
        let mut col = div().flex().flex_col().gap_2().child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).text_color(rgb(TEXT)).child(p.name()))
                .child(small(
                    match p.runs {
                        Runs::Patching => "runs while patching".to_string(),
                        Runs::InApp => format!("runs inside the app · {} classes", p.classes),
                    },
                    MUTED,
                )),
        );
        let mut any = false;
        for check in Check::ALL {
            if !self.check_on(check) {
                continue;
            }
            let findings: Vec<&Finding> = p.findings.iter().filter(|f| f.check == check && self.shown(f)).collect();
            let domains: Vec<&mp_engine::mp_security::Domain> = if check == Check::Network {
                p.domains.iter().filter(|d| self.settings.security.libraries || !d.library_only).collect()
            } else {
                Vec::new()
            };
            if findings.is_empty() && domains.is_empty() {
                continue;
            }
            any = true;
            col = col.child(div().pt_1().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(rgb(SUBTEXT)).child(check.title().to_uppercase()));
            for f in findings {
                let color = match f.effective_severity() {
                    Severity::High => RED,
                    Severity::Warning => YELLOW,
                    Severity::Info => MUTED,
                };
                let shown: Vec<String> = f.classes.iter().take(3).map(|c| c.rsplit('.').next().unwrap_or(c).to_string()).collect();
                let where_ = format!(
                    "{}{}{}",
                    shown.join(", "),
                    if f.class_count as usize > shown.len() { format!(" +{}", f.class_count as usize - shown.len()) } else { String::new() },
                    if f.library_only { " (library code)" } else { "" },
                );
                let search = links.and_then(|l| f.classes.first().and_then(|c| l.class_search(c)));
                let row_id = SharedString::from(format!("find-{key}-{}-{}", p.file, f.rule));
                col = col.child(
                    div()
                        .id(row_id)
                        .flex()
                        .flex_row()
                        .gap_2()
                        .when_some(search, |d, url| {
                            d.child(ink(12.0)).on_click(move |_, _, cx| {
                                cx.stop_propagation();
                                platform::open_url(&url);
                            })
                        })
                        .child(div().mt(px(6.0)).size(px(8.0)).flex_none().rounded_full().bg(rgb(color)))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w(px(0.0))
                                .child(div().text_sm().text_color(rgb(TEXT)).child(f.title.clone()))
                                .child(small(where_, MUTED)),
                        ),
                );
            }
            if !domains.is_empty() {
                // Every full address, grouped by server; long lists fold.
                const FOLDED: usize = 8;
                let urls: usize = domains.iter().map(|d| d.urls.len().max(1)).sum();
                let fold_key = format!("{key}|{}", p.file);
                let unfolded = self.sec_urls_open.contains(&fold_key);
                let mut list = div().flex().flex_col().gap(px(6.0)).child(div().text_sm().text_color(rgb(TEXT)).child(format!(
                    "Contains {urls} address{} on {} server{}",
                    if urls == 1 { "" } else { "es" },
                    domains.len(),
                    if domains.len() == 1 { "" } else { "s" }
                )));
                let mut left = if unfolded { usize::MAX } else { FOLDED };
                for d in &domains {
                    if left == 0 {
                        break;
                    }
                    let mut host = div()
                        .flex()
                        .flex_col()
                        .gap(px(1.0))
                        .pl_2()
                        .border_l_2()
                        .border_color(rgb(SURFACE_TOP))
                        .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(rgb(SUBTEXT)).child(format!(
                            "{}{}",
                            d.host,
                            if d.library_only { " (library code)" } else { "" }
                        )));
                    if d.urls.is_empty() {
                        left -= 1;
                    }
                    for u in d.urls.iter().take(left) {
                        host = host.child(div().text_xs().text_color(rgb(MUTED)).child(u.clone()));
                        left -= 1;
                    }
                    list = list.child(host);
                }
                if urls > FOLDED {
                    let k = fold_key.clone();
                    list = list.child(
                        div()
                            .id(SharedString::from(format!("urls-{fold_key}")))
                            .py_1()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(ACCENT))
                            .child(if unfolded { "Show less".to_string() } else { format!("Show all {urls} addresses") })
                            .child(ink(12.0)).on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                if !this.sec_urls_open.remove(&k) {
                                    this.sec_urls_open.insert(k.clone());
                                }
                                cx.notify();
                            })),
                    );
                }
                col = col.child(list);
            }
        }
        if !any {
            col = col.child(small("Nothing found in the enabled checks", GREEN));
        }
        col.into_any_element()
    }

    /// Settings → Security.
    pub(super) fn security_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let st = &self.settings.security;
        let group = div().flex().flex_col().px_4().py_1().rounded(px(24.0)).bg(rgb(SURFACE));
        let mut g = group.child(row("sec-enabled", "Security tab", "Show what each bundle's code can do on app pages", switch(st.enabled), cx.listener(|this, _, _, cx| {
            this.save_settings(|s| s.security.enabled = !s.security.enabled);
            if !this.settings.security.enabled && this.app_tab == AppTab::Security {
                this.app_tab = AppTab::Patch;
            }
            cx.notify();
        })));
        if st.enabled {
            let items: [(&str, &str, &str, bool, fn(&mut mp_core::settings::SecuritySettings)); 6] = [
                ("sec-net", "Internet & sending data", "Network calls and the servers in the code", st.network, |s| s.network = !s.network),
                ("sec-data", "Personal data access", "Accounts, contacts, SMS, location, clipboard, IDs", st.personal_data, |s| s.personal_data = !s.personal_data),
                ("sec-code", "Code loading & commands", "Downloaded code, shell commands, root, installs", st.code_loading, |s| s.code_loading = !s.code_loading),
                ("sec-perm", "Permissions", "Android permissions the code names", st.permissions, |s| s.permissions = !s.permissions),
                ("sec-crypto", "Encryption & hidden strings", "Ciphers and Base64-decoded data", st.crypto, |s| s.crypto = !s.crypto),
                ("sec-lib", "Include library code", "Also list what bundled libraries (OkHttp, Kotlin…) can do", st.libraries, |s| s.libraries = !s.libraries),
            ];
            for (id, name, desc, on, flip) in items {
                g = g.child(divider()).child(row(id, name, desc, switch(on), cx.listener(move |this, _, _, cx| {
                    this.save_settings(move |s| flip(&mut s.security));
                    cx.notify();
                })));
            }
        }
        g.into_any_element()
    }
}
