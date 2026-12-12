//! Calls into the Java bridge (dev.xacnio.yamako.Bridge) and the native
//! entry points Java calls back. Off Android every call is a harmless stub so
//! the UI code stays platform-neutral.

use mp_engine::Installed;
use serde::Deserialize;

#[derive(Debug, Clone, Default, Deserialize)]
pub struct DeviceInfo {
    #[serde(default)]
    pub sdk: u32,
    #[serde(default)]
    pub abis: Vec<String>,
    #[serde(default)]
    pub locale: String,
    #[serde(default)]
    pub dpi: u32,
    #[serde(default)]
    pub model: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PackageInfoJson {
    version_name: Option<String>,
    version_code: u64,
    #[serde(default)]
    signatures: Vec<String>,
    #[serde(default)]
    apks: Vec<String>,
}

pub fn package_info(pkg: &str) -> Option<Installed> {
    let json = imp::package_info(pkg)?;
    let p: PackageInfoJson = serde_json::from_str(&json).ok()?;
    Some(Installed {
        version_name: p.version_name.unwrap_or_default(),
        version_code: p.version_code,
        signatures: p.signatures,
        apks: p.apks,
    })
}

/// Package name and requested permissions of an APK file.
pub fn apk_permissions(path: &str) -> Option<(String, Vec<String>)> {
    #[derive(Deserialize)]
    struct Perms {
        package: String,
        #[serde(default)]
        permissions: Vec<String>,
    }
    let p: Perms = serde_json::from_str(&imp::apk_permissions(path)?).ok()?;
    Some((p.package, p.permissions))
}

/// What an APK file says about itself.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApkSigners {
    pub package: String,
    #[serde(default)]
    pub version_name: String,
    #[serde(default)]
    pub version_code: u64,
    /// sha256 of the signing certificates.
    #[serde(default)]
    pub signatures: Vec<String>,
}

/// Package, version and signers of an APK (or the base of a split bundle).
pub fn apk_signers(path: &str) -> Option<ApkSigners> {
    serde_json::from_str(&imp::apk_signers(path)?).ok()
}

/// Open a browser page that catches an APK download; reports back as
/// "webDownload" events with the same `id`.
pub fn web_download(request: &serde_json::Value) {
    imp::web_download(&request.to_string());
}

/// A launchable user app installed on the device.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalApp {
    pub package: String,
    pub label: String,
    #[serde(default)]
    pub version_name: String,
    #[serde(default)]
    pub version_code: u64,
    /// PNG of the launcher icon in the cache dir.
    #[serde(default)]
    pub icon: Option<String>,
    /// Installed as split APKs.
    #[serde(default)]
    pub split: bool,
}

/// Installed user apps, sorted by label. Slow on first call (renders icons):
/// call it off the UI thread.
pub fn installed_apps() -> Vec<LocalApp> {
    imp::installed_apps_raw().and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default()
}

/// Cached launcher icon of an installed package.
pub fn app_icon(pkg: &str) -> Option<String> {
    imp::app_icon_raw(pkg).filter(|s| !s.is_empty())
}

pub fn device_info() -> DeviceInfo {
    imp::device_info().and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default()
}

pub use imp::*;

#[cfg(target_os = "android")]
mod imp {
    use gpui_mobile::android::jni as helpers;
    use jni::objects::{JClass, JValue};
    use jni::{jni_sig, jni_str, Env};

    const BRIDGE: &str = "dev.xacnio.yamako.Bridge";

    fn err(env: &Env, e: jni::errors::Error) -> String {
        env.exception_clear();
        e.to_string()
    }

    fn with_bridge<T>(f: impl FnOnce(&mut Env, &JClass) -> Result<T, String>) -> Result<T, String> {
        helpers::with_env(|env| {
            let cls = helpers::find_app_class(env, BRIDGE)?;
            f(env, &cls)
        })
    }

    fn log_err<T>(what: &str, r: Result<T, String>) -> Option<T> {
        r.map_err(|e| log::error!("bridge {what}: {e}")).ok()
    }

    /// Must run once before any other call (passes the Activity for a Context).
    pub fn init() -> bool {
        log_err(
            "init",
            with_bridge(|env, cls| {
                let act = helpers::activity(env)?;
                env.call_static_method(cls, jni_str!("init"), jni_sig!("(Landroid/content/Context;)V"), &[JValue::Object(&act)])
                    .map_err(|e| err(env, e))?;
                Ok(())
            }),
        )
        .is_some()
    }

