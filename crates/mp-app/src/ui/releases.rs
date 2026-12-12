use super::*;

#[derive(serde::Deserialize)]
struct ReleaseApp {
    repo: String,
    package: String,
    label: String,
    #[serde(default)]
    installed: Option<String>,
    auto: bool,
    /// The APK picked from the latest release, and from which release.
    #[serde(default)]
    asset: Option<String>,
    #[serde(default)]
    tag: Option<String>,
    /// Picked by the user rather than automatically.
    #[serde(default)]
    chosen: bool,
    /// The user's APK filter ("" = automatic).
    #[serde(default)]
    filter: String,
    #[serde(default)]
    choices: Vec<ReleaseChoice>,
    /// The filter automatic mode is locked to, as the last check found it.
    #[serde(default)]
    locked: Option<String>,
    /// The APK installed last; automatic mode looks for one named like it.
    #[serde(default)]
    installed_asset: Option<String>,
    /// A close call or a missing build the user should check.
    #[serde(default)]
    warning: Option<String>,
}

impl ReleaseApp {
    /// The filter automatic mode is locked to, if any.
    fn lock(&self) -> Option<String> {
        if self.chosen {
            return None;
        }
        self.locked.clone().filter(|l| !l.is_empty()).or_else(|| {
            self.installed_asset
                .as_deref()
                .filter(|a| !a.is_empty())
                .map(mp_engine::releases::rule_for)
        })
    }
}

#[derive(serde::Deserialize)]
struct ReleaseChoice {
    name: String,
    #[serde(default)]
    size: u64,
    /// Why it won't run on this phone.
    #[serde(default)]
    problem: Option<String>,
}

struct ReleaseAction {
    name: &'static str,
    repo: String,
}

pub(super) struct ReleaseView {
    apps: Vec<ReleaseApp>,
    repo: String,
    /// The APK filter typed on the add form.
    filter: String,
    automatic: bool,
    /// The repository whose APK list is open.
    picking: Option<String>,
    /// The filter being edited for the open repository.
    draft: String,
    busy: Option<ReleaseAction>,
    status: Option<(String, bool)>,
    /// The add card's options (filter, automatic updates) are shown.
    options: bool,
}

impl Default for ReleaseView {
    fn default() -> Self {
        Self {
            apps: Vec::new(),
            repo: String::new(),
            filter: String::new(),
            automatic: true,
            picking: None,
            draft: String::new(),
            busy: None,
            status: None,
            options: false,
        }
    }
}

impl Yamako {
    /// The Android package of a tracked repository's app.
    pub(super) fn release_package(&self, repo: &str) -> Option<String> {
        self.releases.apps.iter().find(|app| app.repo == repo).map(|app| app.package.clone())
    }

    /// The name shown for a tracked repository.
    /// Opens the app's page; a missing bundle is offered first (added when the user taps Add).
    fn open_patch_link(&mut self, pkg: String, bundle: Option<String>) {
        let missing = bundle.filter(|b| {
            let id = mp_github::patches::SourceKind::parse(b).map(|k| k.id());
            !self.settings.patch_sources.iter().any(|s| id.as_ref().is_some_and(|id| s.repo.eq_ignore_ascii_case(id)))
        });
        if let Some(bundle) = missing {
            self.pending_app = Some(pkg);
            self.switch_tab(Screen::Settings);
            self.go(Screen::SettingsPage(super::SettingsPage::Bundles));
            self.bundle_input = Some(bundle);
            self.toast("This app needs a patch bundle. Tap Add, then you can patch it.", false);
            return;
        }
        self.switch_tab(Screen::Home);
        self.load_details(&pkg);
        self.go(Screen::App(pkg));
    }

    /// Running release action: repo, step, tracked.
    pub(super) fn release_task(&self) -> Option<(String, &'static str, bool)> {
        let action = self.releases.busy.as_ref()?;
        let step = match action.name {
            "choose" => "Downloading and installing the APK you picked…",
            "remove" => "Removing…",
            "add" => "Adding from GitHub…",
            _ => "Checking the latest release…",
        };
        Some((action.repo.clone(), step, action.name != "add"))
    }

