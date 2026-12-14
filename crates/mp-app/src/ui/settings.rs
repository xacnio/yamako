//! Settings: a list of categories with search, each opening its own page.

use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SettingsPage {
    Install,
    Play,
    Bundles,
    Sources,
    Security,
    Signing,
    SelfUpdate,
    About,
}

impl SettingsPage {
    pub(super) fn title(self) -> &'static str {
        match self {
            Self::Install => "Installing",
            Self::Play => "Google Play",
            Self::Bundles => "Patch bundles",
            Self::Sources => "Download sources",
            Self::Security => "Security",
            Self::Signing => "Signing key",
            Self::SelfUpdate => "Yamako updates",
            Self::About => "About",
        }
    }
}

/// Where a category or a search result leads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Target {
    Page(SettingsPage),
    Updates,
    Permissions,
    Credits,
}

impl Target {
    fn title(self) -> &'static str {
        match self {
            Self::Page(p) => p.title(),
            Self::Updates => "Updates",
            Self::Permissions => "Permissions",
            Self::Credits => "Credits",
        }
    }

    fn screen(self) -> Screen {
        match self {
            Self::Page(p) => Screen::SettingsPage(p),
            Self::Updates => Screen::Updates,
            Self::Permissions => Screen::Permissions,
            Self::Credits => Screen::Credits,
        }
    }
}

use SettingsPage as P;

/// Every setting, for search: title, extra words, page.
const INDEX: &[(&str, &str, Target)] = &[
    ("Install method", "system installer shizuku root silent", Target::Page(P::Install)),
    ("Shizuku", "silent install adb", Target::Page(P::Install)),
    ("Root access", "su magisk silent install", Target::Page(P::Install)),
    ("Google account", "sign in login email play", Target::Page(P::Play)),
    ("Use anonymous instead", "sign out shared account", Target::Page(P::Play)),
    ("New anonymous session", "renew login downloads stopped", Target::Page(P::Play)),
    ("Patch bundles", "sources morphe add remove channel", Target::Page(P::Bundles)),
    ("Add patch bundle", "github url mpp", Target::Page(P::Bundles)),
    ("Bundle catalogs", "community registry catalog", Target::Page(P::Bundles)),
    ("Check for new patches", "bundle updates", Target::Page(P::Bundles)),
    ("Update all bundles now", "refresh patches", Target::Page(P::Bundles)),
    ("Download sources", "stores order apkmirror apkpure uptodown f-droid aptoide appteka apkcube github play", Target::Page(P::Sources)),
    ("Check signatures", "verify store apk key", Target::Page(P::Sources)),
    ("Security tab", "scan bundle code", Target::Page(P::Security)),
    ("Internet & sending data", "network servers security", Target::Page(P::Security)),
    ("Personal data access", "contacts sms location clipboard security", Target::Page(P::Security)),
    ("Code loading & commands", "shell root dex security", Target::Page(P::Security)),
    ("Encryption & hidden strings", "base64 cipher security", Target::Page(P::Security)),
    ("Include library code", "okhttp kotlin security", Target::Page(P::Security)),
    ("Use Morphe's key", "signing keystore import export certificate", Target::Page(P::Signing)),
    ("Check for Yamako updates", "self update version", Target::Page(P::SelfUpdate)),
    ("Install updates automatically", "self update silent", Target::Page(P::SelfUpdate)),
    ("Update channel", "stable dev pre-release", Target::Page(P::SelfUpdate)),
    ("Check in the background", "interval schedule hours", Target::Updates),
    ("New app versions", "check updates", Target::Updates),
    ("New patches", "check updates", Target::Updates),
    ("Download new patches", "bundle auto", Target::Updates),
    ("Update apps automatically", "auto repatch", Target::Updates),
    ("Only tested versions", "supported versions", Target::Updates),
    ("When patches fail", "skip failure", Target::Updates),
    ("Run now", "check updates", Target::Updates),
    ("Use mobile data", "wifi network cellular", Target::Updates),
    ("Monthly limit", "mobile data usage", Target::Updates),
    ("GitHub token", "rate limit api private", Target::Updates),
    ("After installing", "apk cache keep delete", Target::Updates),
    ("Clear downloaded APKs", "cache storage", Target::Updates),
    ("Notifications", "permission alerts", Target::Permissions),
    ("No battery restrictions", "battery optimization background", Target::Permissions),
    ("Install apps", "unknown sources permission", Target::Permissions),
    ("Developer", "author xacnio", Target::Page(P::About)),
    ("Source code", "github repository", Target::Page(P::About)),
    ("Buy me a coffee", "donate support", Target::Page(P::About)),
    ("License", "gpl", Target::Page(P::About)),
    ("Credits", "libraries licenses open source", Target::Credits),
];

