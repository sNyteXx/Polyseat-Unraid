package polyseat.helper;

import android.app.Activity;
import android.app.KeyguardManager;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.view.Gravity;
import android.view.WindowManager;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.TextView;

/**
 * Lies between whatever the device shows and Moonlight. That it comes to the front switches on the
 * screen, and ends a stream that was there: its player is out of sight then, and that is when
 * Moonlight closes the connection. From here the keyguard can be asked to go, too.
 */
public final class OpenActivity extends Activity {
    /**
     * Until an earlier stream has ended. Two at once would get in each other's way, and the other
     * Moonlight would go on behind this one, where nobody sees it.
     */
    private static final long SETTLE = 1200;
    /** Until Moonlight is in front. Android does not say if it never gets there. */
    private static final long APPEAR = 6000;

    private static OpenActivity current;

    private final Handler handler = new Handler(Looper.getMainLooper());
    private final Look look = new Look(this);
    private KeyguardManager keyguard;
    private Opening opening;
    private boolean visible;
    /** It says that somebody has to unlock the device. */
    private boolean locked;
    /** Moonlight was started, and this page is only waiting to be covered by it. */
    private boolean started;

    /** Takes the page away, if it still waits for somebody. */
    static void dismiss() {
        new Handler(Looper.getMainLooper()).post(() -> {
            if (current != null) current.finish();
        });
    }

    private final BroadcastReceiver unlocked = new BroadcastReceiver() {
        @Override
        public void onReceive(Context context, Intent intent) {
            step();
        }
    };

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        current = this;
        keyguard = getSystemService(KeyguardManager.class);
        registerReceiver(unlocked, new IntentFilter(Intent.ACTION_USER_PRESENT), RECEIVER_NOT_EXPORTED);
        begin();
    }

    /** Another order, while this one still waits. */
    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        setTurnScreenOn(true);
        begin();
        if (visible) step();
    }

    @Override
    protected void onResume() {
        super.onResume();
        visible = true;
        handler.postDelayed(this::step, opening != null && opening.inUse ? SETTLE : 0);
    }

    @Override
    protected void onPause() {
        visible = false;
        if (started) opening.done();
        super.onPause();
    }

    @Override
    protected void onStop() {
        super.onStop();
        // Not earlier, or what was there before would show up for a moment.
        if (started) finish();
    }

    @Override
    protected void onDestroy() {
        if (current == this) current = null;
        handler.removeCallbacksAndMessages(null);
        unregisterReceiver(unlocked);
        if (opening != null && isFinishing()) opening.failed("Auf dem Gerät wollte jemand etwas anderes");
        super.onDestroy();
    }

    private void begin() {
        handler.removeCallbacksAndMessages(null);
        started = false;
        locked = false;
        opening = Opening.latest();
        // It came too late. That can happen when the device falls asleep in between.
        if (opening == null) {
            finish();
            return;
        }
        show("Gleich ist " + opening.order.app + " da", false);
        handler.postDelayed(this::giveUp, opening.end - SystemClock.elapsedRealtime());
    }

    /** Does what is next, and can be called whenever something has changed. */
    private void step() {
        if (opening == null || !opening.isOpen() || started || isFinishing()) return;
        if (SystemClock.elapsedRealtime() >= opening.end) {
            giveUp();
        } else if (keyguard.isDeviceLocked()) {
            opening.locked();
            if (!locked) show("Entsperren, dann geht das Bild auf", true);
            locked = true;
        } else if (keyguard.isKeyguardLocked()) {
            unlock();
        } else {
            open();
        }
    }

    /** Asks the keyguard to go. With a PIN or a pattern it asks for that first. */
    private void unlock() {
        keyguard.requestDismissKeyguard(this, new KeyguardManager.KeyguardDismissCallback() {
            @Override
            public void onDismissSucceeded() {
                open();
            }

            @Override
            public void onDismissError() {
                // It was not ready yet, or not there any more.
                handler.postDelayed(OpenActivity.this::step, 500);
            }
        });
    }

    private void open() {
        if (!opening.isOpen() || started) return;
        started = true;
        Intent intent = new Intent(Intent.ACTION_VIEW)
                .setClassName(opening.moonlight, "com.limelight.ShortcutTrampoline")
                .putExtra("UUID", opening.order.uuid)
                // Moonlight reads a text and makes a number of it.
                .putExtra("AppId", String.valueOf(opening.order.appId))
                // Only a label, because there is a number.
                .putExtra("AppName", opening.order.app)
                // If a Moonlight is still there, it would only come to the front, with what it was
                // asked the last time. Clearing its task is what makes it listen.
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_CLEAR_TASK);
        try {
            startActivity(intent);
        } catch (RuntimeException e) {
            fail("Dieses Moonlight lässt sich nicht von außen öffnen");
            return;
        }
        handler.postDelayed(() -> fail("Moonlight kommt nicht nach vorn"), APPEAR);
    }

    private void giveUp() {
        fail("Niemand hat das Gerät entsperrt");
    }

    private void fail(String problem) {
        // The board has its answer already.
        if (locked && opening.isOpen()) Device.journal(this).add(opening.order + ": " + problem);
        opening.failed(problem);
        finish();
    }

    private void show(String text, boolean button) {
        LinearLayout column = look.column();
        column.setGravity(Gravity.CENTER_HORIZONTAL);
        TextView title = look.title(text);
        title.setGravity(Gravity.CENTER);
        look.add(column, title, 0);
        FrameLayout page = new FrameLayout(this);
        look.clear(page, 24);
        page.addView(column, new FrameLayout.LayoutParams(FrameLayout.LayoutParams.MATCH_PARENT,
                FrameLayout.LayoutParams.WRAP_CONTENT, Gravity.CENTER));
        if (button) {
            look.add(column, look.pill("Entsperren", this::unlock), 28);
            page.setOnClickListener(view -> unlock());
            getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        } else {
            getWindow().clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        }
        setContentView(page);
    }
}
