package io.github.yhzion.velody

import android.app.Application

class VelodyApp : Application() {
    override fun onCreate() {
        super.onCreate()
        // A tile or a notification Stop can create the process without a user launch.
        runCatching { io.github.yhzion.velody.cast.PhoneVolume(this).restore() }
    }
}