/// Categories on the main settings page: target, icon, summary.
const CATEGORIES: &[&[(Target, &str, &str)]] = &[
    &[
        (Target::Page(P::Install), "download", "System installer, Shizuku or root"),
        (Target::Page(P::Play), "play", "Account used for Play downloads"),
        (Target::Page(P::Sources), "apps", "Stores, their order and signature checks"),
    ],
    &[
        (Target::Page(P::Bundles), "puzzle", "Bundles, catalogs and patch updates"),
        (Target::Page(P::Security), "shield", "What the bundle scanner reports"),
        (Target::Page(P::Signing), "person", "Key used to sign patched apps"),
    ],
    &[
        (Target::Updates, "update", "Checks, automatic updates, mobile data, APK cache"),
        (Target::Permissions, "check", "Notifications, background work, installs"),
        (Target::Page(P::SelfUpdate), "refresh", "Updates of Yamako itself"),
        (Target::Page(P::About), "info", "Developer, source code, credits"),
    ],
];

fn matches(query: &str, title: &str, words: &str, page: &str) -> bool {
    let hay = format!("{title} {words} {page}").to_lowercase();
    query.to_lowercase().split_whitespace().all(|w| hay.contains(w))
}

fn group() -> Div {
    div().flex().flex_col().px_4().py_1().rounded(px(24.0)).bg(rgb(SURFACE))
}

impl Yamako {
    fn open_target(&mut self, target: Target) {
        match target {
            Target::Updates => self.open_updates(),
            Target::Permissions => self.open_permissions(),
            t => self.go(t.screen()),
        }
    }

    pub(super) fn apply_settings_query(&mut self, typed: Vec<String>) {
        for t in typed {
            match t.as_str() {
                "\x08" | "\x7f" => {
                    self.settings_query.pop();
                }
                "\n" | "\r" => {
                    self.stop_typing();
                    return;
                }
                s if s.starts_with('\x1b') => {}
                s => self.settings_query.push_str(&s.replace(['\n', '\r'], "")),
            }
        }
    }

    fn settings_search_field(&self, cx: &mut Context<Self>) -> AnyElement {
        let typing = self.typing && self.input == Input::SettingsSearch;
        let q = &self.settings_query;
        let text: AnyElement = if q.is_empty() && !typing {
            div().flex_1().text_base().text_color(rgb(MUTED)).child("Search settings").into_any_element()
        } else {
            div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_row()
                .items_center()
                .overflow_hidden()
                .child(div().text_base().text_color(rgb(TEXT)).child(q.clone()))
                .when(typing, |d| d.child(self.caret()))
                .into_any_element()
        };
        div()
            .id("settings-search")
            .flex()
            .flex_row()
            .items_center()
            .gap_3()
            .h(px(52.0))
            .px_4()
            .rounded_full()
            .bg(rgb(SURFACE_HI))
            .when(typing, |d| d.border_2().border_color(rgb(ACCENT)))
            .child(icon("search", 20.0, SUBTEXT))
            .child(text)
            .when(!q.is_empty(), |d| {
                d.child(icon_button("settings-search-clear", "close", SUBTEXT, cx.listener(|this, _, _, cx| {
                    this.settings_query.clear();
                    cx.stop_propagation();
                    cx.notify();
                })))
            })
            .child(ink(999.0))
            .on_click(cx.listener(|this, _, _, cx| {
                this.start_typing(Input::SettingsSearch);
                cx.notify();
            }))
            .into_any_element()
    }

