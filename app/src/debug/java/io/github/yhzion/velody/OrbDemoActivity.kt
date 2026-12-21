package io.github.yhzion.velody

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.runtime.LaunchedEffect
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import io.github.yhzion.velody.ui.VelodyRoot
import io.github.yhzion.velody.ui.VelodyTheme
import io.github.yhzion.velody.voice.Block
import io.github.yhzion.velody.voice.Card
import io.github.yhzion.velody.voice.LyricLine
import io.github.yhzion.velody.voice.Mode
import io.github.yhzion.velody.voice.MusicState
import io.github.yhzion.velody.voice.PreviewVoiceController
import io.github.yhzion.velody.voice.Scene
import io.github.yhzion.velody.voice.Track
import io.github.yhzion.velody.voice.UiState
import io.github.yhzion.velody.voice.VoiceState
import kotlinx.coroutines.delay
import kotlin.math.PI
import kotlin.math.sin
import kotlin.random.Random

/**
 * Debug-build only. Renders the real screen with scripted voice levels so every orb
 * state can be captured without a gateway:
 *
 *   am start -n io.github.yhzion.velody.debug/io.github.yhzion.velody.OrbDemoActivity \
 *     --es mode tap --es state speaking --es voice velody --ez cards true --es scene christmas --ez music true
 *
 * voice: none | boss | velody | both.  scene: default | christmas | rain | storm | snow | night.
 */
class OrbDemoActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        WindowCompat.setDecorFitsSystemWindows(window, false)
        WindowInsetsControllerCompat(window, window.decorView).apply {
            hide(WindowInsetsCompat.Type.systemBars())
            systemBarsBehavior = WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
        }
        val extra = intent.extras
        val mode = Mode.of(extra?.getString("mode") ?: Mode.TAP.wire)
        val voiceState = VoiceState.of(extra?.getString("state") ?: VoiceState.LISTENING.wire)
        val voice = extra?.getString("voice") ?: "none"
        val scene = scenes[extra?.getString("scene") ?: "default"] ?: scenes.getValue("default")
        val withCards = extra?.getBoolean("cards", false) ?: false
        val withMusic = extra?.getBoolean("music", false) ?: false
        val controller = PreviewVoiceController()
        setContent {
            VelodyTheme {
                VelodyRoot(controller, startWithPermissionIntro = false, onPermissionIntroDismissed = {}, onRequestPermissions = {})
            }
            LaunchedEffect(Unit) {
                var t = 0f
                val random = Random(7)
                while (true) {
                    t += 0.04f
                    val boss = voice == "boss" || voice == "both"
                    val velody = voice == "velody" || voice == "both"
                    val bossLevel = if (boss) envelope(t, 2.1f) else 0f
                    val voiceLevel = if (velody) envelope(t + 0.9f, 1.7f) else 0f
                    controller.set(
                        UiState(
                            connection = io.github.yhzion.velody.voice.Connection.ONLINE,
                            mode = mode,
                            state = voiceState,
                            micLevel = bossLevel,
                            voiceLevel = voiceLevel,
                            micWave = bins(bossLevel, random),
                            voiceWave = bins(voiceLevel, random),
                            assistantText = if (velody) "오후 두 시까지 강수 확률이 68퍼센트예요." else "",
                            userText = if (boss) "오늘 오후에 비 와?" else "",
                            cards = if (withCards) listOf(weatherCard, rexCard) else emptyList(),
                            scene = scene,
                            music = if (withMusic) musicState(t) else MusicState(),
                        ),
                    )
                    delay(40)
                }
            }
        }
    }

    private fun envelope(t: Float, period: Float): Float {
        val syllables = 0.55f + 0.45f * sin(2f * PI.toFloat() * 2.3f * t)
        val phrase = 0.5f + 0.5f * sin(2f * PI.toFloat() * t / period)
        return (syllables * phrase).coerceIn(0f, 1f)
    }

    private fun bins(level: Float, random: Random): FloatArray =
        FloatArray(32) { i -> (level * (0.35f + 0.65f * sin(PI.toFloat() * (i + 1) / 33f)) * random.nextFloat()).coerceIn(0f, 1f) }

    private fun musicState(t: Float): MusicState {
        val lyrics = listOf(
            LyricLine(0, "창밖에 눈이 내려와"), LyricLine(3200, "다가올 저녁처럼"), LyricLine(6400, "조용히 쌓이네"),
        )
        val track = Track("demo", "눈 오는 날의 오후", "벨로디 라디오", 9_200, lyrics = lyrics)
        return MusicState(current = track, queue = listOf(track), playing = true, positionMs = ((t * 1000f) % 9_200f).toLong())
    }

    private val weatherCard = Card(
        id = "weather", kind = "weather", title = "대전광역시 유성구 날씨", subtitle = "눈", accent = "#7cd6f4",
        blocks = listOf(
            Block.Metric("기온", "-2", "°C"), Block.Metric("체감", "-6", "°C"),
            Block.Metric("습도", "71", "%"), Block.Metric("바람", "3.2", "m/s"),
            Block.LineChart((6..17).map { h -> "${h}시" to (-3 + 2 * sin(h / 3.0)).toFloat().toDouble() }, "°C"),
            Block.BarChart((6..17).map { h -> "${h}시" to if (h in 13..15) 0.68 else 0.0 }, "%"),
        ),
        ttlSeconds = 600,
    )

    private val rexCard = Card(
        id = "rex-status", kind = "briefing", title = "Rex 작업 현황", subtitle = "탭 5개 · 결정 대기 1개",
        blocks = listOf(
            Block.Metric("결정 대기", "1", "개"),
            Block.ListBlock(listOf(
                io.github.yhzion.velody.voice.ListItem("velo / PR #1280 병합 충돌 확인", "지금 테스트 중", "working"),
                io.github.yhzion.velody.voice.ListItem("velody / 마일스톤 진행", "승인 기다림", "waiting"),
            )),
        ),
    )

    private companion object {
        private val baseOrb = listOf(0xFF7CD6F4L, 0xFF9B8CFFL, 0xFFFF9EC7L)
        private val scenes: Map<String, Scene> = mapOf(
            "default" to Scene(),
            "christmas" to Scene("christmas", "christmas", listOf(0xFF0B1E3AL, 0xFF123B5CL), listOf(0xFFE63946L, 0xFFF4D35EL, 0xFFFFFFFFL),
                0xFFF8F9FAL, 0xFFE63946L, "snow", 0.5, 0.5, 0.1, decoration = "santa_hat", caption = "루돌프 코가 반짝반짝"),
            "rain" to Scene("rain", "rain", listOf(0xFF0B1220L, 0xFF16243AL), listOf(0xFF7CD6F4L, 0xFF9B8CFFL, 0xFFFF9EC7L),
                0xFFF2F4FFL, 0xFF7CD6F4L, "rain", 0.7, 0.9, 0.2),
            "storm" to Scene("storm", "storm", listOf(0xFF05070DL, 0xFF101828L), baseOrb, 0xFFF2F4FFL, 0xFFFFD166L,
                "storm", 1.0, 1.2, 0.5, energy = 0.9, lightning = true, vignette = 0.5),
            "snow" to Scene("snow", "snow", listOf(0xFF0E1430L, 0xFF1D2A52L), baseOrb, 0xFFF2F4FFL, 0xFFBFE3FFL,
                "snow", 0.6, 0.4, 0.15),
            "night" to Scene("night", "night", listOf(0xFF05060AL, 0xFF0B1020L), baseOrb, 0xFFF2F4FFL, 0xFF7CD6F4L,
                "stars", 0.4, 0.2, 0.0),
        )
    }
}
