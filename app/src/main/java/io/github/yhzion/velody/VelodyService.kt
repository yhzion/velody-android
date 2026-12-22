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
import android.os.Build
import android.os.IBinder
import android.os.PowerManager
import android.util.Log
import io.github.yhzion.velody.voice.VoiceController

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
        // A conversation gets the microphone type; while idle the service keeps the connection alive without it.
        val mic = intent?.getBooleanExtra(EXTRA_MIC, false) ?: false
        try {
            val notification = buildNotification(mic)
            if (Build.VERSION.SDK_INT >= 34) {
                val type = if (mic) ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE else ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE
                startForeground(NOTIF_ID, notification, type)
            } else if (Build.VERSION.SDK_INT >= 29 && mic) {
                startForeground(NOTIF_ID, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE)
            } else {
                startForeground(NOTIF_ID, notification)
            }
        } catch (e: Exception) {
            Log.w(TAG, "startForeground failed", e)
            releaseWakeLock()
            stopSelf()
            return START_NOT_STICKY
        }
        acquireWakeLock()
        return START_STICKY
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
        // The 1.0.6 channel said Velody was listening; it only listens during a conversation now.
        nm.deleteNotificationChannel(LEGACY_CHANNEL_ID)
        val channel = NotificationChannel(CHANNEL_ID, "벨로디 상태", NotificationManager.IMPORTANCE_LOW)
        channel.description = "벨로디가 연결되어 있는 동안 표시됩니다."
        nm.createNotificationChannel(channel)
    }

    private fun buildNotification(mic: Boolean): Notification {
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
            .setContentTitle(if (mic) "벨로디가 듣고 있어요" else "벨로디가 연결되어 있어요")
            .setContentText(if (mic) "오브를 누르면 대화를 멈춥니다" else "대화는 벨로디를 열고 오브를 눌러 시작합니다")
            .setContentIntent(openPending)
            .setOngoing(true)
            .addAction(stopAction)
            .build()
    }

    companion object {
        const val ACTION_START = "io.github.yhzion.velody.START"
        const val ACTION_STOP = "io.github.yhzion.velody.STOP"
        const val EXTRA_MIC = "mic"
        private const val TAG = "VelodyService"
        private const val CHANNEL_ID = "velody_status"
        private const val LEGACY_CHANNEL_ID = "velody_listening"
        private const val NOTIF_ID = 1001
    }
}
