package app.nearlane.android

import android.Manifest
import android.app.Notification
import android.app.NotificationManager
import android.graphics.Bitmap
import android.os.Looper
import android.provider.DocumentsContract
import android.provider.DocumentsContract.Document
import androidx.core.graphics.scale
import androidx.core.net.toUri
import com.google.zxing.RGBLuminanceSource
import kotlin.io.path.createTempDirectory
import kotlinx.coroutines.MainScope
import kotlinx.serialization.json.JsonNull
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.fakes.RoboCursor

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [36])
class LogicTest {
    private val app = RuntimeEnvironment.getApplication() as NearlaneApp
    private val model = app.model

    /** Copying happens on other threads. */
    private fun waitUntil(isDone: () -> Boolean) {
        repeat(500) {
            shadowOf(Looper.getMainLooper()).idle()
            if (isDone()) return
            Thread.sleep(10)
        }
        fail("nothing happened")
    }

    @Test
    fun `requests and replies have the form that the engine wants`() {
        assertEquals("""{"to":"a","paths":["/x"],"accept":true,"revision":7}""", json("to" to "a", "paths" to listOf("/x"), "accept" to true, "revision" to 7L).toString())
        assertEquals("busy", assertThrows(EngineException::class.java) { result("""{"error":{"code":"busy","detail":"later"}}""") }.code)
        result("""{"ok":null}""")
    }

    @Test
    fun `copies go when their transfer will not read them again`() {
        val template = state("busy").transfers.first()
        fun transfer(id: String, status: Transfer.Status, canRetry: Boolean = false) = template.copy(id = id, status = status, canRetry = canRetry)
        val after = listOf(
            transfer("queued", Transfer.Status.Queued),
            transfer("repeatable", Transfer.Status.Failed, canRetry = true),
            transfer("hopeless", Transfer.Status.Failed),
            transfer("done", Transfer.Status.Completed),
        )
        val used = setOf("queued", "repeatable", "hopeless", "done", "dismissed", "just started")
        assertEquals(setOf("hopeless", "done", "dismissed"), finished(used, listOf(transfer("dismissed", Transfer.Status.Failed)), after, isFirst = false))
        // What an earlier run of the app left behind.
        assertEquals(setOf("hopeless", "done", "dismissed", "just started"), finished(used, emptyList(), after, isFirst = true))
    }

    @Test
    fun `pairing keeps the chosen device, and nothing else changes it`() {
        val nearby = Device("nl-0123abcd", "Pixel", trusted = false, online = true)
        val paired = nearby.copy(id = "0123abcd".padEnd(64, '7'), trusted = true)
        val other = paired.copy(id = "f".repeat(64))
        val snapshot = state("normal")
        model.recipient = nearby.id
        model.show(snapshot.copy(devices = listOf(other, nearby)))
        assertEquals(nearby.id, model.recipient)
        model.show(snapshot.copy(devices = listOf(other)))
        assertEquals(nearby.id, model.recipient)
        model.show(snapshot.copy(devices = listOf(other, paired.copy(trusted = false))))
        assertEquals(nearby.id, model.recipient)
        model.show(snapshot.copy(devices = listOf(other, paired)))
        assertEquals(paired.id, model.recipient)
        // Two that fit are no answer.
        assertNull(idAfterPairing(nearby.id, listOf(paired, paired.copy(id = "0123abcd".padEnd(64, '8')))))
    }

    @Test
    fun `a pairing that is over ends before the next one starts`() {
        val calls = mutableListOf<String>()
        val model = AppModel(app, MainScope()) { method, _ -> JsonNull.also { calls += method } }
        fun show(status: Pairing.Status?, vararg approvals: Approval) {
            val attempt = status?.let { Pairing.Attempt("Pixel", null, it, null) }
            model.show(state("normal").copy(approvals = approvals.toList(), pairing = Pairing(null, attempt)))
        }
        fun callsOf(action: () -> Unit): List<String> {
            calls.clear()
            action()
            shadowOf(Looper.getMainLooper()).idle()
            return calls.toList()
        }
        show(Pairing.Status.Failed)
        assertEquals(listOf("pair_cancel", "pair_request"), callsOf { model.requestPairing("nl-0123abcd") })
        show(Pairing.Status.Waiting)
        assertEquals(emptyList<String>(), callsOf { model.openPairing("nearlane://pair?v=1") })
        callsOf(model::closePairing)

        // Who agrees to pair sees how it goes, and not how it went the last time.
        val question = state("questions").approvals.first { it.kind == Approval.Kind.Pairing }
        show(Pairing.Status.Paired, question)
        assertEquals(listOf("pair_cancel", "answer"), callsOf { model.answer(question.id, accept = true) })
        assertFalse(model.showsPairing)
        show(Pairing.Status.Waiting)
        assertTrue(model.showsPairing)
        assertEquals(emptyList<String>(), callsOf { model.answer(question.id, accept = true) })
        assertNull(model.failure)
    }

