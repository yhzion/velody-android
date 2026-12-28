package io.github.yhzion.velody.voice

import android.content.res.AssetManager
import com.k2fsa.sherpa.onnx.KeywordSpotter
import com.k2fsa.sherpa.onnx.KeywordSpotterConfig
import com.k2fsa.sherpa.onnx.OnlineModelConfig
import com.k2fsa.sherpa.onnx.OnlineStream
import com.k2fsa.sherpa.onnx.OnlineTransducerModelConfig

/**
 * 하이 벨로디 for a small Korean keyword model that runs on the phone. keywords.txt also has the ways in which it writes
 * the call when it is said quickly or far away, such as 하이 별로디; tools/wake/keywords.py makes it.
 * [folder] is in the [assets], or on the disk without them. A missing file is an IllegalArgumentException and a missing library a
 * LinkageError, but a damaged file ends the process: WakeDetectorTest runs the ones that are in the app.
 */
internal class KoreanSpotter(assets: AssetManager?, folder: String = "wake") : CallSpotter {
    private val spotter = KeywordSpotter(
        assets,
        KeywordSpotterConfig(
            modelConfig = OnlineModelConfig(
                transducer = OnlineTransducerModelConfig(
                    encoder = "$folder/encoder.int8.onnx",
                    decoder = "$folder/decoder.int8.onnx",
                    joiner = "$folder/joiner.int8.onnx",
                ),
                tokens = "$folder/tokens.txt",
            ),
            keywordsFile = "$folder/keywords.txt",
            keywordsScore = 2f,
            keywordsThreshold = 0.1f,
            numTrailingBlanks = 1,
        ),
    )
    private var stream: OnlineStream? = null

    override fun begin() {
        end()
        stream = spotter.createStream()
    }

    override fun hear(samples: FloatArray): Boolean {
        val stream = stream ?: return false
        stream.acceptWaveform(samples, AudioMath.SAMPLE_RATE)
        while (spotter.isReady(stream)) {
            spotter.decode(stream)
            if (spotter.getResult(stream).keyword.isNotEmpty()) return true
        }
        return false
    }

    override fun end() {
        stream?.release()
        stream = null
    }
}
