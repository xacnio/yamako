//! Download sources (Google Play and other APK stores): their order, the
//! builds they offer on the app page, the check run on their files before
//! patching, and their settings (global, or per app).

use super::*;
use mp_engine::mp_stores::{self, same_version, Offer, Store};
use mp_core::settings::StoreSetting;
use gpui::Pixels;
use mp_engine::KnownSigner;

/// Builds per store shown in the version list.
const PER_STORE: usize = 2;

pub(super) type StoreOffers = Vec<(Store, Result<Vec<Offer>, String>)>;

impl Yamako {
    /// Download sources of `pkg` in preferred order: its own list if it has
    /// one, else the global one.
    pub(super) fn stores_for(&self, pkg: &str) -> Vec<StoreSetting> {
        match self.library.app(pkg).and_then(|a| a.stores.clone()) {
            Some(mut own) => {
                mp_core::settings::fill_stores(&mut own);
                own
            }
            None => self.settings.stores.clone(),
        }
    }

    /// Turned-on sources of `pkg`, in order.
    pub(super) fn enabled_stores(&self, pkg: &str) -> Vec<Store> {
        self.stores_for(pkg).iter().filter(|s| s.enabled).map(|s| s.store).collect()
    }

    /// Turned-on sources in the global order.
    pub(super) fn enabled_stores_global(&self) -> Vec<Store> {
        self.settings.stores.iter().filter(|s| s.enabled).map(|s| s.store).collect()
    }

    /// Search results from every source in one list, best match first.
    pub(super) fn search_results(&self, mut col: Div, q: &str, cx: &mut Context<Self>) -> Div {
        let as_info = |package: &str, title: &str, developer: String, icon: Option<String>| AppInfo {
            package: package.to_string(),
            title: title.to_string(),
            developer,
            version_code: 0,
            version_name: String::new(),
            icon_url: icon,
            changes_html: None,
            offer_type: 0,
            free: true,
            cert_hashes: Vec::new(),
            rating: None,
            downloads: None,
        };
        let mut hits: Vec<Hit> = Vec::new();
        let mut add = |info: AppInfo, source: &str, rank: usize, patched: bool| match hits.iter_mut().find(|h| h.info.package == info.package) {
            Some(h) => {
                if !h.sources.iter().any(|s| s == source) {
                    h.sources.push(source.to_string());
                }
                h.best_rank = h.best_rank.min(rank);
                h.patched |= patched;
                // Play's entry has the richest details (rating, downloads).
                if source == "Google Play" {
                    h.info = info;
                }
            }
            None => hits.push(Hit { info, sources: vec![source.to_string()], best_rank: rank, patched, score: 0 }),
        };

        // Apps the bundles have dedicated patches for.
        let patched: std::collections::HashSet<&str> = self.support.iter().flat_map(|(_, a)| a).map(|a| a.package.as_str()).collect();
        for (_, apps) in &self.support {
            for (i, app) in apps.iter().enumerate() {
                if app.name.to_lowercase().contains(q) || app.package.to_lowercase().contains(q) {
                    let info = match self.details.get(&app.package) {
                        Some(Ok(d)) => d.clone(),
                        _ => as_info(&app.package, &app.name, app.package.clone(), None),
                    };
                    add(info, "Patches", i, true);
                }
            }
        }
        let play_on = self.enabled_stores_global().contains(&Store::GooglePlay);
        let mut errors = Vec::new();
        if play_on {
            match &self.results {
                Some(Ok(list)) => {
                    for (i, a) in list.iter().enumerate() {
                        add(a.clone(), "Google Play", i, patched.contains(a.package.as_str()));
                    }
                }
                Some(Err(e)) => errors.push(format!("Google Play: {e}")),
                None => {}
            }
        }
        if let Some((_, Some(found))) = &self.store_results {
            let mut pos: HashMap<Store, usize> = HashMap::new();
            for f in found {
                let i = pos.entry(f.store).or_insert(0);
                let line = f.developer.clone().unwrap_or_else(|| f.package.clone());
                add(as_info(&f.package, &f.title, line, f.icon.clone()), f.store.name(), *i, patched.contains(f.package.as_str()));
                *i += 1;
            }
        }
        for h in &mut hits {
            h.score = score(&h.info.title, &h.info.package, q) + if h.patched { 30 } else { 0 } + 6 * (h.sources.len() as i32 - 1)
                - 2 * h.best_rank.min(10) as i32;
        }
        // Stable: equal scores keep the order the sources gave.
        hits.sort_by(|a, b| b.score.cmp(&a.score));

        let mut waiting = Vec::new();
        if play_on && self.searching {
            waiting.push("Google Play");
        }
        if matches!(&self.store_results, Some((_, None))) {
            waiting.push("other stores");
        }
        if !waiting.is_empty() {
            col = col.child(hint(format!("Searching {}…", waiting.join(" and "))));
        }
        for e in errors {
            col = col.child(hint(format!("Search failed: {e}")));
        }
        if hits.is_empty() && waiting.is_empty() {
            col = col.child(hint("Nothing found"));
        }
        for (i, h) in hits.into_iter().enumerate() {
            let mut info = h.info;
            let from = h.sources.iter().filter(|s| *s != "Patches").cloned().collect::<Vec<_>>().join(", ");
            info.developer = match (from.is_empty(), info.developer.is_empty()) {
                (true, _) => info.developer,
                (false, true) => from,
                (false, false) => format!("{} · {from}", info.developer),
            };
            col = col.child(self.play_row(i, "res", &info, cx));
        }
        col
    }

