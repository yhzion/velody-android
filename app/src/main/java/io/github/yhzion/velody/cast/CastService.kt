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
        val grant = current
        // An obsolete start must neither redeem the next grant nor stop its service.
        if (grant != null && (grant.id != intent?.getStringExtra("grant") || grant.service != null)) {
            return START_NOT_STICKY
        }
        grant?.service = this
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
            val data = grant?.data ?: return@runCatching null
            grant.data = null
            getSystemService(MediaProjectionManager::class.java).getMediaProjection(Activity.RESULT_OK, data)
        }.getOrNull()
        if (grant == null) {
            // Stop beat onStartCommand. Android still requires the foreground handshake.
            finish(startId)
        } else {
            grant.ready(projection)
            if (projection == null) end(grant.id)
        }
        return START_NOT_STICKY
    }

    private fun finish(startId: Int? = null) {
        try {
            stopForeground(STOP_FOREGROUND_REMOVE)
        } finally {
            if (startId == null) stopSelf() else stopSelf(startId)
        }
    }

    override fun onDestroy() {
        val grant = current
        if (grant?.service === this) {
            current = null
            grant.ready(null)
        }
        super.onDestroy()
    }

    private class Grant(val id: String, var data: Intent?, val ready: (MediaProjection?) -> Unit) {
        var service: CastService? = null
    }

    companion object {
        private var current: Grant? = null

        internal fun begin(context: Context, id: String, data: Intent, ready: (MediaProjection?) -> Unit) {
            check(current == null)
            current = Grant(id, data, ready)
            checkNotNull(context.startForegroundService(Intent(context, CastService::class.java).putExtra("grant", id)))
        }

        internal fun end(id: String) {
            val grant = current?.takeIf { it.id == id } ?: return
            current = null
            grant.service?.finish()
        }
    }
}
