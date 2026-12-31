package io.github.yhzion.velody

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.graphics.drawable.Icon
import android.os.IBinder
import android.os.PowerManager
import android.util.Log
import io.github.yhzion.velody.voice.VoiceController

/**
 * Whether the service is to run. The system ends the app when a service it is still starting is stopped
 * before it has shown its notification, so one called off that early is let in and leaves by itself.
 */
class ServiceGate {
    private var wanted = false
    private var shown = false

    /** A start is on its way, and until it has come nothing is stopped from outside. Returns whether the service was there already. */
    @Synchronized
    fun open(): Boolean {
        val wasShown = shown
        wanted = true
        shown = false
        return wasShown
    }

    /** The system did not take the start that [open] was for. */
    @Synchronized
    fun refused(wasShown: Boolean) {
        shown = wasShown
    }

    @Synchronized
    fun isWanted() = wanted

    /** Returns whether the service can be stopped from outside now. */
    @Synchronized
    fun close(): Boolean {
        wanted = false
        return shown.also { shown = false }
    }

    /** The service shows its notification. Returns whether it is still wanted. */
    @Synchronized
    fun enter(): Boolean {
        shown = wanted
        return wanted
    }
}

class VelodyService : Service() {
    private var wakeLock: PowerManager.WakeLock? = null

    override fun onCreate() {
        super.onCreate()
        createChannel()
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == ACTION_STOP) {
            (VelodyRuntime.controller(applicationContext) as? VoiceController)?.stopFromService()
            // An Android task goes on without his microphone and music. The start that says so is on its way.
            if (gate.isWanted()) return START_NOT_STICKY
            stopForeground(STOP_FOREGROUND_REMOVE)
            releaseWakeLock()
            stopSelf(startId) // a start that was called off meanwhile leaves by itself
            return START_NOT_STICKY
        }
        val listening = intent?.getBooleanExtra(EXTRA_LISTENING, true) ?: true
        val songOn = intent?.getBooleanExtra(EXTRA_SONG, false) ?: false
        val navigating = intent?.getBooleanExtra(EXTRA_WAY, false) ?: false
        val following = !listening && !songOn && !navigating // only an Android task keeps it here
        val notification = buildNotification(listening, navigating, following)
        val types = (if (listening) ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE else 0) or
            (if (songOn || navigating) ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK else 0) or
            (if (navigating) ServiceInfo.FOREGROUND_SERVICE_TYPE_LOCATION else 0) or
            (if (following) ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC else 0)
        // Android lets no microphone be opened from the background. On a way the rest goes on without it: she still says the turns.
        if (!show(notification, types) && !(navigating && listening && show(notification, types and ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE.inv()))) {
            releaseWakeLock()
            stopSelf()
            return START_NOT_STICKY
        }
        if (!gate.enter()) {
            stopForeground(STOP_FOREGROUND_REMOVE)
            stopSelf(startId) // a newer start is already on its way otherwise
            return START_NOT_STICKY
        }
        acquireWakeLock()
        return if (following) START_NOT_STICKY else START_STICKY // the task is gone with the app
    }

    private fun show(notification: Notification, types: Int): Boolean = try {
        startForeground(NOTIF_ID, notification, types)
        true
    } catch (e: Exception) {
        Log.w(TAG, "startForeground failed", e)
        false
    }

    override fun onDestroy() {
        releaseWakeLock()
        super.onDestroy()
    }

    override fun onBind(intent: Intent?): IBinder? = null

    private fun acquireWakeLock() {
        if (wakeLock?.isHeld == true) return
        try {
            val pm = getSystemService(Context.POWER_SERVICE) as PowerManager
            wakeLock = pm.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "velody:stream").apply {
                setReferenceCounted(false)
                acquire()
            }
        } catch (e: Exception) {
            Log.w(TAG, "wake lock failed", e)
        }
    }

    private fun releaseWakeLock() {
        val lock = wakeLock
        wakeLock = null
        try {
            if (lock?.isHeld == true) lock.release()
        } catch (_: Exception) {
        }
    }

    private fun createChannel() {
        val nm = getSystemService(NotificationManager::class.java)
        val channel = NotificationChannel(CHANNEL_ID, "Velody listening", NotificationManager.IMPORTANCE_LOW)
        channel.description = "Shown while you talk to Velody or listen to music."
        nm.createNotificationChannel(channel)
    }

    /** [listening]: a conversation is open; his microphone may be muted while she answers. [following]: a task is stopped in the app, where it is seen. */
    private fun buildNotification(listening: Boolean, navigating: Boolean, following: Boolean): Notification {
        val openIntent = Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP)
        val openPending = PendingIntent.getActivity(
            this,
            0,
            openIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        val stopIntent = Intent(this, VelodyService::class.java).setAction(ACTION_STOP)
        val stopPending = PendingIntent.getService(
            this,
            1,
            stopIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        val stopAction = Notification.Action.Builder(
            Icon.createWithResource(this, R.drawable.ic_velody_notify),
            "Stop",
            stopPending,
        ).build()
        val (title, text) = when {
            navigating -> "Velody is navigating" to "Open the app to see the map"
            listening -> "Talking with Velody" to "Turn on or mute the microphone in the app"
            following -> "Velody is following an Android task" to "Open the app to see how it goes"
            else -> "Velody is playing music" to "Touch and hold the screen in the app to talk"
        }
        return Notification.Builder(this, CHANNEL_ID)
            .setSmallIcon(R.drawable.ic_velody_notify)
            .setContentTitle(title)
            .setContentText(text)
            .setContentIntent(openPending)
            .setOngoing(true)
            .apply { if (!following) addAction(stopAction) }
            .build()
    }

    companion object {
        private val gate = ServiceGate()

        /** Again with another purpose, it changes to that one. With none of the three it follows an Android task. */
        fun start(context: Context, listening: Boolean, songOn: Boolean, navigating: Boolean) {
            val wasShown = gate.open()
            try {
                context.startForegroundService(
                    Intent(context, VelodyService::class.java).setAction(ACTION_START)
                        .putExtra(EXTRA_LISTENING, listening).putExtra(EXTRA_SONG, songOn).putExtra(EXTRA_WAY, navigating),
                )
            } catch (e: Exception) {
                gate.refused(wasShown)
                throw e
            }
        }

        fun stop(context: Context) {
            if (gate.close()) context.stopService(Intent(context, VelodyService::class.java))
        }

        private const val ACTION_START = "io.github.yhzion.velody.START"
        private const val EXTRA_LISTENING = "listening"
        private const val EXTRA_SONG = "song"
        private const val EXTRA_WAY = "way"
        private const val ACTION_STOP = "io.github.yhzion.velody.STOP"
        private const val TAG = "VelodyService"
        private const val CHANNEL_ID = "velody_listening"
        private const val NOTIF_ID = 1001
    }
}
