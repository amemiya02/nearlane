package app.nearlane.android

import android.app.Application
import android.content.Intent
import androidx.core.content.pm.ShortcutInfoCompat
import androidx.core.content.pm.ShortcutManagerCompat
import androidx.core.graphics.drawable.IconCompat
import kotlinx.coroutines.MainScope

class NearlaneApp : Application() {
    lateinit var model: AppModel
        private set
    lateinit var notifier: Notifier
        private set
    private var offered: List<Pair<String, String>>? = null

    override fun onCreate() {
        super.onCreate()
        model = AppModel(this, MainScope())
        notifier = Notifier(this, model)
        model.onChange = { before ->
            notifier.update(before)
            offerDevices()
        }
    }

    /** Puts the user's own devices into the system's share sheet and the menu of the app's icon. */
    private fun offerDevices() {
        val devices = model.devices.filter { it.trusted }
            .take(ShortcutManagerCompat.getMaxShortcutCountPerActivity(this))
            .map { it.id to it.name }
        if (devices.toSet() == offered?.toSet()) return
        offered = devices
        val shortcuts = devices.map { (id, name) ->
            ShortcutInfoCompat.Builder(this, id)
                .setShortLabel(name)
                .setIcon(IconCompat.createWithResource(this, R.mipmap.ic_launcher))
                .setCategories(setOf("app.nearlane.android.category.SHARE_TARGET"))
                .setLongLived(true)
                .setIntent(Intent(MainActivity.SHOW_DEVICE, null, this, MainActivity::class.java).putExtra(ShortcutManagerCompat.EXTRA_SHORTCUT_ID, id))
                .build()
        }
        ShortcutManagerCompat.setDynamicShortcuts(this, shortcuts)
    }
}