    /// Position of `store` in `pkg`'s order (lower = preferred).
    pub(super) fn store_rank(&self, pkg: &str, store: Store) -> usize {
        self.stores_for(pkg).iter().position(|s| s.store == store).unwrap_or(usize::MAX)
    }

    /// Ask the turned-on stores what they have for the app page `page`
    /// (once per app; cached under the Play package).
    pub(super) fn ensure_store_offers(&mut self, page: &str) {
        let pkg = self.base(page).to_string();
        let stores: Vec<Store> = self.enabled_stores(page).into_iter().filter(|s| *s != Store::GooglePlay).collect();
        if stores.is_empty() || self.store_offers.contains_key(&pkg) {
            return;
        }
        self.store_offers.insert(pkg.clone(), None);
        let p = pkg.clone();
        let wanted = self.wanted_versions(&pkg);
        std::thread::spawn(move || {
            let list = mp_engine::store_offers(&stores, &p, &wanted);
            for (store, r) in &list {
                if let Err(e) = r {
                    log::warn!("{} offers for {p}: {e}", store.name());
                }
            }
            let offers: Vec<serde_json::Value> = list
                .into_iter()
                .map(|(store, r)| match r {
                    Ok(o) => serde_json::json!({ "store": store, "offers": o }),
                    Err(e) => serde_json::json!({ "store": store, "error": e }),
                })
                .collect();
            queue::push(Msg::Java(serde_json::json!({ "type": "_storeOffers", "package": p, "stores": offers })));
        });
    }

    /// Versions worth looking for where a store can't list them: the ones
    /// the patches were tested on (newest first), then Play's newest.
    fn wanted_versions(&self, pkg: &str) -> Vec<mp_stores::Wanted> {
        use mp_core::version::Version;
        let mut out: Vec<mp_stores::Wanted> = Vec::new();
        let mut tested: Vec<&mp_github::patches::SupportedVersion> =
            self.support.iter().flat_map(|(_, a)| a).filter(|a| a.package == pkg).flat_map(|a| a.versions.iter()).collect();
        tested.sort_by(|a, b| Version::parse(&b.version).cmp(&Version::parse(&a.version)));
        for v in tested {
            if !out.iter().any(|w| w.version == v.version) {
                out.push(mp_stores::Wanted { version: v.version.clone(), code: v.version_codes.iter().max().copied() });
            }
        }
        if let Some(Ok(play)) = self.details.get(pkg) {
            if !out.iter().any(|w| w.version == play.version_name) {
                out.push(mp_stores::Wanted { version: play.version_name.clone(), code: Some(play.version_code) });
            }
        }
        out
    }

