//! Yamako Android app: gpui-mobile UI over mp-engine, with the Java bridge
//! (android/app/src/main/java/dev/xacnio/yamako) doing what must run on ART:
//! patching with morphe-patcher, signing and installing.

// Link gpui-mobile so its JNI symbols (ANativeActivity glue, IME, ...) are exported.
extern crate gpui_mobile;

mod assets;
mod icons;
pub mod platform;
pub mod queue;
mod theme;
mod ui;

use std::sync::Once;

pub fn init_logging() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        #[cfg(target_os = "android")]
        android_logger::init_once(
            android_logger::Config::default()
                .with_max_level(log::LevelFilter::Info)
                .with_tag("Yamako"),
        );
    });
}

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
fn android_main(app: android_activity::AndroidApp) {
    use gpui::{prelude::*, App, Application, WindowOptions};
    use gpui_mobile::android::jni;

    init_logging();
    jni::install_panic_hook();
    log::info!("Yamako {} starting", mp_core::APP_VERSION);

    let _platform = jni::init_platform(&app);
    let Some(shared) = jni::shared_platform() else {
        log::error!("gpui platform unavailable");
        return;
    };

    // Blocks on the Android event loop; the closure runs once the native
    // window exists.
    Application::with_platform(shared.into_rc()).with_assets(assets::Assets).run(|cx: &mut App| {
        let opened = cx.open_window(WindowOptions { window_bounds: None, ..Default::default() }, |window, cx| {
            cx.new(|cx| ui::Yamako::new(window, cx))
        });
        if let Err(e) = opened {
            log::error!("open_window failed: {e:#}");
        }
        cx.activate(true);
    });
}
