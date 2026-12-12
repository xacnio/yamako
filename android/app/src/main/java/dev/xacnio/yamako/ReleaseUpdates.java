package dev.xacnio.yamako;

import android.content.Context;
import android.content.SharedPreferences;
import android.content.pm.PackageInfo;
import android.content.pm.PackageInstaller;
import android.content.pm.PackageManager;
import android.content.pm.Signature;
import android.net.ConnectivityManager;
import android.os.Build;
import android.util.Log;

import org.json.JSONArray;
import org.json.JSONObject;

import java.io.File;
import java.util.Arrays;
import java.util.HashSet;

/** Tracks APKs distributed by GitHub, independently of patched Play apps. */
final class ReleaseUpdates {
    private static final Object LOCK = new Object();
    private static final String PREFS = "release-apps";

    private enum Check { ADD, UPDATE, CHOOSE, SCHEDULED, UPDATE_ALL }

    private ReleaseUpdates() {}

    private static SharedPreferences sources(Context context) {
        return context.getSharedPreferences(PREFS, Context.MODE_PRIVATE);
    }

    private static JSONObject source(Context context, String repo) throws Exception {
        String json = sources(context).getString(repo, null);
        return json == null ? null : new JSONObject(json);
    }

    private static void save(Context context, JSONObject source) throws Exception {
        if (!sources(context).edit().putString(source.getString("repo"), source.toString()).commit()) {
            throw new IllegalStateException("Couldn't save the release source");
        }
        Events.send(Events.of("releaseAppsChanged"));
    }

    static JSONArray apps(Context context) {
        JSONArray rows = new JSONArray();
        for (String repo : sources(context).getAll().keySet()) {
            try {
                JSONObject row = source(context, repo);
                if (row == null) continue;
                PackageInfo installed = installed(context, row.getString("package"), 0);
                if (installed != null) {
                    row.put("installed", installed.versionName == null ? String.valueOf(version(installed)) : installed.versionName);
                }
                rows.put(row);
            } catch (Exception error) {
                Log.w("Yamako", "Read release source " + repo, error);
            }
        }
        return rows;
    }

    static void action(Context context, String json) {
        new Thread(() -> {
            try {
                JSONObject request = new JSONObject(json);
                String repo = request.getString("repo");
                synchronized (LOCK) {
                    String action = request.getString("action");
                    if ("add".equals(action)) {
                        JSONObject app = new JSONObject().put("repo", repo)
                                .put("filter", request.optString("filter")).put("auto", request.optBoolean("auto", true));
                        check(context, app, Check.ADD, metered(context));
                    } else {
                        JSONObject app = source(context, repo);
                        if (app == null) throw new IllegalArgumentException("Release source was removed");
                        switch (action) {
                            case "update":
                                check(context, app, Check.UPDATE, metered(context));
                                break;
                            case "choose": {
                                // The user's pick of APK ("" = automatic), kept by its
                                // name's shape so it still matches future versions.
                                String asset = request.optString("asset");
                                app.put("filter", asset);
                                // Back to automatic: let it pick (and lock) afresh.
                                if (asset.isEmpty()) app.remove("installed_asset");
                                save(context, app);
                                check(context, app, Check.CHOOSE, metered(context));
                                break;
                            }
                            case "toggle":
                                app.put("auto", !app.optBoolean("auto"));
                                save(context, app);
                                Events.send(Events.of("releaseAction", "message", "Saved"));
                                break;
                            case "remove":
                                if (!sources(context).edit().remove(repo).commit()) {
                                    throw new IllegalStateException("Couldn't remove the release source");
                                }
                                Events.send(Events.of("releaseAppsChanged"));
                                Events.send(Events.of("releaseAction", "message", "Source removed"));
                                break;
                            default:
                                throw new IllegalArgumentException("Unknown release action");
                        }
                    }
                }
            } catch (Exception error) {
                Events.send(Events.of("releaseAction", "error", String.valueOf(error.getMessage())));
            }
        }, "yamako-release").start();
    }

