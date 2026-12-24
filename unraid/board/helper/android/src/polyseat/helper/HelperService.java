package polyseat.helper;

import android.app.AlarmManager;
import android.app.KeyguardManager;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.content.pm.ServiceInfo;
import android.net.ConnectivityManager;
import android.net.LinkAddress;
import android.net.LinkProperties;
import android.net.Network;
import android.os.Handler;
import android.os.HandlerThread;
import android.os.IBinder;
import android.os.Looper;
import android.os.PowerManager;
import android.os.SystemClock;
import android.provider.Settings;
import java.io.IOException;
import java.net.InetAddress;
import java.util.HashSet;
import java.util.Set;

/** Stays in the background with a question open at the board, and does what the board answers. */
public final class HelperService extends Service {
    private static final int NOTE = 1;
    /** The board waits 20 s for the answer to an order. */
    private static final long PATIENCE = 14 * Loop.SECOND;
    /** After that nobody remembers why Moonlight should open. */
    private static final long UNLOCK = 120 * Loop.SECOND;
    /**
     * Android would tell the app in front that its user is leaving, and Moonlight may take that for
     * a reason to shrink the stream to a small window instead of ending it.
     */
    private static final int QUIETLY =
            Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_NO_USER_ACTION;

    // What the page shows. All of this belongs to the main thread.
    private static HelperService running;
    private static long connected;
    private static String trouble;
    private static Runnable watcher;

    private final Handler main = new Handler(Looper.getMainLooper());
    private PowerManager power;
    private PowerManager.WakeLock awake;
    private AlarmManager alarms;
    private Handler events;
    private volatile Line line;

    // ------------------------------------------------------- For the rest of the app

    /** Starts it, or makes it take the new key. Does nothing without one. */
    static void start(Context context) {
        if (Device.store(context).key() == null) return;
        try {
            context.startForegroundService(new Intent(context, HelperService.class));
        } catch (IllegalStateException e) {
            // Without the exemption from battery optimisation it may not start by itself.
            Device.journal(context).add("Android lässt den Helfer nicht starten: " + e.getMessage());
        }
    }

    static void stop(Context context) {
        context.stopService(new Intent(context, HelperService.class));
    }

    /** The alarm, a restart of the device, or an update of the app. */
    static void wake(Context context) {
        if (running == null || running.line == null) {
            start(context);
        } else {
            running.awake.acquire(15 * Loop.SECOND);
            running.events.post(running.line.loop::alarm);
        }
    }

    /** Somebody is at the device, and may have changed something in the settings. */
    static void look() {
        if (running != null && running.line != null) running.events.post(running.line.loop::look);
    }

    /** Since when it is connected. 0 if it is not. */
    static long connected() {
        return running == null ? 0 : connected;
    }

    /** What keeps it from being connected. Null if nothing is known. */
    static String trouble() {
        return running == null ? null : trouble;
    }

    /** Runs whenever one of the two has changed. */
    static void watch(Runnable page) {
        watcher = page;
    }

    // ------------------------------------------------------- Its life

