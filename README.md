<p align="center">
  <img src="assets/logo.svg" width="112" alt="Yamako logo">
</p>

<h1 align="center">Yamako</h1>

<p align="center">
  <b>Patch once. Stay patched.</b><br>
  Download Android apps, patch them with <a href="https://morphe.software">Morphe</a> patch bundles,
  install them, and let Yamako keep both the apps and the patches up to date.
</p>

<p align="center">
  <a href="https://github.com/xacnio/yamako/releases/latest"><b>Download</b></a> ·
  <a href="https://xacnio.github.io/yamako/">Website</a> ·
  <a href="#add-to-yamako-links">Add to Yamako links</a> ·
  <a href="#credits">Credits</a>
</p>

<p align="center">
  <img src="web/screenshots/home.png" width="200" alt="Home">
  <img src="web/screenshots/job.png" width="200" alt="Patching">
  <img src="web/screenshots/tasks.png" width="200" alt="Tasks">
  <img src="web/screenshots/bundles.png" width="200" alt="Patch bundles">
</p>
<p align="center"><sub>Sample data.</sub></p>

## Why Yamako

A patched app normally stops getting updates. You have to notice there is a new
version, find the APK, check it's the right one, patch it again with the same
patches and install it. Then a new patch release comes out and you do it all again.

Yamako does that for you. Pick an app and the patches you want once, and from
then on it keeps the app current on its own.

## Automatic update and re-patch

Yamako checks in the background (every few hours, configurable) for:

- **New app versions** on your download sources.
- **New patch bundle releases**, which are downloaded automatically.

When either is found, it runs the whole pipeline again:

1. **Download** the new APK from your preferred source and verify its signature.
2. **Patch** it with the same patch selection you made before.
3. **Install** it silently with Shizuku or root, or with one tap on a
   notification with the system installer.

You decide how it behaves:

| Setting | What it does |
|---|---|
| Auto update per app | Turn automatic updates on or off for each app |
| Update on new app version / new patches | Choose which events trigger an update |
| Only tested versions | Only move to app versions the patches were tested on |
| On patch failure | Skip the failing patches and install the rest, or stop |
| Wi-Fi only, mobile data budget | Limit background downloads on metered networks |
| APK cache | Keep the latest download, keep all, or delete after install |

Yamako also updates apps installed from GitHub releases, and itself.

## Features

- **Many download sources.** Google Play, APKMirror, APKPure, Uptodown,
  F-Droid, Aptoide, Appteka, APKCube, GitHub releases and official developer
  links. Set the source order globally or per app.
- **Verified downloads.** Signatures, package names and ABIs are checked, so a
  store can't hand you a different app.
- **Patch bundles.** Add Morphe bundles from a GitHub repository, a direct link
  or community catalogs. Browse patches with their descriptions and options, and
  pick the app version to patch, older ones included.