    /// The repository an app is tracked from.
    pub(super) fn releases_has(&self, pkg: &str) -> Option<String> {
        self.releases.apps.iter().find(|a| a.package == pkg).map(|a| a.repo.clone())
    }

    pub(super) fn release_label(&self, repo: &str) -> String {
        self.releases
            .apps
            .iter()
            .find(|app| app.repo == repo)
            .map_or_else(|| repo.to_string(), |app| app.label.clone())
    }

    pub(super) fn refresh_release_apps(&mut self) {
        if let Some(mut apps) = platform::release_apps()
            .and_then(|json| serde_json::from_str::<Vec<ReleaseApp>>(&json).ok())
        {
            apps.sort_by_key(|app| app.label.to_lowercase());
            self.releases.apps = apps;
        }
    }

    /// A `yamako://add/<repository>` link opens the GitHub tab with the
    /// repository filled in, `yamako://bundle/<link>` the patch bundle field.
    /// Adding still takes a tap, so a web page can't add anything by itself.
    pub(super) fn open_link(&mut self, url: &str) {
        if let Some(page) = url.strip_prefix("yamako://demo/") {
            if self.demo_link(page.trim_end_matches('/')) {
                return;
            }
        }
        if let Some((pkg, bundle)) = patch_link(url) {
            self.open_patch_link(pkg, bundle);
            return;
        }
        if let Some(bundle) = link_target(url, "bundle") {
            self.switch_tab(Screen::Settings);
            self.go(Screen::SettingsPage(super::SettingsPage::Bundles));
            self.bundle_input = Some(bundle);
            self.toast("Opened from a link. Tap Add to add the bundle.", false);
            return;
        }
        let Some(repo) = link_repo(url) else {
            // A bare yamako://add just opens the GitHub page.
            if url.trim().trim_end_matches('/').ends_with("add") {
                self.switch_tab(Screen::Discover);
                self.mode = Mode::GitHub;
                self.refresh_release_apps();
            } else {
                self.toast("This Yamako link isn't supported", true);
            }
            return;
        };
        self.switch_tab(Screen::Discover);
        self.mode = Mode::GitHub;
        self.refresh_release_apps();
        let tracked = self.releases.apps.iter().any(|app| {
            let name = app.repo.to_ascii_lowercase();
            let wanted = repo.to_ascii_lowercase();
            wanted.trim_end_matches('/').ends_with(&format!("/{name}")) || wanted == name
        });
        self.releases.status = Some(if tracked {
            (format!("{repo} is already tracked."), false)
        } else {
            (format!("Opened from a link: {repo}. Tap Add and install to continue."), false)
        });
        if !tracked {
            self.releases.repo = repo;
        }
    }

    pub(super) fn apply_release_text(&mut self, typed: Vec<String>) {
        self.releases.status = None;
        let editing = self.input;
        let field = match editing {
            Input::ReleaseFilter => &mut self.releases.filter,
            Input::ReleaseDraft => &mut self.releases.draft,
            _ => &mut self.releases.repo,
        };
        for input in typed {
            match input.as_str() {
                "\x08" | "\x7f" => {
                    field.pop();
                }
                "\n" | "\r" => {
                    if editing == Input::ReleaseDraft {
                        self.save_release_draft();
                    } else {
                        self.submit_release();
                    }
                    return;
                }
                text if text.starts_with('\x1b') => {}
                text => field.push_str(&text.replace(['\n', '\r'], "")),
            }
        }
    }

    pub(super) fn submit_release(&mut self) {
        if self.releases.repo.trim().is_empty() {
            self.releases.status =
                Some(("Enter a GitHub repository URL or owner/repo.".into(), true));
            return;
        }
        let filter = self.releases.filter.trim().to_string();
        self.send_release("add", self.releases.repo.clone(), &filter);
    }

    /// Saves the filter being edited for the open repository, if it finds an
    /// APK that runs on this phone in the latest release.
    pub(super) fn save_release_draft(&mut self) {
        let Some(repo) = self.releases.picking.clone() else { return };
        let draft = self.releases.draft.trim().to_string();
        if let Some(app) = self.releases.apps.iter().find(|app| app.repo == repo) {
            if !draft.is_empty() && filter_preview(app, &draft).pick.is_none() {
                self.releases.status = Some(("No APK that runs on this phone matches this filter.".into(), true));
                return;
            }
        }
        self.releases.picking = None;
        self.send_release("choose", repo, &draft);
    }

