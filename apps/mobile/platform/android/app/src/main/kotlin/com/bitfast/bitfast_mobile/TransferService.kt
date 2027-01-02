package com.bitfast.bitfast_mobile

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import android.os.PowerManager

/**
 * Keeps a running transfer alive while the app is in the background.
 *
 * The sockets, the chunk loop and the hashing all live in Rust, inside this
 * process. Android is free to kill a backgrounded process whenever it needs the
 * memory - and it will, in the middle of a 20 GB upload. A foreground service
 * with an ongoing notification is the only configuration in which the system
 * keeps the process running with the screen off, which is why this exists and
 * why it is not optional for phone-sized transfers.
 *
 * Deliberate choices:
 *
 * * `dataSync` is the correct foreground service type (Android 14 refuses a
 *   start without a declared type, and Play requires a reason for anything
 *   else). The manifest declares it; this class asks for the matching type.
 * * `START_NOT_STICKY`: if the process is killed, Rust's transfer state died
 *   with it. Restarting the service alone would show a notification for a
 *   transfer that no longer exists. The app resumes from the bytes already on
 *   disk on the next launch instead, which is what the resumable design is for.
 * * A partial wake lock is held while the service runs. Without it the CPU can
 *   sleep between chunks and TCP stalls until the next alarm.
 */
class TransferService : Service() {
    companion object {
        const val ACTION_START = "com.bitfast.bitfast_mobile.START"
        const val ACTION_UPDATE = "com.bitfast.bitfast_mobile.UPDATE"
        const val ACTION_STOP = "com.bitfast.bitfast_mobile.STOP"

        const val EXTRA_LABEL = "label"
        const val EXTRA_TRANSFERRED = "transferredBytes"
        const val EXTRA_TOTAL = "totalBytes"

        const val CHANNEL_ID = "bitfast_transfers"
        const val NOTIFICATION_ID = 4701

        /** Ask the system to run [action] as a foreground service. */
        fun send(context: Context, action: String, extras: Map<String, Any?> = emptyMap()) {
            val intent = Intent(context, TransferService::class.java).setAction(action)
            extras.forEach { (key, value) ->
                when (value) {
                    is Int -> intent.putExtra(key, value)
                    is Long -> intent.putExtra(key, value)
                    is String -> intent.putExtra(key, value)
                }
            }
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                context.startForegroundService(intent)
            } else {
                context.startService(intent)
            }
        }
    }

    private var wakeLock: PowerManager.WakeLock? = null

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent == null) {
            stop()
            return START_NOT_STICKY
        }
        when (intent.action) {
            ACTION_START -> start(intent)
            ACTION_UPDATE -> update(intent)
            else -> stop()
        }
        return START_NOT_STICKY
    }

    private fun start(intent: Intent) {
        createChannel()
        acquireWakeLock()
        val label = intent.getStringExtra(EXTRA_LABEL) ?: "Transfer"
        val notification = buildNotification(label, 0L, intent.getLongExtra(EXTRA_TOTAL, 0L))
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            startForeground(NOTIFICATION_ID, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC)
        } else {
            startForeground(NOTIFICATION_ID, notification)
        }
    }

    private fun update(intent: Intent) {
        val notified = intent.getLongExtra(EXTRA_TRANSFERRED, 0L)
        val total = intent.getLongExtra(EXTRA_TOTAL, 0L)
        val label = intent.getStringExtra(EXTRA_LABEL) ?: "Transfer"
        // On Android 13+ without POST_NOTIFICATIONS this throws; the transfer
        // keeps running either way, so the exception must not escape.
        try {
            notificationManager()?.notify(NOTIFICATION_ID, buildNotification(label, notified, total))
        } catch (error: SecurityException) {
            // Hidden notification; nothing to do.
        }
    }

    @Suppress("DEPRECATION")
    private fun stop() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.N) {
            stopForeground(STOP_FOREGROUND_REMOVE)
        } else {
            stopForeground(true)
        }
        releaseWakeLock()
        stopSelf()
    }

    override fun onDestroy() {
        releaseWakeLock()
        super.onDestroy()
    }

    /**
     * The ongoing notification.
     *
     * Progress is scaled to 1000 steps on purpose: `setProgress` takes an `Int`,
     * and a 6 GB transfer overflows one.
     */
    @Suppress("DEPRECATION")
    private fun buildNotification(label: String, notified: Long, total: Long): Notification {
        val known = total > 0L && notified in 0..total
        val percent = if (known) ((notified * 100L) / total).toInt() else -1
        val openApp = PendingIntent.getActivity(
            this,
            0,
            Intent(this, MainActivity::class.java),
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        val builder = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            Notification.Builder(this, CHANNEL_ID)
        } else {
            Notification.Builder(this)
        }
        builder
            .setContentTitle("Bit-Fast")
            .setContentText(if (percent >= 0) "$label · $percent%" else label)
            .setSmallIcon(android.R.drawable.stat_sys_upload)
            .setContentIntent(openApp)
            .setOngoing(true)
            .setOnlyAlertOnce(true)
        if (percent < 0) {
            builder.setProgress(0, 0, true)
        } else {
            builder.setProgress(1000, ((notified * 1000L) / total).toInt(), false)
        }
        return builder.build()
    }

    private fun createChannel() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) {
            return
        }
        val manager = notificationManager() ?: return
        if (manager.getNotificationChannel(CHANNEL_ID) != null) {
            return
        }
        // Low importance: progress, not a conversation. It must not buzz.
        manager.createNotificationChannel(
            NotificationChannel(CHANNEL_ID, "File transfers", NotificationManager.IMPORTANCE_LOW).apply {
                description = "Shown while Bit-Fast is moving a file."
                setShowBadge(false)
            },
        )
    }

    private fun notificationManager(): NotificationManager? =
        getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager

    private fun acquireWakeLock() {
        if (wakeLock?.isHeld == true) {
            return
        }
        val power = getSystemService(Context.POWER_SERVICE) as? PowerManager ?: return
        wakeLock = power.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "Bit-Fast:transfer").apply {
            setReferenceCounted(false)
            acquire(60 * 60 * 1000L)
        }
    }

    private fun releaseWakeLock() {
        val lock = wakeLock ?: return
        wakeLock = null
        if (lock.isHeld) {
            lock.release()
        }
    }
}
