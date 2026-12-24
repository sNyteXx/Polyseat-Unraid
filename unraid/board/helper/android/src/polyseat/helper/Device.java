package polyseat.helper;

import android.Manifest;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.net.Uri;
import android.os.Build;
import android.os.PowerManager;
import android.provider.Settings;
import java.util.LinkedHashMap;
import java.util.Map;

/** What only Android can tell, and the pages of its settings. */
final class Device {
    static final String CHANNEL = "waiting";

    private static Store store;
    private static Journal journal;

    private Device() {
    }

    // Both lie where Android neither makes a backup of them nor copies them to a new device.

    static synchronized Store store(Context context) {
        if (store == null) store = new Store(context.getNoBackupFilesDir());
        return store;
    }

    static synchronized Journal journal(Context context) {
        if (journal == null) journal = new Journal(context.getNoBackupFilesDir());
        return journal;
    }

    static int version(Context context) {
        try {
            PackageManager packages = context.getPackageManager();
            return (int) packages.getPackageInfo(context.getPackageName(), 0).getLongVersionCode();
        } catch (PackageManager.NameNotFoundException e) {
            throw new IllegalStateException(e);
        }
    }

    static Condition look(Context context) {
        Map<String, String> installed = new LinkedHashMap<>();
        for (String name : Condition.PACKAGES) {
            try {
                PackageManager packages = context.getPackageManager();
                // A Moonlight that was switched off in the settings is as good as none.
                if (!packages.getApplicationInfo(name, 0).enabled) continue;
                installed.put(name, String.valueOf(packages.getPackageInfo(name, 0).versionName));
            } catch (PackageManager.NameNotFoundException e) {
                // Not there, which is an answer as well.
            }
        }
        PowerManager power = context.getSystemService(PowerManager.class);
        return new Condition(installed, store(context).moonlight(), Settings.canDrawOverlays(context),
                power.isIgnoringBatteryOptimizations(context.getPackageName()), mayNotify(context));
    }

    static String hello(Context context) {
        return look(context).hello(version(context), Build.MODEL, Build.VERSION.RELEASE);
    }

    private static boolean mayNotify(Context context) {
        NotificationManager notes = context.getSystemService(NotificationManager.class);
        NotificationChannel channel = notes.getNotificationChannel(CHANNEL);
        return notes.areNotificationsEnabled()
                && (channel == null || channel.getImportance() != NotificationManager.IMPORTANCE_NONE);
    }

    // ------------------------------------------------------- Settings

    /** The page about this app. */
    static Intent about(Context context) {
        return new Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, self(context));
    }

    /** Android shows all apps there, whichever one it is asked for. */
    static Intent overlays(Context context) {
        return new Intent(Settings.ACTION_MANAGE_OVERLAY_PERMISSION, self(context));
    }

    static Intent battery(Context context) {
        return new Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS, self(context));
    }

    static Intent notifications(Context context) {
        return new Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS)
                .putExtra(Settings.EXTRA_APP_PACKAGE, context.getPackageName());
    }

    /** Samsung's list of the apps that are never put to sleep, as Samsung tells developers to open it. */
    static Intent neverSleeping() {
        return new Intent("com.samsung.android.sm.ACTION_OPEN_CHECKABLE_LISTACTIVITY")
                .setPackage("com.samsung.android.lool")
                .putExtra("activity_type", 2);
    }

    static Intent store() {
        return new Intent(Intent.ACTION_VIEW, Uri.parse("market://details?id=" + Condition.PACKAGES[0]));
    }

    /** What the settings call the permission to come to the front. */
    static String overlay() {
        return isSamsung() ? "Am Anfang anzeigen" : "Über anderen Apps einblenden";
    }

    static boolean isSamsung() {
        return Build.MANUFACTURER.equalsIgnoreCase("samsung");
    }

    static boolean mayAskToNotify(Context context) {
        return context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS)
                != PackageManager.PERMISSION_GRANTED;
    }

    private static Uri self(Context context) {
        return Uri.fromParts("package", context.getPackageName(), null);
    }
}