    pub(super) fn on_store_offers(&mut self, v: &serde_json::Value) {
        let pkg = v["package"].as_str().unwrap_or_default().to_string();
        let list: StoreOffers = v["stores"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|s| {
                let store: Store = serde_json::from_value(s["store"].clone()).ok()?;
                Some(match s["error"].as_str() {
                    Some(e) => (store, Err(e.to_string())),
                    None => (store, Ok(serde_json::from_value(s["offers"].clone()).unwrap_or_default())),
                })
            })
            .collect();
        self.store_offers.insert(pkg, Some(list));
    }

    /// Store builds for the version list of app page `page`: the tested
    /// versions each store has, then its newest. `verdict` labels a version
    /// like Play's rows.
    /// With `all`, every build each store lists.
    pub(super) fn store_sources(&self, page: &str, tested: &[String], verdict: &dyn Fn(&str) -> (String, u32), all: bool) -> Vec<(Source, String, u32)> {
        let Some(Some(list)) = self.store_offers.get(self.base(page)) else { return vec![] };
        let order = self.enabled_stores(page);
        let mut out = Vec::new();
        for store in order {
            let Some((_, Ok(offers))) = list.iter().find(|(s, _)| *s == store) else { continue };
            let mut picked: Vec<&Offer> = Vec::new();
            if all {
                picked.extend(offers.iter());
            }
            for v in tested {
                if let Some(o) = offers.iter().find(|o| same_version(&o.version_name, v)) {
                    if !picked.contains(&o) {
                        picked.push(o);
                    }
                }
            }
            if let Some(o) = offers.first() {
                if !picked.contains(&o) {
                    picked.push(o);
                }
            }
            for o in picked.into_iter().take(if all { usize::MAX } else { PER_STORE }) {
                let (note, color) = verdict(&o.version_name);
                out.push((Source::Store { offer: o.clone() }, format!("{}{note}", offer_label(o)), color));
            }
        }
        out
    }

    /// Hint under the version list while stores answer, or when they had nothing.
    pub(super) fn store_hint(&self, page: &str) -> Option<String> {
        if !self.enabled_stores(page).iter().any(|s| *s != Store::GooglePlay) {
            return None;
        }
        match self.store_offers.get(self.base(page)) {
            Some(None) => Some("Checking other stores…".into()),
            Some(Some(list)) => {
                let failed: Vec<&str> = list.iter().filter(|(_, r)| r.is_err()).map(|(s, _)| s.name()).collect();
                let empty = list.iter().all(|(_, r)| r.as_ref().map_or(true, |o| o.is_empty()));
                if !failed.is_empty() {
                    Some(format!("Couldn't reach {}", failed.join(", ")))
                } else if empty {
                    Some("Not on the other stores you turned on".into())
                } else {
                    None
                }
            }
            None => None,
        }
    }

    /// Progress and result of a browser-page download (APKMirror, APKCube).
    pub(super) fn on_web_download(&mut self, v: &serde_json::Value) {
        let Some(job) = self.job.as_mut().filter(|j| j.stage == Stage::Preparing && !j.cancelled()) else { return };
        let Source::Store { offer } = job.source.clone() else { return };
        match v["state"].as_str() {
            Some("progress") => {
                job.step = format!("Downloading from {}", offer.store.name());
                job.progress = Some((v["done"].as_u64().unwrap_or(0), v["total"].as_u64().unwrap_or(0)));
            }
            Some("done") => {
                job.step = "Checking the file".into();
                job.progress = None;
                let path = std::path::PathBuf::from(v["path"].as_str().unwrap_or_default());
                self.continue_store_job(offer, vec![path]);
            }
            Some("failed") => self.fail_job(format!("Download from {}: {}", offer.store.name(), v["error"].as_str().unwrap_or("failed"))),
            _ => self.fail_job("Cancelled".into()),
        }
    }

