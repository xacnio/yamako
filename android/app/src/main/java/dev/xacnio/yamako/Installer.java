package dev.xacnio.yamako;

import android.app.PendingIntent;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageInstaller;
import android.content.pm.PackageManager;
import android.os.Build;

import java.io.File;
import java.io.FileInputStream;
import java.io.InputStream;
import java.io.OutputStream;
import java.lang.reflect.Method;
import java.util.concurrent.TimeUnit;

import rikka.shizuku.Shizuku;

/**
 * Installs an APK with one of three methods. Results arrive in Rust as
 * {"type":"install","package":..,"ok":bool,"status":int,"message":..}.
 * status -2 = conflict (signature mismatch: the original app must be removed first).
 */
final class Installer {
    static final int STATUS_CONFLICT = -2;

    private Installer() {}

    private static Context appCtx;

    static void install(Context ctx, String method, String apkPath, String pkg) {
        new Thread(() -> installNow(ctx, method, apkPath, pkg), "yamako-install").start();
    }

    /**
     * Installs on the calling thread. Shizuku/root return when pm is done;
     * a PackageInstaller session returns once committed (its result arrives
     * at {@link InstallReceiver}). The background job uses this so it doesn't
     * finish (and get frozen) while pm is still running.
     */
    static void installNow(Context ctx, String method, String apkPath, String pkg) {
        installNow(ctx, method, apkPath, pkg, false);
    }

    static void installRelease(Context ctx, String method, String apkPath, String pkg) {
        installNow(ctx, method, apkPath, pkg, true);
    }

    private static void installNow(Context ctx, String method, String apkPath, String pkg, boolean release) {
        appCtx = ctx.getApplicationContext();
        try {
            switch (method) {
                case "shizuku":
                    if ("ready".equals(shizukuState())) {
                        shell(ctx, true, apkPath, pkg, release);
                    } else {
                        // Shizuku stops on reboot: fall back to the system
                        // installer, which asks the user to confirm.
                        android.util.Log.i("Yamako", "Shizuku not ready, using the system installer for " + pkg);
                        session(ctx, apkPath, pkg, release);
                    }
                    break;
                case "root":
                    shell(ctx, false, apkPath, pkg, release);
                    break;
                default:
                    session(ctx, apkPath, pkg, release);
            }
        } catch (Throwable t) {
            result(pkg, false, PackageInstaller.STATUS_FAILURE, String.valueOf(t.getMessage()), release);
        }
    }

    static void result(String pkg, boolean ok, int status, String message, boolean release) {
        android.util.Log.i("Yamako", "install " + pkg + " ok=" + ok + " status=" + status + " " + message);
        Context ctx = appCtx;
        if (release) {
            if (ctx != null) ReleaseUpdates.installResult(ctx, pkg, ok, message);
            return;
        }
        Events.send(Events.of("install", "package", pkg, "ok", ok, "status", status, "message", message));
        if (ctx == null) return;
        // Background updates are recorded (and announced) here, since the
        // UI may not be running.
        try {
            String versionName = "";
            long versionCode = 0;
            if (ok) {
                android.content.pm.PackageInfo info = ctx.getPackageManager().getPackageInfo(pkg, 0);
                versionName = info.versionName == null ? "" : info.versionName;
                versionCode = Build.VERSION.SDK_INT >= 28 ? info.getLongVersionCode() : info.versionCode;
            }
            String n = Native.installFinished(ctx.getFilesDir().getAbsolutePath(), pkg, ok, versionName, versionCode);
            if (n != null && !n.equals("null")) {
                Events.send(Events.of("libraryChanged"));
            }
            UpdateJobService.post(ctx, n);
        } catch (Throwable t) {
            android.util.Log.w("Yamako", "installFinished", t);
        }
    }

    static void setContext(Context ctx) {
        appCtx = ctx.getApplicationContext();
    }

    // ── PackageInstaller session (asks the user) ────────────────────────────

