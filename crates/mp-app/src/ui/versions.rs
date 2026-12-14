//! Every version of an app the sources offer, to patch an older one.

use super::*;
use mp_core::version::{is_newer, Version};
use mp_engine::mp_stores::same_version;
use mp_github::patches::SupportedVersion;

/// How the bundles rate an app version.
pub(super) struct Verdict {
    /// No bundle lists versions: any version is fine.
    any: bool,
    pub versions: Vec<SupportedVersion>,
    newest: Option<String>,
}

impl Verdict {
    /// Note to append to a version's label, and its color.
    pub fn of(&self, v: &str) -> (String, u32) {
        if self.any {
            return (String::new(), GREEN);
        }
        match self.versions.iter().filter(|x| same_version(&x.version, v)).map(|x| x.experimental).min() {
            Some(false) => (" · tested with the patches".into(), GREEN),
            Some(true) => (" · experimental support".into(), ACCENT),
            None => match &self.newest {
                Some(n) if is_newer(v, n) => (format!(" · newer than the patches were tested on (up to {n}), some may fail"), YELLOW),
                Some(n) => (format!(" · not a tested version (newest tested: {n})"), YELLOW),
                None => (String::new(), YELLOW),
            },
        }
    }

    fn badge(&self, v: &str) -> Option<(&'static str, u32)> {
        if self.any {
            return None;
        }
        Some(match self.versions.iter().filter(|x| same_version(&x.version, v)).map(|x| x.experimental).min() {
            Some(false) => ("Tested", GREEN),
            Some(true) => ("Experimental", ACCENT),
            None => ("Not tested", YELLOW),
        })
    }

    fn tested(&self, v: &str) -> bool {
        self.any || self.versions.iter().any(|x| same_version(&x.version, v))
    }
}

impl Yamako {
    /// Versions the bundles were tested with, from every bundle with
    /// dedicated patches for the app. A bundle without a list = any version.
    pub(super) fn version_verdict(&self, pkg: &str) -> Verdict {
        let pkg = self.base(pkg);
        let support: Vec<&mp_github::patches::AppSupport> =
            self.support.iter().flat_map(|(_, a)| a).filter(|a| a.package == pkg).collect();
        let any = support.is_empty() || support.iter().any(|s| s.versions.is_empty());
        let versions: Vec<SupportedVersion> = support.iter().flat_map(|s| s.versions.iter().cloned()).collect();
        let newest = versions.iter().map(|v| v.version.clone()).max_by(|a, b| Version::parse(a).cmp(&Version::parse(b)));
        Verdict { any, versions, newest }
    }

    /// Where a source downloads from, for a row of the version list.
    pub(super) fn source_label(&self, page: &str, src: &Source) -> String {
        match src {
            Source::Play { version_code, .. } => match self.details.get(self.base(page)) {
                Some(Ok(p)) if p.version_code == *version_code => "Latest on Google Play".into(),
                _ => "Google Play".into(),
            },
            Source::Installed { .. } => "Installed on this phone".into(),
            Source::File { .. } => "File".into(),
            Source::Store { offer } => stores::offer_label(offer),
        }
    }

    /// Every source of every version, grouped by version, newest first.
    fn version_groups(&self, page: &str) -> Vec<(String, Vec<Source>)> {
        let judge = self.version_verdict(page);
        let tested: Vec<String> = judge.versions.iter().map(|v| v.version.clone()).collect();
        let verdict = |v: &str| judge.of(v);
        let mut all: Vec<Source> = self.sources_for(page).into_iter().map(|s| s.0).collect();
        for (src, _, _) in self.store_sources(page, &tested, &verdict, true) {
            if !all.contains(&src) {
                all.push(src);
            }
        }
        let mut groups: Vec<(String, Vec<Source>)> = Vec::new();
        for src in all {
            let Some(v) = src.version_name().map(str::to_string) else { continue };
            match groups.iter_mut().find(|(g, _)| same_version(g, &v)) {
                Some((_, list)) => list.push(src),
                None => groups.push((v, vec![src])),
            }
        }
        // Tested versions no source has: listed so the user knows to look elsewhere.
        for v in &tested {
            if !groups.iter().any(|(g, _)| same_version(g, v)) {
                groups.push((v.clone(), vec![]));
            }
        }
        groups.sort_by(|a, b| Version::parse(&b.0).cmp(&Version::parse(&a.0)));
        groups
    }