    macro_rules! string_noargs {
        ($fn_name:ident, $java:literal) => {
            pub fn $fn_name() -> Option<String> {
                log_err(
                    $java,
                    with_bridge(|env, cls| {
                        let v = env
                            .call_static_method(cls, jni_str!($java), jni_sig!("()Ljava/lang/String;"), &[])
                            .and_then(|v| v.l())
                            .map_err(|e| err(env, e))?;
                        Ok(helpers::get_string(env, &v))
                    }),
                )
            }
        };
    }

    macro_rules! void_noargs {
        ($fn_name:ident, $java:literal) => {
            pub fn $fn_name() {
                log_err(
                    $java,
                    with_bridge(|env, cls| {
                        env.call_static_method(cls, jni_str!($java), jni_sig!("()V"), &[]).map_err(|e| err(env, e))?;
                        Ok(())
                    }),
                );
            }
        };
    }

    string_noargs!(files_dir, "filesDir");
    string_noargs!(cache_dir, "cacheDir");
    string_noargs!(installed_apps_raw, "installedApps");
    string_noargs!(device_info, "deviceInfo");
    string_noargs!(release_apps, "releaseApps");
    string_noargs!(shizuku_state_raw, "shizukuState");
    void_noargs!(cancel_patcher, "cancelPatcher");
    void_noargs!(open_install_permission_settings, "openInstallPermissionSettings");
    void_noargs!(request_shizuku, "requestShizuku");
    void_noargs!(check_root, "checkRoot");
    void_noargs!(leave_app, "leaveApp");
    void_noargs!(run_updates_now, "runUpdatesNow");
    void_noargs!(update_all_now, "updateAllNow");
    void_noargs!(request_notifications, "requestNotifications");
    void_noargs!(request_ignore_battery_optimizations, "requestIgnoreBatteryOptimizations");
    void_noargs!(open_app_settings, "openAppSettings");
    void_noargs!(haptic, "haptic");
    void_noargs!(google_login, "googleLogin");

    pub fn ignoring_battery_optimizations() -> bool {
        log_err(
            "ignoringBatteryOptimizations",
            with_bridge(|env, cls| {
                env.call_static_method(cls, jni_str!("ignoringBatteryOptimizations"), jni_sig!("()Z"), &[])
                    .and_then(|v| v.z())
                    .map_err(|e| err(env, e))
            }),
        )
        .unwrap_or(true)
    }

    pub fn notifications_allowed() -> bool {
        log_err(
            "notificationsAllowed",
            with_bridge(|env, cls| {
                env.call_static_method(cls, jni_str!("notificationsAllowed"), jni_sig!("()Z"), &[])
                    .and_then(|v| v.z())
                    .map_err(|e| err(env, e))
            }),
        )
        .unwrap_or(true)
    }

    pub fn shizuku_state() -> String {
        shizuku_state_raw().unwrap_or_else(|| "unavailable".into())
    }

    pub fn app_icon_raw(pkg: &str) -> Option<String> {
        log_err(
            "appIcon",
            with_bridge(|env, cls| {
                let p = env.new_string(pkg).map_err(|e| err(env, e))?;
                let v = env
                    .call_static_method(cls, jni_str!("appIcon"), jni_sig!("(Ljava/lang/String;)Ljava/lang/String;"), &[JValue::Object(&p)])
                    .and_then(|v| v.l())
                    .map_err(|e| err(env, e))?;
                Ok(helpers::get_string(env, &v))
            }),
        )
    }

    pub fn package_info(pkg: &str) -> Option<String> {
        log_err(
            "packageInfo",
            with_bridge(|env, cls| {
                let p = env.new_string(pkg).map_err(|e| err(env, e))?;
                let v = env
                    .call_static_method(
                        cls,
                        jni_str!("packageInfo"),
                        jni_sig!("(Ljava/lang/String;)Ljava/lang/String;"),
                        &[JValue::Object(&p)],
                    )
                    .and_then(|v| v.l())
                    .map_err(|e| err(env, e))?;
                Ok(helpers::get_string(env, &v))
            }),
        )
        .filter(|s| !s.is_empty())
    }

