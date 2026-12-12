package dev.xacnio.yamako;

import android.content.Intent;
import android.os.Build;
import android.os.Bundle;
import android.window.OnBackInvokedCallback;
import android.window.OnBackInvokedDispatcher;

import dev.gpui.mobile.GpuiActivity;

/**
 * gpui-mobile's activity plus in-app Back navigation. With predictive back
 * (targetSdk 36) the Back key never reaches the native key handler; the
 * system finishes the activity unless a callback is registered. We forward
 * Back to Rust, which navigates or calls {@link #leave()} when there is
 * nowhere left to go.
 */
public class MainActivity extends GpuiActivity {
    private OnBackInvokedCallback backCallback;
    private static final int PICK_KEYSTORE = 41;
    private java.io.File keystoreTarget;

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        Bridge.setActivity(this);
        if (Build.VERSION.SDK_INT >= 33) {
            backCallback = () -> Native.onEvent("{\"type\":\"back\"}");
            getOnBackInvokedDispatcher().registerOnBackInvokedCallback(
                    OnBackInvokedDispatcher.PRIORITY_DEFAULT, backCallback);
        }
        if (savedInstanceState == null) openLink(getIntent());
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        setIntent(intent);
        openLink(intent);
    }

    /** yamako:// links and task notifications. */
    private void openLink(Intent intent) {
        if (intent != null && Tasks.ACTION.equals(intent.getAction())) {
            Events.send(Events.of("_openTasks", "target", intent.getStringExtra(Tasks.EXTRA)));
            return;
        }
        if (intent == null || !Intent.ACTION_VIEW.equals(intent.getAction()) || intent.getData() == null) return;
        if (!"yamako".equals(intent.getData().getScheme())) return;
        Events.send(Events.of("link", "url", intent.getData().toString()));
    }

    private boolean resumedOnce;
    /** The UI is on screen, so system dialogs can be opened directly. */
    static volatile boolean visible;

    @Override
    protected void onPause() {
        visible = false;
        super.onPause();
    }

    @Override
    protected void onResume() {
        super.onResume();
        visible = true;
        // The background job may have updated apps while we were away.
        if (resumedOnce) Events.send(Events.of("resumed"));
        resumedOnce = true;
        Tasks.publish();
    }

    @Override
    protected void onDestroy() {
        if (Build.VERSION.SDK_INT >= 33 && backCallback != null) {
            getOnBackInvokedDispatcher().unregisterOnBackInvokedCallback(backCallback);
        }
        Bridge.setActivity(null);
        super.onDestroy();
    }

    /** Ask for the notification permission (Android 13+), once. */
    void requestNotifications() {
        if (Build.VERSION.SDK_INT < 33) return;
        runOnUiThread(() -> {
            if (checkSelfPermission(android.Manifest.permission.POST_NOTIFICATIONS)
                    != android.content.pm.PackageManager.PERMISSION_GRANTED) {
                requestPermissions(new String[]{android.Manifest.permission.POST_NOTIFICATIONS}, 42);
            }
        });
    }

    /** Let the user pick a keystore file (e.g. Morphe.keystore) to sign with. */
    void pickKeystore(java.io.File target) {
        runOnUiThread(() -> {
            keystoreTarget = target;
            Intent i = new Intent(Intent.ACTION_OPEN_DOCUMENT)
                    .addCategory(Intent.CATEGORY_OPENABLE)
                    .setType("*/*");
            try {
                startActivityForResult(i, PICK_KEYSTORE);
            } catch (Exception e) {
                Events.send(Events.of("keystoreImported", "error", "No file picker available"));
            }
        });
    }

    @Override
    protected void onActivityResult(int requestCode, int resultCode, Intent data) {
        super.onActivityResult(requestCode, resultCode, data);
        if (requestCode != PICK_KEYSTORE) return;
        java.io.File target = keystoreTarget;
        if (resultCode != RESULT_OK || data == null || data.getData() == null || target == null) {
            Events.send(Events.of("keystoreImported", "cancelled", true));
            return;
        }
        android.net.Uri uri = data.getData();
        android.content.Context ctx = getApplicationContext();
        new Thread(() -> Events.send(Signing.importFrom(ctx, uri, target)), "keystore-import").start();
    }

    /** Back with nothing to go back to: behave like the launcher activity's default. */
    void leave() {
        runOnUiThread(() -> moveTaskToBack(true));
    }
}
