package dev.xacnio.yamako;

import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageInfo;
import android.content.pm.PackageManager;
import android.content.pm.Signature;
import android.net.Uri;
import android.os.Build;
import android.provider.Settings;

import org.json.JSONArray;
import org.json.JSONObject;

import java.io.File;
import java.io.FileInputStream;
import java.security.KeyStore;
import java.security.MessageDigest;
import java.security.cert.Certificate;
import java.util.Locale;

/**
 * Static entry points the Rust app calls over JNI (crates/mp-app/src/android/bridge.rs).
 * Methods returning String return JSON (or "" for "nothing"); long-running work
 * reports back through {@link Native#onEvent}.
 */
public final class Bridge {
    private static Context app;

    private Bridge() {}

    private static java.lang.ref.WeakReference<MainActivity> main = new java.lang.ref.WeakReference<>(null);

    static void setActivity(MainActivity a) {
        main = new java.lang.ref.WeakReference<>(a);
    }

    /** Leave the app (Back on the root screen). */
    public static void leaveApp() {
        MainActivity a = main.get();
        if (a != null) a.leave();
    }

    public static void init(Context activity) {
        app = activity.getApplicationContext();
    }

    public static String filesDir() {
        return app.getFilesDir().getAbsolutePath();
    }

    public static String cacheDir() {
        return app.getCacheDir().getAbsolutePath();
    }

    /** ABIs, SDK, locale and screen density of this device. */
    public static String deviceInfo() {
        try {
            JSONObject o = new JSONObject();
            o.put("sdk", Build.VERSION.SDK_INT);
            o.put("abis", new JSONArray(Build.SUPPORTED_ABIS));
            o.put("locale", Locale.getDefault().toLanguageTag());
            o.put("dpi", app.getResources().getDisplayMetrics().densityDpi);
            o.put("model", Build.MODEL);
            PackageInfo self = app.getPackageManager().getPackageInfo(app.getPackageName(), 0);
            o.put("versionName", self.versionName);
            return o.toString();
        } catch (Exception e) {
            return "{}";
        }
    }

    /** JSON {package, permissions[]} an APK file asks for; null when it can't be read. */
    public static String apkPermissions(String path) {
        try {
            PackageInfo pi = app.getPackageManager().getPackageArchiveInfo(path, PackageManager.GET_PERMISSIONS);
            if (pi == null) return null;
            JSONObject o = new JSONObject();
            o.put("package", pi.packageName);
            JSONArray perms = new JSONArray();
            if (pi.requestedPermissions != null) for (String p : pi.requestedPermissions) perms.put(p);
            o.put("permissions", perms);
            return o.toString();
        } catch (Throwable t) {
            android.util.Log.w("Yamako", "apkPermissions " + path, t);
            return null;
        }
    }

    /**
     * Package, version and signing certificates (sha256) of an APK file. For
     * split bundles (.xapk/.apks/.apkm) the largest APK inside, the base, is
     * read. Returns null when Android can't parse it.
     */
    public static String apkSigners(String path) {
        File tmp = null;
        try {
            String target = path;
            if (!path.toLowerCase(Locale.ROOT).endsWith(".apk")) {
                tmp = new File(app.getCacheDir(), "signer-check.apk");
                try (java.util.zip.ZipFile zip = new java.util.zip.ZipFile(path)) {
                    java.util.zip.ZipEntry best = null;
                    java.util.Enumeration<? extends java.util.zip.ZipEntry> en = zip.entries();
                    while (en.hasMoreElements()) {
                        java.util.zip.ZipEntry e = en.nextElement();
                        if (e.getName().endsWith(".apk") && !e.getName().contains("/")
                                && (best == null || e.getSize() > best.getSize())) best = e;
                    }
                    if (best == null) return null;
                    try (java.io.InputStream in = zip.getInputStream(best);
                         java.io.FileOutputStream out = new java.io.FileOutputStream(tmp)) {
                        byte[] buf = new byte[64 * 1024];
                        int n;
                        while ((n = in.read(buf)) > 0) out.write(buf, 0, n);
                    }
                }
                target = tmp.getPath();
            }
            int flags = Build.VERSION.SDK_INT >= 28 ? PackageManager.GET_SIGNING_CERTIFICATES : PackageManager.GET_SIGNATURES;
            PackageInfo pi = app.getPackageManager().getPackageArchiveInfo(target, flags);
            if (pi == null) return null;
            Signature[] sigs;
            if (Build.VERSION.SDK_INT >= 28) {
                sigs = pi.signingInfo == null ? new Signature[0]
                        : pi.signingInfo.hasMultipleSigners() ? pi.signingInfo.getApkContentsSigners()
                        : pi.signingInfo.getSigningCertificateHistory();
            } else {
                sigs = pi.signatures;
            }
            JSONObject o = new JSONObject();
            o.put("package", pi.packageName);
            o.put("versionName", pi.versionName == null ? "" : pi.versionName);
            o.put("versionCode", Build.VERSION.SDK_INT >= 28 ? pi.getLongVersionCode() : pi.versionCode);
            JSONArray hashes = new JSONArray();
            if (sigs != null) for (Signature s : sigs) hashes.put(sha256(s.toByteArray()));
            o.put("signatures", hashes);
            return o.toString();
        } catch (Throwable t) {
            android.util.Log.w("Yamako", "apkSigners " + path, t);
            return null;
        } finally {
            if (tmp != null) tmp.delete();
        }
    }