    /// What the store file's signature is compared with: the copy from
    /// Google Play, else the installed original (if it isn't our build).
    pub(super) fn installed_signer(&self, pkg: &str) -> Option<KnownSigner> {
        let inst = self.installed.get(pkg)?.as_ref()?;
        let ours = self.key_sha256.as_deref();
        if inst.signatures.is_empty() || ours.is_some_and(|k| inst.signatures.iter().any(|s| s.eq_ignore_ascii_case(k))) {
            return None;
        }
        Some(KnownSigner { signatures: inst.signatures.clone(), from: "installed app".into(), at: mp_engine::now() })
    }

    /// The source list being edited: global (`None`) or an app's own.
    fn store_list_of(&self, target: &Option<String>) -> Vec<StoreSetting> {
        match target {
            None => self.settings.stores.clone(),
            Some(pkg) => self.stores_for(pkg),
        }
    }

    /// Save a source list: global settings, or the app's own order.
    pub(super) fn save_store_list(&mut self, target: Option<String>, list: Option<Vec<StoreSetting>>) {
        match target {
            None => {
                let Some(list) = list else { return };
                self.save_settings(move |s| s.stores = list);
                self.store_offers.clear();
            }
            Some(pkg) => {
                if let Some(app) = self.library.app_mut(&pkg) {
                    app.stores = list.clone();
                }
                let base = self.base(&pkg).to_string();
                self.store_offers.remove(&base);
                self.chosen.remove(&pkg);
                let p = pkg.clone();
                work(&self.engine, move |e| {
                    if let Some(app) = e.library.app_mut(&p) {
                        app.stores = list;
                    }
                    match e.save_library() {
                        Ok(()) => snapshot(e),
                        Err(err) => Msg::Error(format!("{err:#}")),
                    }
                });
                self.ensure_store_offers(&pkg);
            }
        }
    }