    /// Stops tracking a repository (after the user confirmed it).
    pub(super) fn release_remove(&mut self, repo: String) {
        self.send_release_action("remove", repo);
    }

    fn send_release_action(&mut self, action: &'static str, repo: String) {
        self.send_release(action, repo, "");
    }

    /// `asset` is the APK filter: of a new repository on "add", the new one on "choose".
    fn send_release(&mut self, action: &'static str, repo: String, asset: &str) {
        if self.releases.busy.is_some() {
            return;
        }
        self.stop_typing();
        self.releases.status = None;
        platform::release_action(
            &serde_json::json!({
                "action": action,
                "repo": repo,
                "filter": if action == "add" { asset } else { "" },
                "asset": asset,
                "auto": self.releases.automatic,
            })
            .to_string(),
        );
        self.releases.busy = Some(ReleaseAction { name: action, repo });
    }

    pub(super) fn release_event(&mut self, event: &serde_json::Value) {
        self.refresh_release_apps();
        match event["type"].as_str() {
            Some("releaseAction") => {
                let adding = self
                    .releases
                    .busy
                    .take()
                    .is_some_and(|action| action.name == "add");
                if let Some(error) = event["error"].as_str() {
                    self.releases.status = Some((error.into(), true));
                    if !self.on_github() || !adding {
                        self.toast(error, true);
                    }
                } else if let Some(message) = event["message"].as_str() {
                    self.releases.status = Some((message.into(), false));
                    if adding {
                        self.releases.repo.clear();
                        self.releases.filter.clear();
                    } else {
                        self.toast(message, false);
                    }
                }
            }
            Some("releaseInstall") => {
                let pkg = event["package"].as_str().unwrap_or_default();
                let label = self
                    .releases
                    .apps
                    .iter()
                    .find(|app| app.package == pkg)
                    .map_or(pkg, |app| &app.label);
                let (message, error) = if event["pending"].as_bool() == Some(true) {
                    ("Confirm the install in Android".into(), false)
                } else if event["ok"].as_bool() == Some(true) {
                    (format!("{label} installed"), false)
                } else {
                    let error = event["message"].as_str().unwrap_or_default();
                    (format!("Couldn't install {label}: {error}"), true)
                };
                self.releases.status = Some((message.clone(), error));
                if !self.on_github() || error || event["ok"].is_boolean() {
                    self.toast(message, error);
                }
            }
            _ => {}
        }
    }

    fn release_field(
        &self,
        id: &'static str,
        label: &'static str,
        placeholder: &str,
        value: &str,
        input: Input,
        cx: &mut Context<Self>,
    ) -> Div {
        let typing = self.typing && self.input == input;
        div()
            .flex()
            .flex_col()
            .gap_1()
            .when(!label.is_empty(), |d| d.child(small(label, TEXT)))
            .child(
                div()
                    .id(id)
                    .flex()
                    .flex_row()
                    .items_center()
                    .h(px(52.0))
                    .px_4()
                    .rounded(px(16.0))
                    .bg(rgb(SURFACE_HI))
                    .overflow_hidden()
                    .when(typing, |d| d.border_2().border_color(rgb(ACCENT)))
                    .child(
                        div()
                            .text_base()
                            .text_color(rgb(if value.is_empty() && !typing {
                                MUTED
                            } else {
                                TEXT
                            }))
                            .child(if value.is_empty() && !typing {
                                placeholder.to_string()
                            } else {
                                value.to_string()
                            }),
                    )
                    .when(typing, |d| d.child(self.caret()))
                    .child(ink(16.0)).on_click(cx.listener(move |this, _, _, cx| {
                        if this.releases.busy.is_none() {
                            this.start_typing(input);
                            cx.notify();
                        }
                    })),
            )
    }

