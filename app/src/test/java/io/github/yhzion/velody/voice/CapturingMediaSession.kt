package io.github.yhzion.velody.voice

import android.media.MediaMetadata
import android.media.session.MediaSession
import android.media.session.PlaybackState
import org.robolectric.annotation.Implementation
import org.robolectric.annotation.Implements
import org.robolectric.annotation.RealObject
import org.robolectric.shadows.ShadowMediaSession

/** Robolectric's controller shadow does not copy values written through MediaSession. */
@Implements(MediaSession::class)
class CapturingMediaSession : ShadowMediaSession() {
    @RealObject
    private lateinit var real: MediaSession

    @Implementation
    fun setMetadata(metadata: MediaMetadata?) {
        metadataByToken[real.sessionToken] = metadata
    }

    @Implementation
    fun setPlaybackState(state: PlaybackState?) {
        playbackStateByToken[real.sessionToken] = state
    }

    companion object {
        val metadataByToken = mutableMapOf<MediaSession.Token, MediaMetadata?>()
        val playbackStateByToken = mutableMapOf<MediaSession.Token, PlaybackState?>()

        fun reset() {
            metadataByToken.clear()
            playbackStateByToken.clear()
        }
    }
}
