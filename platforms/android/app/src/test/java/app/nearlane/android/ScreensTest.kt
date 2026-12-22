package app.nearlane.android

import android.content.Intent
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Rect
import android.os.Looper
import android.os.SystemClock
import android.view.Gravity
import android.view.WindowManager
import android.view.WindowManager.LayoutParams.FLAG_DIM_BEHIND
import android.view.inspector.WindowInspector
import androidx.core.graphics.createBitmap
import androidx.core.graphics.withTranslation
import java.io.File
import java.time.Duration
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.ParameterizedRobolectricTestRunner
import org.robolectric.ParameterizedRobolectricTestRunner.Parameters
import org.robolectric.Robolectric
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.shadows.ShadowChoreographer

/** The state of the interface in `tests/ui-states/<name>.json`, with questions that are still open. */
internal fun state(name: String): Snapshot {
    val snapshot = EngineJson.decodeFromString<Snapshot>(File(System.getProperty("nearlane.states"), "$name.json").readText())
    val soon = System.currentTimeMillis() + 95_000
    return snapshot.copy(
        approvals = snapshot.approvals.map { it.copy(expiresAtMs = soon) },
        pairing = snapshot.pairing.copy(invitation = snapshot.pairing.invitation?.copy(expiresAtMs = soon)),
    )
}

/** Shows every state in the real activity, and leaves pictures of them in `app/build/pictures`. */
@RunWith(ParameterizedRobolectricTestRunner::class)
@Config(sdk = [36])
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class ScreensTest(private val state: String, private val view: String, private val device: String) {
    @Test
    fun shows() {
        RuntimeEnvironment.setQualifiers(devices.getValue(device))
        if (device == "large text") RuntimeEnvironment.setFontScale(2f)
        // Frames come with the clock and not at once, or endless animations never let go.
        ShadowChoreographer.setPaused(true)
        ShadowChoreographer.setFrameDelay(FRAME)
        SystemClock.setCurrentTimeMillis(System.currentTimeMillis())
        val model = (RuntimeEnvironment.getApplication() as NearlaneApp).model
        val snapshot = state(state)
        model.show(snapshot)
        prepare(model)
        val activity = Robolectric.buildActivity(MainActivity::class.java, intent(snapshot)).setup()
        if (view in setOf("pairing", "link", "scan")) {
            // An attempt that is over would be ended first.
            model.show(snapshot.copy(pairing = snapshot.pairing.copy(attempt = null)))
            model.openPairing()
            settle()
            model.show(snapshot)
        }
        settle()
        when (view) {
            "link" -> model.openPairing("nearlane://pair?v=1")
            "failure" -> model.failure = "unreachable"
            "expired" -> model.show(snapshot.copy(pairing = Pairing(null, null)))
            "without code" -> model.show(
                snapshot.copy(
                    approvals = snapshot.approvals.map { it.copy(code = "") },
                    transfers = snapshot.transfers.map { if (it.code != null) it.copy(code = null, trusted = false) else it },
                ),
            )
        }
        settle()
        // Lists move their rows into place only when they are drawn.
        picture()
        settle()
        val file = File(System.getProperty("nearlane.pictures"), "$device/$state $view.png")
        file.parentFile!!.mkdirs()
        file.outputStream().use { picture().compress(Bitmap.CompressFormat.PNG, 100, it) }
        activity.close()
        // Compose keeps one dispatcher for the whole process. Work left in it would block the next test.
        settle()
    }

    /** All windows, with those on top last. */
    private fun picture(): Bitmap {
        val screen = RuntimeEnvironment.getApplication().resources.displayMetrics
        val picture = createBitmap(screen.widthPixels, screen.heightPixels)
        val canvas = Canvas(picture)
        for (window in WindowInspector.getGlobalWindowViews()) {
            val layout = window.layoutParams as WindowManager.LayoutParams
            if (layout.flags and FLAG_DIM_BEHIND != 0) canvas.drawColor(Color.argb(layout.dimAmount, 0f, 0f, 0f))
            // Robolectric leaves every window in the corner.
            val place = Rect()
            Gravity.apply(layout.gravity, window.width, window.height, Rect(0, 0, picture.width, picture.height), place)
            canvas.withTranslation(place.left.toFloat(), place.top.toFloat()) { window.draw(this) }
        }
        return picture
    }

    private fun settle() = repeat(12) { shadowOf(Looper.getMainLooper()).idleFor(FRAME) }

    private fun prepare(model: AppModel) {
        when (view) {
            "without code" -> if (state == "busy") model.screen = Screen.Activity
            "settings" -> model.screen = Screen.Settings
            "expired", "failure" -> model.openPairing()
            "draft" -> {
                model.draft.write("The pictures from Sunday")
                model.draft.files += DraftFile().apply { name = "IMG_2041.HEIC"; copy = File(name) }
                model.draft.files += DraftFile().apply { name = "Footage of the whole weekend.mov"; progress = 0.4f }
            }
        }
    }

    private fun intent(snapshot: Snapshot) = Intent(RuntimeEnvironment.getApplication(), MainActivity::class.java).apply {
        when (view) {
            "device", "draft" -> setAction(MainActivity.SHOW_DEVICE).putExtra(Intent.EXTRA_SHORTCUT_ID, snapshot.devices.first().id)
            "activity" -> setAction(MainActivity.SHOW_ACTIVITY)
            "shared" -> setAction(Intent.ACTION_SEND).putExtra(Intent.EXTRA_TEXT, "https://example.org")
        }
    }

    companion object {
        private val FRAME = Duration.ofMillis(100)
        private val devices = mapOf(
            "phone" to "en-w411dp-h891dp-port-notnight-xhdpi",
            "phone zh dark" to "zh-rCN-w411dp-h891dp-port-night-xhdpi",
            "large text" to "zh-rCN-w360dp-h800dp-port-notnight-xhdpi",
            "landscape" to "en-w891dp-h411dp-land-night-xhdpi",
            "tablet" to "en-w1100dp-h800dp-land-notnight-xhdpi",
        )
        private val views = mapOf(
            "empty" to listOf("devices", "activity", "settings"),
            "normal" to listOf("devices", "device", "draft", "shared", "activity", "settings", "scan"),
            "busy" to listOf("devices", "device", "activity", "without code"),
            "extreme" to listOf("devices", "device", "activity"),
            "offline" to listOf("devices", "device"),
            "problems" to listOf("devices", "activity"),
            "questions" to listOf("devices", "without code"),
            "pair-show" to listOf("pairing", "link", "expired"),
            "pair-comparing" to listOf("pairing", "failure"),
            "pair-waiting" to listOf("pairing"),
            "pair-paired" to listOf("pairing"),
            "pair-failed" to listOf("pairing"),
        )

        @JvmStatic
        @Parameters(name = "{0} {1} on {2}")
        fun all() = devices.keys.flatMap { device -> views.flatMap { (state, views) -> views.map { arrayOf(state, it, device) } } }
    }
}