    pub fn web_download(request: &str) {
        log_err(
            "webDownload",
            with_bridge(|env, cls| {
                let r = env.new_string(request).map_err(|e| err(env, e))?;
                env.call_static_method(cls, jni_str!("webDownload"), jni_sig!("(Ljava/lang/String;)V"), &[JValue::Object(&r)])
                    .map(|_| ())
                    .map_err(|e| err(env, e))
            }),
        );
    }

    /// The patch job's ongoing notification; "" removes it.
    pub fn job_notice(json: &str) {
        log_err(
            "jobNotice",
            with_bridge(|env, cls| {
                let j = env.new_string(json).map_err(|e| err(env, e))?;
                env.call_static_method(cls, jni_str!("jobNotice"), jni_sig!("(Ljava/lang/String;)V"), &[JValue::Object(&j)])
                    .map(|_| ())
                    .map_err(|e| err(env, e))
            }),
        );
    }

    pub fn share_file(path: &str, mime: &str, subject: &str) {
        log_err(
            "shareFile",
            with_bridge(|env, cls| {
                let p = env.new_string(path).map_err(|e| err(env, e))?;
                let m = env.new_string(mime).map_err(|e| err(env, e))?;
                let s = env.new_string(subject).map_err(|e| err(env, e))?;
                env.call_static_method(
                    cls,
                    jni_str!("shareFile"),
                    jni_sig!("(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)V"),
                    &[JValue::Object(&p), JValue::Object(&m), JValue::Object(&s)],
                )
                .map(|_| ())
                .map_err(|e| err(env, e))
            }),
        );
    }

    pub fn apk_signers(path: &str) -> Option<String> {
        log_err(
            "apkSigners",
            with_bridge(|env, cls| {
                let p = env.new_string(path).map_err(|e| err(env, e))?;
                let v = env
                    .call_static_method(
                        cls,
                        jni_str!("apkSigners"),
                        jni_sig!("(Ljava/lang/String;)Ljava/lang/String;"),
                        &[JValue::Object(&p)],
                    )
                    .and_then(|v| v.l())
                    .map_err(|e| err(env, e))?;
                Ok(helpers::get_string(env, &v))
            }),
        )
        .filter(|s| !s.is_empty())
    }

    pub fn apk_permissions(path: &str) -> Option<String> {
        log_err(
            "apkPermissions",
            with_bridge(|env, cls| {
                let p = env.new_string(path).map_err(|e| err(env, e))?;
                let v = env
                    .call_static_method(
                        cls,
                        jni_str!("apkPermissions"),
                        jni_sig!("(Ljava/lang/String;)Ljava/lang/String;"),
                        &[JValue::Object(&p)],
                    )
                    .and_then(|v| v.l())
                    .map_err(|e| err(env, e))?;
                Ok(helpers::get_string(env, &v))
            }),
        )
        .filter(|s| !s.is_empty())
    }

    fn void_str(java: &'static str, f: impl FnOnce(&mut Env, &JClass, &jni::objects::JString) -> jni::errors::Result<()>, arg: &str) {
        log_err(
            java,
            with_bridge(|env, cls| {
                let s = env.new_string(arg).map_err(|e| err(env, e))?;
                f(env, cls, &s).map_err(|e| err(env, e))
            }),
        );
    }

    pub fn release_action(json: &str) {
        let result = with_bridge(|env, cls| {
            let value = env.new_string(json).map_err(|e| err(env, e))?;
            env.call_static_method(cls, jni_str!("releaseAction"), jni_sig!("(Ljava/lang/String;)V"), &[JValue::Object(&value)])
                .map_err(|e| err(env, e))?;
            Ok(())
        });
        if let Err(error) = result {
            crate::queue::push(crate::queue::Msg::Java(serde_json::json!({
                "type": "releaseAction", "error": error,
            })));
        }
    }

    pub fn pick_keystore(target: &str) {
        void_str(
            "pickKeystore",
            |env, cls, s| {
                env.call_static_method(cls, jni_str!("pickKeystore"), jni_sig!("(Ljava/lang/String;)V"), &[JValue::Object(s)])
                    .map(|_| ())
            },
            target,
        );
    }

