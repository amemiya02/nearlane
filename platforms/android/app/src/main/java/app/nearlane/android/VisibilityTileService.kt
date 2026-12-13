package app.nearlane.android

import android.service.quicksettings.Tile
import android.service.quicksettings.TileService

/**
 * Quick Settings Tile toggling Nearlane visibility: Everyone -> Fleet Only -> Stealth (§7.2).
 */
class VisibilityTileService : TileService() {
    private var modeIndex = 0

    override fun onStartListening() {
        super.onStartListening()
        updateTile()
    }

    override fun onClick() {
        super.onClick()
        modeIndex = (modeIndex + 1) % 3
        updateTile()
    }

    private fun updateTile() {
        val tile = qsTile ?: return
        when (modeIndex) {
            0 -> {
                tile.state = Tile.STATE_ACTIVE
                tile.label = getString(R.string.visibility_everyone)
            }
            1 -> {
                tile.state = Tile.STATE_ACTIVE
                tile.label = getString(R.string.visibility_fleet_only)
            }
            else -> {
                tile.state = Tile.STATE_INACTIVE
                tile.label = getString(R.string.visibility_stealth)
            }
        }
        tile.updateTile()
    }
}
