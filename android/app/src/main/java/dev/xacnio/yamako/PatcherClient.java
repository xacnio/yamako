package dev.xacnio.yamako;

import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.content.ServiceConnection;
import android.os.Bundle;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import android.os.Message;
import android.os.Messenger;
import android.os.Process;
import android.os.RemoteException;

import org.json.JSONException;
import org.json.JSONObject;

/** UI-process side of {@link PatcherService}: one request at a time. */
final class PatcherClient {
    private static PatcherClient current;

    private final Context ctx;
    private final String request;
    private ServiceConnection conn;
    private int pid = -1;
    private boolean done;

    private PatcherClient(Context ctx, String request) {
        this.ctx = ctx.getApplicationContext();
        this.request = request;
    }

    static synchronized void start(Context ctx, String requestJson) {
        if (current != null && !current.done) {
            Events.send(Events.of("failed", "error", "Another patch job is running"));
            return;
        }
        current = new PatcherClient(ctx, requestJson);
        new Handler(Looper.getMainLooper()).post(current::bind);
    }

    /**
     * Runs a request in the patcher process and waits for its result (for
     * the background update job; never on the main thread). Progress events
     * are dropped. Returns the final event ("finished" or "failed").
     */
    static JSONObject runBlocking(Context ctx, String requestJson, long timeoutMs) {
        synchronized (PatcherClient.class) {
            if (current != null && !current.done) {
                return Events.of("failed", "error", "Another patch job is running");
            }
        }
        java.util.concurrent.CountDownLatch latch = new java.util.concurrent.CountDownLatch(1);
        JSONObject[] result = {null};
        Context app = ctx.getApplicationContext();
        Messenger replies = new Messenger(new Handler(Looper.getMainLooper()) {
            @Override
            public void handleMessage(Message msg) {
                if (msg.what != PatcherService.MSG_EVENT) return;
                try {
                    JSONObject ev = new JSONObject(PatcherService.eventOf(msg));
                    String type = ev.optString("type");
                    if ("finished".equals(type) || "failed".equals(type)) {
                        result[0] = ev;
                        latch.countDown();
                    }
                } catch (JSONException | java.io.IOException ignored) {
                }
            }
        });
        ServiceConnection conn = new ServiceConnection() {
            @Override
            public void onServiceConnected(ComponentName name, IBinder binder) {
                Message m = Message.obtain(null, PatcherService.MSG_REQUEST);
                Bundle b = new Bundle();
                b.putString(PatcherService.KEY_JSON, requestJson);
                m.setData(b);
                m.replyTo = replies;
                try {
                    new Messenger(binder).send(m);
                } catch (RemoteException e) {
                    result[0] = Events.of("failed", "error", "Could not reach the patcher process");
                    latch.countDown();
                }
            }

            @Override
            public void onServiceDisconnected(ComponentName name) {
                result[0] = Events.of("failed", "error", "The patcher process stopped unexpectedly (out of memory?)");
                latch.countDown();
            }
        };
        new Handler(Looper.getMainLooper()).post(() -> {
            boolean ok = app.bindService(new Intent(app, PatcherService.class), conn,
                    Context.BIND_AUTO_CREATE | Context.BIND_IMPORTANT);
            if (!ok) {
                result[0] = Events.of("failed", "error", "Could not start the patcher process");
                latch.countDown();
            }
        });
        try {
            if (!latch.await(timeoutMs, java.util.concurrent.TimeUnit.MILLISECONDS)) {
                result[0] = Events.of("failed", "error", "Patching took too long");
            }
        } catch (InterruptedException e) {
            result[0] = Events.of("failed", "error", "Interrupted");
        }
        new Handler(Looper.getMainLooper()).post(() -> {
            try {
                app.unbindService(conn);
            } catch (IllegalArgumentException ignored) {
            }
        });
        return result[0];
    }

    static synchronized void cancel() {
        if (current == null || current.done) return;
        PatcherClient c = current;
        new Handler(Looper.getMainLooper()).post(() -> {
            if (c.pid > 0) Process.killProcess(c.pid);
            c.finish(Events.of("cancelled"));
        });
    }

    private final Messenger replies = new Messenger(new Handler(Looper.getMainLooper()) {
        @Override
        public void handleMessage(Message msg) {
            if (msg.what != PatcherService.MSG_EVENT) return;
            String json = null;
            try {
                json = PatcherService.eventOf(msg);
                JSONObject ev = new JSONObject(json);
                String type = ev.optString("type");
                if ("started".equals(type)) pid = ev.optInt("pid", -1);
                if ("finished".equals(type) || "failed".equals(type) || "patches".equals(type)) {
                    finish(ev);
                    return;
                }
                Events.send(ev);
            } catch (java.io.IOException e) {
                finish(Events.of("failed", "error", "Could not read the patcher result: " + e.getMessage()));
            } catch (JSONException e) {
                Events.send(Events.of("log", "level", "warn", "msg", "bad patcher event: " + json));
            }
        }
    });

    private void bind() {
        conn = new ServiceConnection() {
            @Override
            public void onServiceConnected(ComponentName name, IBinder binder) {
                Message m = Message.obtain(null, PatcherService.MSG_REQUEST);
                Bundle b = new Bundle();
                b.putString(PatcherService.KEY_JSON, request);
                m.setData(b);
                m.replyTo = replies;
                try {
                    new Messenger(binder).send(m);
                } catch (RemoteException e) {
                    finish(Events.of("failed", "error", "Could not reach the patcher process"));
                }
            }

            @Override
            public void onServiceDisconnected(ComponentName name) {
                // The process died before reporting a result (usually OOM).
                finish(Events.of("failed", "error",
                        "The patcher process stopped unexpectedly (out of memory?)"));
            }
        };
        Intent intent = new Intent(ctx, PatcherService.class);
        boolean ok = ctx.bindService(intent, conn,
                Context.BIND_AUTO_CREATE | Context.BIND_IMPORTANT | Context.BIND_ABOVE_CLIENT);
        if (!ok) finish(Events.of("failed", "error", "Could not start the patcher process"));
    }

    private void finish(JSONObject event) {
        if (done) return;
        done = true;
        if (conn != null) {
            try {
                ctx.unbindService(conn);
            } catch (IllegalArgumentException ignored) {
            }
        }
        Events.send(event);
    }
}