    pub(super) fn render_releases(&self, cx: &mut Context<Self>) -> AnyElement {
        let adding = self.releases.busy.as_ref().is_some_and(|action| action.name == "add");
        let options = self.releases.options;
        let add = div()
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
                    .child(
                        div()
                            .size(px(40.0))
                            .flex_none()
                            .rounded_full()
                            .bg(rgb(ACCENT_CONTAINER))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon("github", 22.0, ACCENT)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex()
                            .flex_col()
                            .child(title("Add from GitHub"))
                            .child(small("Paste a repository link. Yamako finds the APK for this phone.", SUBTEXT)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().min_w(px(0.0)).child(self.release_field(
                        "release-repo",
                        "",
                        "github.com/owner/repo",
                        &self.releases.repo,
                        Input::ReleaseRepo,
                        cx,
                    )))
                    .child(
                        button(
                            "release-add",
                            if adding { "Adding…" } else { "Add" },
                            true,
                            cx.listener(|this, _, _, cx| {
                                this.submit_release();
                                cx.notify();
                            }),
                        )
                        .h(px(52.0))
                        .flex_none(),
                    ),
            )
            .child(
                div()
                    .id("release-options")
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .child(small(
                        if options { "Hide options" } else { "Options: APK filter, automatic updates" },
                        ACCENT,
                    ))
                    .child(icon(if options { "expand_less" } else { "expand_more" }, 18.0, ACCENT))
                    .child(ink(12.0)).on_click(cx.listener(|this, _, _, cx| {
                        this.releases.options = !this.releases.options;
                        cx.notify();
                    })),
            )
            .when(options, |d| {
                d.child(self.release_field(
                    "release-filter",
                    "APK filter",
                    "Empty: the best APK for this phone",
                    &self.releases.filter,
                    Input::ReleaseFilter,
                    cx,
                ))
                .child(small(FILTER_HELP, SUBTEXT))
                .child(row(
                    "release-auto-default",
                    "Automatic updates",
                    "Install new releases in the background",
                    switch(self.releases.automatic),
                    cx.listener(|this, _, _, cx| {
                        this.releases.automatic = !this.releases.automatic;
                        cx.notify();
                    }),
                ))
            });
        let mut content = div().flex().flex_col().gap_3().px_4().pb_3().child(add);
        if adding {
            content = content.child(hint("Checking GitHub and downloading the APK…"));
        } else if let Some((message, error)) = &self.releases.status {
            content = content.child(small(message.clone(), if *error { RED } else { SUBTEXT }));
        }
        if self.releases.apps.is_empty() {
            return content
                .child(hint("Your GitHub apps show up here. A website can also add one with a yamako://add/<link> button."))
                .into_any_element();
        }
        content = content.child(section(format!("Your GitHub apps · {}", self.releases.apps.len())));
        let mut list = div().flex().flex_col().rounded(px(24.0)).bg(rgb(SURFACE)).overflow_hidden();
        for (index, app) in self.releases.apps.iter().enumerate() {
            list = list.child(self.release_row(app, index > 0, cx));
        }
        content.child(list).into_any_element()
    }

