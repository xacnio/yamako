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
    private static final String TAG = "Yamako/Patcher";

    private static final java.util.concurrent.ExecutorService QUEUE =
            java.util.concurrent.Executors.newSingleThreadExecutor(
                    r -> new Thread(null, r, "morphe-patcher", 256L * 1024 * 1024));
    /** Requests queued or running; touched on the main thread only. */
    private static int active;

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
        return messenger.getBinder();
    }

    private static void send(Messenger reply, JSONObject event) {
        Message m = Message.obtain(null, MSG_EVENT);
        Bundle b = new Bundle();
        b.putString(KEY_JSON, event.toString());
        m.setData(b);
        try {
            reply.send(m);
        } catch (RemoteException e) {
            // That client is gone; other queued requests may still need us.
            Log.w(TAG, "client gone", e);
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
        // When nothing else is queued: give the message a moment to leave,
        // then free everything.
        Handler main = new Handler(Looper.getMainLooper());
        main.post(() -> {
            active--;
            main.postDelayed(() -> {
                if (active > 0) return;
                stopSelf();
                Process.killProcess(Process.myPid());
            }, 500);
        });
    }
}
