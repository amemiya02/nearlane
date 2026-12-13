package app.nearlane.android

import android.content.Context
import android.content.Intent
import androidx.core.app.Person
import androidx.core.content.pm.ShortcutInfoCompat
import androidx.core.content.pm.ShortcutManagerCompat

/**
 * Pushes frequent Fleet devices into Android Direct Share sheet via Sharing Shortcuts (§7.1, §7.2).
 */
object SharingShortcutsManager {
    private const val SHARE_CATEGORY = "app.nearlane.android.category.SHARE_TARGET"

    fun publishFleetShortcuts(context: Context, fleetDevices: List<Pair<String, String>>) {
        val shortcuts = fleetDevices.take(4).map { (spkiHex, deviceName) ->
            val person = Person.Builder()
                .setName(deviceName)
                .setKey(spkiHex)
                .build()
            ShortcutInfoCompat.Builder(context, "fleet_$spkiHex")
                .setShortLabel(deviceName)
                .setLongLived(true)
                .setPerson(person)
                .setCategories(setOf(SHARE_CATEGORY))
                .setIntent(
                    Intent(context, MainActivity::class.java)
                        .setAction(Intent.ACTION_SEND)
                        .putExtra("target_spki", spkiHex)
                )
                .build()
        }
        ShortcutManagerCompat.setDynamicShortcuts(context, shortcuts)
    }
}