    pub(super) fn render_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut col = div().flex().flex_col().gap_3().px_4().child(self.settings_search_field(cx));
        let q = self.settings_query.trim();
        if !q.is_empty() {
            let hits: Vec<_> = INDEX.iter().filter(|(t, w, target)| matches(q, t, w, target.title())).collect();
            if hits.is_empty() {
                return col.child(hint("No settings match")).into_any_element();
            }
            let mut list = group();
            for (i, (title, _, target)) in hits.iter().enumerate() {
                if i > 0 {
                    list = list.child(divider());
                }
                let target = *target;
                list = list.child(row(("settings-hit", i), *title, target.title(), icon("chevron", 20.0, SUBTEXT), cx.listener(move |this, _, _, cx| {
                    this.stop_typing();
                    let title = *title;
                    this.after_ripple(cx, move |this, _| {
                        this.open_target(target);
                        spotlight(title, this.scroll_handle());
                    });
                })));
            }
            return col.child(list).into_any_element();
        }
        let missing = [self.perms.notifications, self.perms.battery, self.perms.installs].iter().filter(|x| !**x).count();
        for (g, items) in CATEGORIES.iter().enumerate() {
            let mut list = group();
            for (i, (target, icon_name, summary)) in items.iter().enumerate() {
                if i > 0 {
                    list = list.child(divider());
                }
                let target = *target;
                let tile = div()
                    .size(px(40.0))
                    .flex_none()
                    .rounded(px(12.0))
                    .bg(rgb(ACCENT_CONTAINER))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(icon_name, 22.0, ACCENT));
                let trailing: AnyElement = if target == Target::Permissions && missing > 0 {
                    chip(format!("{missing} missing"), YELLOW).into_any_element()
                } else {
                    icon("chevron", 20.0, SUBTEXT).into_any_element()
                };
                list = list.child(
                    div()
                        .id(("settings-cat", g * 10 + i))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_4()
                        .py_3()
                        .child(tile)
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w(px(0.0))
                                .gap(px(2.0))
                                .child(div().text_base().text_color(rgb(TEXT)).child(target.title()))
                                .child(div().text_xs().text_color(rgb(SUBTEXT)).child(*summary)),
                        )
                        .child(trailing)
                        .child(ink(12.0))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.after_ripple(cx, move |this, _| this.open_target(target));
                        })),
                );
            }
            col = col.child(list);
        }
        col.child(div().pt_2().flex().justify_center().child(small(
            format!("Yamako {} · {}", mp_core::APP_VERSION, self.device.model),
            MUTED,
        )))
        .into_any_element()
    }

    pub(super) fn render_settings_page(&self, page: SettingsPage, cx: &mut Context<Self>) -> AnyElement {
        let col = div().flex().flex_col().gap_1().px_4();
        let col = match page {
            P::Install => col.child(self.settings_install(cx)),
            P::Play => col.child(self.settings_play(cx)),
            P::Bundles => self.settings_bundles(col, cx),
            P::Sources => col.child(self.stores_settings(cx)),
            P::Security => col.child(self.security_settings(cx)),
            P::Signing => col.child(self.settings_signing(cx)),
            P::SelfUpdate => col.child(self.settings_self_update(cx)),
            P::About => col.child(super::about::about_header()).child(self.about_settings(cx)),
        };
        col.into_any_element()
    }

    fn settings_install(&self, cx: &mut Context<Self>) -> Div {
        let st = &self.settings;
        let method = match st.install_method {
            InstallMethod::PackageInstaller => "System installer",
            InstallMethod::Shizuku => "Shizuku",
            InstallMethod::Root => "Root",
        };
        let mut install = group().child(row("method", "Install method", "Shizuku and root install silently", value_text(method), cx.listener(|this, _, _, cx| {
            this.save_settings(|s| {
                s.install_method = match s.install_method {
                    InstallMethod::PackageInstaller => InstallMethod::Shizuku,
                    InstallMethod::Shizuku => InstallMethod::Root,
                    InstallMethod::Root => InstallMethod::PackageInstaller,
                }
            });
            cx.notify();
        })));
        match st.install_method {
            InstallMethod::Shizuku => {
                let (state, color) = match self.shizuku.as_str() {
                    "ready" => ("Ready", GREEN),
                    "no_permission" => ("Tap to grant", ACCENT),
                    _ => ("Not running", YELLOW),
                };
                install = install.child(divider()).child(row("shizuku", "Shizuku", "Start Shizuku, then grant Yamako access", chip(state, color), cx.listener(|this, _, _, cx| {
                    platform::request_shizuku();
                    this.shizuku = platform::shizuku_state();
                    cx.notify();
                })));
            }
            InstallMethod::Root => {
                let (state, color) = match self.root_ok {
                    Some(true) => ("Granted", GREEN),
                    Some(false) => ("Denied", RED),
                    None => ("Tap to check", ACCENT),
                };
                install = install.child(divider()).child(row("root", "Root access", "Your root manager will ask once", chip(state, color), |_, _, _| platform::check_root()));
            }
            InstallMethod::PackageInstaller => {}
        }
        install
    }

    fn settings_play(&self, cx: &mut Context<Self>) -> Div {
        let google = self.settings.play_login == PlayLogin::Google;
        let (account_sub, account_value) = match (&self.play_email, google, self.signing_in) {
            (_, _, true) => ("Checking your account with Google…".to_string(), value_text("Signing in")),
            (Some(email), true, _) => (email.clone(), value_text("Sign out")),
            (None, true, _) => ("Signed out; sign in again to download".to_string(), chip("Sign in", ACCENT)),
            _ => ("Anonymous: a shared account from the Aurora dispenser".to_string(), chip("Sign in", ACCENT)),
        };
        let play = group().child(row("login", "Google account", account_sub, account_value, cx.listener(|this, _, _, cx| {
            if this.signing_in {
                return;
            }
            match (&this.play_email, this.settings.play_login == PlayLogin::Google) {
                (Some(email), true) => this.confirm = Some(Confirm::SignOut(email.clone())),
                _ => {
                    this.signing_in = true;
                    platform::google_login();
                }
            }
            cx.notify();
        })));
        if google {
            play.child(divider()).child(row("anon", "Use anonymous instead", "Sign out and download with the shared account", value_text("Switch"), cx.listener(|this, _, _, cx| {
                let email = this.play_email.clone().unwrap_or_else(|| "Your account".into());
                this.confirm = Some(Confirm::SignOut(email));
                cx.notify();
            })))
        } else {
            play.child(divider()).child(row("relogin", "New anonymous session", "Use when downloads stop working", value_text("Renew"), cx.listener(|this, _, _, cx| {
                work(&this.engine, |e| {
                    e.logout();
                    match e.login_anonymous() {
                        Ok(()) => Msg::Info("New Play session".into()),
                        Err(err) => Msg::Error(format!("Play login: {err:#}")),
                    }
                });
                cx.notify();
            })))
        }
    }

    fn settings_bundles(&self, mut col: Div, cx: &mut Context<Self>) -> Div {
        let st = &self.settings;
        col = col.child(
            group()
                .child(row("patch-check", "Check for new patches", "", switch(st.patch_update_check), cx.listener(|this, _, _, cx| {
                    this.save_settings(|s| s.patch_update_check = !s.patch_update_check);
                    cx.notify();
                })))
                .child(divider())
                .child(row("patch-now", "Update all bundles now", "", value_text("Update"), cx.listener(|this, _, _, cx| {
                    this.update_bundles();
                    cx.notify();
                }))),
        );
        col = col.child(section("Bundles"));
        for (i, src) in st.patch_sources.iter().enumerate() {
            col = col.child(self.bundle_card(i, src, cx));
        }
        col.child(self.add_bundle_card(cx)).child(section("Bundle catalogs")).child(self.catalogs_card(cx))
    }

    fn settings_signing(&self, cx: &mut Context<Self>) -> Div {
        let (key_desc, key_value) = match (&self.key_sha256, &self.settings.signing_alias) {
            _ if self.importing_key => ("Waiting for the file…".to_string(), "…"),
            (Some(sha), Some(alias)) => (format!("Imported ({alias}) · SHA-256 {}", short_sha(sha)), "Replace"),
            (Some(sha), None) => (format!("Yamako's own key · SHA-256 {}", short_sha(sha)), "Import"),
            (None, _) => ("Created on the first patch".to_string(), "Import"),
        };
        let imported = self.settings.signing_alias.is_some();
        group()
            .child(row("key-import", "Use Morphe's key", key_desc, value_text(key_value), cx.listener(|this, _, _, cx| {
                if !this.importing_key {
                    this.importing_key = true;
                    this.keep_own_key();
                    platform::pick_keystore(&this.keystore);
                }
                cx.notify();
            })))
            .when(imported, |g| {
                g.child(divider()).child(row("key-remove", "Use Yamako's own key", "Remove the imported key", icon("delete", 20.0, SUBTEXT), cx.listener(|this, _, _, cx| {
                    this.confirm = Some(Confirm::RemoveKey);
                    cx.notify();
                })))
            })
            .child(div().pb_3().child(small(
                "In Morphe: Settings → Signing key → Export, then pick that file here. Builds signed with the same key install as updates over each other, so apps Morphe patched can be updated here without uninstalling. Apps Yamako signed with its previous key will need a reinstall.",
                SUBTEXT,
            )))
    }

    fn settings_self_update(&self, cx: &mut Context<Self>) -> Div {
        let st = &self.settings;
        let channel = if st.self_update_channel == UpdateChannel::Dev { "Dev" } else { "Stable" };
        group()
            .child(row("self-check", "Check for Yamako updates", st.self_update_repo.clone(), switch(st.self_update_check), cx.listener(|this, _, _, cx| {
                this.save_settings(|s| s.self_update_check = !s.self_update_check);
                cx.notify();
            })))
            .child(divider())
            .child(row("self-auto", "Install updates automatically", "Silent with Shizuku or root", switch(st.self_update_auto), cx.listener(|this, _, _, cx| {
                this.save_settings(|s| s.self_update_auto = !s.self_update_auto);
                cx.notify();
            })))
            .child(divider())
            .child(row("self-channel", "Update channel", "Dev includes pre-releases", value_text(channel), cx.listener(|this, _, _, cx| {
                this.save_settings(|s| {
                    s.self_update_channel = if s.self_update_channel == UpdateChannel::Dev { UpdateChannel::Stable } else { UpdateChannel::Dev }
                });
                cx.notify();
            })))
    }
}

