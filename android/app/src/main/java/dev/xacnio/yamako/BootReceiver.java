package dev.xacnio.yamako;

import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;

/** Re-registers the periodic update check after boot and after self-update. */
public class BootReceiver extends BroadcastReceiver {
    @Override
    public void onReceive(Context ctx, Intent intent) {
        UpdateJobService.reschedule(ctx);
    }
}