    public static String packageInfo(String pkg) {
        PackageManager pm = app.getPackageManager();
        try {
            int flags = Build.VERSION.SDK_INT >= 28 ? PackageManager.GET_SIGNING_CERTIFICATES : PackageManager.GET_SIGNATURES;
            PackageInfo pi = pm.getPackageInfo(pkg, flags);
            JSONObject o = new JSONObject();
            o.put("package", pkg);
            o.put("versionName", pi.versionName);
            o.put("versionCode", Build.VERSION.SDK_INT >= 28 ? pi.getLongVersionCode() : pi.versionCode);
            o.put("label", String.valueOf(pi.applicationInfo.loadLabel(pm)));
            Signature[] sigs;
            if (Build.VERSION.SDK_INT >= 28) {
                sigs = pi.signingInfo == null ? new Signature[0]
                        : pi.signingInfo.hasMultipleSigners() ? pi.signingInfo.getApkContentsSigners()
                        : pi.signingInfo.getSigningCertificateHistory();
            } else {
                sigs = pi.signatures;
            }
            JSONArray hashes = new JSONArray();
            if (sigs != null) for (Signature s : sigs) hashes.put(sha256(s.toByteArray()));
            o.put("signatures", hashes);
            JSONArray apks = new JSONArray();
            apks.put(pi.applicationInfo.sourceDir);
            if (pi.applicationInfo.splitSourceDirs != null) {
                for (String s : pi.applicationInfo.splitSourceDirs) apks.put(s);
            }
            o.put("apks", apks);
            if (Build.VERSION.SDK_INT >= 30) {
                o.put("installer", pm.getInstallSourceInfo(pkg).getInstallingPackageName());
            }
            return o.toString();
        } catch (PackageManager.NameNotFoundException e) {
            return "";
        } catch (Exception e) {
            return "";
        }
    }

    /**
     * Launchable, non-system apps (plus updated system apps), sorted by label.
     * Each icon is rendered once to cache/icons/<package>.png for the UI.
     */
    public static String installedApps() {
        PackageManager pm = app.getPackageManager();
        File dir = new File(app.getCacheDir(), "icons");
        dir.mkdirs();
        JSONArray out = new JSONArray();
        try {
            java.util.List<PackageInfo> list = pm.getInstalledPackages(0);
            java.util.List<JSONObject> rows = new java.util.ArrayList<>();
            for (PackageInfo pi : list) {
                android.content.pm.ApplicationInfo ai = pi.applicationInfo;
                if (ai == null || pi.packageName.equals(app.getPackageName())) continue;
                boolean system = (ai.flags & android.content.pm.ApplicationInfo.FLAG_SYSTEM) != 0;
                boolean updated = (ai.flags & android.content.pm.ApplicationInfo.FLAG_UPDATED_SYSTEM_APP) != 0;
                if (system && !updated) continue;
                if (pm.getLaunchIntentForPackage(pi.packageName) == null) continue;
                JSONObject o = new JSONObject();
                o.put("package", pi.packageName);
                o.put("label", String.valueOf(ai.loadLabel(pm)));
                o.put("versionName", pi.versionName == null ? "" : pi.versionName);
                o.put("versionCode", Build.VERSION.SDK_INT >= 28 ? pi.getLongVersionCode() : pi.versionCode);
                o.put("split", ai.splitSourceDirs != null && ai.splitSourceDirs.length > 0);
                File icon = new File(dir, pi.packageName + ".png");
                if (!icon.exists()) writeIcon(ai.loadIcon(pm), icon);
                if (icon.exists()) o.put("icon", icon.getAbsolutePath());
                rows.add(o);
            }
            rows.sort((a, b) -> a.optString("label").compareToIgnoreCase(b.optString("label")));
            for (JSONObject o : rows) out.put(o);
        } catch (Exception e) {
            android.util.Log.w("Yamako", "installedApps", e);
        }
        return out.toString();
    }

