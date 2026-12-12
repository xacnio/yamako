package dev.xacnio.yamako;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.job.JobInfo;
import android.app.job.JobParameters;
import android.app.job.JobScheduler;
import android.app.job.JobService;
import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.os.Build;
import android.util.Log;

import org.json.JSONArray;
import org.json.JSONObject;

/**
 * Periodic background check. The check itself is Rust (Native.backgroundCheck):
 * self-update, patch bundle updates and Play versions of the managed apps.
 * This class only schedules it and posts the notifications it returns.
 */
public class UpdateJobService extends JobService {
    private static final int JOB_ID = 4202;
    private static final String CHANNEL = "updates";
    private static final String PREFS = "yamako";

    static void schedule(Context ctx, int hours, boolean unmeteredOnly) {
        ctx.getSharedPreferences(PREFS, MODE_PRIVATE).edit()
                .putInt("check_hours", hours)
                .putBoolean("unmetered", unmeteredOnly)
                .apply();
        JobScheduler js = ctx.getSystemService(JobScheduler.class);
        if (hours <= 0) {
            js.cancel(JOB_ID);
            return;
        }
        JobInfo job = new JobInfo.Builder(JOB_ID, new ComponentName(ctx, UpdateJobService.class))
                .setPeriodic(hours * 3_600_000L)
                .setRequiredNetworkType(unmeteredOnly ? JobInfo.NETWORK_TYPE_UNMETERED : JobInfo.NETWORK_TYPE_ANY)
                .setPersisted(true)
                .build();
        js.schedule(job);
    }

    /** Run the check (and automatic updates) once, now. */
    static void runNow(Context ctx) {
        runNow(ctx, false);
    }

    /** {@code all}: update every app now, ignoring the auto-update settings. */
    static void runNow(Context ctx, boolean all) {
        JobScheduler js = ctx.getSystemService(JobScheduler.class);
        android.os.PersistableBundle extras = new android.os.PersistableBundle();
        extras.putBoolean("all", all);
        JobInfo job = new JobInfo.Builder(JOB_ID + 1, new ComponentName(ctx, UpdateJobService.class))
                .setExtras(extras)
                .setRequiredNetworkType(JobInfo.NETWORK_TYPE_ANY)
                .setOverrideDeadline(0)
                .build();
        js.schedule(job);
    }

    static void reschedule(Context ctx) {
        int hours = ctx.getSharedPreferences(PREFS, MODE_PRIVATE).getInt("check_hours", 12);
        boolean unmetered = ctx.getSharedPreferences(PREFS, MODE_PRIVATE).getBoolean("unmetered", true);
        schedule(ctx, hours, unmetered);
    }

    @Override
    public boolean onStartJob(JobParameters params) {
        new Thread(() -> {
            try {
                android.net.ConnectivityManager cm = getSystemService(android.net.ConnectivityManager.class);
                boolean metered = cm == null || cm.isActiveNetworkMetered();
                String dir = getFilesDir().getAbsolutePath();
                boolean all = params.getExtras().getBoolean("all", false);
                try {
                    JSONObject out = new JSONObject(Native.backgroundCheck(dir, metered, all));
                    Events.send(Events.of("libraryChanged"));
                    notifyAll(out.optJSONArray("notifications"));
                    runJobs(dir, out.optJSONArray("jobs"));
                } finally {
                    ReleaseUpdates.background(this, metered, all);
                }
            } catch (Throwable t) {
                Log.e("Yamako", "background check failed", t);
            }
            jobFinished(params, false);
        }, "yamako-check").start();
        return true;
    }