    @Test
    fun `files that cannot be read are reported, and the others stay`() {
        val readable = "content://other/good.txt".toUri()
        shadowOf(app.contentResolver).registerInputStream(readable, "good".byteInputStream())
        model.add(listOf("content://other/gone.txt".toUri(), readable, "file:///etc/hosts".toUri()))
        waitUntil { model.failure != null && model.draft.isReady }
        assertEquals("source_unreadable", model.failure)
        assertEquals(listOf("good"), model.draft.files.map { it.copy!!.readText() })
    }

    @Test
    fun `a folder comes without what cannot be read in it, which is reported`() {
        val tree = DocumentsContract.buildTreeDocumentUri("other", "root")
        fun document(id: String) = DocumentsContract.buildDocumentUriUsingTree(tree, id)
        fun documents(vararg rows: Array<Any>) = RoboCursor().apply {
            setColumnNames(listOf(Document.COLUMN_DOCUMENT_ID, Document.COLUMN_DISPLAY_NAME, Document.COLUMN_MIME_TYPE))
            setResults(arrayOf(*rows))
        }
        shadowOf(app.contentResolver).apply {
            setCursor(document("root"), documents(arrayOf("root", "Trip", Document.MIME_TYPE_DIR)))
            setCursor(
                DocumentsContract.buildChildDocumentsUriUsingTree(tree, "root"),
                documents(arrayOf("a", "a.txt", "text/plain"), arrayOf("b", "b.txt", "text/plain"), arrayOf("c", "c", Document.MIME_TYPE_DIR)),
            )
            registerInputStream(document("a"), "a".byteInputStream())
        }
        model.add(listOf(tree))
        waitUntil { model.failure != null }
        assertEquals("source_unreadable", model.failure)
        assertEquals(listOf("a.txt"), model.draft.files.single().copy!!.list()!!.toList())
    }

    @Test
    fun `a notification offers to accept only what holds no programs`() {
        shadowOf(app).grantPermissions(Manifest.permission.POST_NOTIFICATIONS)
        val approval = state("questions").approvals.first().copy(kind = Approval.Kind.Files, items = listOf("a.pdf"), entriesTotal = 3)
        model.show(state("normal").copy(approvals = listOf(approval.copy(id = "plain", hasExecutable = false), approval.copy(id = "programs", hasExecutable = true, code = ""))))
        val shown = shadowOf(app.getSystemService(NotificationManager::class.java)).activeNotifications.associateBy { it.tag }
        fun actions(id: String) = shown.getValue(id).notification.actions.map { it.title.toString() }
        fun words(id: String) = shown.getValue(id).notification.extras.getCharSequence(Notification.EXTRA_BIG_TEXT).toString()
        assertEquals(listOf("Decline", "Accept"), actions("plain"))
        assertEquals(listOf("Decline"), actions("programs"))
        assertTrue(words("plain"), "a.pdf" in words("plain") && codeWords(approval.code) in words("plain"))
        for (warning in listOf(R.string.approval_programs, R.string.approval_no_code)) assertTrue(app.getString(warning) in words("programs"))
        // The next run of the app cannot answer them.
        Notifier(app, model)
        assertEquals(emptyList<String>(), shadowOf(app.getSystemService(NotificationManager::class.java)).activeNotifications.map { it.tag })
    }

    @Test
    fun `names from other apps stay inside their folder`() {
        assertEquals("Report 1.pdf", fileName("Report 1.pdf"))
        assertEquals(".._.._secret", fileName("../../secret"))
        assertEquals("a_b", fileName("a\u0000b"))
        for (name in listOf(null, "", " ", ".", "..", "/")) assertEquals("file", fileName(name))
        assertEquals("image.png", fileName(null, "image/png"))
        val long = fileName("好".repeat(200) + ".jpeg")
        assertTrue(long.endsWith("好.jpeg") && long.toByteArray().size <= 255)
    }

    @Test
    fun `equal names in one folder do not replace each other`() {
        val folder = createTempDirectory().toFile()
        try {
            val names = List(3) { unusedFile(folder, "a.txt").also { it.createNewFile() }.name }
            assertEquals(listOf("a.txt", "a (2).txt", "a (3).txt"), names)
        } finally {
            folder.deleteRecursively()
        }
    }

    @Test
    fun `only pages on the web count as links`() {
        assertNotNull(ReceivedText("1", " https://example.org/a \n").link())
        for (text in listOf("see https://example.org", "intent://x#Intent;end", "file:///etc/hosts", "javascript:alert(1)", "https://", "content://a/b")) {
            assertNull(text, ReceivedText("1", text).link())
        }
    }

    @Test
    fun `the scanner reads what the app shows`() {
        val link = "nearlane://pair?v=1&spki=${"A".repeat(43)}&token=${"b".repeat(22)}&addrs=192.168.1.12:53318"
        val code = qrCode(link)
        val picture = Bitmap.createBitmap(640, 480, Bitmap.Config.ARGB_8888).apply {
            eraseColor(android.graphics.Color.WHITE)
            val large = code.scale(code.width * 5, code.height * 5, filter = false)
            android.graphics.Canvas(this).drawBitmap(large, 60f, 60f, null)
        }
        val pixels = IntArray(640 * 480).also { picture.getPixels(it, 0, 640, 0, 0, 640, 480) }
        assertEquals(link, findCode(RGBLuminanceSource(640, 480, pixels)))
    }
}
