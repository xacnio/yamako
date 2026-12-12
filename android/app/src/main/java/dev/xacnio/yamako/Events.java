package dev.xacnio.yamako;

import android.util.Log;

import org.json.JSONException;
import org.json.JSONObject;

/** Small helpers to build the JSON events sent to Rust. */
final class Events {
    private static final String TAG = "Yamako";

    private Events() {}

    static JSONObject of(String type, Object... kv) {
        JSONObject o = new JSONObject();
        try {
            o.put("type", type);
            for (int i = 0; i + 1 < kv.length; i += 2) {
                o.put((String) kv[i], kv[i + 1] == null ? JSONObject.NULL : kv[i + 1]);
            }
        } catch (JSONException e) {
            Log.e(TAG, "event build failed", e);
        }
        return o;
    }

    /** Send to Rust; never let a JNI problem crash the caller. */
    static void send(JSONObject event) {
        try {
            Native.onEvent(event.toString());
        } catch (Throwable t) {
            Log.e(TAG, "Native.onEvent failed for " + event, t);
        }
    }

    static String stackTrace(Throwable t) {
        return Log.getStackTraceString(t);
    }
}