    pub(super) fn render_versions(&self, page: &str, cx: &mut Context<Self>) -> AnyElement {
        let judge = self.version_verdict(page);
        let tested_only = self.versions_tested_only;
        let groups: Vec<(String, Vec<Source>)> =
            self.version_groups(page).into_iter().filter(|(v, _)| !tested_only || judge.tested(v)).collect();
        let chosen = self.chosen.get(page).cloned().or_else(|| self.sources_for(page).first().map(|s| s.0.clone()));
        let mut col = div().flex().flex_col().gap_3().px_4().pt_2();

        let filter = |id: &'static str, label: &'static str, on: bool, value: bool| {
            div()
                .id(id)
                .px(px(14.0))
                .py(px(7.0))
                .rounded_full()
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .when(on, |d| d.bg(rgb(ACCENT_CONTAINER)).text_color(rgb(ACCENT)))
                .when(!on, |d| d.border_1().border_color(rgb(BORDER)).text_color(rgb(SUBTEXT)))
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.versions_tested_only = value;
                    cx.notify();
                }))
        };
        col = col.child(
            div()
                .flex()
                .flex_row()
                .gap_2()
                .child(filter("v-all", "All", !tested_only, false))
                .when(!judge.any, |d| d.child(filter("v-tested", "Tested", tested_only, true))),
        );

        if let Some(h) = self.store_hint(page) {
            col = col.child(small(h, SUBTEXT));
        }
        if groups.is_empty() {
            col = col.child(hint(if tested_only { "No tested versions found" } else { "Looking for versions…" }));
        }

        for (gi, (version, sources)) in groups.iter().enumerate() {
            let mut card = div().flex().flex_col().rounded(px(20.0)).bg(rgb(SURFACE)).py_1();
            card = card.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px_4()
                    .pt_3()
                    .pb_1()
                    .child(div().flex_1().min_w(px(0.0)).text_base().font_weight(FontWeight::SEMIBOLD).child(version.clone()))
                    .children(judge.badge(version).map(|(t, c)| chip(t, c))),
            );
            if sources.is_empty() {
                card = card.child(
                    div().px_4().pb_3().child(small("Not in the sources you turned on. Try APKMirror or Uptodown.", MUTED)),
                );
            }
            for (i, src) in sources.iter().enumerate() {
                let selected = chosen.as_ref() == Some(src);
                let (p, s) = (page.to_string(), src.clone());
                let src_icon = match src {
                    Source::Play { .. } => "play",
                    Source::Store { .. } => "download",
                    _ => "phone",
                };
                card = card.child(
                    div()
                        .id(SharedString::from(format!("v-{gi}-{i}")))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_3()
                        .px_4()
                        .py_3()
                        .child(radio(selected))
                        .child(div().flex_1().min_w(px(0.0)).text_sm().text_color(rgb(TEXT)).child(self.source_label(page, src)))
                        .child(icon(src_icon, 20.0, SUBTEXT))
                        .child(ink(12.0))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.chosen.insert(p.clone(), s.clone());
                            this.after_ripple(cx, |this, _| this.go_back());
                        })),
                );
            }
            col = col.child(card);
        }

        col = col.child(small(
            "Google Play only gives its newest version, and older ones whose version code the bundles publish. Other stores keep older versions: turn them on in Settings › Download sources.",
            MUTED,
        ));
        col.child(div().h(px(24.0))).into_any_element()
    }
}
