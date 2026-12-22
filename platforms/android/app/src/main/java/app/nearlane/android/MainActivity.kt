package app.nearlane.android

import android.content.Intent
import android.net.Uri
import android.os.Bundle
import android.view.KeyEvent
import android.view.KeyboardShortcutGroup
import android.view.KeyboardShortcutInfo
import android.view.Menu
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts.OpenMultipleDocuments
import androidx.annotation.StringRes
import androidx.core.content.IntentCompat
import androidx.core.content.pm.ShortcutManagerCompat

class MainActivity : ComponentActivity() {
    private val app get() = application as NearlaneApp
    private val model get() = app.model
    private val pickFiles = registerForActivityResult(OpenMultipleDocuments()) { model.add(it) }

    override fun onCreate(savedInstanceState: Bundle?) {
        enableEdgeToEdge()
        super.onCreate(savedInstanceState)
        setContent { NearlaneTheme { RootScreen(model) } }
        if (savedInstanceState == null) take(intent)
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        take(intent)
    }

    override fun onStart() {
        super.onStart()
        model.isVisible = true
        app.notifier.update(model.transfers)
        startService(EngineService.intent(this))
    }

    override fun onStop() {
        super.onStop()
        // It comes back at once after a rotation.
        if (isChangingConfigurations) return
        model.isVisible = false
        app.notifier.update(model.transfers)
    }

    /** Takes what other apps share, links, and taps on notifications and shortcuts. */
    private fun take(intent: Intent) {
        // Opening the app again from the list of recent apps repeats the last intent.
        if (intent.flags and Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY != 0) return
        when (intent.action) {
            Intent.ACTION_SEND, Intent.ACTION_SEND_MULTIPLE -> {
                model.add(sharedFiles(intent))
                intent.getCharSequenceExtra(Intent.EXTRA_TEXT)?.let(model.draft::write)
                showDevice(intent)
            }
            SHOW_DEVICE -> showDevice(intent)
            SHOW_DEVICES -> model.screen = Screen.Devices
            SHOW_ACTIVITY -> model.screen = Screen.Activity
            OPEN_RECEIVED -> {
                model.screen = Screen.Activity
                // Only what was received can be opened this way, because other apps can send this too.
                val transfer = model.transfers.find { it.id == intent.data?.schemeSpecificPart }
                if (transfer != null && !open(transfer.saved)) model.failure = "source_unreadable"
            }
            Intent.ACTION_VIEW -> intent.dataString?.let(model::openPairing)
        }
    }

    private fun sharedFiles(intent: Intent): List<Uri> =
        IntentCompat.getParcelableArrayListExtra(intent, Intent.EXTRA_STREAM, Uri::class.java)
            ?: listOfNotNull(IntentCompat.getParcelableExtra(intent, Intent.EXTRA_STREAM, Uri::class.java))

    /** Shows the device that the user chose in the share sheet, or lets them choose now. */
    private fun showDevice(intent: Intent) {
        val device = intent.getStringExtra(ShortcutManagerCompat.EXTRA_SHORTCUT_ID)
        if (device != null) model.recipient = device
        model.wantedPane = if (device != null) Pane.Device else Pane.List
        model.screen = Screen.Devices
        // It would hide what was just shared.
        if (model.showsPairing && model.pairing.attempt?.isOver != false) model.closePairing()
    }

    private enum class Shortcut(val key: Int, val needsShift: Boolean, @StringRes val title: Int) {
        Send(KeyEvent.KEYCODE_ENTER, false, R.string.action_send),
        AddFiles(KeyEvent.KEYCODE_O, false, R.string.compose_add_files),
        Paste(KeyEvent.KEYCODE_V, true, R.string.compose_paste),
        Pair(KeyEvent.KEYCODE_N, false, R.string.pair_title),
        ClearFinished(KeyEvent.KEYCODE_K, false, R.string.action_clear_finished),
        ShowReceived(KeyEvent.KEYCODE_R, true, R.string.action_show_received),
    }

    override fun onKeyShortcut(keyCode: Int, event: KeyEvent): Boolean {
        when (Shortcut.entries.find { it.key == keyCode && it.needsShift == event.isShiftPressed && event.isCtrlPressed }) {
            Shortcut.Send -> model.composedFor?.let(model::send)
            Shortcut.AddFiles -> pickFiles.launch(arrayOf("*/*"))
            Shortcut.Paste -> pasteInto(model)
            Shortcut.Pair -> model.openPairing()
            Shortcut.ClearFinished -> model.perform("clear_transfers")
            Shortcut.ShowReceived -> showReceived(model)
            null -> return super.onKeyShortcut(keyCode, event)
        }
        return true
    }

    override fun onProvideKeyboardShortcuts(data: MutableList<KeyboardShortcutGroup>, menu: Menu?, deviceId: Int) {
        super.onProvideKeyboardShortcuts(data, menu, deviceId)
        val shortcuts = Shortcut.entries.map {
            KeyboardShortcutInfo(getString(it.title), it.key, KeyEvent.META_CTRL_ON or if (it.needsShift) KeyEvent.META_SHIFT_ON else 0)
        }
        data += KeyboardShortcutGroup(getString(R.string.app_name), shortcuts)
    }

    companion object {
        const val SHOW_DEVICE = "app.nearlane.android.SHOW_DEVICE"
        const val SHOW_DEVICES = "app.nearlane.android.SHOW_DEVICES"
        const val SHOW_ACTIVITY = "app.nearlane.android.SHOW_ACTIVITY"
        const val OPEN_RECEIVED = "app.nearlane.android.OPEN_RECEIVED"
    }
}
