package io.github.yhzion.velody.eyes

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.ImageFormat
import android.hardware.camera2.CameraCaptureSession
import android.hardware.camera2.CameraCharacteristics
import android.hardware.camera2.CameraDevice
import android.hardware.camera2.CameraManager
import android.hardware.camera2.CaptureRequest
import android.hardware.camera2.params.OutputConfiguration
import android.hardware.camera2.params.SessionConfiguration
import android.media.ImageReader
import android.os.Handler
import android.os.HandlerThread
import android.os.SystemClock
import android.util.Log
import android.util.Range
import android.util.Size
import io.github.yhzion.velody.voice.VoiceEndpoint
import java.nio.ByteBuffer
import java.util.concurrent.TimeUnit
import kotlin.math.min
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import okio.ByteString.Companion.toByteString
import org.json.JSONObject

/** A frame as the stage reads it (backend/stage/eyes.py): the length of the head, the head, the picture. */
internal fun eyeFrame(focal: Float, turn: Int, jpeg: ByteArray): ByteArray {
    val head = JSONObject().put("focal", focal.toDouble()).put("turn", turn).toString().toByteArray()
    return ByteBuffer.allocate(4 + head.size + jpeg.size).putInt(head.size).put(head).put(jpeg).array()
}

/** Degrees a picture of the back camera must be turned clockwise to stand upright, with the screen turned by [display] degrees. */
internal fun uprightTurn(sensor: Int, display: Int): Int = (sensor - display + 360) % 360

/** The focal length in pixels of a picture of [width] x [height] cut from the middle of a sensor of [sensorWidth] x [sensorHeight] mm. */
internal fun focalPixels(focalMm: Float, sensorWidth: Float, sensorHeight: Float, width: Int, height: Int): Float =
    focalMm * width / min(sensorWidth, sensorHeight * width / height)

/**
 * The back camera looking at the road while he is on a way (#349): about six pictures a second to the stage, which tells the page
 * what stands on the road. Nothing is shown or kept on the phone. It runs only while the app is in front.
 */
internal class RoadCamera(private val context: Context, private val url: String, private val screenDegrees: () -> Int) {
    private val thread = HandlerThread("velody-road").apply { start() }
    private val handler = Handler(thread.looper)
    private var device: CameraDevice? = null
    private var reader: ImageReader? = null
    @Volatile private var socket: WebSocket? = null
    @Volatile private var stopped = false
    private var failures = 0
    private var sentAt = 0L

    fun start() = handler.post {
        connect()
        open()
    }

    fun stop() {
        handler.post {
            stopped = true
            device?.close()
            reader?.close()
            socket?.close(1000, null)
            thread.quitSafely()
        }
    }

    private fun connect() {
        if (stopped) return
        socket = client.newWebSocket(
            Request.Builder().url(url).build(),
            object : WebSocketListener() {
                override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) = lost()
                override fun onClosed(webSocket: WebSocket, code: Int, reason: String) = lost()
                private fun lost() {
                    handler.post {
                        socket = null
                        if (!stopped) handler.postDelayed(::connect, VoiceEndpoint.backoffMs(failures++))
                    }
                }
            },
        )
    }

    @SuppressLint("MissingPermission") // asked for before it is started
    private fun open() {
        try {
            val manager = context.getSystemService(CameraManager::class.java)
            val id = manager.cameraIdList.firstOrNull {
                manager.getCameraCharacteristics(it).get(CameraCharacteristics.LENS_FACING) == CameraCharacteristics.LENS_FACING_BACK
            } ?: return
            val about = manager.getCameraCharacteristics(id)
            val sizes = about.get(CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP)?.getOutputSizes(ImageFormat.JPEG) ?: return
            // The smallest picture that is wide enough, of the sensor's own shape where there is one.
            val wide = sizes.filter { it.width >= WIDTH }
            val size: Size = wide.filter { it.width * 3 == it.height * 4 }.minByOrNull { it.width } ?: wide.minByOrNull { it.width } ?: return
            val sensor = about.get(CameraCharacteristics.SENSOR_INFO_PHYSICAL_SIZE) ?: return
            val lens = about.get(CameraCharacteristics.LENS_INFO_AVAILABLE_FOCAL_LENGTHS)?.firstOrNull() ?: return
            val focal = focalPixels(lens, sensor.width, sensor.height, size.width, size.height)
            val mounted = about.get(CameraCharacteristics.SENSOR_ORIENTATION) ?: 90
            val pictures = ImageReader.newInstance(size.width, size.height, ImageFormat.JPEG, 2)
            reader = pictures
            pictures.setOnImageAvailableListener({ source -> send(source, focal, mounted) }, handler)
            manager.openCamera(
                id,
                object : CameraDevice.StateCallback() {
                    override fun onOpened(camera: CameraDevice) = watch(camera, pictures)
                    override fun onDisconnected(camera: CameraDevice) = camera.close()
                    override fun onError(camera: CameraDevice, error: Int) = camera.close()
                },
                handler,
            )
        } catch (e: Exception) {
            Log.w(TAG, "no camera", e)
        }
    }

    private fun watch(camera: CameraDevice, pictures: ImageReader) {
        if (stopped) return camera.close()
        device = camera
        try {
            val request = camera.createCaptureRequest(CameraDevice.TEMPLATE_PREVIEW).apply {
                addTarget(pictures.surface)
                set(CaptureRequest.CONTROL_AF_MODE, CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_PICTURE)
                set(CaptureRequest.CONTROL_AE_TARGET_FPS_RANGE, Range(7, 15)) // little light work for the battery
                set(CaptureRequest.JPEG_QUALITY, 60.toByte())
            }.build()
            camera.createCaptureSession(
                SessionConfiguration(
                    SessionConfiguration.SESSION_REGULAR,
                    listOf(OutputConfiguration(pictures.surface)),
                    { handler.post(it) },
                    object : CameraCaptureSession.StateCallback() {
                        override fun onConfigured(session: CameraCaptureSession) {
                            if (!stopped) runCatching { session.setRepeatingRequest(request, null, handler) }
                        }
                        override fun onConfigureFailed(session: CameraCaptureSession) = Unit
                    },
                ),
            )
        } catch (e: Exception) {
            Log.w(TAG, "the camera does not look", e)
        }
    }

    private fun send(source: ImageReader, focal: Float, mounted: Int) {
        val image = runCatching { source.acquireLatestImage() }.getOrNull() ?: return
        image.use {
            val now = SystemClock.elapsedRealtime()
            val link = socket ?: return
            // A line that is slow gets fewer pictures, never old ones.
            if (now - sentAt < EVERY_MS || link.queueSize() > WAITING) return
            sentAt = now
            val data = it.planes[0].buffer
            val jpeg = ByteArray(data.remaining()).also(data::get)
            if (link.send(eyeFrame(focal, uprightTurn(mounted, screenDegrees()), jpeg).toByteString())) failures = 0
        }
    }

    private companion object {
        const val TAG = "RoadCamera"
        const val WIDTH = 640
        const val EVERY_MS = 160L
        const val WAITING = 200_000L // bytes that have not left yet
        val client: OkHttpClient = OkHttpClient.Builder().followRedirects(false).pingInterval(5, TimeUnit.SECONDS).build()
    }
}
