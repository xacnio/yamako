package dev.xacnio.yamako;

import android.app.Service;
import android.content.Intent;
import android.os.Bundle;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import android.os.Message;
import android.os.Messenger;
import android.os.Process;
import android.os.RemoteException;
import android.util.Log;

import org.json.JSONObject;

import java.io.File;
import java.io.IOException;
import java.nio.charset.StandardCharsets;

/**
 * Runs in the ":patcher" process. Receives requests (list or run) from the UI
 * and the background update job, runs them one at a time (the patcher and
 * ARSCLib share static state, so two at once crash), streams JSON events back
 * through Messenger, and exits once nothing is queued so the memory the
 * patcher used is returned to the system.
 */
public class PatcherService extends Service {
    static final int MSG_REQUEST = 1;
    static final int MSG_EVENT = 2;
    static final String KEY_JSON = "json";
    /** Set instead of KEY_JSON when the event is too big for a binder call. */
    static final String KEY_FILE = "file";
    /** Binder calls fail past ~500 KB (a list from a 200-app bundle is more). */
    private static final int MAX_INLINE = 200 * 1024;
    private static final String TAG = "Yamako/Patcher";

    private static final java.util.concurrent.ExecutorService QUEUE =
            java.util.concurrent.Executors.newSingleThreadExecutor(
                    r -> new Thread(null, r, "morphe-patcher", 256L * 1024 * 1024));
    /** Requests queued or running; touched on the main thread only. */
    private static int active;
    /** Whether a client is bound; touched on the main thread only. */
    private static boolean bound;

    private final Messenger messenger = new Messenger(new Handler(Looper.getMainLooper()) {
        @Override
        public void handleMessage(Message msg) {
            if (msg.what != MSG_REQUEST) return;
            String json = msg.getData().getString(KEY_JSON);
            Messenger reply = msg.replyTo;
            if (active > 0) {
                send(reply, Events.of("log", "level", "info", "msg", "Waiting for another patch job to finish"));
            }
            active++;
            QUEUE.execute(() -> work(json, reply));
        }
    });

    @Override
    public IBinder onBind(Intent intent) {
        bound = true;
        return messenger.getBinder();
    }

    @Override
    public void onRebind(Intent intent) {
        bound = true;
    }

    @Override
    public boolean onUnbind(Intent intent) {
        bound = false;
        exitWhenIdle();
        return true; // get onRebind for the next client
    }

    /** Exits when idle and unbound; a bound client would see a crash. */
    private void exitWhenIdle() {
        Handler main = new Handler(Looper.getMainLooper());
        main.postDelayed(() -> {
            if (active > 0 || bound) return;
            stopSelf();
            Process.killProcess(Process.myPid());
        }, 1000);
    }

    private void send(Messenger reply, JSONObject event) {
        Message m = Message.obtain(null, MSG_EVENT);
        Bundle b = new Bundle();
        String json = event.toString();
        if (json.length() > MAX_INLINE) {
            try {
                File f = File.createTempFile("event", ".json", getCacheDir());
                try (java.io.Writer w = new java.io.OutputStreamWriter(
                        new java.io.FileOutputStream(f), StandardCharsets.UTF_8)) {
                    w.write(json);
                }
                b.putString(KEY_FILE, f.getPath());
            } catch (IOException e) {
                Log.e(TAG, "could not write event", e);
                b.putString(KEY_JSON, Events.of("failed", "error", "Could not pass the result: " + e).toString());
            }
        } else {
            b.putString(KEY_JSON, json);
        }
        m.setData(b);
        try {
            reply.send(m);
        } catch (RemoteException e) {
            // That client is gone; other queued requests may still need us.
            Log.w(TAG, "client gone", e);
        }
    }

    /** The event in a MSG_EVENT message, read (and removed) from a file if needed. */
    static String eventOf(Message msg) throws IOException {
        Bundle b = msg.getData();
        String path = b.getString(KEY_FILE);
        if (path == null) return b.getString(KEY_JSON);
        File f = new File(path);
        try {
            byte[] data = new byte[(int) f.length()];
            try (java.io.DataInputStream in = new java.io.DataInputStream(new java.io.FileInputStream(f))) {
                in.readFully(data);
            }
            return new String(data, StandardCharsets.UTF_8);
        } finally {
            //noinspection ResultOfMethodCallIgnored
            f.delete();
        }
    }

    private void work(String json, Messenger reply) {
        send(reply, Events.of("started", "pid", Process.myPid()));
        PatchJob job = new PatchJob(event -> send(reply, event));
        JSONObject result;
        try {
            JSONObject req = new JSONObject(json);
            result = "list".equals(req.optString("op")) ? job.list(req) : job.run(req);
        } catch (Throwable t) {
            Log.e(TAG, "patcher failed", t);
            String msg = t instanceof OutOfMemoryError
                    ? "Out of memory while patching"
                    : (t.getMessage() != null ? t.getMessage() : t.toString());
            result = Events.of("failed", "error", msg, "trace", Events.stackTrace(t));
        }
        send(reply, result);
        new Handler(Looper.getMainLooper()).post(() -> {
            active--;
            exitWhenIdle();
        });
    }
}
