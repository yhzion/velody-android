package io.github.yhzion.velody.cast

import android.app.*
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.media.projection.MediaProjection
import android.media.projection.MediaProjectionManager
import android.os.IBinder
import io.github.yhzion.velody.R

/** Independent of the voice service: a completed utterance must never end the projection. */
class CastService : Service() {
    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val id = intent?.getLongExtra("grant", -1) ?: -1
        val grant = pending?.takeIf { id == serial }
        val projection = runCatching {
            val channel = "velody_projection"
            getSystemService(NotificationManager::class.java).createNotificationChannel(
                NotificationChannel(channel, "Velody screen casting", NotificationManager.IMPORTANCE_LOW)
            )
            val notice = Notification.Builder(this, channel)
                .setSmallIcon(R.drawable.ic_velody_notify)
                .setContentTitle("Sharing Velody's screen and audio")
                .setOngoing(true).build()
            startForeground(6823, notice, ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PROJECTION)
            if (grant == null) null
            else getSystemService(MediaProjectionManager::class.java)
                .getMediaProjection(Activity.RESULT_OK, grant.first)
        }.getOrNull()
        if (grant != null) {
            pending = null
            grant.second(projection)
        }
        if (projection == null) stopSelf(startId)
        return START_NOT_STICKY
    }

    companion object {
        private var serial = 0L
        private var pending: Pair<Intent, (MediaProjection?) -> Unit>? = null

        internal fun begin(context: Context, data: Intent, ready: (MediaProjection?) -> Unit) {
            pending = data to ready
            context.startForegroundService(Intent(context, CastService::class.java).putExtra("grant", ++serial))
        }

        internal fun end(context: Context) {
            val started = pending == null
            pending = null
            if (started) context.stopService(Intent(context, CastService::class.java))
        }
    }
}
