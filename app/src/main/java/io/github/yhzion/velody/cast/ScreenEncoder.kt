package io.github.yhzion.velody.cast

import android.graphics.SurfaceTexture
import android.hardware.display.DisplayManager
import android.hardware.display.VirtualDisplay
import android.media.MediaCodec
import android.media.MediaCodecInfo
import android.media.MediaFormat
import android.media.projection.MediaProjection
import android.opengl.*
import android.opengl.GLES20.*
import android.os.Bundle
import android.os.Handler
import android.os.HandlerThread
import android.util.Log
import android.view.Surface
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.concurrent.atomic.AtomicBoolean

/** One virtual display for the entire grant. The OES texture keeps the last permitted frame
 * even when Android stops producing frames. Only the GL thread owns these surfaces. */
internal class ScreenEncoder(
    private val projection: MediaProjection,
    private val density: Int,
    private val gate: Gate,
    private val queued: () -> Long,
    private val send: (Kind, Long, ByteArray) -> Boolean,
    private val failed: (Exception) -> Unit,
) {
    private val thread = HandlerThread("cast-video").apply { start() }
    private val worker = Handler(thread.looper)
    private val refresh = AtomicBoolean(true)
    private val load = Load()
    private var display: VirtualDisplay? = null
    private var video: Encoder? = null
    private var next = 0L
    private var last = 0L
    private var lastCheck = 0L
    private var count = 0
    private var waiting = false
    @Volatile private var closed = false
    @Volatile var active = false

    fun start(window: Shape) = worker.post {
        protect {
            resize(window.fit(load.longSide))
            tick.run()
        }
    }

    private fun resize(shape: Shape) {
        display?.surface = null
        video?.close()
        val encoder = Encoder(shape, load.bitrate, send)
        video = encoder
        encoder.open(worker)
        val old = display
        if (old == null) {
            display = checkNotNull(projection.createVirtualDisplay(
                "Velody", shape.w, shape.h, density, DisplayManager.VIRTUAL_DISPLAY_FLAG_AUTO_MIRROR,
                encoder.source, null, worker,
            ))
        } else {
            old.resize(shape.w, shape.h, density)
            old.surface = encoder.source
        }
        refresh.set(true)
        lastCheck = System.nanoTime()
        count = 0
    }

    fun key() { refresh.set(true) }

    private fun protect(block: () -> Unit) {
        if (closed) return
        try { block() } catch (e: Exception) {
            if (!closed) failed(e)
        }
    }

    private val tick = object : Runnable {
        override fun run() = protect {
            val now = System.nanoTime()
            val wanted = gate.captured?.fit(load.longSide)
            if (active && gate.open && wanted != null && wanted != video?.shape) resize(wanted)
            val v = checkNotNull(video)
            if (gate.open && v.geometry != gate.geometry) {
                v.geometry = gate.geometry
                refresh.set(true)
            }
            if (gate.open && v.pictures.gap()) refresh.set(true)
            if (active && load.queued(queued())) {
                if (waiting) { waiting = false; refresh.set(true) }
                if (v.bitrate != load.bitrate) v.rate(load.bitrate)
                if (gate.open && v.arrived) v.latch()
                if (v.latched) {
                    if (refresh.getAndSet(false)) v.key()
                    val stamp = maxOf(last + 1, now / 1000)
                    last = stamp
                    v.draw(stamp)
                    count += v.drain()
                    if (now - lastCheck >= 3_000_000_000L) {
                        val fps = count * 1e9 / (now - lastCheck)
                        Log.d("Cast", "frames/s=$fps size=${v.shape} bitrate=${v.bitrate}")
                        if (fps < 58) load.slow()
                        lastCheck = now
                        count = 0
                    }
                } else lastCheck = now
            } else {
                waiting = true
                count = 0
                lastCheck = now
            }
            next = maxOf(next + 1_000_000_000L / 60, now)
            worker.postDelayed(this, ((next - System.nanoTime()) / 1_000_000).coerceAtLeast(1))
        }
    }

    fun close() {
        closed = true
        worker.post {
            runCatching { display?.release() }
            video?.close()
            thread.quitSafely()
        }
    }
}