    /// One tracked repository in the list; opens its page.
    fn release_row(&self, app: &ReleaseApp, divider: bool, cx: &mut Context<Self>) -> AnyElement {
        let repo = app.repo.clone();
        let busy = self.releases.busy.as_ref().is_some_and(|action| action.repo == app.repo);
        let detail = if busy {
            "Working…".to_string()
        } else {
            match &app.installed {
                Some(version) => format!("{version} · {}", app.repo),
                None => format!("Not installed · {}", app.repo),
            }
        };
        let warning = app.warning.as_deref().is_some_and(|w| !w.is_empty());
        div()
            .id(SharedString::from(format!("release-row-{}", app.repo)))
            .flex()
            .flex_row()
            .items_center()
            .gap_3()
            .px_4()
            .py_3()
            .when(divider, |d| d.border_t_1().border_color(rgb(BORDER)))
            .child(app_icon(self.icon_for(&app.package, &app.label, None), 44.0))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(div().text_base().font_weight(FontWeight::MEDIUM).text_color(rgb(TEXT)).child(app.label.clone()))
                    .child(small(detail, SUBTEXT)),
            )
            .when(warning, |d| d.child(icon("info", 18.0, YELLOW)))
            .when(app.auto, |d| d.child(chip("Auto", GREEN)))
            .child(icon("chevron", 20.0, SUBTEXT))
            .child(ink(12.0)).on_click(cx.listener(move |this, _, _, cx| {
                let repo = repo.clone();
                this.after_ripple(cx, move |this, _| {
                    this.releases.picking = None;
                    this.go(Screen::Release(repo));
                });
            }))
            .into_any_element()
    }

    /// The page of one tracked repository: what is installed, which APK and
    /// filter, automatic updates.
    pub(super) fn render_release(&self, repo: &str, cx: &mut Context<Self>) -> AnyElement {
        let Some(app) = self.releases.apps.iter().find(|app| app.repo == repo) else {
            return div().px_4().child(hint("This repository isn't tracked any more.")).into_any_element();
        };
        let mut col = div().flex().flex_col().gap_3().px_4().pb_3();
        col = col.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_4()
                .p_4()
                .rounded(px(24.0))
                .bg(rgb(SURFACE))
                .child(app_icon(self.icon_for(&app.package, &app.label, None), 64.0))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(div().text_xl().font_weight(FontWeight::SEMIBOLD).text_color(rgb(TEXT)).child(app.label.clone()))
                        .child(small(app.repo.clone(), SUBTEXT))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .flex_wrap()
                                .gap_2()
                                .pt_1()
                                .child(match &app.installed {
                                    Some(version) => chip(format!("Installed {version}"), GREEN),
                                    None => chip("Not installed", SUBTEXT),
                                })
                                .when_some(app.tag.clone(), |d, tag| d.child(chip(format!("Latest {tag}"), ACCENT))),
                        ),
                ),
        );
        if let Some(warning) = app.warning.clone().filter(|w| !w.is_empty()) {
            col = col.child(
                div()
                    .flex()
                    .flex_row()
                    .gap_2()
                    .p_3()
                    .rounded(px(16.0))
                    .bg(tint(YELLOW, 0x1a))
                    .child(icon("info", 18.0, YELLOW))
                    .child(div().flex_1().min_w(px(0.0)).child(small(warning, YELLOW))),
            );
        }
        if let Some(action) = self.releases.busy.as_ref().filter(|action| action.repo == app.repo) {
            col = col.child(hint(match action.name {
                "choose" => "Downloading and installing the APK you picked…",
                "remove" => "Removing…",
                _ => "Checking the latest release…",
            }));
        } else if let Some((message, error)) = &self.releases.status {
            col = col.child(small(message.clone(), if *error { RED } else { SUBTEXT }));
        }

        let picking = self.releases.picking.as_deref() == Some(repo);
        let filter = if app.chosen && !app.filter.trim().is_empty() {
            format!("Filter: {}", app.filter.trim())
        } else if let Some(lock) = app.lock() {
            format!("Automatic, locked to {lock} (named like the installed APK)")
        } else if let Some(asset) = &app.asset {
            format!(
                "Automatic, now {} (the best APK for this phone in each release)",
                mp_engine::releases::rule_for(asset)
            )
        } else {
            "Automatic: the best APK for this phone in each release".to_string()
        };
        let pick = repo.to_string();
        col = col.child(section("APK")).child(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .p_4()
                .rounded(px(24.0))
                .bg(rgb(SURFACE))
                .when_some(app.asset.clone(), |d, asset| {
                    d.child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .child(icon("download", 18.0, SUBTEXT))
                            .child(div().flex_1().min_w(px(0.0)).text_sm().text_color(rgb(TEXT)).child(asset))
                            .child(if app.chosen { chip("Your filter", YELLOW) } else { chip("Automatic", GREEN) }),
                    )
                })
                .child(small(filter, SUBTEXT))
                .when(!app.choices.is_empty(), |d| {
                    d.child(button(
                        "release-pick",
                        if picking { "Close" } else { "Change APK or filter" },
                        false,
                        cx.listener(move |this, _, _, cx| {
                            this.stop_typing();
                            if this.releases.picking.as_deref() == Some(pick.as_str()) {
                                this.releases.picking = None;
                            } else {
                                let filter = this
                                    .releases
                                    .apps
                                    .iter()
                                    .find(|app| app.repo == pick)
                                    .filter(|app| app.chosen)
                                    .map(|app| app.filter.trim().to_string())
                                    .unwrap_or_default();
                                this.releases.draft = filter;
                                this.releases.picking = Some(pick.clone());
                            }
                            cx.notify();
                        }),
                    ))
                })
                .when(picking, |d| d.child(self.release_choices(app, cx))),
        );
        let toggle = repo.to_string();
        col = col.child(section("Updates")).child(
            div().px_4().rounded(px(24.0)).bg(rgb(SURFACE)).child(row(
                "release-auto",
                "Automatic updates",
                "Install new releases in the background",
                switch(app.auto),
                cx.listener(move |this, _, _, cx| {
                    this.send_release_action("toggle", toggle.clone());
                    cx.notify();
                }),
            )),
        );
        col.into_any_element()
    }

    /// Fixed bottom bar of a repository's page: open, remove, check.
    pub(super) fn release_action_bar(&self, repo: &str, cx: &mut Context<Self>) -> AnyElement {
        let Some(app) = self.releases.apps.iter().find(|app| app.repo == repo) else {
            return div().into_any_element();
        };
        let busy = self.releases.busy.as_ref().is_some_and(|action| action.repo == repo);
        let mut bar = div().flex().flex_row().items_center().gap_2().px_3().py_3().bg(rgb(SURFACE));
        if app.installed.is_some() {
            let pkg = app.package.clone();
            bar = bar.child(bar_tile("release-open", "open", "Open", TEXT, move |_, _, _| { platform::launch(&pkg); }));
        }
        let remove = repo.to_string();
        bar = bar.child(bar_tile(
            "release-remove",
            "delete",
            "Remove",
            TEXT,
            cx.listener(move |this, _, _, cx| {
                this.confirm = Some(Confirm::RemoveRelease(remove.clone()));
                cx.notify();
            }),
        ));
        let update = repo.to_string();
        let label = if busy {
            "Working…"
        } else if app.installed.is_some() {
            "Check and update"
        } else {
            "Install"
        };
        bar = bar.child(
            button(
                "release-update",
                label,
                !busy,
                cx.listener(move |this, _, _, cx| {
                    this.send_release_action("update", update.clone());
                    cx.notify();
                }),
            )
            .flex_1()
            .min_w(px(0.0))
            .h(px(52.0)),
        );
        bar.into_any_element()
    }

    /// The APK filter and every APK of the latest release, marked by match and pick.
    /// Tapping an APK fills in a filter that finds it again in later releases.
    fn release_choices(&self, app: &ReleaseApp, cx: &mut Context<Self>) -> AnyElement {
        let draft = self.releases.draft.trim().to_string();
        // Empty means automatic: locked to the installed build when there is
        // one that fits, the best APK for this phone otherwise.
        let lock = app.lock().filter(|lock| filter_preview(app, lock).pick.is_some());
        let shown = match (&lock, draft.is_empty()) {
            (Some(lock), true) => filter_preview(app, lock),
            _ => filter_preview(app, &draft),
        };
        let automatic = match (&lock, shown.pick.or(filter_preview(app, "").pick)) {
            (Some(lock), _) => format!("Automatic: {lock}"),
            (None, Some(index)) => format!("Automatic: {}", mp_engine::releases::rule_for(&app.choices[index].name)),
            (None, None) => "Automatic: the best APK for this phone".to_string(),
        };
        let mut list = div()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .rounded(px(14.0))
            .bg(rgb(SURFACE_HI))
            .child(self.release_field(
                "release-draft",
                "APK filter",
                &automatic,
                &self.releases.draft,
                Input::ReleaseDraft,
                cx,
            ))
            .child(small(FILTER_HELP, SUBTEXT));
        let summary = match shown.pick.map(|index| &app.choices[index].name) {
            Some(name) if draft.is_empty() && lock.is_some() => (
                format!("Automatic: installs {name}. New releases: the APK named like the installed one, else the best for this phone."),
                SUBTEXT,
            ),
            Some(name) if draft.is_empty() => (format!("Automatic: installs {name}. Each new release is checked the same way."), SUBTEXT),
            Some(name) if mp_engine::releases::is_pattern(&draft) => {
                (format!("Installs {name}. In new releases, the APK whose name fits {draft}."), GREEN)
            }
            Some(name) => (format!("Installs {name}. In new releases, the APK named like it with other version numbers."), GREEN),
            None if app.choices.is_empty() => ("This release has no APK.".to_string(), RED),
            None => ("No APK that runs on this phone matches this filter.".to_string(), RED),
        };
        list = list.child(small(summary.0, summary.1));

        let option = |id: String, name: String, detail: String, usable: bool, matched: bool, picked: bool| {
            div()
                .id(SharedString::from(id))
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .p_2()
                .rounded(px(10.0))
                .when(picked, |d| d.bg(rgb(ACCENT_CONTAINER)))
                .when(!matched && !picked, |d| d.opacity(0.5))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex()
                        .flex_col()
                        .child(small(name, if usable { TEXT } else { MUTED }))
                        .child(small(detail, if usable { SUBTEXT } else { RED })),
                )
                .child(if picked {
                    chip("Installs", ACCENT)
                } else if matched && usable && !draft.is_empty() {
                    chip("Fits", SUBTEXT)
                } else {
                    div()
                })
        };
        for (index, choice) in app.choices.iter().enumerate() {
            let detail = match &choice.problem {
                Some(problem) => format!("{problem} · won't run on this phone"),
                None => human_bytes(choice.size),
            };
            let usable = choice.problem.is_none();
            let mut item = option(
                format!("release-choice-{index}-{}", app.repo),
                choice.name.clone(),
                detail,
                usable,
                shown.matched.get(index).copied().unwrap_or(false),
                shown.pick == Some(index),
            );
            if usable {
                let rule = rule_picking(app, index);
                item = item.child(ink(12.0)).on_click(cx.listener(move |this, _, _, cx| {
                    this.stop_typing();
                    this.releases.status = None;
                    this.releases.draft = rule.clone();
                    cx.notify();
                }));
            }
            list = list.child(item);
        }
        let can_save = draft.is_empty() || shown.pick.is_some();
        list = list.child(
            div()
                .flex()
                .flex_row()
                .flex_wrap()
                .gap_2()
                .child(
                    button(
                        format!("release-filter-save-{}", app.repo),
                        "Save",
                        true,
                        cx.listener(|this, _, _, cx| {
                            this.stop_typing();
                            this.save_release_draft();
                            cx.notify();
                        }),
                    )
                    .when(!can_save, |d| d.opacity(0.5)),
                )
                .when(!draft.is_empty(), |d| {
                    d.child(button(
                        format!("release-filter-auto-{}", app.repo),
                        "Automatic",
                        false,
                        cx.listener(|this, _, _, cx| {
                            this.stop_typing();
                            this.releases.draft.clear();
                            cx.notify();
                        }),
                    ))
                }),
        );
        list.into_any_element()
    }
}