    pub(super) fn stores_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut g = self.store_list(None, cx);
        let verify = self.settings.verify_store_signatures;
        g = g.child(div().px_2().child(row(
            "store-verify",
            "Check signatures",
            "Stop when a store's APK isn't signed with the same key as the Google Play copy or the installed original",
            switch(verify),
            cx.listener(|this, _, _, cx| {
                this.save_settings(|s| s.verify_store_signatures = !s.verify_store_signatures);
                cx.notify();
            }),
        )));
        g.into_any_element()
    }

    /// Per-app sources on the app page: follow Settings, or an own order.
    pub(super) fn app_stores_card(&self, pkg: &str, cx: &mut Context<Self>) -> AnyElement {
        let own = self.library.app(pkg).is_some_and(|a| a.stores.is_some());
        let open = self.app_stores_open.contains(pkg);
        let first: Vec<&str> = self.enabled_stores(pkg).iter().take(3).map(|s| s.name()).collect();
        let summary = if first.is_empty() { "No sources turned on".to_string() } else { format!("{}{}", first.join(" › "), if self.enabled_stores(pkg).len() > 3 { " › …" } else { "" }) };
        let p = pkg.to_string();
        let mut card = div().flex().flex_col().rounded(px(20.0)).bg(rgb(SURFACE)).child(
            div()
                .id("app-stores")
                .flex()
                .flex_row()
                .items_center()
                .gap_3()
                .px_4()
                .py_3()
                .child(icon("download", 20.0, SUBTEXT))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w(px(0.0))
                        .gap(px(2.0))
                        .child(title(if own { "Sources: this app's order" } else { "Sources: default order" }))
                        .child(small(summary, SUBTEXT)),
                )
                .child(icon(if open { "expand_less" } else { "expand_more" }, 22.0, SUBTEXT))
                .child(ink(12.0)).on_click(cx.listener(move |this, _, _, cx| {
                    if !this.app_stores_open.remove(&p) {
                        this.app_stores_open.insert(p.clone());
                    }
                    cx.notify();
                })),
        );
        if open {
            let p = pkg.to_string();
            card = card.child(div().px_4().child(row(
                "app-stores-own",
                "Own order for this app",
                if own { "Changes here only affect this app" } else { "Off: follows Settings › Download sources" },
                switch(own),
                cx.listener(move |this, _, _, cx| {
                    let list = if own { None } else { Some(this.settings.stores.clone()) };
                    this.save_store_list(Some(p.clone()), list);
                    cx.notify();
                }),
            )));
            if own {
                card = card.child(div().p_1().child(self.store_list(Some(pkg.to_string()), cx)));
            }
        }
        card.into_any_element()
    }

    /// Drag-to-order list of sources with on/off switches.
    fn store_list(&self, target: Option<String>, cx: &mut Context<Self>) -> Div {
        let order: Vec<StoreSetting> = match &self.store_drag {
            Some(d) if d.target == target => d.order.clone(),
            _ => self.store_list_of(&target),
        };
        let dragging = self.store_drag.as_ref().filter(|d| d.target == target).map(|d| d.store);
        let key = target.clone().unwrap_or_else(|| "global".into());
        let rows = self.store_rows.clone();
        rows.borrow_mut().clear();
        let mut g = div().flex().flex_col().gap_1().p_2().rounded(px(24.0)).bg(rgb(SURFACE));
        g = g.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .child(icon("info", 16.0, SUBTEXT))
                .child(div().flex_1().min_w(px(0.0)).text_xs().text_color(rgb(SUBTEXT)).child(
                    "Drag the handle to change the order. App pages list versions from the sources at the top first.",
                )),
        );
        let mut rank = 0;
        for st in &order {
            let store = st.store;
            let lifted = dragging == Some(store);
            if st.enabled {
                rank += 1;
            }
            let badge = div()
                .size(px(26.0))
                .flex_none()
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .bg(if st.enabled { tint(ACCENT, 0x2a) } else { tint(MUTED, 0x22) })
                .text_color(rgb(if st.enabled { ACCENT } else { MUTED }))
                .child(if st.enabled { rank.to_string() } else { "–".into() });
            let text = div()
                .id(SharedString::from(format!("store-{key}-{}", mp_stores::store_id(store))))
                .flex()
                .flex_row()
                .items_center()
                .gap_3()
                .flex_1()
                .min_w(px(0.0))
                .py_2()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w(px(0.0))
                        .gap(px(2.0))
                        .child(div().text_base().text_color(rgb(if st.enabled { TEXT } else { SUBTEXT })).child(store.name()))
                        .child(div().text_xs().text_color(rgb(if st.enabled { SUBTEXT } else { MUTED })).child(store.about())),
                )
                .child(switch(st.enabled))
                .child(ink(12.0)).on_click({
                    let target = target.clone();
                    cx.listener(move |this, _, _, cx| {
                        if this.store_drag.is_some() {
                            return;
                        }
                        let mut list = this.store_list_of(&target);
                        if let Some(x) = list.iter_mut().find(|x| x.store == store) {
                            x.enabled = !x.enabled;
                        }
                        this.save_store_list(target.clone(), Some(list));
                        cx.notify();
                    })
                });
            let row = div()
                .relative()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .pl_1()
                .pr_3()
                .rounded(px(18.0))
                .when(lifted, |d| d.bg(rgb(SURFACE_HI)).border_1().border_color(rgb(ACCENT)))
                .child(drag_handle(store, target.clone(), cx))
                .child(badge)
                .child(text)
                .child(row_probe(store, rows.clone()));
            g = g.child(row);
        }
        g
    }

    /// Drag in progress: move the lifted row past the middle of the row
    /// under the finger.
    fn drag_store_to(&mut self, y: Pixels) {
        let Some(d) = self.store_drag.as_mut() else { return };
        let rows = self.store_rows.borrow();
        let Some(from) = d.order.iter().position(|s| s.store == d.store) else { return };
        let Some((target, b)) = d
            .order
            .iter()
            .enumerate()
            .filter(|(_, s)| s.store != d.store)
            .find_map(|(i, s)| rows.get(&s.store).filter(|b| y >= b.top() && y < b.bottom()).map(|b| (i, *b)))
        else {
            return;
        };
        let middle = b.top() + b.size.height / 2.0;
        if (target < from && y < middle) || (target > from && y > middle) {
            let item = d.order.remove(from);
            d.order.insert(target, item);
        }
    }

    fn end_store_drag(&mut self) {
        let Some(d) = self.store_drag.take() else { return };
        if d.order != self.store_list_of(&d.target) {
            self.save_store_list(d.target, Some(d.order));
        }
    }
}

