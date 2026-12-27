package io.github.yhzion.velody.voice

import android.bluetooth.BluetoothClass
import android.media.AudioDeviceInfo

/** A sound device as the phone lists it. [bluetoothClass] is what a Bluetooth device says it is
 * (`BluetoothClass.getDeviceClass`); null when it is not Bluetooth, says nothing or may not be asked. */
internal data class SoundDevice(val type: Int, val bluetoothClass: Int? = null, val info: AudioDeviceInfo? = null)

/** How a conversation hears the boss and speaks to him. [call]: the phone's call audio mode, with its echo canceller. */
internal enum class AudioRoute(val call: Boolean) {
    /** A headset or a car: its own microphone and its own sound. */
    HEADSET(true),

    /** The phone alone: its microphones, its speaker and its echo canceller. */
    PHONE(true),

    /**
     * A Bluetooth loudspeaker, or a computer that plays the sound of the phone: the phone's microphones, and her voice where
     * the music plays. Never the call audio mode: it takes the music off the loudspeaker, and the loudspeaker's own
     * microphone hears the music instead of the boss.
     */
    LOUDSPEAKER(false),

    /** Bluetooth headphones without a microphone for calls: as [LOUDSPEAKER], but her voice cannot reach the microphone. */
    HEADPHONES(false),
}

/** The [device] is the one to talk through, null when the phone has none to name. */
internal data class RouteChoice(val route: AudioRoute, val device: SoundDevice?) {
    /** Whether the conversation goes through a car. Its microphone is made for a voice in that noise and is used like a headset's,
     * but it hears the car's own loudspeakers: the phone's echo canceller is attached there and does not keep all of her out. */
    val inCar: Boolean
        get() = route == AudioRoute.HEADSET && device?.type == AudioDeviceInfo.TYPE_BLUETOOTH_SCO && device.bluetoothClass !in ON_HEAD_CLASSES
}

/** Bluetooth devices worn on the head or built into a car: only their microphone is near the boss. */
private val HEADSET_CLASSES = setOf(
    BluetoothClass.Device.AUDIO_VIDEO_WEARABLE_HEADSET,
    BluetoothClass.Device.AUDIO_VIDEO_HANDSFREE,
    BluetoothClass.Device.AUDIO_VIDEO_HEADPHONES,
    BluetoothClass.Device.AUDIO_VIDEO_CAR_AUDIO,
)

/** What a car says it is; many only say that they are hands-free. */
private val CAR_CLASSES = setOf(BluetoothClass.Device.AUDIO_VIDEO_CAR_AUDIO, BluetoothClass.Device.AUDIO_VIDEO_HANDSFREE)

/** Whether one of the [devices] that are connected is a car. */
internal fun connectedToCar(devices: List<SoundDevice>): Boolean = devices.any { it.bluetoothClass in CAR_CLASSES }

/** What nobody but the boss hears. */
private val ON_HEAD_CLASSES = setOf(
    BluetoothClass.Device.AUDIO_VIDEO_WEARABLE_HEADSET,
    BluetoothClass.Device.AUDIO_VIDEO_HEADPHONES,
)

private val LOUDSPEAKER_CLASSES = setOf(
    BluetoothClass.Device.AUDIO_VIDEO_LOUDSPEAKER,
    BluetoothClass.Device.AUDIO_VIDEO_PORTABLE_AUDIO,
    BluetoothClass.Device.AUDIO_VIDEO_HIFI_AUDIO,
)

/** Bluetooth outputs that sit on the ears, if their class says so where one is needed. */
private fun SoundDevice.isOnEars(): Boolean = when (type) {
    AudioDeviceInfo.TYPE_BLUETOOTH_SCO, AudioDeviceInfo.TYPE_BLUETOOTH_A2DP -> bluetoothClass in ON_HEAD_CLASSES
    // LE Audio has a type of its own, and a device of it may state no class. A stated car, loudspeaker or TV is none.
    AudioDeviceInfo.TYPE_BLE_HEADSET ->
        bluetoothClass == null || bluetoothClass == BluetoothClass.Device.Major.UNCATEGORIZED || bluetoothClass in ON_HEAD_CLASSES
    AudioDeviceInfo.TYPE_HEARING_AID -> true
    else -> false
}

/**
 * Whether she is heard now. [elsewhere]: a computer takes all sound of the phone. [output]: the Bluetooth device the
 * phone plays her on, null when that is none, is not known, or may not be asked (without the Bluetooth permission).
 */
internal fun sheIsHeard(mode: VoiceMode, elsewhere: Boolean, output: SoundDevice?): Boolean = when (mode) {
    VoiceMode.ALWAYS -> true
    VoiceMode.HEADSET -> !elsewhere && output?.isOnEars() == true
    VoiceMode.MUTED -> false
}