const FILTER_HELP: &str = "* is any text, # a version number. app-v#-arm64-v8a.apk finds app-v1.2.0-arm64-v8a.apk, then app-v1.3.0-arm64-v8a.apk.";

/// What `filter` does to the APKs of `app`'s latest release.
fn filter_preview(app: &ReleaseApp, filter: &str) -> mp_engine::releases::Preview {
    let names: Vec<(&str, bool)> = app.choices.iter().map(|c| (c.name.as_str(), c.problem.is_none())).collect();
    mp_engine::releases::preview(&names, filter, &app.repo)
}

/// The filter for the APK at `index`: its name with the version numbers as
/// `#`, or the name itself when that would pick another APK.
fn rule_picking(app: &ReleaseApp, index: usize) -> String {
    let name = &app.choices[index].name;
    let rule = mp_engine::releases::rule_for(name);
    if mp_engine::releases::is_pattern(&rule) && filter_preview(app, &rule).pick == Some(index) {
        rule
    } else {
        name.clone()
    }
}

/// The repository of `yamako://add/<link>` (also `?url=<link>`), with
/// percent-escapes decoded.
fn link_repo(url: &str) -> Option<String> {
    link_target(url, "add")
}

/// The link inside `yamako://<action>/<link>` or `yamako://<action>?url=<link>`.
fn link_target(url: &str, action: &str) -> Option<String> {
    let rest = url.trim();
    let rest = rest
        .strip_prefix("yamako://")
        .or_else(|| rest.strip_prefix("yamako:"))?
        .strip_prefix(action)?;
    if !(rest.is_empty() || rest.starts_with('/') || rest.starts_with('?')) {
        return None;
    }
    let rest = rest.strip_prefix("?url=").or_else(|| rest.strip_prefix('/')).unwrap_or(rest);
    decode(rest)
}

