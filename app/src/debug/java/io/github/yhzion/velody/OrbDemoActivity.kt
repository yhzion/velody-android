package io.github.yhzion.velody

import android.os.Bundle
import android.util.Log
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.runtime.LaunchedEffect
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import io.github.yhzion.velody.ui.VelodyRoot
import io.github.yhzion.velody.ui.VelodyTheme
import io.github.yhzion.velody.voice.Connection
import io.github.yhzion.velody.voice.Heard
import io.github.yhzion.velody.voice.Mode
import io.github.yhzion.velody.voice.MusicState
import io.github.yhzion.velody.voice.PreviewVoiceController
import io.github.yhzion.velody.voice.Settings
import io.github.yhzion.velody.voice.Track
import io.github.yhzion.velody.voice.UiState
import io.github.yhzion.velody.voice.UpdateNotice
import io.github.yhzion.velody.voice.VoiceControllerApi
import io.github.yhzion.velody.voice.VoiceState
import kotlin.math.PI
import kotlin.math.sin
import kotlin.random.Random
import kotlinx.coroutines.delay

/**
 * Debug-build only. Renders the real screen with scripted voices and no gateway: the native orb, or
 * with host and token the generated page as well. What the page asks for is logged as OrbDemo.
 *
 *   am start -n io.github.yhzion.velody.debug/io.github.yhzion.velody.OrbDemoActivity \
 *     --es mode tap --es state speaking --es voice velody --ez music true --ez update true \
 *     --ez permission true --es host HOST --es token TOKEN
 *
 * voice: none | boss | velody | both.
 */
class OrbDemoActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        WindowCompat.setDecorFitsSystemWindows(window, false)
        WindowInsetsControllerCompat(window, window.decorView).apply {
            hide(WindowInsetsCompat.Type.systemBars())
            systemBarsBehavior = WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
        }
        var mode = Mode.of(intent.getStringExtra("mode") ?: Mode.TAP.wire)
        var held = false
        val voiceState = VoiceState.of(intent.getStringExtra("state") ?: VoiceState.LISTENING.wire)
        val voice = intent.getStringExtra("voice") ?: "none"
        val withMusic = intent.getBooleanExtra("music", false)
        val withUpdate = intent.getBooleanExtra("update", false)
        val needsPermission = intent.getBooleanExtra("permission", false)
        val settings = Settings(
            serverHost = intent.getStringExtra("host").orEmpty(),
            token = intent.getStringExtra("token").orEmpty(),
        )
        val preview = PreviewVoiceController(UiState(settings = settings))
        val controller = object : VoiceControllerApi by preview {
            override fun onOrbTap() = log("tap")
            override fun toggleMute() {
                mode = if (mode == Mode.CONTINUOUS) Mode.IDLE else Mode.CONTINUOUS
                log("mute ${mode != Mode.CONTINUOUS}")
            }

            override fun mute() {
                mode = Mode.IDLE
                log("mute true")
            }

            override fun onHold() {
                held = true
                log("hold")
            }

            override fun onRelease() {
                held = false
                log("release")
            }

            override fun say(text: String) = log("say $text")
            override fun music(action: String) = log("music $action")
            override fun video(playing: Boolean) = log("video $playing")
            override fun sing(on: Boolean) = log("sing $on")
        }
        setContent {
            VelodyTheme {
                VelodyRoot(
                    controller,
                    startWithPermissionIntro = false,
                    onPermissionIntroDismissed = {},
                    onRequestPermissions = {})
            }
            LaunchedEffect(Unit) {
                var t = 0f
                val random = Random(7)
                while (true) {
                    t += 0.033f
                    val boss = voice == "boss" || voice == "both"
                    val velody = voice == "velody" || voice == "both"
                    val bossLevel = if (boss) envelope(t, 2.1f) else 0f
                    val voiceLevel = if (velody) envelope(t + 0.9f, 1.7f) else 0f
                    preview.set(
                        UiState(
                            connection = Connection.ONLINE,
                            mode = mode,
                            state = voiceState,
                            micLevel = bossLevel,
                            voiceLevel = voiceLevel,
                            micWave = bins(bossLevel, random),
                            voiceWave = bins(voiceLevel, random),
                            hearing = held,
                            heard = if (boss) sentence(t) else Heard(),
                            music = if (withMusic) song(t) else MusicState(),
                            update = if (withUpdate) UpdateNotice("Updating", (t / 20f) % 1f) else null,
                            settings = settings,
                            needsPermission = needsPermission,
                        ),
                    )
                    delay(33)
                }
            }
        }
    }

    private fun log(what: String) {
        Log.i("OrbDemo", what)
    }

    private fun envelope(t: Float, period: Float): Float {
        val syllables = 0.55f + 0.45f * sin(2f * PI.toFloat() * 2.3f * t)
        val phrase = 0.5f + 0.5f * sin(2f * PI.toFloat() * t / period)
        return (syllables * phrase).coerceIn(0f, 1f)
    }

    private fun bins(level: Float, random: Random): FloatArray =
        FloatArray(32) { i ->
            (level * (0.35f + 0.65f * sin(PI.toFloat() * (i + 1) / 33f)) * random.nextFloat()).coerceIn(
                0f,
                1f
            )
        }

    /** A new sentence every eight seconds, corrected in place after one. */
    private fun sentence(t: Float): Heard {
        val n = (t / 8f).toLong() + 1
        return Heard(if (t % 8f < 1f) "오늘 오후에 비 아" else "오늘 오후에 비 와?", seq = n)
    }

    /** The position moves four times a second, as the player reports it. */
    private fun song(t: Float): MusicState =
        MusicState(current = Track("demo", 9_200), playing = true, positionMs = (t * 4).toLong() * 250 % 9_200)
}