    /** Icon of one installed package as a PNG path, "" if unavailable. */
    public static String appIcon(String pkg) {
        try {
            File icon = new File(new File(app.getCacheDir(), "icons"), pkg + ".png");
            if (!icon.exists()) {
                icon.getParentFile().mkdirs();
                writeIcon(app.getPackageManager().getApplicationIcon(pkg), icon);
            }
            return icon.exists() ? icon.getAbsolutePath() : "";
        } catch (Exception e) {
            return "";
        }
    }

    private static void writeIcon(android.graphics.drawable.Drawable d, File dest) {
        try {
            int size = 144;
            android.graphics.Bitmap bmp = android.graphics.Bitmap.createBitmap(size, size, android.graphics.Bitmap.Config.ARGB_8888);
            android.graphics.Canvas c = new android.graphics.Canvas(bmp);
            d.setBounds(0, 0, size, size);
            d.draw(c);
            File tmp = new File(dest.getPath() + ".tmp");
            try (java.io.FileOutputStream os = new java.io.FileOutputStream(tmp)) {
                bmp.compress(android.graphics.Bitmap.CompressFormat.PNG, 100, os);
            }
            tmp.renameTo(dest);
            bmp.recycle();
        } catch (Exception ignored) {
        }
    }

    /** Share a file from the cache's reports/ folder through the share sheet. */
    public static void shareFile(String path, String mime, String subject) {
        try {
            android.content.Context ctx = main.get() != null ? main.get() : app;
            android.net.Uri uri = androidx.core.content.FileProvider.getUriForFile(ctx, ctx.getPackageName() + ".files", new File(path));
            android.content.Intent send = new android.content.Intent(android.content.Intent.ACTION_SEND)
                    .setType(mime)
                    .putExtra(android.content.Intent.EXTRA_STREAM, uri)
                    .putExtra(android.content.Intent.EXTRA_SUBJECT, subject)
                    .addFlags(android.content.Intent.FLAG_GRANT_READ_URI_PERMISSION);
            send.setClipData(android.content.ClipData.newRawUri(subject, uri));
            android.content.Intent chooser = android.content.Intent.createChooser(send, subject);
            if (!(ctx instanceof android.app.Activity)) chooser.addFlags(android.content.Intent.FLAG_ACTIVITY_NEW_TASK);
            ctx.startActivity(chooser);
        } catch (Throwable t) {
            android.util.Log.e("Yamako", "shareFile " + path, t);
            Events.send(Events.of("shareFailed", "error", String.valueOf(t.getMessage())));
        }
    }

    /** Open the Google sign-in web flow; ends with a "googleLogin" event. */
    public static void googleLogin() {
        MainActivity a = main.get();
        if (a == null) {
            Events.send(Events.of("googleLogin", "error", "App is not in the foreground"));
            return;
        }
        a.runOnUiThread(() -> a.startActivity(new android.content.Intent(a, GoogleLoginActivity.class)));
    }

    /** Open a browser page to catch an APK download (see WebDownloadActivity). */
    public static void webDownload(String requestJson) {
        MainActivity a = main.get();
        String id = "";
        try { id = new JSONObject(requestJson).optString("id"); } catch (Exception ignored) {}
        if (a == null) {
            Events.send(Events.of("webDownload", "id", id, "state", "failed", "error", "App is not in the foreground"));
            return;
        }
        a.runOnUiThread(() -> a.startActivity(new android.content.Intent(a, WebDownloadActivity.class).putExtra("request", requestJson)));
    }

    public static void pickKeystore(String targetPath) {
        MainActivity a = main.get();
        if (a != null) a.pickKeystore(new File(targetPath));
        else Events.send(Events.of("keystoreImported", "error", "App is not in the foreground"));
    }

    /** JSON {sha256, createdAt} of the signing key; {} when there is none yet. */
    public static String signingKeyInfo(String path, String alias, String password) {
        return Signing.info(new File(path), alias, password).toString();
    }

    /** sha256 of the certificate in our signing keystore, "" if it doesn't exist yet. */
    public static String keystoreCertSha256(String path, String alias, String password) {
        File f = new File(path);
        if (!f.exists()) return "";
        try (FileInputStream in = new FileInputStream(f)) {
            KeyStore ks = KeyStore.getInstance("PKCS12");
            ks.load(in, password.toCharArray());
            Certificate c = ks.getCertificate(alias);
            return c == null ? "" : sha256(c.getEncoded());
        } catch (Exception e) {
            return "";
        }
    }

    private static String sha256(byte[] data) throws Exception {
        byte[] d = MessageDigest.getInstance("SHA-256").digest(data);
        StringBuilder sb = new StringBuilder();
        for (byte b : d) sb.append(String.format("%02x", b));
        return sb.toString();
    }

