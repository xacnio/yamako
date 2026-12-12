package dev.xacnio.yamako;

/** Entry points implemented in Rust (crates/mp-app/src/android/exports.rs). */
public final class Native {
    static {
        // Already loaded by NativeActivity in the UI process; this matters for
        // processes without the activity (background update job).
        try {
            System.loadLibrary("yamako");
        } catch (Throwable ignored) {
        }
    }

    private Native() {}

    /** Delivers a JSON event (patcher progress, install result, ...) to the Rust app. */
    public static native void onEvent(String json);

    /**
     * Runs the update check without UI (from {@link UpdateJobService}).
     * Returns JSON: {"notifications":[{"id","title","text"}], "jobs":[{"package",
     * "label","version","request","output","method"}]}. `metered`: on mobile data.
     */
    public static native String backgroundCheck(String filesDir, boolean metered, boolean all);

    /** Selects an APK from GitHub Releases and optionally downloads it. */
    public static native String prepareRelease(String filesDir, String requestJson);

    /** A background patch job finished; skippedJson lists patches left out. */
    public static native void backgroundPatched(String filesDir, String pkg, String skippedJson);

    /** A background patch job failed. Returns a notification JSON or "null". */
    public static native String backgroundFailed(String filesDir, String pkg, String error);

    /**
     * An install finished (UI or background). Records background updates;
     * returns a notification JSON for them, otherwise "null".
     */
    public static native String installFinished(String filesDir, String pkg, boolean ok, String versionName, long versionCode);
}
