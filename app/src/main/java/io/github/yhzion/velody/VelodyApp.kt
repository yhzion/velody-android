package io.github.yhzion.velody

import android.app.Application

class VelodyApp : Application() {
    override fun onCreate() {
        super.onCreate()
        VelodyRuntime.controller(this)
    }
}
