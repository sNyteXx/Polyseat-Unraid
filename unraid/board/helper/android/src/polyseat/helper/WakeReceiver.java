package polyseat.helper;

import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;

/** Gets the service going after a restart of the device, after an update, and when it is time. */
public final class WakeReceiver extends BroadcastReceiver {
    @Override
    public void onReceive(Context context, Intent intent) {
        HelperService.wake(context);
    }
}