- **Ad patches.** [Yamako Patches](https://github.com/xacnio/yamako-patches) comes
  with the app: it blocks AdMob, Unity Ads and AppLovin MAX ads in any app, and can
  give rewards without watching the ad.
- **Security review.** Yamako reads the code of a patch bundle and shows what it
  can reach: network, personal data, code loading, permissions and crypto. When
  a patched app asks for new permissions, you see the difference first.
- **GitHub apps.** Track any app released on GitHub, on the stable or
  pre-release channel.
- **Signing.** Sign with Yamako's own key, or import your Morphe Manager
  keystore so existing installs update in place.
- **Installers.** System installer, Shizuku or root.
- **Quick actions.** Long-press an app to open, update, re-patch, see its info or
  uninstall it.

## Download

Get the latest APK from [Releases](https://github.com/xacnio/yamako/releases/latest).
Android 8.0 or newer. Each release has an APK per architecture and a universal one:

| APK | For |
|---|---|
| `arm64-v8a` | Most phones (64-bit ARM) |
| `armeabi-v7a` | Older 32-bit phones |
| `x86_64` | Emulators and Chromebooks |
| `universal` | Any device, bigger download |

Yamako updates itself after that, picking the APK for your device.

## Add to Yamako links

Websites and READMEs can send people straight to Yamako with a link. The app
opens with the repository or bundle filled in; nothing is added until the user
taps Add.

| Link | Opens |
|---|---|
| `https://xacnio.github.io/yamako/add/?repo=owner/repo` | The GitHub apps page with `owner/repo` filled in |
| `https://xacnio.github.io/yamako/bundle/?url=<owner/repo or https link>` | Settings → Patch bundles with the bundle filled in |
| `https://xacnio.github.io/yamako/patch/?app=<package>&bundle=<owner/repo or https link>` | The app's page, ready to patch. A missing bundle is offered first, then the app opens |
| `yamako://add/<GitHub link>` | Same as `add`, directly in the app |
| `yamako://bundle/<link>` | Same as `bundle`, directly in the app |
| `yamako://patch/<package>?bundle=<link>` | Same as `patch`, directly in the app; `bundle` is optional |

The web links open Yamako when it's installed and the download page when it
isn't. Values in `yamako://` links should be URL-encoded.

A badge for your README:

[![Get it with Yamako](https://xacnio.github.io/yamako/badge.svg)](https://xacnio.github.io/yamako/add/?repo=xacnio/yamako)

```markdown
[![Get it with Yamako](https://xacnio.github.io/yamako/badge.svg)](https://xacnio.github.io/yamako/add/?repo=owner/repo)
```

The [website](https://xacnio.github.io/yamako/#links) can generate these for you.

## Building

Requirements: Rust with the `aarch64-linux-android` target,
[cargo-ndk](https://github.com/bbqsrc/cargo-ndk), Android SDK (platform 36,
NDK r27) and JDK 17+.

```sh
./scripts/build-android.ps1            # debug-signed APK
./scripts/build-android.ps1 -Release   # release APK, needs a signing key
cargo test                             # host tests
python scripts/make-icon.py            # app icons from assets/logo.svg
./scripts/screenshots.ps1              # screenshots on an emulator, with sample data
```

`screenshots.ps1` builds an x86_64 APK, boots an emulator
(`system-images;android-35;google_apis;x86_64`), turns on the app's demo mode and
saves each page to `web/screenshots/`. Demo mode shows made-up apps and never
touches the network or your real data.

Release builds read the signing key from `android/keystore.properties` or the
`YAMAKO_KEYSTORE*` environment variables. Every release must use the same key,
otherwise self-update can't install it.

The website in `web/` is published by the `pages` workflow. Set the repository's
Pages source to GitHub Actions once.

## Project layout

| Path | Contents |
|---|---|
| `crates/mp-core` | Settings, library, versions, update rules |
| `crates/mp-play` | Google Play client |
| `crates/mp-stores` | Other download sources |
| `crates/mp-github` | GitHub releases, bundles and catalogs |
| `crates/mp-security` | Patch bundle code scanner |
| `crates/mp-engine` | App logic tying the crates together |
| `crates/mp-app` | The app UI ([gpui](https://github.com/zed-industries/zed)) and JNI bridge |
| `android/` | Gradle project; Java for patching, installing and background jobs |
| `vendor/gpui-mobile` | [gpui-mobile](https://github.com/itsbalamurali/gpui-mobile) with local fixes |
| `web/` | Website and link redirects |

## Credits

### Libraries

| Project | Used for | License |
|---|---|---|
| [Morphe Patcher](https://github.com/MorpheApp/morphe-patcher) | Applies the patches | GPL-3.0 |
| [gpui](https://github.com/zed-industries/zed) | UI framework, by Zed Industries | Apache-2.0 |
| [gpui-mobile](https://github.com/itsbalamurali/gpui-mobile) | gpui on Android | Apache-2.0 / GPL-3.0 |
| [gplayapi](https://gitlab.com/AuroraOSS/gplayapi) | Google Play protocol, ported to Rust | GPL-3.0 |
| [morphe-download-helper](https://github.com/GeneralZyonix/morphe-download-helper) | Store APIs and official app links | MIT |
| [Shizuku API](https://github.com/RikkaApps/Shizuku-API) | Silent installs | Apache-2.0 |
| [AndroidX Core](https://developer.android.com/jetpack/androidx/releases/core) | Android support library | Apache-2.0 |
| [Material Symbols](https://github.com/google/material-design-icons) | Icons | Apache-2.0 |
| [android-activity](https://github.com/rust-mobile/android-activity) | Native activity glue | MIT / Apache-2.0 |
| [jni-rs](https://github.com/jni-rs/jni-rs) | Java bridge | MIT / Apache-2.0 |
| [ureq](https://github.com/algesten/ureq) | HTTP client | MIT / Apache-2.0 |
| [rustls](https://github.com/rustls/rustls) | TLS | MIT / Apache-2.0 / ISC |
| [serde](https://github.com/serde-rs/serde) | Serialization | MIT / Apache-2.0 |
| [prost](https://github.com/tokio-rs/prost) | Protocol Buffers | Apache-2.0 |
| [zip](https://github.com/zip-rs/zip2) | Reading bundles | MIT |
| [RustCrypto hashes](https://github.com/RustCrypto/hashes) | SHA-256 | MIT / Apache-2.0 |
| [anyhow](https://github.com/dtolnay/anyhow), [thiserror](https://github.com/dtolnay/thiserror) | Error handling | MIT / Apache-2.0 |
| [rand](https://github.com/rust-random/rand), [base64](https://github.com/marshallpierce/rust-base64), [hex](https://github.com/KokaKiwi/rust-hex), [log](https://github.com/rust-lang/log) | Utilities | MIT / Apache-2.0 |

### Services

| Service | Used for |
|---|---|
| [Morphe](https://morphe.software) | Patch bundles |
| [Google Play](https://play.google.com) | Downloads |
| [APKMirror](https://www.apkmirror.com) | Downloads |
| [APKPure](https://apkpure.com) | Downloads |
| [Uptodown](https://uptodown.com) | Downloads |
| [F-Droid](https://f-droid.org) | Downloads |
| [Aptoide](https://aptoide.com) | Downloads |
| [Appteka](https://appteka.store) | Downloads |
| [APKCube](https://apkcube.com) | Downloads |
| [GitHub](https://github.com) | Releases and bundles |

Yamako is not affiliated with any of these projects or services. The same list
is in the app under Settings → About → Credits.

## Support

If Yamako is useful to you, you can [buy me a coffee](https://buymeacoffee.com/xacnio).

## License

[GPL-3.0-or-later](https://www.gnu.org/licenses/gpl-3.0.html) ·
Made by [Alperen Çetin (xacnio)](https://github.com/xacnio)