    static void background(Context context, boolean metered, boolean all) {
        for (String repo : sources(context).getAll().keySet()) {
            synchronized (LOCK) {
                try {
                    JSONObject app = source(context, repo);
                    if (app == null || installed(context, app.getString("package"), 0) == null) continue;
                    Tasks.put("release:" + repo, "release", app.optString("label", repo), app.optString("package"), "Checking the latest release…");
                    check(context, app, all ? Check.UPDATE_ALL : Check.SCHEDULED, metered);
                } catch (Exception error) {
                    Log.w("Yamako", "Check release " + repo, error);
                    // GitHub's rate limit: the next check tries again, no need to alarm anyone.
                    String message = String.valueOf(error.getMessage());
                    if (message.contains("hourly limit")) continue;
                    notify(context, repo, "Release update not installed", repo + ": " + message);
                } finally {
                    Tasks.remove("release:" + repo);
                }
            }
        }
    }

    private static void check(Context context, JSONObject app, Check check, boolean metered) throws Exception {
        boolean adding = check == Check.ADD;
        boolean automatic = check == Check.SCHEDULED;
        boolean background = automatic || check == Check.UPDATE_ALL;
        boolean download = !automatic || app.optBoolean("auto");
        String repo = app.getString("repo");
        String pkg = app.optString("package");
        String label = app.optString("label", repo);
        PackageInfo existing = adding ? null : installed(context, pkg, 0);
        if (background && existing == null) return;
        if (download && !adding && pending(context, pkg)) {
            if (!background) message("An install is already waiting for Android");
            return;
        }
        JSONObject request = new JSONObject().put("repo", repo).put("filter", app.optString("filter"))
                .put("abis", new JSONArray(Arrays.asList(Build.SUPPORTED_ABIS)))
                .put("download", download).put("metered", metered).put("automatic", automatic);
        if (adding) request.put("tracked_repos", new JSONArray(sources(context).getAll().keySet()));
        if (!app.optString("installed_asset").isEmpty()) request.put("locked_asset", app.optString("installed_asset"));
        if (existing != null && version(existing) >= app.optLong("checked_code")) {
            request.put("known_asset", app.optString("checked_asset"));
        }
        JSONObject candidate = new JSONObject(Native.prepareRelease(context.getFilesDir().getAbsolutePath(), request.toString()));
        if (candidate.has("error")) throw new IllegalStateException(candidate.getString("error"));
        // What was picked from which APKs, so the user can check and change it.
        app.put("asset", candidate.getString("asset")).put("tag", candidate.getString("tag"))
                .put("chosen", candidate.optBoolean("chosen"))
                .put("choices", candidate.optJSONArray("choices") == null ? new JSONArray() : candidate.getJSONArray("choices"));
        putOrRemove(app, "locked", candidate.isNull("locked") ? "" : candidate.optString("locked"));
        putOrRemove(app, "warning", candidate.isNull("warning") ? "" : candidate.optString("warning"));
        // Installed and verified but not yet locked: lock to it.
        if (candidate.getBoolean("current") && app.optString("installed_asset").isEmpty()) {
            app.put("installed_asset", candidate.getString("asset"));
            app.remove("warning");
        }
        if (!adding) save(context, app);
        if (candidate.getBoolean("current")) {
            if (!background) message(label + " is up to date");
            return;
        }
        if (candidate.isNull("path")) {
            notify(context, repo, "Release update available", label + " " + candidate.getString("tag") + " is available.");
            return;
        }

        File apk = new File(candidate.getString("path"));
        try {
            repo = candidate.getString("repo");
            PackageManager pm = context.getPackageManager();
            int flags = Build.VERSION.SDK_INT >= 28 ? PackageManager.GET_SIGNING_CERTIFICATES : PackageManager.GET_SIGNATURES;
            PackageInfo archive = pm.getPackageArchiveInfo(apk.getAbsolutePath(), flags);
            if (archive == null || archive.applicationInfo == null || signers(archive).length == 0) {
                throw new IllegalArgumentException("The selected asset isn't a signed Android APK");
            }
            if (archive.packageName.equals(context.getPackageName())) {
                throw new IllegalArgumentException("Use Yamako's self-update for this package");
            }
            if (!adding && !archive.packageName.equals(pkg)) {
                throw new IllegalArgumentException("Release package changed: expected " + pkg + ", found " + archive.packageName);
            }
            pkg = archive.packageName;
            if (adding) {
                for (String trackedRepo : sources(context).getAll().keySet()) {
                    JSONObject tracked = source(context, trackedRepo);
                    if (tracked != null && pkg.equals(tracked.optString("package"))) {
                        throw new IllegalArgumentException("Already tracked from " + trackedRepo);
                    }
                }
            }
            existing = installed(context, pkg, flags);
            if (background && existing == null) return; // Removed while the download was running.
            if (existing != null && !compatibleSigner(existing, archive)) {
                throw new IllegalArgumentException("The release APK has a different signing certificate");
            }

            archive.applicationInfo.sourceDir = apk.getAbsolutePath();
            archive.applicationInfo.publicSourceDir = archive.applicationInfo.sourceDir;
            label = String.valueOf(archive.applicationInfo.loadLabel(pm));
            app.put("repo", repo).put("package", pkg).put("label", label)
                    .put("checked_asset", candidate.getString("key")).put("checked_code", version(archive))
                    // The right package and signer: automatic mode sticks to this build.
                    .put("installed_asset", candidate.getString("asset"));
            save(context, app);
            // A new pick of the same version is reinstalled; never a downgrade.
            boolean newer = check == Check.CHOOSE
                    ? version(archive) >= version(existing == null ? archive : existing)
                    : existing == null || version(archive) > version(existing);
            if (!newer) {
                if (!background) message(label + " is up to date");
                return;
            }
            if (pending(context, pkg)) {
                if (!background) message("An install is already waiting for Android");
                return;
            }
            String method = candidate.getString("method");
            boolean system = "package_installer".equals(method)
                    || ("shizuku".equals(method) && !"ready".equals(Installer.shizukuState()));
            if (system && !pm.canRequestPackageInstalls()) {
                throw new IllegalStateException("Allow Yamako to install apps in Settings → Permissions, then try again");
            }
            if (!background) message("Installing " + label);
            Installer.installRelease(context, method, apk.getAbsolutePath(), pkg);
        } finally {
            if (!apk.delete() && apk.exists()) Log.w("Yamako", "Could not remove " + apk.getName());
        }
    }

