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

    @Synchronized
    fun open() {
        wanted = true
    }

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
            stopForeground(STOP_FOREGROUND_REMOVE)
            releaseWakeLock()
            stopSelf()
            return START_NOT_STICKY
        }
        val listening = intent?.getBooleanExtra(EXTRA_LISTENING, true) ?: true
        val songOn = intent?.getBooleanExtra(EXTRA_SONG, false) ?: false
        val navigating = intent?.getBooleanExtra(EXTRA_WAY, false) ?: false
        val notification = buildNotification(listening, navigating)
        val types = (if (listening) ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE else 0) or
            (if (songOn || navigating) ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK else 0) or
            (if (navigating) ServiceInfo.FOREGROUND_SERVICE_TYPE_LOCATION else 0)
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
        return START_STICKY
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
        val channel = NotificationChannel(CHANNEL_ID, "벨로디 듣기", NotificationManager.IMPORTANCE_LOW)
        channel.description = "벨로디와 대화하거나 노래를 듣는 동안 표시됩니다."
        nm.createNotificationChannel(channel)
    }

    /** [listening]: a conversation is open; his microphone may be muted while she answers. */
    private fun buildNotification(listening: Boolean, navigating: Boolean): Notification {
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
            "중지",
            stopPending,
        ).build()
        return Notification.Builder(this, CHANNEL_ID)
            .setSmallIcon(R.drawable.ic_velody_notify)
            .setContentTitle(if (navigating) "벨로디가 길을 안내하고 있어요" else if (listening) "벨로디와 대화 중이에요" else "벨로디가 노래를 들려주고 있어요")
            .setContentText(if (navigating) "앱을 열면 지도가 보여요" else if (listening) "앱에서 마이크를 켜거나 음소거할 수 있어요" else "앱 화면을 누르고 있으면 말할 수 있어요")
            .setContentIntent(openPending)
            .setOngoing(true)
            .addAction(stopAction)
            .build()
    }

    companion object {
        private val gate = ServiceGate()

        /** Again with another purpose, it changes to that one. */
        fun start(context: Context, listening: Boolean, songOn: Boolean, navigating: Boolean) {
            gate.open()
            context.startForegroundService(
                Intent(context, VelodyService::class.java).setAction(ACTION_START)
                    .putExtra(EXTRA_LISTENING, listening).putExtra(EXTRA_SONG, songOn).putExtra(EXTRA_WAY, navigating),
            )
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
