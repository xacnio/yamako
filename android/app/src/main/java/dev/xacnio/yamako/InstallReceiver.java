package dev.xacnio.yamako;

import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageInstaller;
import android.os.Build;

/** Result of a PackageInstaller session commit. */
public class InstallReceiver extends BroadcastReceiver {
    static final String EXTRA_PKG = "dev.xacnio.yamako.PKG";
    static final String EXTRA_RELEASE = "dev.xacnio.yamako.RELEASE";

    @Override
    public void onReceive(Context ctx, Intent intent) {
        String pkg = intent.getStringExtra(EXTRA_PKG);
        boolean release = intent.getBooleanExtra(EXTRA_RELEASE, false);
        Installer.setContext(ctx);
        int status = intent.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE);
        String message = intent.getStringExtra(PackageInstaller.EXTRA_STATUS_MESSAGE);

        if (status == PackageInstaller.STATUS_PENDING_USER_ACTION) {
            Intent confirm = Build.VERSION.SDK_INT >= 33
                    ? intent.getParcelableExtra(Intent.EXTRA_INTENT, Intent.class)
                    : intent.getParcelableExtra(Intent.EXTRA_INTENT);
            if (confirm != null) {
                confirm.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
                if (!MainActivity.visible
                        && (release || new java.io.File(ctx.getFilesDir(), "pending/" + pkg + ".json").exists())) {
                    // A background update: apps in the background can't open
                    // the system dialog, so ask through a notification.
                    UpdateJobService.askToInstall(ctx, pkg, confirm, release);
                } else {
                    ctx.startActivity(confirm);
                }
            }
            Events.send(Events.of(release ? "releaseInstall" : "install", "package", pkg, "pending", true));
            return;
        }
        boolean ok = status == PackageInstaller.STATUS_SUCCESS;
        if (status == PackageInstaller.STATUS_FAILURE_CONFLICT
                || (message != null && message.contains("INSTALL_FAILED_UPDATE_INCOMPATIBLE"))) {
            status = Installer.STATUS_CONFLICT;
        }
        Installer.result(pkg, ok, status, message, release);
    }
}