    @Override
    public void onCreate() {
        super.onCreate();
        running = this;
        power = getSystemService(PowerManager.class);
        alarms = getSystemService(AlarmManager.class);
        awake = power.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "polyseat:order");
        awake.setReferenceCounted(false);
        HandlerThread thread = new HandlerThread("events");
        thread.start();
        events = new Handler(thread.getLooper());
        IntentFilter screen = new IntentFilter(Intent.ACTION_SCREEN_ON);
        registerReceiver(seen, screen, null, events, RECEIVER_NOT_EXPORTED);
        IntentFilter packages = new IntentFilter(Intent.ACTION_PACKAGE_ADDED);
        packages.addAction(Intent.ACTION_PACKAGE_REMOVED);
        packages.addDataScheme("package");
        registerReceiver(seen, packages, null, events, RECEIVER_NOT_EXPORTED);
        network.begin(getSystemService(ConnectivityManager.class));
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int id) {
        try {
            startForeground(NOTE, notice(), ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE);
        } catch (IllegalStateException e) {
            // As in start(). The next try comes when somebody opens the app, or restarts the device.
            Device.journal(this).add("Android lässt den Helfer nicht laufen: " + e.getMessage());
            stopSelf();
            return START_NOT_STICKY;
        }
        String key = Device.store(this).key();
        if (key == null) {
            stopSelf();
            return START_NOT_STICKY;
        }
        if (line == null || !line.key.equals(key)) {
            if (line != null) line.loop.stop();
            connected = 0;
            trouble = null;
            line = new Line(Device.store(this).board(), key);
            new Thread(line.loop, "board").start();
        }
        return START_STICKY;
    }

    @Override
    public void onDestroy() {
        running = null;
        if (line != null) line.loop.stop();
        unregisterReceiver(seen);
        getSystemService(ConnectivityManager.class).unregisterNetworkCallback(network);
        events.getLooper().quitSafely();
        alarms.cancel(alarm());
        awake.release();
        changed();
        super.onDestroy();
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }

    private static void changed() {
        if (watcher != null) watcher.run();
    }

    /** Android wants everybody to see that this runs, but it need not be on the lock screen. */
    private Notification notice() {
        NotificationChannel channel = new NotificationChannel(
                Device.CHANNEL, "Bereitschaft", NotificationManager.IMPORTANCE_LOW);
        channel.setShowBadge(false);
        channel.setLockscreenVisibility(Notification.VISIBILITY_SECRET);
        getSystemService(NotificationManager.class).createNotificationChannel(channel);
        PendingIntent page = PendingIntent.getActivity(this, 0,
                new Intent(this, MainActivity.class), PendingIntent.FLAG_IMMUTABLE);
        return new Notification.Builder(this, Device.CHANNEL)
                .setSmallIcon(R.drawable.ic_note)
                .setColor(Look.CORAL)
                .setContentTitle("Wartet auf das Board")
                .setContentIntent(page)
                .setShowWhen(false)
                .setOngoing(true)
                .build();
    }

    private PendingIntent alarm() {
        return PendingIntent.getBroadcast(this, 0,
                new Intent(this, WakeReceiver.class), PendingIntent.FLAG_IMMUTABLE);
    }

    // ------------------------------------------------------- What happens on the device

    private final BroadcastReceiver seen = new BroadcastReceiver() {
        @Override
        public void onReceive(Context context, Intent intent) {
            look();
        }
    };

    private final Net network = new Net();

    /** Notices when the network is another one, because no open question survives that. */
    private final class Net extends ConnectivityManager.NetworkCallback {
        volatile boolean online;
        private Network now;
        private Set<InetAddress> addresses;

        void begin(ConnectivityManager all) {
            now = all.getActiveNetwork();
            online = now != null;
            addresses = addresses(all.getLinkProperties(now));
            all.registerDefaultNetworkCallback(this, events);
        }

        @Override
        public void onAvailable(Network network) {
            // Its addresses are the next thing that Android tells.
            if (!network.equals(now)) addresses = null;
            now = network;
        }

        @Override
        public void onLinkPropertiesChanged(Network network, LinkProperties properties) {
            Set<InetAddress> fresh = addresses(properties);
            if (fresh.equals(addresses)) return;
            addresses = fresh;
            online = true;
            tell();
        }

        @Override
        public void onBlockedStatusChanged(Network network, boolean blocked) {
            if (!blocked) look();
        }

        @Override
        public void onLost(Network network) {
            now = null;
            addresses = null;
            online = false;
            tell();
        }

        private void tell() {
            Line current = line;
            if (current != null) current.loop.network();
        }

        private Set<InetAddress> addresses(LinkProperties properties) {
            Set<InetAddress> addresses = new HashSet<>();
            if (properties == null) return addresses;
            for (LinkAddress one : properties.getLinkAddresses()) addresses.add(one.getAddress());
            return addresses;
        }
    }

    // ------------------------------------------------------- Orders

    private boolean isInUse() {
        KeyguardManager keyguard = getSystemService(KeyguardManager.class);
        return power.isInteractive() && !keyguard.isKeyguardLocked();
    }

    private boolean open(Order order) throws Problem {
        Condition condition = Device.look(this);
        String moonlight = condition.used();
        if (moonlight == null) throw new Problem("Auf dem Gerät gibt es kein Moonlight");
        // Android would not say that it did nothing.
        if (!condition.overlay) throw forbidden();
        Opening opening = Opening.begin(
                order, moonlight, isInUse(), SystemClock.elapsedRealtime() + UNLOCK);
        startActivity(new Intent(this, OpenActivity.class)
                .addFlags(QUIETLY | Intent.FLAG_ACTIVITY_NO_ANIMATION));
        if (!opening.await(PATIENCE)) {
            opening.failed(power.isInteractive() ? "Android lässt den Helfer nicht nach vorn"
                    : "Das Display des Geräts geht nicht an");
        }
        return opening.result();
    }

    /**
     * The way out is the home screen. Once nobody can see its player any more, Moonlight closes the
     * connection and itself, and never asks the host to quit the game.
     */
    private void leave() throws Problem {
        Opening.cancel();
        OpenActivity.dismiss();
        // With the screen off, or behind the keyguard, that has happened already.
        if (!isInUse()) return;
        if (!Settings.canDrawOverlays(this)) throw forbidden();
        startActivity(new Intent(Intent.ACTION_MAIN)
                .addCategory(Intent.CATEGORY_HOME)
                .addFlags(QUIETLY));
    }

    private static Problem forbidden() {
        return new Problem("Auf dem Gerät fehlt die Erlaubnis „" + Device.overlay()
                + "“. Der Helfer dort zeigt, wo es sie gibt");
    }

    /** One key, and the loop that asks with it. */
    private final class Line implements Loop.Device {
        final String key;
        final Loop loop;
        private final String board;

        Line(String board, String key) {
            this.board = board;
            this.key = key;
            loop = new Loop(this, new Board(board, key), Device.version(HelperService.this), Loop.HOLD);
        }

        @Override
        public long now() {
            return SystemClock.elapsedRealtime();
        }

        @Override
        public boolean online() {
            return network.online;
        }

        @Override
        public String hello() {
            return Device.hello(HelperService.this);
        }

        @Override
        public boolean carryOut(Order order) throws Problem {
            if (order.opens) return open(order);
            leave();
            return false;
        }

        @Override
        public void stayAwake(long time) {
            if (time > 0) awake.acquire(time);
            else awake.release();
        }

        @Override
        public void wakeAt(long time) {
            alarms.setAndAllowWhileIdle(AlarmManager.ELAPSED_REALTIME_WAKEUP, time, alarm());
        }

        @Override
        public void tell(String trouble, String detail) {
            note(trouble == null ? "Verbunden mit " + Invitation.shown(board)
                    : "Nicht verbunden: " + trouble + (detail == null ? "" : " (" + detail + ")"));
            main.post(() -> {
                if (line != this) return;
                HelperService.trouble = trouble;
                connected = trouble == null ? System.currentTimeMillis() : 0;
                changed();
            });
        }

        @Override
        public void note(String line) {
            Device.journal(HelperService.this).add(line);
        }

        @Override
        public void revoked() {
            note("Das Board kennt dieses Gerät nicht mehr");
            try {
                Device.store(HelperService.this).revoke(key);
            } catch (IOException e) {
                note("Der Schlüssel lässt sich nicht löschen: " + e.getMessage());
            }
            main.post(() -> {
                if (line == this) stopSelf();
            });
        }
    }
}
