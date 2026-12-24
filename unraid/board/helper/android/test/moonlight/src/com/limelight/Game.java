package com.limelight;

import android.app.Activity;
import android.app.PictureInPictureParams;
import android.content.res.Configuration;
import android.os.Bundle;
import android.util.Log;
import android.view.WindowManager;
import android.widget.TextView;

/**
 * The player. Writes down what Android tells it. One stream goes on in a small window when its user
 * leaves, which is what the real one does if somebody has switched that on.
 */
public final class Game extends Activity {
    private String app;

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        app = getIntent().getStringExtra("app");
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        boolean small = app.equals("Small window");
        setPictureInPictureParams(new PictureInPictureParams.Builder().setAutoEnterEnabled(small).build());
        TextView picture = new TextView(this);
        picture.setText("Stream: " + app);
        setContentView(picture);
        note("begins");
    }

    @Override
    protected void onResume() {
        super.onResume();
        note("is in front");
    }

    @Override
    protected void onUserLeaveHint() {
        super.onUserLeaveHint();
        note("is left by its user");
    }

    @Override
    public void onPictureInPictureModeChanged(boolean small, Configuration configuration) {
        super.onPictureInPictureModeChanged(small, configuration);
        note(small ? "is small" : "is not small any more");
    }

    @Override
    protected void onStop() {
        super.onStop();
        // Here the real one closes the connection.
        note("ends");
        finish();
    }

    private void note(String what) {
        Log.i("FakeMoonlight", app + " " + what);
    }
}