    private static void putOrRemove(JSONObject object, String key, String value) throws Exception {
        if (value.isEmpty()) object.remove(key); else object.put(key, value);
    }

    private static boolean pending(Context context, String pkg) {
        for (PackageInstaller.SessionInfo session : context.getPackageManager().getPackageInstaller().getMySessions()) {
            if (pkg.equals(session.getAppPackageName())) return true;
        }
        return false;
    }

    private static PackageInfo installed(Context context, String pkg, int flags) {
        try {
            return context.getPackageManager().getPackageInfo(pkg, flags);
        } catch (PackageManager.NameNotFoundException ignored) {
            return null;
        }
    }

    private static long version(PackageInfo info) {
        return Build.VERSION.SDK_INT >= 28 ? info.getLongVersionCode() : info.versionCode;
    }

    private static Signature[] signers(PackageInfo info) {
        Signature[] values = Build.VERSION.SDK_INT >= 28
                ? (info.signingInfo == null ? null : info.signingInfo.getApkContentsSigners())
                : info.signatures;
        return values == null ? new Signature[0] : values;
    }

    private static boolean compatibleSigner(PackageInfo existing, PackageInfo update) {
        Signature[] before = signers(existing);
        Signature[] after = signers(update);
        if (before.length == 0 || after.length == 0) return false;
        if (new HashSet<>(Arrays.asList(before)).equals(new HashSet<>(Arrays.asList(after)))) return true;
        if (Build.VERSION.SDK_INT < 28 || before.length != 1 || after.length != 1) return false;
        Signature[] history = update.signingInfo.getSigningCertificateHistory();
        return history != null && Arrays.asList(history).contains(before[0]);
    }

    private static boolean metered(Context context) {
        ConnectivityManager manager = context.getSystemService(ConnectivityManager.class);
        return manager == null || manager.isActiveNetworkMetered();
    }

    private static void message(String message) {
        Events.send(Events.of("releaseAction", "message", message));
    }

    private static void notify(Context context, String repo, String title, String message) {
        UpdateJobService.post(context, Events.of("notification", "id", 110_000 + Math.floorMod(repo.hashCode(), 100_000),
                "title", title, "text", message).toString());
    }

    static void installResult(Context context, String pkg, boolean ok, String detail) {
        Events.send(Events.of("releaseInstall", "package", pkg, "ok", ok, "message", detail == null ? "" : detail));
        if (!MainActivity.visible) {
            notify(context, pkg, ok ? "Release app updated" : "Release install failed",
                    ok ? pkg + " was installed." : pkg + ": " + detail);
        }
    }
}