    private static void session(Context ctx, String apkPath, String pkg, boolean release) throws Exception {
        PackageInstaller pi = ctx.getPackageManager().getPackageInstaller();
        PackageInstaller.SessionParams params =
                new PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL);
        params.setAppPackageName(pkg);
        if (Build.VERSION.SDK_INT >= 31) {
            params.setRequireUserAction(PackageInstaller.SessionParams.USER_ACTION_NOT_REQUIRED);
        }
        if (Build.VERSION.SDK_INT >= 33) {
            params.setPackageSource(PackageInstaller.PACKAGE_SOURCE_LOCAL_FILE);
        }
        if (Build.VERSION.SDK_INT >= 34) {
            params.setRequestUpdateOwnership(true);
        }
        int id = pi.createSession(params);
        File apk = new File(apkPath);
        try (PackageInstaller.Session s = pi.openSession(id)) {
            try (InputStream in = new FileInputStream(apk);
                 OutputStream out = s.openWrite("base.apk", 0, apk.length())) {
                byte[] buf = new byte[1 << 16];
                int n;
                while ((n = in.read(buf)) > 0) out.write(buf, 0, n);
                s.fsync(out);
            }
            Intent intent = new Intent(ctx, InstallReceiver.class).putExtra(InstallReceiver.EXTRA_PKG, pkg)
                    .putExtra(InstallReceiver.EXTRA_RELEASE, release);
            int flags = PendingIntent.FLAG_UPDATE_CURRENT
                    | (Build.VERSION.SDK_INT >= 31 ? PendingIntent.FLAG_MUTABLE : 0);
            PendingIntent pending = PendingIntent.getBroadcast(ctx, id, intent, flags);
            s.commit(pending.getIntentSender());
        } catch (Exception error) {
            try {
                pi.abandonSession(id);
            } catch (Exception cleanupError) {
                error.addSuppressed(cleanupError);
            }
            throw error;
        }
    }

    // ── pm install through Shizuku or su (silent) ───────────────────────────

    private static void shell(Context ctx, boolean shizuku, String apkPath, String pkg, boolean release) throws Exception {
        File apk = new File(apkPath);
        String[] cmd = {"pm", "install", "-r", "-t", "--user", "current", "-S", String.valueOf(apk.length())};
        Process p;
        if (shizuku) {
            if (!Shizuku.pingBinder()) throw new IllegalStateException("Shizuku is not running");
            if (Shizuku.checkSelfPermission() != PackageManager.PERMISSION_GRANTED) {
                throw new IllegalStateException("Shizuku permission not granted");
            }
            // newProcess is hidden in API 13 but still the simplest way to run pm.
            Method m = Shizuku.class.getDeclaredMethod("newProcess", String[].class, String[].class, String.class);
            m.setAccessible(true);
            p = (Process) m.invoke(null, cmd, null, null);
        } else {
            p = Runtime.getRuntime().exec(new String[]{"su", "-c", String.join(" ", cmd)});
        }
        try (InputStream in = new FileInputStream(apk); OutputStream out = p.getOutputStream()) {
            byte[] buf = new byte[1 << 16];
            int n;
            while ((n = in.read(buf)) > 0) out.write(buf, 0, n);
        }
        String stdout = readAll(p.getInputStream());
        String stderr = readAll(p.getErrorStream());
        // Both streams hit EOF, so pm is done. Shizuku's remote process
        // throws "process hasn't exited" from the timed waitFor, so use the
        // plain one, and judge by pm's output either way.
        try {
            p.waitFor();
        } catch (Throwable t) {
            android.util.Log.w("Yamako", "pm waitFor", t);
        }
        String all = (stdout + "\n" + stderr).trim();
        boolean ok = stdout.contains("Success");
        int status = ok ? PackageInstaller.STATUS_SUCCESS
                : all.contains("INSTALL_FAILED_UPDATE_INCOMPATIBLE") ? STATUS_CONFLICT
                : PackageInstaller.STATUS_FAILURE;
        result(pkg, ok, status, all, release);
    }

    private static String readAll(InputStream in) throws java.io.IOException {
        StringBuilder sb = new StringBuilder();
        byte[] buf = new byte[4096];
        int n;
        while ((n = in.read(buf)) > 0) sb.append(new String(buf, 0, n));
        return sb.toString();
    }

    // ── Helpers used by the UI ──────────────────────────────────────────────

    /** "unavailable" | "no_permission" | "ready" */
    static String shizukuState() {
        try {
            if (!Shizuku.pingBinder()) return "unavailable";
            if (Shizuku.isPreV11()) return "unavailable";
            return Shizuku.checkSelfPermission() == PackageManager.PERMISSION_GRANTED ? "ready" : "no_permission";
        } catch (Throwable t) {
            return "unavailable";
        }
    }

    static void requestShizuku() {
        try {
            Shizuku.addRequestPermissionResultListener(new Shizuku.OnRequestPermissionResultListener() {
                @Override
                public void onRequestPermissionResult(int requestCode, int grantResult) {
                    Shizuku.removeRequestPermissionResultListener(this);
                    Events.send(Events.of("shizuku", "state", shizukuState()));
                }
            });
            Shizuku.requestPermission(4201);
        } catch (Throwable t) {
            Events.send(Events.of("shizuku", "state", "unavailable"));
        }
    }

    /** Asks su for access (shows the root manager prompt); reports via event. */
    static void checkRoot() {
        new Thread(() -> {
            boolean ok = false;
            try {
                Process p = Runtime.getRuntime().exec(new String[]{"su", "-c", "id"});
                String out = readAll(p.getInputStream());
                ok = p.waitFor(20, TimeUnit.SECONDS) && out.contains("uid=0");
            } catch (Throwable ignored) {
            }
            Events.send(Events.of("root", "ok", ok));
        }, "yamako-root").start();
    }
}
