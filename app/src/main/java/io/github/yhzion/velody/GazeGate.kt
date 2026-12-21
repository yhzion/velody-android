package io.github.yhzion.velody

import android.content.Context
import android.graphics.Bitmap
import android.graphics.Matrix
import android.util.Log
import androidx.camera.core.ImageAnalysis
import androidx.camera.core.ImageProxy
import org.tensorflow.lite.Interpreter
import org.tensorflow.lite.nnapi.NnApiDelegate
import java.io.FileInputStream
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.nio.MappedByteBuffer
import java.nio.channels.FileChannel
import kotlin.math.abs
import kotlin.math.atan2
import kotlin.math.min
import kotlin.math.sqrt

/** Lightweight MediaPipe face-mesh gaze estimator; NNAPI (Hexagon) is attempted first. */
class GazeAnalyzer(
    private val context: Context,
    private val onResult: (GazeState) -> Unit,
) : ImageAnalysis.Analyzer {
    private var interpreter: Interpreter? = null
    private var nnapi: NnApiDelegate? = null
    private var accelerator = "cpu"
    private var lastTs = 0L
    private var lastMouthOpen = 0f
    private var lipMotionUntil = 0L
    private val input = ByteBuffer.allocateDirect(1 * 192 * 192 * 3 * 4).order(ByteOrder.nativeOrder())
    private val output = Array(1) { Array(1) { Array(1) { FloatArray(1404) } } }

    init {
        try {
            val model = loadModel()
            try {
                val delegate = NnApiDelegate()
                val options = Interpreter.Options().setNumThreads(4)
                options.addDelegate(delegate)
                interpreter = Interpreter(model, options)
                nnapi = delegate
                accelerator = "nnapi"
            } catch (e: Throwable) {
                Log.w(TAG, "NNAPI delegate unavailable, using CPU", e)
                val options = Interpreter.Options().setNumThreads(4)
                interpreter = Interpreter(model, options)
                accelerator = "cpu"
            }
        } catch (e: Exception) {
            Log.e(TAG, "gaze model init failed", e)
        }
    }

    override fun analyze(image: ImageProxy) {
        val now = System.currentTimeMillis()
        if (now - lastTs < 200) {
            image.close()
            return
        }
        lastTs = now
        try {
            val bitmap = image.toBitmap()
            val rotated = rotate(bitmap, image.imageInfo.rotationDegrees)
            val scaled = Bitmap.createScaledBitmap(rotated, 192, 192, true)
            onResult(estimate(scaled))
        } catch (e: Exception) {
            onResult(GazeState(looking = false, confidence = 0f, accelerator = accelerator, error = e.message))
        } finally {
            image.close()
        }
    }

    private fun estimate(bitmap: Bitmap): GazeState {
        val interp =
            interpreter ?: return GazeState(looking = false, accelerator = accelerator, error = "model not loaded")
        input.rewind()
        val pixels = IntArray(192 * 192)
        bitmap.getPixels(pixels, 0, 192, 0, 0, 192, 192)
        for (p in pixels) {
            input.putFloat(((p shr 16) and 0xff) / 255f)
            input.putFloat(((p shr 8) and 0xff) / 255f)
            input.putFloat((p and 0xff) / 255f)
        }
        input.rewind()
        interp.run(input, output)
        val flat = output[0][0][0]
        fun p(i: Int) = floatArrayOf(flat[i * 3], flat[i * 3 + 1], flat[i * 3 + 2])
        fun avg(ids: IntArray): FloatArray {
            var x = 0f
            var y = 0f
            for (i in ids) {
                x += p(i)[0]; y += p(i)[1]
            }
            return floatArrayOf(x / ids.size, y / ids.size)
        }

        fun dist(a: FloatArray, b: FloatArray): Float =
            sqrt((a[0] - b[0]) * (a[0] - b[0]) + (a[1] - b[1]) * (a[1] - b[1]))

        val leftIds = intArrayOf(33, 133, 159, 145, 153, 154)
        val rightIds = intArrayOf(362, 263, 386, 374, 373, 380)
        val left = avg(leftIds)
        val right = avg(rightIds)
        val eyeMid = floatArrayOf((left[0] + right[0]) / 2f, (left[1] + right[1]) / 2f)
        val eyeDist = dist(left, right)
        val nose = p(1)
        val yaw = atan2(nose[0] - eyeMid[0], eyeDist)
        val pitch = atan2(nose[1] - eyeMid[1], eyeDist)
        val roll = atan2(right[1] - left[1], right[0] - left[0])
        fun ear(ids: IntArray): Float {
            val p1 = p(ids[0])
            val p2 = p(ids[2])
            val p3 = p(ids[3])
            val p4 = p(ids[1])
            val p5 = p(ids[4])
            val p6 = p(ids[5])
            return (dist(p2, p6) + dist(p3, p5)) / (2f * dist(p1, p4) + 1e-6f)
        }

        val eyeOpen = min(ear(leftIds), ear(rightIds))
        val looking = abs(yaw) < 0.38f && abs(pitch) < 0.38f && abs(roll) < 0.30f && eyeOpen > 0.12f && eyeDist > 0.08f
        val confidence =
            (1f - min(1f, abs(yaw) / 0.55f)) * (1f - min(1f, abs(pitch) / 0.55f)) * min(1f, eyeOpen / 0.25f)
        val mouthOpen = dist(p(13), p(14)) / (dist(p(61), p(291)) + 1e-6f)
        val now = System.currentTimeMillis()
        if (abs(mouthOpen - lastMouthOpen) > 0.02f || mouthOpen > 0.35f) lipMotionUntil = now + 1500L
        lastMouthOpen = mouthOpen
        val lipMotion = now < lipMotionUntil
        return GazeState(
            looking = looking,
            confidence = confidence,
            accelerator = accelerator,
            mouthOpen = mouthOpen,
            lipMotion = lipMotion,
        )
    }

    private fun rotate(bitmap: Bitmap, degrees: Int): Bitmap {
        if (degrees == 0) return bitmap
        val matrix = Matrix().apply { postRotate(degrees.toFloat()) }
        return Bitmap.createBitmap(bitmap, 0, 0, bitmap.width, bitmap.height, matrix, true)
    }

    private fun loadModel(): MappedByteBuffer {
        context.assets.openFd("face_landmark.tflite").use { fd ->
            FileInputStream(fd.fileDescriptor).channel.use { channel ->
                return channel.map(FileChannel.MapMode.READ_ONLY, fd.startOffset, fd.declaredLength)
            }
        }
    }

    fun close() {
        try {
            interpreter?.close()
        } catch (_: Exception) {
        }
        try {
            nnapi?.close()
        } catch (_: Exception) {
        }
        interpreter = null
        nnapi = null
    }

    companion object {
        private const val TAG = "GazeAnalyzer"
    }
}