private class Encoder(val shape: Shape, var bitrate: Int, send: (Kind, Long, ByteArray) -> Boolean) {
    private val egl = EGL14.eglGetDisplay(EGL14.EGL_DEFAULT_DISPLAY)
    private var context = EGL14.EGL_NO_CONTEXT
    private var surface = EGL14.EGL_NO_SURFACE
    private val codec = MediaCodec.createEncoderByType(MediaFormat.MIMETYPE_VIDEO_AVC)
    private var input: Surface? = null
    private lateinit var texture: SurfaceTexture
    lateinit var source: Surface
    private val matrix = FloatArray(16)
    private var transform = 0
    private val info = MediaCodec.BufferInfo()
    var geometry: Geometry? = null
    val pictures = Pictures(send)
    private var csd: ByteArray? = null
    var arrived = false
    var latched = false

    fun open(handler: Handler) {
        codec.configure(MediaFormat.createVideoFormat(MediaFormat.MIMETYPE_VIDEO_AVC, shape.w, shape.h).apply {
            setInteger(MediaFormat.KEY_COLOR_FORMAT, MediaCodecInfo.CodecCapabilities.COLOR_FormatSurface)
            setInteger(MediaFormat.KEY_BITRATE_MODE, MediaCodecInfo.EncoderCapabilities.BITRATE_MODE_CBR)
            setInteger(MediaFormat.KEY_BIT_RATE, bitrate)
            setInteger(MediaFormat.KEY_FRAME_RATE, 60)
            setInteger(MediaFormat.KEY_I_FRAME_INTERVAL, 2)
            setInteger(MediaFormat.KEY_MAX_B_FRAMES, 0)
            setInteger(MediaFormat.KEY_LATENCY, 1)
        }, null, null, MediaCodec.CONFIGURE_FLAG_ENCODE)
        input = codec.createInputSurface()
        codec.start()
        check(EGL14.eglInitialize(egl, null, 0, null, 0))
        val config = arrayOfNulls<EGLConfig>(1)
        val options = intArrayOf(
            EGL14.EGL_RENDERABLE_TYPE, EGL14.EGL_OPENGL_ES2_BIT,
            EGL14.EGL_RED_SIZE, 8, EGL14.EGL_GREEN_SIZE, 8, EGL14.EGL_BLUE_SIZE, 8,
            EGL14.EGL_SURFACE_TYPE, EGL14.EGL_WINDOW_BIT, 0x3142, 1, EGL14.EGL_NONE,
        )
        check(EGL14.eglChooseConfig(egl, options, 0, config, 0, 1, IntArray(1), 0) && config[0] != null)
        context = EGL14.eglCreateContext(egl, config[0], EGL14.EGL_NO_CONTEXT,
            intArrayOf(EGL14.EGL_CONTEXT_CLIENT_VERSION, 2, EGL14.EGL_NONE), 0)
        surface = EGL14.eglCreateWindowSurface(egl, config[0], input, intArrayOf(EGL14.EGL_NONE), 0)
        check(EGL14.eglMakeCurrent(egl, surface, surface, context))
        val name = IntArray(1)
        val oes = GLES11Ext.GL_TEXTURE_EXTERNAL_OES
        glGenTextures(1, name, 0)
        glBindTexture(oes, name[0])
        glTexParameteri(oes, GL_TEXTURE_MIN_FILTER, GL_LINEAR)
        glTexParameteri(oes, GL_TEXTURE_MAG_FILTER, GL_LINEAR)
        glTexParameteri(oes, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE)
        glTexParameteri(oes, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE)
        texture = SurfaceTexture(name[0]).apply {
            setDefaultBufferSize(shape.w, shape.h)
            setOnFrameAvailableListener({ arrived = true }, handler)
        }
        source = Surface(texture)
        val program = glCreateProgram()
        fun shader(kind: Int, text: String) {
            val id = glCreateShader(kind)
            glShaderSource(id, text)
            glCompileShader(id)
            val ok = IntArray(1)
            glGetShaderiv(id, GL_COMPILE_STATUS, ok, 0)
            check(ok[0] != 0) { glGetShaderInfoLog(id) }
            glAttachShader(program, id)
            glDeleteShader(id)
        }
        shader(GL_VERTEX_SHADER, """
            attribute vec2 p;
            varying vec2 uv;
            uniform mat4 transform;
            void main() {
                gl_Position=vec4(p,0.,1.);
                uv=(transform*vec4(p*.5+.5,0.,1.)).xy;
            }
        """)
        shader(GL_FRAGMENT_SHADER, """
            #extension GL_OES_EGL_image_external : require
            precision mediump float;
            varying vec2 uv;
            uniform samplerExternalOES image;
            void main() { gl_FragColor=texture2D(image,uv); }
        """)
        glLinkProgram(program)
        val ok = IntArray(1)
        glGetProgramiv(program, GL_LINK_STATUS, ok, 0)
        check(ok[0] != 0) { glGetProgramInfoLog(program) }
        glUseProgram(program)
        transform = glGetUniformLocation(program, "transform")
        val points = ByteBuffer.allocateDirect(32).order(ByteOrder.nativeOrder()).asFloatBuffer()
        points.put(floatArrayOf(-1f,-1f, 1f,-1f, -1f,1f, 1f,1f)).rewind()
        val vertex = glGetAttribLocation(program, "p")
        val vbo = IntArray(1)
        glGenBuffers(1, vbo, 0)
        glBindBuffer(GL_ARRAY_BUFFER, vbo[0])
        glBufferData(GL_ARRAY_BUFFER, 32, points, GL_STATIC_DRAW)
        glVertexAttribPointer(vertex, 2, GL_FLOAT, false, 0, 0)
        glEnableVertexAttribArray(vertex)
        glViewport(0, 0, shape.w, shape.h)
        check(glGetError() == GL_NO_ERROR)
    }

