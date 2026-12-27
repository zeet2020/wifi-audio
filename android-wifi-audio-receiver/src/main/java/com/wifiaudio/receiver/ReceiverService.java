package com.wifiaudio.receiver;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.net.nsd.NsdManager;
import android.net.nsd.NsdServiceInfo;
import android.net.wifi.WifiManager;
import android.os.Build;
import android.os.IBinder;
import android.os.PowerManager;
import android.widget.Toast;

/** Keeps playing with the screen off. */
public class ReceiverService extends Service {
    static final String BUFFER_MS = "bufferMs", CHANNEL = "channel", EQ = "eq"; // settings
    static final String STOP = "stop", MUTE = "mute"; // actions

    /** Not a saved setting: starting again always makes sound. */
    static volatile boolean muted;

    /** Name the PC lists us under, null while not announced. */
    static volatile String announcedAs;

    private PowerManager.WakeLock cpu;
    private WifiManager.WifiLock wifi;
    private WifiManager.MulticastLock multicast;

    private final NsdManager.RegistrationListener announcement = new NsdManager.RegistrationListener() {
        @Override public void onServiceRegistered(NsdServiceInfo info) {
            announcedAs = info.getServiceName(); // Android renames us if the name is taken
        }
        @Override public void onRegistrationFailed(NsdServiceInfo info, int error) {}
        @Override public void onServiceUnregistered(NsdServiceInfo info) {}
        @Override public void onUnregistrationFailed(NsdServiceInfo info, int error) {}
    };

    static SharedPreferences settings(Context context) {
        return context.getSharedPreferences("MainActivity", MODE_PRIVATE); // where 0.2 kept the buffer length
    }

    private static void setMuted(boolean on) {
        muted = on;
        Native.setMuted(on);
    }

    /** Shows the current mute state in the notification. */
    private void updateNotification() {
        getSystemService(NotificationManager.class).notify(1, notification());
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int id) {
        String action = intent.getAction();
        if (STOP.equals(action) || MUTE.equals(action) && cpu == null) {
            stopSelf();
            return START_NOT_STICKY;
        }
        if (MUTE.equals(action)) {
            setMuted(!muted);
            updateNotification();
            return START_NOT_STICKY;
        }
        boolean first = cpu == null;
        if (first) {
            setMuted(false);
            SharedPreferences settings = settings(this);
            Native.setChannel(settings.getInt(CHANNEL, 0));
            for (int band = 0; Native.eqHz(band) > 0; band++) {
                Native.setEq(band, settings.getInt(EQ + band, 0));
            }
        }
        startForeground(1, notification());
        int error = Native.start(Native.PORT, settings(this).getInt(BUFFER_MS, 60));
        if (error != 0) {
            Toast.makeText(this, error == 1 ? getString(R.string.error_port, Native.PORT) : getString(R.string.error_output),
                    Toast.LENGTH_LONG).show();
            stopSelf();
            return START_NOT_STICKY;
        }
        if (first) {
            cpu = getSystemService(PowerManager.class).newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "wifiaudio:play");
            cpu.acquire();
            // Without this the wifi chip naps and packets arrive in clumps.
            WifiManager manager = getSystemService(WifiManager.class);
            wifi = manager.createWifiLock(WifiManager.WIFI_MODE_FULL_HIGH_PERF, "wifiaudio");
            wifi.acquire();
            // Without this the PC's discovery queries are filtered out while the screen
            // is off, and we would vanish from its output list mid-song.
            multicast = manager.createMulticastLock("wifiaudio");
            multicast.acquire();

            NsdServiceInfo info = new NsdServiceInfo();
            info.setServiceName(Build.MODEL);
            info.setServiceType("_wifi-audio._udp");
            info.setPort(Native.PORT);
            getSystemService(NsdManager.class).registerService(info, NsdManager.PROTOCOL_DNS_SD, announcement);
        }
        return START_NOT_STICKY;
    }

    private Notification notification() {
        getSystemService(NotificationManager.class).createNotificationChannel(
                new NotificationChannel("play", getString(R.string.notification_channel), NotificationManager.IMPORTANCE_LOW));
        PendingIntent open = PendingIntent.getActivity(this, 0,
                new Intent(this, MainActivity.class), PendingIntent.FLAG_IMMUTABLE);
        return new Notification.Builder(this, "play")
                .setSmallIcon(R.drawable.ic_receiver)
                .setContentTitle(getString(R.string.notification_title))
                .setContentText(muted ? getString(R.string.notification_muted) : null)
                .setContentIntent(open)
                .addAction(button(muted ? R.string.unmute : R.string.mute, MUTE))
                .addAction(button(R.string.stop, STOP))
                .setOngoing(true)
                .build();
    }

    private Notification.Action button(int label, String action) {
        PendingIntent intent = PendingIntent.getService(this, 0,
                new Intent(this, ReceiverService.class).setAction(action), PendingIntent.FLAG_IMMUTABLE);
        return new Notification.Action.Builder(null, getString(label), intent).build();
    }

    @Override
    public void onDestroy() {
        Native.stop();
        announcedAs = null;
        if (cpu != null) {
            getSystemService(NsdManager.class).unregisterService(announcement);
            multicast.release();
            cpu.release();
            wifi.release();
        }
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }
}
