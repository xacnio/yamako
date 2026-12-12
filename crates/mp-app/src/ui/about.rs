//! About section of Settings and the credits page.

use gpui::img;

use super::*;

pub(super) const DEVELOPER: &str = "Alperen Çetin (xacnio)";
pub(super) const PROFILE_URL: &str = "https://github.com/xacnio";
pub(super) const REPO_URL: &str = "https://github.com/xacnio/yamako";
pub(super) const DONATE_URL: &str = "https://buymeacoffee.com/xacnio";

/// Name, what it is used for, link, license.
type Credit = (&'static str, &'static str, &'static str, &'static str);

const LIBRARIES: &[Credit] = &[
    ("Morphe Patcher", "Applies the patches", "https://github.com/MorpheApp/morphe-patcher", "GPL-3.0"),
    ("gpui", "UI framework, by Zed Industries", "https://github.com/zed-industries/zed", "Apache-2.0"),
    ("gpui-mobile", "gpui on Android", "https://github.com/itsbalamurali/gpui-mobile", "Apache-2.0 / GPL-3.0"),
    ("gplayapi", "Google Play protocol, ported to Rust", "https://gitlab.com/AuroraOSS/gplayapi", "GPL-3.0"),
    ("morphe-download-helper", "Store APIs and official app links", "https://github.com/GeneralZyonix/morphe-download-helper", "MIT"),
    ("Shizuku API", "Silent installs", "https://github.com/RikkaApps/Shizuku-API", "Apache-2.0"),
    ("AndroidX Core", "Android support library", "https://developer.android.com/jetpack/androidx/releases/core", "Apache-2.0"),
    ("Material Symbols", "Icons", "https://github.com/google/material-design-icons", "Apache-2.0"),
    ("android-activity", "Native activity glue", "https://github.com/rust-mobile/android-activity", "MIT / Apache-2.0"),
    ("jni-rs", "Java bridge", "https://github.com/jni-rs/jni-rs", "MIT / Apache-2.0"),
    ("ureq", "HTTP client", "https://github.com/algesten/ureq", "MIT / Apache-2.0"),
    ("rustls", "TLS", "https://github.com/rustls/rustls", "MIT / Apache-2.0 / ISC"),
    ("serde", "Serialization", "https://github.com/serde-rs/serde", "MIT / Apache-2.0"),
    ("prost", "Protocol Buffers", "https://github.com/tokio-rs/prost", "Apache-2.0"),
    ("zip", "Reading bundles", "https://github.com/zip-rs/zip2", "MIT"),
    ("RustCrypto hashes", "SHA-256", "https://github.com/RustCrypto/hashes", "MIT / Apache-2.0"),
    ("anyhow, thiserror", "Error handling", "https://github.com/dtolnay/anyhow", "MIT / Apache-2.0"),
    ("rand, base64, hex, log", "Utilities", "https://crates.io", "MIT / Apache-2.0"),
];

const SOURCES: &[Credit] = &[
    ("Morphe", "Patch bundles", "https://morphe.software", ""),
    ("Google Play", "Downloads", "https://play.google.com", ""),
    ("APKMirror", "Downloads", "https://www.apkmirror.com", ""),
    ("APKPure", "Downloads", "https://apkpure.com", ""),
    ("Uptodown", "Downloads", "https://uptodown.com", ""),
    ("F-Droid", "Downloads", "https://f-droid.org", ""),
    ("Aptoide", "Downloads", "https://aptoide.com", ""),
    ("Appteka", "Downloads", "https://appteka.store", ""),
    ("APKCube", "Downloads", "https://apkcube.com", ""),
    ("GitHub", "Releases and bundles", "https://github.com", ""),
];

/// Logo, name and version at the top of the About page.
pub(super) fn about_header() -> AnyElement {
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap_2()
        .pt_4()
        .pb_5()
        .child(img("logo.svg").size(px(88.0)).rounded(px(26.0)))
        .child(div().text_xl().font_weight(FontWeight::SEMIBOLD).text_color(rgb(TEXT)).child("Yamako"))
        .child(small(format!("Version {}", mp_core::APP_VERSION), SUBTEXT))
        .into_any_element()
}

impl Yamako {
    pub(super) fn about_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let link = |id: &'static str, name: &'static str, desc: &'static str, url: &'static str| {
            row(id, name, desc, icon("open", 20.0, SUBTEXT), move |_, _, _| platform::open_url(url))
        };
        div()
            .flex()
            .flex_col()
            .px_4()
            .py_1()
            .rounded(px(24.0))
            .bg(rgb(SURFACE))
            .child(row("about-dev", "Developer", "", value_text(DEVELOPER), |_, _, _| platform::open_url(PROFILE_URL)))
            .child(divider())
            .child(link("about-repo", "Source code", "github.com/xacnio/yamako", REPO_URL))
            .child(divider())
            .child(link("about-donate", "Buy me a coffee", "buymeacoffee.com/xacnio", DONATE_URL))
            .child(divider())
            .child(row("about-license", "License", "", value_text("GPL-3.0"), |_, _, _| {
                platform::open_url("https://www.gnu.org/licenses/gpl-3.0.html")
            }))
            .child(divider())
            .child(row("about-credits", "Credits", "Libraries and services Yamako uses", icon("chevron", 20.0, SUBTEXT), cx.listener(|this, _, _, cx| {
                this.after_ripple(cx, |this, _| this.go(Screen::Credits));
            })))
            .into_any_element()
    }

    pub(super) fn render_credits(&self) -> AnyElement {
        let list = |items: &'static [Credit], prefix: &'static str| {
            let mut card = div().flex().flex_col().px_4().py_1().rounded(px(24.0)).bg(rgb(SURFACE));
            for (i, (name, what, url, license)) in items.iter().enumerate() {
                if i > 0 {
                    card = card.child(divider());
                }
                let url = *url;
                let value: AnyElement = if license.is_empty() {
                    icon("open", 18.0, SUBTEXT).into_any_element()
                } else {
                    chip(*license, SUBTEXT).into_any_element()
                };
                card = card.child(row((prefix, i), *name, *what, value, move |_, _, _| platform::open_url(url)));
            }
            card
        };
        div()
            .flex()
            .flex_col()
            .gap_1()
            .px_4()
            .child(section("Libraries"))
            .child(list(LIBRARIES, "credit-lib"))
            .child(section("Sources"))
            .child(list(SOURCES, "credit-src"))
            .child(div().pt_3().px_2().child(small(
                "Yamako isn't affiliated with any of these. App names and trademarks belong to their owners.",
                MUTED,
            )))
            .into_any_element()
    }
}