/** Bluetooth outputs that music plays on. */
internal val BLUETOOTH_MUSIC_TYPES = setOf(
    AudioDeviceInfo.TYPE_BLUETOOTH_A2DP,
    AudioDeviceInfo.TYPE_BLE_HEADSET,
    AudioDeviceInfo.TYPE_BLE_SPEAKER,
)

/** Headsets in the order they are preferred. */
private val HEADSET_TYPES = listOf(
    AudioDeviceInfo.TYPE_BLUETOOTH_SCO,
    AudioDeviceInfo.TYPE_BLE_HEADSET,
    AudioDeviceInfo.TYPE_WIRED_HEADSET,
    AudioDeviceInfo.TYPE_WIRED_HEADPHONES,
    AudioDeviceInfo.TYPE_USB_HEADSET,
    AudioDeviceInfo.TYPE_HEARING_AID,
)

/**
 * A classic Bluetooth device counts as a headset only when it says so. An unknown one is taken for a loudspeaker: if that
 * is wrong, the phone's microphones hear the boss a little less well; the other mistake makes Velody deaf and spoils the
 * music. An LE Audio headset already has a type of its own, so there only a stated loudspeaker is none.
 */
private fun SoundDevice.isHeadset(): Boolean = when (type) {
    AudioDeviceInfo.TYPE_BLUETOOTH_SCO, AudioDeviceInfo.TYPE_BLUETOOTH_A2DP -> bluetoothClass in HEADSET_CLASSES
    AudioDeviceInfo.TYPE_BLE_HEADSET -> bluetoothClass !in LOUDSPEAKER_CLASSES
    else -> type in HEADSET_TYPES
}

/** [calls]: the devices the phone offers for a conversation; [music]: the Bluetooth output music plays on, if any;
 * [elsewhere]: a computer takes all sound, whatever is connected to the phone. */
internal fun chooseRoute(calls: List<SoundDevice>, music: SoundDevice?, elsewhere: Boolean = false): RouteChoice {
    if (elsewhere) return RouteChoice(AudioRoute.LOUDSPEAKER, null)
    // Where the music plays decides first: a headset that is only connected must not take it off the loudspeaker.
    if (music != null && !music.isHeadset()) return RouteChoice(AudioRoute.LOUDSPEAKER, music)
    val headset = HEADSET_TYPES.firstNotNullOfOrNull { type -> calls.firstOrNull { it.type == type && it.isHeadset() } }
    if (headset != null) return RouteChoice(AudioRoute.HEADSET, headset)
    if (music != null) { // its calls are switched off: only the music goes there
        val worn = music.type == AudioDeviceInfo.TYPE_BLE_HEADSET || music.bluetoothClass in ON_HEAD_CLASSES
        return RouteChoice(if (worn) AudioRoute.HEADPHONES else AudioRoute.LOUDSPEAKER, music)
    }
    return RouteChoice(AudioRoute.PHONE, calls.firstOrNull { it.type == AudioDeviceInfo.TYPE_BUILTIN_SPEAKER })
}

/** The microphone that belongs to an output; a device without one leaves it to the phone's own. */
internal fun microphoneOf(output: Int?): Int = when (output) {
    AudioDeviceInfo.TYPE_BLUETOOTH_SCO,
    AudioDeviceInfo.TYPE_BLE_HEADSET,
    AudioDeviceInfo.TYPE_WIRED_HEADSET,
    AudioDeviceInfo.TYPE_USB_HEADSET -> output
    else -> AudioDeviceInfo.TYPE_BUILTIN_MIC
}

/** A device's type in words for the logs. Never its name or address. */
internal fun deviceName(type: Int): String = when (type) {
    AudioDeviceInfo.TYPE_BUILTIN_MIC -> "builtin_mic"
    AudioDeviceInfo.TYPE_BUILTIN_SPEAKER -> "builtin_speaker"
    AudioDeviceInfo.TYPE_BUILTIN_EARPIECE -> "earpiece"
    AudioDeviceInfo.TYPE_BLUETOOTH_SCO -> "bt_sco"
    AudioDeviceInfo.TYPE_BLUETOOTH_A2DP -> "bt_a2dp"
    AudioDeviceInfo.TYPE_BLE_HEADSET -> "ble_headset"
    AudioDeviceInfo.TYPE_BLE_SPEAKER -> "ble_speaker"
    AudioDeviceInfo.TYPE_HEARING_AID -> "hearing_aid"
    AudioDeviceInfo.TYPE_WIRED_HEADSET -> "wired_headset"
    AudioDeviceInfo.TYPE_WIRED_HEADPHONES -> "wired_headphones"
    AudioDeviceInfo.TYPE_USB_HEADSET -> "usb_headset"
    else -> "type_$type"
}

/** What a conversation really uses: [mic] and [output] are device types in words, null when nothing is open. [inCar]: she comes out of
 * a car's loudspeakers, and some of it back in through the microphone whatever [cancelsEcho] says. */
data class AudioInUse(val cancelsEcho: Boolean, val mic: String? = null, val output: String? = null, val inCar: Boolean = false)