    pub fn signing_key_info(path: &str, alias: &str, password: &str) -> Option<String> {
        log_err(
            "signingKeyInfo",
            with_bridge(|env, cls| {
                let p = env.new_string(path).map_err(|e| err(env, e))?;
                let a = env.new_string(alias).map_err(|e| err(env, e))?;
                let w = env.new_string(password).map_err(|e| err(env, e))?;
                let v = env
                    .call_static_method(
                        cls,
                        jni_str!("signingKeyInfo"),
                        jni_sig!("(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;"),
                        &[JValue::Object(&p), JValue::Object(&a), JValue::Object(&w)],
                    )
                    .and_then(|v| v.l())
                    .map_err(|e| err(env, e))?;
                Ok(helpers::get_string(env, &v))
            }),
        )
    }

    pub fn start_patcher(request_json: &str) {
        void_str(
            "startPatcher",
            |env, cls, s| {
                env.call_static_method(cls, jni_str!("startPatcher"), jni_sig!("(Ljava/lang/String;)V"), &[JValue::Object(s)])
                    .map(|_| ())
            },
            request_json,
        );
    }

    pub fn uninstall(pkg: &str) {
        void_str(
            "uninstall",
            |env, cls, s| {
                env.call_static_method(cls, jni_str!("uninstall"), jni_sig!("(Ljava/lang/String;)V"), &[JValue::Object(s)])
                    .map(|_| ())
            },
            pkg,
        );
    }

    pub fn open_package_settings(pkg: &str) {
        void_str(
            "openPackageSettings",
            |env, cls, s| {
                env.call_static_method(cls, jni_str!("openPackageSettings"), jni_sig!("(Ljava/lang/String;)V"), &[JValue::Object(s)])
                    .map(|_| ())
            },
            pkg,
        );
    }

    pub fn open_url(url: &str) {
        void_str(
            "openUrl",
            |env, cls, s| {
                env.call_static_method(cls, jni_str!("openUrl"), jni_sig!("(Ljava/lang/String;)V"), &[JValue::Object(s)])
                    .map(|_| ())
            },
            url,
        );
    }

    pub fn launch(pkg: &str) -> bool {
        log_err(
            "launch",
            with_bridge(|env, cls| {
                let s = env.new_string(pkg).map_err(|e| err(env, e))?;
                env.call_static_method(cls, jni_str!("launch"), jni_sig!("(Ljava/lang/String;)Z"), &[JValue::Object(&s)])
                    .and_then(|v| v.z())
                    .map_err(|e| err(env, e))
            }),
        )
        .unwrap_or(false)
    }

    pub fn can_request_installs() -> bool {
        log_err(
            "canRequestInstalls",
            with_bridge(|env, cls| {
                env.call_static_method(cls, jni_str!("canRequestInstalls"), jni_sig!("()Z"), &[])
                    .and_then(|v| v.z())
                    .map_err(|e| err(env, e))
            }),
        )
        .unwrap_or(true)
    }

    /// method: "package_installer" | "shizuku" | "root"
    pub fn install(method: &str, apk: &str, pkg: &str) {
        log_err(
            "install",
            with_bridge(|env, cls| {
                let m = env.new_string(method).map_err(|e| err(env, e))?;
                let a = env.new_string(apk).map_err(|e| err(env, e))?;
                let p = env.new_string(pkg).map_err(|e| err(env, e))?;
                env.call_static_method(
                    cls,
                    jni_str!("install"),
                    jni_sig!("(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)V"),
                    &[JValue::Object(&m), JValue::Object(&a), JValue::Object(&p)],
                )
                .map_err(|e| err(env, e))?;
                Ok(())
            }),
        );
    }

    pub fn schedule_checks(hours: u32, unmetered_only: bool) {
        log_err(
            "scheduleChecks",
            with_bridge(|env, cls| {
                env.call_static_method(
                    cls,
                    jni_str!("scheduleChecks"),
                    jni_sig!("(IZ)V"),
                    &[JValue::Int(hours as i32), JValue::Bool(unmetered_only)],
                )
                .map_err(|e| err(env, e))?;
                Ok(())
            }),
        );
    }

    // ── Java → Rust ─────────────────────────────────────────────────────────
    // Raw JNI so these work in processes where gpui-mobile never initialised
    // (the background job runs without the activity).

    use jni::sys::{jclass, jstring, JNIEnv};