    // ── Patcher ─────────────────────────────────────────────────────────────

    public static void startPatcher(String requestJson) {
        PatcherClient.start(app, requestJson);
    }

    public static void cancelPatcher() {
        PatcherClient.cancel();
    }

    // ── Install / uninstall / launch ────────────────────────────────────────

    public static boolean canRequestInstalls() {
        return Build.VERSION.SDK_INT < 26 || app.getPackageManager().canRequestPackageInstalls();
    }

    public static void openInstallPermissionSettings() {
        Intent i = new Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, Uri.parse("package:" + app.getPackageName()));
        i.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
        app.startActivity(i);
    }

    /** method: "package_installer" | "shizuku" | "root" */
    public static void install(String method, String apkPath, String pkg) {
        Installer.install(app, method, apkPath, pkg);
    }

    public static String releaseApps() {
        return ReleaseUpdates.apps(app).toString();
    }

    public static void releaseAction(String requestJson) {
        ReleaseUpdates.action(app, requestJson);
    }

    public static void uninstall(String pkg) {
        Intent i = new Intent(Intent.ACTION_DELETE, Uri.parse("package:" + pkg));
        i.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
        app.startActivity(i);
    }

    public static boolean launch(String pkg) {
        Intent i = app.getPackageManager().getLaunchIntentForPackage(pkg);
        if (i == null) return false;
        i.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
        app.startActivity(i);
        return true;
    }

    public static void openUrl(String url) {
        Intent i = new Intent(Intent.ACTION_VIEW, Uri.parse(url));
        i.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
        app.startActivity(i);
    }

    public static String shizukuState() {
        return Installer.shizukuState();
    }

    public static void requestShizuku() {
        Installer.requestShizuku();
    }

    public static void checkRoot() {
        Installer.checkRoot();
    }

    // ── Background checks ───────────────────────────────────────────────────

    /** Whether notifications can be shown (permission and app switch). */
    public static boolean notificationsAllowed() {
        android.app.NotificationManager nm = app.getSystemService(android.app.NotificationManager.class);
        return nm != null && nm.areNotificationsEnabled();
    }

    /** Ongoing notification of the patch job ("" removes it). */
    public static void jobNotice(String json) {
        if (app != null) Tasks.job(app, json);
    }

    /** Ask for the notification permission; if it was refused before, open the app's notification settings. */
    public static void requestNotifications() {
        MainActivity a = main.get();
        if (Build.VERSION.SDK_INT >= 33 && a != null
                && a.checkSelfPermission(android.Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
                && !app.getSharedPreferences("yamako", Context.MODE_PRIVATE).getBoolean("asked_notifications", false)) {
            app.getSharedPreferences("yamako", Context.MODE_PRIVATE).edit().putBoolean("asked_notifications", true).apply();
            a.requestNotifications();
            return;
        }
        Intent i = new Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS)
                .putExtra(Settings.EXTRA_APP_PACKAGE, app.getPackageName())
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
        app.startActivity(i);
    }

    /** Whether the app is exempt from battery optimization (background jobs aren't delayed or killed). */
    public static boolean ignoringBatteryOptimizations() {
        android.os.PowerManager pm = app.getSystemService(android.os.PowerManager.class);
        return pm == null || pm.isIgnoringBatteryOptimizations(app.getPackageName());
    }

    /** Ask to be exempt from battery optimization; falls back to the battery settings list. */
    @android.annotation.SuppressLint("BatteryLife")
    public static void requestIgnoreBatteryOptimizations() {
        try {
            Intent i = new Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS, Uri.parse("package:" + app.getPackageName()));
            i.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
            app.startActivity(i);
        } catch (Throwable t) {
            Intent i = new Intent(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS);
            i.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
            app.startActivity(i);
        }
    }

    /** System "App info" page of any package. */
    public static void openPackageSettings(String pkg) {
        Intent i = new Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.parse("package:" + pkg));
        i.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
        app.startActivity(i);
    }

    /** The short buzz of a long press. */
    public static void haptic() {
        MainActivity a = main.get();
        if (a == null) return;
        a.runOnUiThread(() -> a.getWindow().getDecorView()
                .performHapticFeedback(android.view.HapticFeedbackConstants.LONG_PRESS));
    }

    public static void openAppSettings() {
        Intent i = new Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.parse("package:" + app.getPackageName()));
        i.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
        app.startActivity(i);
    }

    public static void runUpdatesNow() {
        UpdateJobService.runNow(app);
    }

    public static void updateAllNow() {
        UpdateJobService.runNow(app, true);
    }

    public static void scheduleChecks(int hours, boolean unmeteredOnly) {
        UpdateJobService.schedule(app, hours, unmeteredOnly);
    }
}