    /** Automatic updates: patch each app, then install it (Rust records the result). */
    private void runJobs(String dir, JSONArray jobs) {
        if (jobs == null) return;
        NotificationManager nm = getSystemService(NotificationManager.class);
        channel(nm);
        for (int i = 0; i < jobs.length(); i++) {
            JSONObject job = jobs.optJSONObject(i);
            if (job == null) continue;
            String pkg = job.optString("package");
            String label = job.optString("label");
            int id = 100 + Math.floorMod(pkg.hashCode(), 100_000);
            String step = "Patching " + job.optString("version") + "…";
            Notification progress = new Notification.Builder(this, CHANNEL)
                    .setSmallIcon(android.R.drawable.stat_sys_download)
                    .setContentTitle("Updating " + label)
                    .setContentText(step)
                    .setOngoing(true)
                    .setProgress(0, 0, true)
                    .setContentIntent(Tasks.open(this, "bg:" + pkg, id))
                    .build();
            try {
                nm.notify(id, progress);
            } catch (SecurityException ignored) {
            }
            String task = "bg:" + pkg;
            Tasks.put(task, "update", label, pkg, step);
            try {
                JSONObject result = PatcherClient.runBlocking(this, job.optJSONObject("request").toString(), 30 * 60_000L);
                nm.cancel(id);
                if (result == null || !"finished".equals(result.optString("type"))) {
                    String error = result == null ? "unknown error" : result.optString("error", "unknown error");
                    post(this, Native.backgroundFailed(dir, pkg, error));
                    continue;
                }
                JSONArray skipped = result.optJSONArray("skipped");
                Native.backgroundPatched(dir, pkg, skipped == null ? "[]" : skipped.toString());
                Tasks.put(task, "update", label, pkg, "Installing…");
                Installer.installNow(this, job.optString("method"), job.optString("output"), pkg);
            } finally {
                Tasks.remove(task);
            }
        }
    }

    private static void channel(NotificationManager nm) {
        nm.createNotificationChannel(new NotificationChannel(CHANNEL, "Updates", NotificationManager.IMPORTANCE_DEFAULT));
    }

    /** Post a {"id","title","text"} notification from Rust ("null" = none). */
    static void post(Context ctx, String json) {
        if (json == null || json.isEmpty() || "null".equals(json)) return;
        try {
            JSONObject n = new JSONObject(json);
            NotificationManager nm = ctx.getSystemService(NotificationManager.class);
            channel(nm);
            nm.notify(n.optInt("id", 3), build(ctx, n.optString("title"), n.optString("text"), openApp(ctx)));
        } catch (Throwable t) {
            Log.w("Yamako", "notification failed", t);
        }
    }

    /** A background update needs the user's OK: the system dialog opens from the notification. */
    static void askToInstall(Context ctx, String pkg, Intent confirm, boolean release) {
        try {
            NotificationManager nm = ctx.getSystemService(NotificationManager.class);
            channel(nm);
            int id = 100 + Math.floorMod(pkg.hashCode(), 100_000);
            PendingIntent pi = PendingIntent.getActivity(ctx, id, confirm,
                    PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE);
            String text = release ? "Tap to install the release update of " : "Tap to install the patched update of ";
            nm.notify(id, build(ctx, "Update ready", text + pkg + ".", pi));
        } catch (Throwable t) {
            Log.w("Yamako", "notification failed", t);
        }
    }

    private static PendingIntent openApp(Context ctx) {
        Intent open = ctx.getPackageManager().getLaunchIntentForPackage(ctx.getPackageName());
        return PendingIntent.getActivity(ctx, 0, open, PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE);
    }

    private static Notification build(Context ctx, String title, String text, PendingIntent pi) {
        return new Notification.Builder(ctx, CHANNEL)
                .setSmallIcon(android.R.drawable.stat_sys_download_done)
                .setContentTitle(title)
                .setContentText(text)
                .setStyle(new Notification.BigTextStyle().bigText(text))
                .setContentIntent(pi)
                .setAutoCancel(true)
                .build();
    }

    @Override
    public boolean onStopJob(JobParameters params) {
        return true;
    }

    private void notifyAll(JSONArray items) {
        if (items == null || items.length() == 0) return;
        NotificationManager nm = getSystemService(NotificationManager.class);
        nm.createNotificationChannel(new NotificationChannel(CHANNEL, "Updates", NotificationManager.IMPORTANCE_DEFAULT));
        Intent open = getPackageManager().getLaunchIntentForPackage(getPackageName());
        PendingIntent pi = PendingIntent.getActivity(this, 0, open,
                PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE);
        for (int i = 0; i < items.length(); i++) {
            JSONObject n = items.optJSONObject(i);
            if (n == null) continue;
            Notification notification = new Notification.Builder(this, CHANNEL)
                    .setSmallIcon(android.R.drawable.stat_sys_download_done)
                    .setContentTitle(n.optString("title"))
                    .setContentText(n.optString("text"))
                    .setStyle(new Notification.BigTextStyle().bigText(n.optString("text")))
                    .setContentIntent(pi)
                    .setAutoCancel(true)
                    .build();
            try {
                nm.notify(n.optInt("id", i + 1), notification);
            } catch (SecurityException e) {
                Log.w("Yamako", "notification permission missing", e);
            }
        }
    }
}