    unsafe fn read_jstring(env: *mut JNIEnv, s: jstring) -> String {
        if s.is_null() {
            return String::new();
        }
        let iface = *env;
        let chars = ((*iface).v1_1.GetStringUTFChars)(env, s, std::ptr::null_mut());
        if chars.is_null() {
            return String::new();
        }
        let out = std::ffi::CStr::from_ptr(chars).to_string_lossy().into_owned();
        ((*iface).v1_1.ReleaseStringUTFChars)(env, s, chars);
        out
    }

    /// `Native.onEvent(String json)`: patcher progress, install results, etc.
    #[unsafe(no_mangle)]
    pub unsafe extern "system" fn Java_dev_xacnio_yamako_Native_onEvent(env: *mut JNIEnv, _class: jclass, json: jstring) {
        let text = read_jstring(env, json);
        match serde_json::from_str(&text) {
            Ok(v) => crate::queue::push(crate::queue::Msg::Java(v)),
            Err(e) => log::warn!("bad event from Java ({e}): {text}"),
        }
    }

    unsafe fn new_jstring(env: *mut JNIEnv, text: &str) -> jstring {
        let c = std::ffi::CString::new(text).unwrap_or_default();
        let iface = *env;
        ((*iface).v1_1.NewStringUTF)(env, c.as_ptr())
    }

