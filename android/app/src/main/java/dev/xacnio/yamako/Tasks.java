package dev.xacnio.yamako;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.content.Context;
import android.content.Intent;
import android.util.Log;

import org.json.JSONArray;
import org.json.JSONObject;

import java.util.LinkedHashMap;
import java.util.Map;

/** Background tasks and the patch job's notification. */
final class Tasks {
    static final String ACTION = "dev.xacnio.yamako.TASKS";
    static final String EXTRA = "target";
    private static final String CHANNEL = "tasks";
    private static final int JOB_ID = 2;
    private static final Map<String, JSONObject> RUNNING = new LinkedHashMap<>();

    private Tasks() {}

    static void put(String id, String kind, String label, String pkg, String step) {
        synchronized (RUNNING) {
            RUNNING.put(id, Events.of("task", "id", id, "kind", kind, "label", label, "package", pkg, "step", step));
        }
        publish();
    }

    static void remove(String id) {
        synchronized (RUNNING) {
            if (RUNNING.remove(id) == null) return;
        }
        publish();
    }

    static void publish() {
        JSONArray items = new JSONArray();
        synchronized (RUNNING) {
            for (JSONObject task : RUNNING.values()) items.put(task);
        }
        Events.send(Events.of("tasks", "items", items));
    }

    /** Opens the Tasks screen ("job": the job page). */
    static PendingIntent open(Context ctx, String target, int request) {
        Intent intent = new Intent(ctx, MainActivity.class)
                .setAction(ACTION)
                .putExtra(EXTRA, target)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_SINGLE_TOP);
        return PendingIntent.getActivity(ctx, request, intent,
                PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE);
    }

    static void channel(NotificationManager nm) {
        nm.createNotificationChannel(new NotificationChannel(CHANNEL, "Running tasks", NotificationManager.IMPORTANCE_LOW));
    }

    /** {"title","text","percent"}; empty removes it. */
    static void job(Context ctx, String json) {
        try {
            NotificationManager nm = ctx.getSystemService(NotificationManager.class);
            if (json == null || json.isEmpty()) {
                nm.cancel(JOB_ID);
                return;
            }
            JSONObject o = new JSONObject(json);
            channel(nm);
            int percent = o.optInt("percent", -1);
            Notification n = new Notification.Builder(ctx, CHANNEL)
                    .setSmallIcon(android.R.drawable.stat_sys_download)
                    .setContentTitle(o.optString("title"))
                    .setContentText(o.optString("text"))
                    .setOngoing(true)
                    .setOnlyAlertOnce(true)
                    .setProgress(100, Math.max(percent, 0), percent < 0)
                    .setContentIntent(open(ctx, "job", JOB_ID))
                    .build();
            nm.notify(JOB_ID, n);
        } catch (SecurityException ignored) {
        } catch (Throwable t) {
            Log.w("Yamako", "job notification failed", t);
        }
    }
}
