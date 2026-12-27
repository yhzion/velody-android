package io.github.yhzion.velody.voice

import android.bluetooth.BluetoothClass.Device
import android.media.AudioDeviceInfo
import org.junit.Assert.assertEquals
import org.junit.Test

class AudioRouteTest {
    private val speaker = SoundDevice(AudioDeviceInfo.TYPE_BUILTIN_SPEAKER)

    private fun calls(deviceClass: Int?) = SoundDevice(AudioDeviceInfo.TYPE_BLUETOOTH_SCO, deviceClass)

    private fun music(deviceClass: Int?) = SoundDevice(AudioDeviceInfo.TYPE_BLUETOOTH_A2DP, deviceClass)

    @Test
    fun `only what is worn or built into a car is talked through`() {
        val expected = mapOf(
            Device.AUDIO_VIDEO_WEARABLE_HEADSET to AudioRoute.HEADSET,
            Device.AUDIO_VIDEO_HANDSFREE to AudioRoute.HEADSET,
            Device.AUDIO_VIDEO_HEADPHONES to AudioRoute.HEADSET,
            Device.AUDIO_VIDEO_CAR_AUDIO to AudioRoute.HEADSET,
            Device.AUDIO_VIDEO_LOUDSPEAKER to AudioRoute.LOUDSPEAKER,
            Device.AUDIO_VIDEO_PORTABLE_AUDIO to AudioRoute.LOUDSPEAKER,
            Device.AUDIO_VIDEO_HIFI_AUDIO to AudioRoute.LOUDSPEAKER,
            Device.COMPUTER_DESKTOP to AudioRoute.LOUDSPEAKER, // his workstation offers itself as a hands-free device too
            Device.AUDIO_VIDEO_UNCATEGORIZED to AudioRoute.LOUDSPEAKER,
            null to AudioRoute.LOUDSPEAKER,
        )
        for ((deviceClass, route) in expected) {
            assertEquals("class $deviceClass", route, chooseRoute(listOf(speaker, calls(deviceClass)), music(deviceClass)).route)
        }
    }

    @Test
    fun `a car is talked through like a headset and known for a car`() {
        val expected = mapOf(
            Device.AUDIO_VIDEO_CAR_AUDIO to true,
            Device.AUDIO_VIDEO_HANDSFREE to true, // what most cars say they are
            Device.AUDIO_VIDEO_WEARABLE_HEADSET to false,
            Device.AUDIO_VIDEO_HEADPHONES to false,
            Device.AUDIO_VIDEO_LOUDSPEAKER to false,
        )
        for ((deviceClass, car) in expected) {
            assertEquals("class $deviceClass", car, chooseRoute(listOf(speaker, calls(deviceClass)), music(deviceClass)).inCar)
        }
        assertEquals("the phone alone", false, chooseRoute(listOf(speaker), null).inCar)
        val le = SoundDevice(AudioDeviceInfo.TYPE_BLE_HEADSET)
        assertEquals("LE Audio earphones", false, chooseRoute(listOf(speaker, le), le).inCar)
    }

    @Test
    fun `a phone that is connected to a car is in one, whether or not anything is said or played`() {
        assertEquals("the car's music", true, connectedToCar(listOf(speaker, music(Device.AUDIO_VIDEO_CAR_AUDIO))))
        assertEquals("a car kit", true, connectedToCar(listOf(speaker, calls(Device.AUDIO_VIDEO_HANDSFREE))))
        for (other in listOf(Device.AUDIO_VIDEO_WEARABLE_HEADSET, Device.AUDIO_VIDEO_HEADPHONES, Device.AUDIO_VIDEO_LOUDSPEAKER, null)) {
            assertEquals("class $other", false, connectedToCar(listOf(speaker, music(other), calls(other))))
        }
    }

    @Test
    fun `a loudspeaker with its calls switched off and headphones without a microphone keep the phone's microphone`() {
        assertEquals(AudioRoute.LOUDSPEAKER, chooseRoute(listOf(speaker), music(Device.AUDIO_VIDEO_LOUDSPEAKER)).route)
        assertEquals(AudioRoute.LOUDSPEAKER, chooseRoute(listOf(speaker), music(Device.AUDIO_VIDEO_CAR_AUDIO)).route)
        assertEquals(AudioRoute.HEADPHONES, chooseRoute(listOf(speaker), music(Device.AUDIO_VIDEO_HEADPHONES)).route)
    }

    @Test
    fun `sound that a computer takes is a loudspeaker in the room, whatever is connected to the phone`() {
        val worn = Device.AUDIO_VIDEO_WEARABLE_HEADSET
        for ((calls, music) in listOf(listOf(speaker) to null, listOf(speaker, calls(worn)) to music(worn))) {
            assertEquals(RouteChoice(AudioRoute.LOUDSPEAKER, null), chooseRoute(calls, music, elsewhere = true))
        }
    }

    @Test
    fun `a hands-free link of something that is no headset is never used, whether or not it plays music`() {
        assertEquals(RouteChoice(AudioRoute.PHONE, speaker), chooseRoute(listOf(calls(Device.COMPUTER_DESKTOP), speaker), null))
    }

    @Test
    fun `a headset that is only connected does not take the music off the loudspeaker`() {
        val route = chooseRoute(listOf(speaker, calls(Device.AUDIO_VIDEO_WEARABLE_HEADSET)), music(Device.AUDIO_VIDEO_LOUDSPEAKER))
        assertEquals(AudioRoute.LOUDSPEAKER, route.route)
    }

    @Test
    fun `an LE Audio headset, a cable and the bare phone keep the call audio mode`() {
        val le = SoundDevice(AudioDeviceInfo.TYPE_BLE_HEADSET)
        assertEquals(RouteChoice(AudioRoute.HEADSET, le), chooseRoute(listOf(speaker, le), le))
        val cable = SoundDevice(AudioDeviceInfo.TYPE_WIRED_HEADSET)
        assertEquals(RouteChoice(AudioRoute.HEADSET, cable), chooseRoute(listOf(speaker, cable), null))
        assertEquals(RouteChoice(AudioRoute.PHONE, speaker), chooseRoute(listOf(speaker), null))
        assertEquals(AudioRoute.LOUDSPEAKER, chooseRoute(listOf(speaker), SoundDevice(AudioDeviceInfo.TYPE_BLE_SPEAKER)).route)
    }
}