/// One app in the merged search results.
struct Hit {
    info: AppInfo,
    /// Where it was found ("Google Play", "APKPure", "Patches"…).
    sources: Vec<String>,
    /// Best position in any source's own result list.
    best_rank: usize,
    patched: bool,
    score: i32,
}

/// How well an app's name matches the query (already lowercase).
fn score(title: &str, package: &str, q: &str) -> i32 {
    let t = title.to_lowercase();
    let p = package.to_lowercase();
    if t == q {
        100
    } else if t.starts_with(q) {
        80
    } else if t.split(|c: char| !c.is_alphanumeric()).any(|w| w.starts_with(q)) {
        65
    } else if t.contains(q) {
        50
    } else if p.split('.').any(|w| w == q) {
        45
    } else if p.contains(q) {
        35
    } else {
        // The store matched on something else (description, developer).
        10
    }
}

/// A download-source row being moved.
#[derive(Debug, Clone)]
pub(super) struct StoreDrag {
    /// `None` = the global list, else the app whose own list it is.
    pub target: Option<String>,
    pub store: Store,
    /// The order shown while dragging; saved on release.
    pub order: Vec<StoreSetting>,
}

pub(super) type RowBounds = std::rc::Rc<std::cell::RefCell<HashMap<Store, gpui::Bounds<Pixels>>>>;

/// Records where a row is drawn (covers the whole row).
fn row_probe(store: Store, rows: RowBounds) -> impl IntoElement {
    gpui::canvas(move |bounds, _, _| { rows.borrow_mut().insert(store, bounds); }, |_, _, _, _| {})
        .absolute()
        .top_0()
        .left_0()
        .size_full()
}

