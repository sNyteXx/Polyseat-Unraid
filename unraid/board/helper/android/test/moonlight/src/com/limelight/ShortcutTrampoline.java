package com.limelight;

import android.app.Activity;
import android.content.Intent;
import android.os.Bundle;
import android.os.Handler;
import android.util.Log;

/** The way into Moonlight from outside. It looks for the host first, and that takes a moment. */
public final class ShortcutTrampoline extends Activity {
    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        String host = getIntent().getStringExtra("UUID");
        // Like the real one: a text that has to be a number.
        int id = Integer.parseInt(getIntent().getStringExtra("AppId"));
        String app = getIntent().getStringExtra("AppName");
        Log.i("FakeMoonlight", "asked " + host + " " + id + " " + app);
        new Handler(getMainLooper()).postDelayed(() -> {
            if (isFinishing()) return;
            finish();
            startActivity(new Intent(this, Game.class).putExtra("app", app));
        }, 500);
    }
}