    fn to_json<T: serde::Serialize>(v: std::thread::Result<T>) -> String {
        v.ok().and_then(|v| serde_json::to_string(&v).ok()).unwrap_or_else(|| "null".into())
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "system" fn Java_dev_xacnio_yamako_Native_prepareRelease(
        env: *mut JNIEnv,
        _class: jclass,
        files_dir: jstring,
        request: jstring,
    ) -> jstring {
        crate::init_logging();
        let dir = read_jstring(env, files_dir);
        let request = read_jstring(env, request);
        let response = std::panic::catch_unwind(|| -> anyhow::Result<_> {
            let request = serde_json::from_str(&request)?;
            mp_engine::releases::prepare(std::path::Path::new(&dir), request)
        });
        let json = match response {
            Ok(Ok(candidate)) => serde_json::to_string(&candidate).unwrap_or_else(|_| "{}".into()),
            Ok(Err(error)) => serde_json::json!({"error": format!("{error:#}")}).to_string(),
            Err(_) => serde_json::json!({"error": "Release check failed"}).to_string(),
        };
        new_jstring(env, &json)
    }

    /// `Native.backgroundCheck(String filesDir, boolean metered, boolean all)` → JSON
    /// {notifications, jobs}.
    #[unsafe(no_mangle)]
    pub unsafe extern "system" fn Java_dev_xacnio_yamako_Native_backgroundCheck(
        env: *mut JNIEnv,
        _class: jclass,
        files_dir: jstring,
        metered: jni::sys::jboolean,
        all: jni::sys::jboolean,
    ) -> jstring {
        crate::init_logging();
        let dir = read_jstring(env, files_dir);
        let out = to_json(std::panic::catch_unwind(|| mp_engine::background::run(&dir, metered, all)));
        new_jstring(env, &out)
    }

    /// `Native.backgroundPatched(filesDir, package, skippedJson)`.
    #[unsafe(no_mangle)]
    pub unsafe extern "system" fn Java_dev_xacnio_yamako_Native_backgroundPatched(
        env: *mut JNIEnv,
        _class: jclass,
        files_dir: jstring,
        package: jstring,
        skipped: jstring,
    ) {
        let (dir, pkg) = (read_jstring(env, files_dir), read_jstring(env, package));
        let skipped: Vec<String> = serde_json::from_str(&read_jstring(env, skipped)).unwrap_or_default();
        let _ = std::panic::catch_unwind(|| mp_engine::background::patched(&dir, &pkg, skipped));
    }

    /// `Native.backgroundFailed(filesDir, package, error)` → notification JSON or "null".
    #[unsafe(no_mangle)]
    pub unsafe extern "system" fn Java_dev_xacnio_yamako_Native_backgroundFailed(
        env: *mut JNIEnv,
        _class: jclass,
        files_dir: jstring,
        package: jstring,
        error: jstring,
    ) -> jstring {
        let (dir, pkg, error) = (read_jstring(env, files_dir), read_jstring(env, package), read_jstring(env, error));
        let out = to_json(std::panic::catch_unwind(|| mp_engine::background::failed(&dir, &pkg, &error)));
        new_jstring(env, &out)
    }

    /// `Native.installFinished(filesDir, package, ok, versionName, versionCode)`
    /// → notification JSON, or "null" when it wasn't a background update.
    #[unsafe(no_mangle)]
    pub unsafe extern "system" fn Java_dev_xacnio_yamako_Native_installFinished(
        env: *mut JNIEnv,
        _class: jclass,
        files_dir: jstring,
        package: jstring,
        ok: jni::sys::jboolean,
        version_name: jstring,
        version_code: jni::sys::jlong,
    ) -> jstring {
        let (dir, pkg, name) = (read_jstring(env, files_dir), read_jstring(env, package), read_jstring(env, version_name));
        let out = to_json(std::panic::catch_unwind(|| {
            mp_engine::background::installed(&dir, &pkg, ok, &name, version_code.max(0) as u64)
        }));
        new_jstring(env, &out)
    }
}

#[cfg(not(target_os = "android"))]
mod imp {
    pub fn init() -> bool {
        true
    }
    pub fn cache_dir() -> Option<String> {
        None
    }
    pub fn installed_apps_raw() -> Option<String> {
        None
    }
    pub fn release_apps() -> Option<String> {
        None
    }
    pub fn release_action(_json: &str) {
        crate::queue::push(crate::queue::Msg::Java(serde_json::json!({
            "type": "releaseAction", "error": "Release installs need Android",
        })));
    }
    pub fn app_icon_raw(_pkg: &str) -> Option<String> {
        None
    }
    pub fn files_dir() -> Option<String> {
        Some(std::env::temp_dir().join("yamako").to_string_lossy().into_owned())
    }
    pub fn device_info() -> Option<String> {
        None
    }
    pub fn shizuku_state() -> String {
        "unavailable".into()
    }
    pub fn cancel_patcher() {}
    pub fn open_install_permission_settings() {}
    pub fn request_shizuku() {}
    pub fn check_root() {}
    pub fn leave_app() {}
    pub fn run_updates_now() {}
    pub fn update_all_now() {}
    pub fn request_notifications() {}
    pub fn request_ignore_battery_optimizations() {}
    pub fn open_app_settings() {}
    pub fn ignoring_battery_optimizations() -> bool {
        true
    }
    pub fn notifications_allowed() -> bool {
        true
    }
    pub fn google_login() {
        crate::queue::push(crate::queue::Msg::Java(serde_json::json!({
            "type": "googleLogin", "error": "Needs Android"
        })));
    }
    pub fn pick_keystore(_target: &str) {
        crate::queue::push(crate::queue::Msg::Java(serde_json::json!({
            "type": "keystoreImported", "error": "Needs Android"
        })));
    }
    pub fn signing_key_info(_path: &str, _alias: &str, _password: &str) -> Option<String> {
        None
    }
    pub fn package_info(_pkg: &str) -> Option<String> {
        None
    }
    pub fn apk_permissions(_path: &str) -> Option<String> {
        None
    }
    pub fn apk_signers(_path: &str) -> Option<String> {
        None
    }
    pub fn web_download(request: &str) {
        log::info!("web download {request}");
    }
    pub fn job_notice(_json: &str) {}
    pub fn share_file(path: &str, _mime: &str, _subject: &str) {
        log::info!("share {path}");
    }
    pub fn start_patcher(_request_json: &str) {
        crate::queue::push(crate::queue::Msg::Java(serde_json::json!({
            "type": "failed", "error": "Patching needs Android"
        })));
    }
    pub fn uninstall(_pkg: &str) {}
    pub fn open_package_settings(_pkg: &str) {}
    pub fn haptic() {}
    pub fn open_url(_url: &str) {}
    pub fn launch(_pkg: &str) -> bool {
        false
    }
    pub fn can_request_installs() -> bool {
        true
    }
    pub fn install(_method: &str, _apk: &str, pkg: &str) {
        crate::queue::push(crate::queue::Msg::Java(serde_json::json!({
            "type": "install", "package": pkg, "ok": false, "status": 1, "message": "Installing needs Android"
        })));
    }
    pub fn schedule_checks(_hours: u32, _unmetered_only: bool) {}
}