/// The grip at the start of a row: a touch drag starting on it moves the row.
fn drag_handle(store: Store, target: Option<String>, cx: &mut Context<Yamako>) -> impl IntoElement {
    let me = cx.entity().downgrade();
    div()
        .relative()
        .size(px(40.0))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .child(icon("drag", 22.0, SUBTEXT))
        .child(
            gpui::canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    let me = me.clone();
                    let target = target.clone();
                    window.on_mouse_event(move |ev: &gpui::TouchDragEvent, phase, window, cx| {
                        if phase != gpui::DispatchPhase::Bubble {
                            return;
                        }
                        let Some(me) = me.upgrade() else { return };
                        match ev.phase {
                            gpui::TouchPhase::Started => {
                                if !bounds.contains(&ev.start_position) {
                                    return;
                                }
                                window.prevent_default();
                                me.update(cx, |this, cx| {
                                    let order = this.store_list_of(&target);
                                    this.store_drag = Some(StoreDrag { target: target.clone(), store, order });
                                    cx.notify();
                                });
                            }
                            gpui::TouchPhase::Moved => me.update(cx, |this, cx| {
                                if this.store_drag.as_ref().is_some_and(|d| d.store == store && d.target == target) {
                                    this.drag_store_to(ev.position.y);
                                    cx.notify();
                                }
                            }),
                            _ => me.update(cx, |this, cx| {
                                if this.store_drag.as_ref().is_some_and(|d| d.store == store && d.target == target) {
                                    this.end_store_drag();
                                    cx.notify();
                                }
                            }),
                        }
                    });
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
}

/// Check a store's file before it is patched: right app, same signing key
/// as the original. Returns lines for the job log, or why to stop.
pub(super) fn check_store_file(offer: &Offer, files: &[std::path::PathBuf], base: &str, reference: Option<KnownSigner>, verify: bool) -> Result<Vec<String>, String> {
    let store = offer.store.name();
    let mut log = vec![format!("Downloaded {} from {store}", offer.version_name)];
    let Some(path) = files.first().map(|p| p.to_string_lossy().into_owned()) else { return Err("Nothing was downloaded".into()) };
    let Some(info) = platform::apk_signers(&path) else {
        if cfg!(target_os = "android") {
            return Err(format!("Android couldn't read the file from {store}; it may be damaged"));
        }
        return Ok(log);
    };
    if info.package != base {
        return Err(format!("{store} sent a different app ({}) instead of {base}", info.package));
    }
    if !info.version_name.is_empty() && !same_version(&info.version_name, &offer.version_name) {
        log.push(format!("{store} listed {} but the file is {}", offer.version_name, info.version_name));
    }
    let short = |s: &str| s.get(..16).unwrap_or(s).to_string();
    let signer = info.signatures.first().map(|s| short(s)).unwrap_or_else(|| "unsigned".into());
    if !verify {
        log.push(format!("Signature not checked (turned off in Settings), key {signer}…"));
        return Ok(log);
    }
    match reference {
        Some(r) if info.signatures.iter().any(|s| r.signatures.iter().any(|x| x.eq_ignore_ascii_case(s))) => {
            log.push(format!("Signed with the same key as the {} copy", r.from));
        }
        Some(_) if offer.store == Store::FDroid => {
            log.push("F-Droid signs apps with its own key, so it differs from other copies (expected)".into());
        }
        Some(r) => {
            return Err(format!(
                "The file from {store} is signed with a different key ({signer}…) than the {} copy. It may have been altered, so it won't be patched. Pick another source, or turn off \"Check signatures\" in Settings if you trust it.",
                r.from
            ));
        }
        None => log.push(format!(
            "Signature not compared: no Google Play copy or original install to compare with (key {signer}…)"
        )),
    }
    Ok(log)
}

/// Run [`check_store_file`] and log its lines; on failure delete the files
/// and return the error message for the job.
pub(super) fn verify_store_files(
    e: &mp_engine::Engine,
    pkg: &str,
    offer: &Offer,
    files: &[std::path::PathBuf],
    installed_signer: Option<KnownSigner>,
    verify: bool,
) -> Result<(), Msg> {
    let reference = e.known_signer(pkg).or(installed_signer);
    match check_store_file(offer, files, &e.base_of(pkg), reference, verify) {
        Ok(lines) => {
            for line in lines {
                queue::push(Msg::Java(serde_json::json!({ "type": "_jobLog", "line": line })));
            }
            Ok(())
        }
        Err(why) => {
            for f in files {
                let _ = std::fs::remove_file(f);
            }
            Err(Msg::Error(why))
        }
    }
}

/// Remember the signer of an APK that came from Google Play.
pub(super) fn learn_play_signer(e: &mp_engine::Engine, pkg: &str, files: &[std::path::PathBuf]) {
    let Some(info) = files.first().and_then(|p| platform::apk_signers(&p.to_string_lossy())) else { return };
    if info.signatures.is_empty() || info.package != e.base_of(pkg) {
        return;
    }
    let signer = KnownSigner { signatures: info.signatures, from: "Google Play".into(), at: mp_engine::now() };
    if let Err(err) = e.save_signer(pkg, &signer) {
        log::warn!("saving signer of {pkg}: {err:#}");
    }
}

/// Store name plus who uploaded the build and how it downloads.
pub(super) fn offer_label(o: &Offer) -> String {
    let mut label = o.store.name().to_string();
    match (&o.publisher, o.store) {
        (Some(p), Store::Aptoide) => label.push_str(&format!(" (store “{p}”)")),
        (Some(p), _) => label.push_str(&format!(" · {p}")),
        _ => {}
    }
    if o.split {
        label.push_str(" · split bundle");
    }
    if o.store.is_web() {
        label.push_str(" · opens a browser page");
    }
    label
}