/// yamako://patch/<package>?bundle=<source>: an app to patch, and the bundle it needs.
pub(super) fn patch_link(url: &str) -> Option<(String, Option<String>)> {
    let rest = url.trim();
    let rest = rest.strip_prefix("yamako://").or_else(|| rest.strip_prefix("yamako:"))?.strip_prefix("patch/")?;
    let (pkg, query) = rest.split_once('?').unwrap_or((rest, ""));
    let pkg = decode(pkg.trim_end_matches('/'))?;
    let valid = pkg.split('.').count() >= 2
        && pkg.split('.').all(|p| p.chars().next().is_some_and(|c| c.is_ascii_alphabetic()) && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'));
    if !valid {
        return None;
    }
    let bundle = query.split('&').find_map(|kv| kv.strip_prefix("bundle=")).and_then(decode);
    Some((pkg, bundle))
}

/// Percent-decodes a link part; None when it ends up empty.
fn decode(rest: &str) -> Option<String> {
    let bytes = rest.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Some(b) = std::str::from_utf8(&bytes[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(b);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    let repo = String::from_utf8(out).ok()?.trim().to_string();
    // "https:/github.com" when a browser folds the double slash.
    let repo = repo.replacen(":/", "://", usize::from(repo.contains(":/") && !repo.contains("://")));
    (!repo.is_empty()).then_some(repo)
}

#[cfg(test)]
mod tests {
    use super::{link_repo, link_target, patch_link};

    #[test]
    fn patch_links() {
        assert_eq!(patch_link("yamako://patch/com.example.app").unwrap(), ("com.example.app".into(), None));
        assert_eq!(
            patch_link("yamako://patch/com.example.app?bundle=https%3A%2F%2Fgithub.com%2Fo%2Fr").unwrap(),
            ("com.example.app".into(), Some("https://github.com/o/r".into()))
        );
        assert_eq!(patch_link("yamako://patch/com.example.app/?bundle=o%2Fr").unwrap().1.as_deref(), Some("o/r"));
        assert!(patch_link("yamako://patch/notapackage").is_none());
        assert!(patch_link("yamako://patch/com.1bad").is_none());
        assert!(patch_link("yamako://bundle/o/r").is_none());
    }

    #[test]
    fn bundle_links() {
        assert_eq!(link_target("yamako://bundle/https%3A%2F%2Fexample.com%2Fb.json", "bundle").unwrap(), "https://example.com/b.json");
        assert_eq!(link_target("yamako://bundle?url=o/r", "bundle").unwrap(), "o/r");
        assert!(link_target("yamako://bundles/o/r", "bundle").is_none());
        assert!(link_target("yamako://add/o/r", "bundle").is_none());
    }

    #[test]
    fn reads_add_links() {
        assert_eq!(link_repo("yamako://add/https://github.com/o/r").unwrap(), "https://github.com/o/r");
        assert_eq!(link_repo("yamako://add/https%3A%2F%2Fgithub.com%2Fo%2Fr").unwrap(), "https://github.com/o/r");
        assert_eq!(link_repo("yamako://add?url=github.com/o/r").unwrap(), "github.com/o/r");
        assert_eq!(link_repo("yamako://add/https:/github.com/o/r").unwrap(), "https://github.com/o/r");
        assert!(link_repo("yamako://add/").is_none());
        assert!(link_repo("https://example.com").is_none());
    }
}