    fun latch() {
        arrived = false
        texture.updateTexImage()
        texture.getTransformMatrix(matrix)
        latched = true
    }

    fun draw(at: Long) {
        glUniformMatrix4fv(transform, 1, false, matrix, 0)
        glDrawArrays(GL_TRIANGLE_STRIP, 0, 4)
        EGLExt.eglPresentationTimeANDROID(egl, surface, at * 1000)
        check(EGL14.eglSwapBuffers(egl, surface))
    }

    fun rate(bits: Int) {
        codec.setParameters(Bundle().apply { putInt(MediaCodec.PARAMETER_KEY_VIDEO_BITRATE, bits) })
        bitrate = bits
    }

    fun key() {
        pictures.again()
        codec.setParameters(Bundle().apply { putInt(MediaCodec.PARAMETER_KEY_REQUEST_SYNC_FRAME, 0) })
    }

    fun drain(): Int {
        var frames = 0
        while (true) {
            val i = codec.dequeueOutputBuffer(info, 0)
            if (i == MediaCodec.INFO_OUTPUT_FORMAT_CHANGED) {
                val format = codec.outputFormat
                csd = checkNotNull(format.getByteBuffer("csd-0")).bytes() +
                    (format.getByteBuffer("csd-1")?.bytes() ?: byteArrayOf())
                pictures.again()
                continue
            }
            if (i < 0) return frames
            if (info.size > 0 && info.flags and MediaCodec.BUFFER_FLAG_CODEC_CONFIG == 0) {
                pictures.put(info.flags and MediaCodec.BUFFER_FLAG_KEY_FRAME != 0, info.presentationTimeUs, { checkNotNull(codec.getOutputBuffer(i)).bytes() }) {
                    CastCodec.videoConfig(shape.w, shape.h, checkNotNull(csd), geometry)
                }
                frames++
            }
            codec.releaseOutputBuffer(i, false)
        }
    }

    fun close() {
        if (::source.isInitialized) source.release()
        if (::texture.isInitialized) texture.release()
        EGL14.eglMakeCurrent(egl, EGL14.EGL_NO_SURFACE, EGL14.EGL_NO_SURFACE, EGL14.EGL_NO_CONTEXT)
        if (surface != EGL14.EGL_NO_SURFACE) EGL14.eglDestroySurface(egl, surface)
        if (context != EGL14.EGL_NO_CONTEXT) EGL14.eglDestroyContext(egl, context)
        EGL14.eglTerminate(egl)
        input?.release()
        codec.release()
    }
}
