package io.github.rippelz.rustudio;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Intent;
import android.content.pm.ServiceInfo;
import android.os.Build;
import android.os.IBinder;
import android.os.PowerManager;
import android.os.SystemClock;
import android.util.Log;

/**
 * Low-priority Foreground Service that keeps Rustudio's process out of Android's
 * Cached App Freezer and protects active editor sessions, unsaved place state,
 * and Team Create connections from aggressive background OOM kills when the user
 * switches to another app (Discord, browser, Files, etc.).
 *
 * Automatically stops when the user swipes Rustudio from Recents
 * (`onTaskRemoved` + `android:stopWithTask="true"`), taps the notification's
 * Stop action, or closes the Activity cleanly.
 */
public class KeepAliveService extends Service {
    private static final String TAG = "RustudioKeepAlive";
    private static final String CHANNEL_ID = "rustudio_session_keepalive";
    private static final int NOTIF_ID = 41010;
    public static final String ACTION_STOP = "io.github.rippelz.rustudio.ACTION_STOP_KEEPALIVE";

    private static volatile boolean running = false;
    private static volatile long startingUntil = 0L;
    private PowerManager.WakeLock cpuLock;

    static void markStarting() {
        startingUntil = SystemClock.elapsedRealtime() + 10000L;
    }

    static void clearStarting() {
        startingUntil = 0L;
    }

    static boolean isStarting() {
        return !running && SystemClock.elapsedRealtime() < startingUntil;
    }

    private void acquireCpuLock() {
        if (cpuLock != null && cpuLock.isHeld()) return;
        try {
            PowerManager pm = getSystemService(PowerManager.class);
            if (pm == null) return;
            cpuLock = pm.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "RuStudio:ActiveEditor");
            cpuLock.setReferenceCounted(false);
            cpuLock.acquire();
        } catch (RuntimeException e) {
            Log.w(TAG, "Could not hold CPU during active background work", e);
        }
    }

    private void releaseCpuLock() {
        if (cpuLock != null) {
            if (cpuLock.isHeld()) cpuLock.release();
            cpuLock = null;
        }
    }

    public static boolean isRunning() {
        return running;
    }

    static boolean notificationsAllowed(android.content.Context context) {
        NotificationManager nm = context.getSystemService(NotificationManager.class);
        if (nm == null || !nm.areNotificationsEnabled()) return false;
        NotificationChannel channel = nm.getNotificationChannel(CHANNEL_ID);
        return channel == null || channel.getImportance() != NotificationManager.IMPORTANCE_NONE;
    }

    @Override
    public void onCreate() {
        super.onCreate();
        ensureChannel();
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        if (intent == null || ACTION_STOP.equals(intent.getAction()) || !notificationsAllowed(this)) {
            stopAndCleanup();
            return START_NOT_STICKY;
        }
        try {
            Notification notif = buildNotification();
            if (Build.VERSION.SDK_INT >= 34) {
                startForeground(
                    NOTIF_ID,
                    notif,
                    ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE
                );
            } else {
                startForeground(NOTIF_ID, notif);
            }
            acquireCpuLock();
            running = true;
            clearStarting();
        } catch (Throwable t) {
            Log.w(TAG, "startForeground failed; continuing without FGS keep-alive", t);
            running = false;
            clearStarting();
            releaseCpuLock();
            stopSelf();
        }
        return START_NOT_STICKY;
    }

    @Override
    public void onTaskRemoved(Intent rootIntent) {
        super.onTaskRemoved(rootIntent);
        stopAndCleanup();
    }

    @Override
    public void onDestroy() {
        running = false;
        clearStarting();
        releaseCpuLock();
        super.onDestroy();
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }

    private void stopAndCleanup() {
        running = false;
        clearStarting();
        releaseCpuLock();
        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.N) {
                stopForeground(STOP_FOREGROUND_REMOVE);
            } else {
                @SuppressWarnings("deprecation")
                boolean remove = true;
                stopForeground(remove);
            }
        } catch (Throwable ignored) {
        }
        stopSelf();
    }

    private void ensureChannel() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) {
            return;
        }
        NotificationManager nm = (NotificationManager) getSystemService(NOTIFICATION_SERVICE);
        if (nm == null) {
            return;
        }
        NotificationChannel ch = new NotificationChannel(
            CHANNEL_ID,
            "Active Editor Session",
            NotificationManager.IMPORTANCE_LOW
        );
        ch.setDescription("Keeps Rustudio alive in the background while you switch apps.");
        ch.setShowBadge(false);
        ch.setSound(null, null);
        ch.enableVibration(false);
        ch.enableLights(false);
        nm.createNotificationChannel(ch);
    }

    private Notification buildNotification() {
        Intent resumeIntent = new Intent(this, RustudioActivity.class);
        resumeIntent.addFlags(
            Intent.FLAG_ACTIVITY_SINGLE_TOP
                | Intent.FLAG_ACTIVITY_CLEAR_TOP
                | Intent.FLAG_ACTIVITY_REORDER_TO_FRONT
        );
        int piFlags = PendingIntent.FLAG_UPDATE_CURRENT;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
            piFlags |= PendingIntent.FLAG_IMMUTABLE;
        }
        PendingIntent resumePi = PendingIntent.getActivity(this, 1, resumeIntent, piFlags);

        Intent stopIntent = new Intent(this, KeepAliveService.class);
        stopIntent.setAction(ACTION_STOP);
        PendingIntent stopPi = PendingIntent.getService(this, 2, stopIntent, piFlags);

        Notification.Builder b = (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O)
            ? new Notification.Builder(this, CHANNEL_ID)
            : new Notification.Builder(this);

        int icon = getApplicationInfo().icon;
        if (icon != 0) {
            b.setSmallIcon(icon);
        }
        b.setContentTitle("RuStudio Enhanced is active")
            .setContentText("Background editor active. Stop when done to save battery.")
            .setContentIntent(resumePi)
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setCategory(Notification.CATEGORY_SERVICE);

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            b.setForegroundServiceBehavior(Notification.FOREGROUND_SERVICE_IMMEDIATE);
        }

        Notification.Action stopAction = new Notification.Action.Builder(
            null,
            "Stop background work",
            stopPi
        ).build();
        b.addAction(stopAction);

        return b.build();
    }
}
