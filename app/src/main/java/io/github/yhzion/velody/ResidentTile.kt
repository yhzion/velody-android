package io.github.yhzion.velody

import android.graphics.drawable.Icon
import android.service.quicksettings.Tile
import android.service.quicksettings.TileService

/** Opening quick settings must neither create a controller nor start a conversation. */
class ResidentTile : TileService() {
    override fun onStartListening() {
        super.onStartListening()
        show()
    }

    override fun onClick() {
        super.onClick()
        VelodyRuntime.instance?.power(false)
        show()
    }

    private fun show() {
        val tile = qsTile ?: return
        tile.icon = Icon.createWithResource(this, R.drawable.ic_velody_notify)
        tile.label = "Stop Velody"
        tile.state = if (VelodyRuntime.instance?.ui?.value?.resident == true) Tile.STATE_ACTIVE else Tile.STATE_UNAVAILABLE
        tile.updateTile()
    }
}