/// Yamako's own keystore, kept aside while an imported one is in use.
fn own_key_path(keystore: &str) -> String {
    format!("{keystore}.own")
}

impl Yamako {
    /// Before the first import, set Yamako's own key aside so it can come back.
    fn keep_own_key(&self) {
        let own = own_key_path(&self.keystore);
        if self.settings.signing_alias.is_none() && std::path::Path::new(&self.keystore).exists() && !std::path::Path::new(&own).exists() {
            if let Err(e) = std::fs::copy(&self.keystore, &own) {
                log::warn!("keep own key: {e}");
            }
        }
    }

    /// Go back to Yamako's own key: the one set aside on import, or the
    /// previous file if it opens with Yamako's credentials, or a new key on
    /// the next patch.
    pub(super) fn remove_imported_key(&mut self) {
        let own = own_key_path(&self.keystore);
        let bak = format!("{}.bak", self.keystore);
        let is_own = |path: &str| platform::signing_key_info(path, mp_engine::KEY_ALIAS, mp_engine::KEY_PASSWORD).is_some();
        let restore = if std::path::Path::new(&own).exists() {
            Some(own)
        } else if std::path::Path::new(&bak).exists() && is_own(&bak) {
            Some(bak)
        } else {
            None
        };
        let result = match &restore {
            Some(from) => std::fs::rename(from, &self.keystore),
            None => std::fs::remove_file(&self.keystore).or_else(|e| if e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(e) }),
        };
        if let Err(e) = result {
            self.toast(format!("Couldn't remove the key: {e}"), true);
            return;
        }
        self.save_settings(|s| {
            s.signing_alias = None;
            s.signing_password = None;
        });
        self.key_sha256 = key_fingerprint(&self.keystore, &self.settings);
        self.toast(
            if restore.is_some() { "Back to Yamako's own key" } else { "Imported key removed. A new key is created on the next patch." },
            false,
        );
    }
}
