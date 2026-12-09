package io.github.reutertu3.oxidefpv;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.content.pm.ServiceInfo;
import android.os.Build;
import android.os.IBinder;
import android.os.PowerManager;

/**
 * Keeps the process and the processor running while an adapter is open: the link, the alarms and a recording
 * continue when the screen goes off or another app is in front. The Rust threads do the work; this service only
 * holds the foreground state and a partial wake lock.
 */
public final class LinkService extends Service {
    private static final String CHANNEL = "link";
    private static final int ID = 1;
    private PowerManager.WakeLock wakeLock;

    static void start(Context context) {
        try {
            context.startForegroundService(new Intent(context, LinkService.class));
        } catch (RuntimeException e) {
            // Android 12+ refuses a start from the background; the activity starts it again when it is in front.
            android.util.Log.w("oxidefpv", "link service: " + e);
        }
    }

    static void stop(Context context) {
        context.stopService(new Intent(context, LinkService.class));
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        NotificationManager nm = getSystemService(NotificationManager.class);
        nm.createNotificationChannel(
                new NotificationChannel(CHANNEL, "Video link", NotificationManager.IMPORTANCE_LOW));
        PendingIntent open = PendingIntent.getActivity(this, 0,
                new Intent(this, MainActivity.class).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP),
                PendingIntent.FLAG_IMMUTABLE);
        Notification n = new Notification.Builder(this, CHANNEL)
                .setSmallIcon(android.R.drawable.stat_sys_download)
                .setContentTitle("OxideFPV")
                .setContentText("The adapter receives the camera.")
                .setContentIntent(open)
                .setOngoing(true)
                .build();
        try {
            if (Build.VERSION.SDK_INT >= 29) {
                startForeground(ID, n, ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE);
            } else {
                startForeground(ID, n);
            }
        } catch (RuntimeException e) {
            android.util.Log.w("oxidefpv", "foreground: " + e);
            stopSelf();
            return START_NOT_STICKY;
        }
        if (wakeLock == null) {
            PowerManager pm = getSystemService(PowerManager.class);
            wakeLock = pm.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "oxidefpv:link");
            wakeLock.setReferenceCounted(false);
            wakeLock.acquire();
        }
        return START_NOT_STICKY;
    }

    @Override
    public void onDestroy() {
        if (wakeLock != null) wakeLock.release();
        wakeLock = null;
        super.onDestroy();
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }
}
