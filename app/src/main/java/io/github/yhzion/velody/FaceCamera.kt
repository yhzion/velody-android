package io.github.yhzion.velody

import android.content.Context
import android.util.Log
import androidx.camera.core.CameraSelector
import androidx.camera.core.ImageAnalysis
import androidx.camera.core.ImageCapture
import androidx.camera.core.ImageCaptureException
import androidx.camera.core.ImageProxy
import androidx.camera.core.Preview
import androidx.camera.lifecycle.ProcessCameraProvider
import androidx.camera.view.PreviewView
import androidx.core.content.ContextCompat
import androidx.lifecycle.LifecycleOwner
import java.util.concurrent.CompletableFuture
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit

/** Front-camera holder for voiceprint face frames and gaze analysis. */
object FaceCamera {
    private const val TAG = "FaceCamera"
    private var provider: ProcessCameraProvider? = null
    private var imageCapture: ImageCapture? = null
    private var analysis: ImageAnalysis? = null
    private var gazeAnalyzer: GazeAnalyzer? = null
    @Volatile
    private var bound = false
    private val cameraExecutor = Executors.newSingleThreadExecutor()
    private val analysisExecutor = Executors.newSingleThreadExecutor()

    fun isReady(): Boolean = bound && imageCapture != null

    fun start(
        context: Context,
        lifecycleOwner: LifecycleOwner,
        previewView: PreviewView,
        onGaze: (GazeState) -> Unit,
    ) {
        if (bound) return
        val future = ProcessCameraProvider.getInstance(context)
        future.addListener({
            try {
                val p = future.get()
                provider = p
                val preview = Preview.Builder().build().also { it.setSurfaceProvider(previewView.surfaceProvider) }
                val capture = ImageCapture.Builder()
                    .setCaptureMode(ImageCapture.CAPTURE_MODE_MINIMIZE_LATENCY)
                    .build()
                val analyzer = GazeAnalyzer(context.applicationContext) { state -> onGaze(state) }
                val analysisUseCase = ImageAnalysis.Builder()
                    .setBackpressureStrategy(ImageAnalysis.STRATEGY_KEEP_ONLY_LATEST)
                    .build()
                analysisUseCase.setAnalyzer(analysisExecutor, analyzer)
                p.unbindAll()
                p.bindToLifecycle(
                    lifecycleOwner,
                    CameraSelector.DEFAULT_FRONT_CAMERA,
                    preview,
                    capture,
                    analysisUseCase
                )
                imageCapture = capture
                analysis = analysisUseCase
                gazeAnalyzer = analyzer
                bound = true
            } catch (e: Exception) {
                Log.e(TAG, "camera start failed", e)
                bound = false
            }
        }, ContextCompat.getMainExecutor(context))
    }

    fun stop() {
        try {
            provider?.unbindAll()
        } catch (_: Exception) {
        }
        try {
            gazeAnalyzer?.close()
        } catch (_: Exception) {
        }
        provider = null
        imageCapture = null
        analysis = null
        gazeAnalyzer = null
        bound = false
    }

    fun captureJpeg(onResult: (ByteArray?, Int) -> Unit) {
        val capture = imageCapture
        if (!bound || capture == null) {
            onResult(null, 0)
            return
        }
        capture.takePicture(
            cameraExecutor,
            object : ImageCapture.OnImageCapturedCallback() {
                override fun onCaptureSuccess(image: ImageProxy) {
                    try {
                        val rotation = image.imageInfo.rotationDegrees
                        val buffer = image.planes[0].buffer
                        val bytes = ByteArray(buffer.remaining())
                        buffer.get(bytes)
                        onResult(bytes, rotation)
                    } catch (e: Exception) {
                        onResult(null, 0)
                    } finally {
                        image.close()
                    }
                }

                override fun onError(exception: ImageCaptureException) {
                    onResult(null, 0)
                }
            },
        )
    }

    fun captureJpegBlocking(timeoutMs: Long = 3000): Pair<ByteArray, Int>? {
        if (!isReady()) return null
        val future = CompletableFuture<Pair<ByteArray, Int>?>()
        captureJpeg { bytes, rotation -> future.complete(bytes?.let { it to rotation }) }
        return try {
            future.get(timeoutMs, TimeUnit.MILLISECONDS)
        } catch (_: Exception) {
            null
        }
    }
}
