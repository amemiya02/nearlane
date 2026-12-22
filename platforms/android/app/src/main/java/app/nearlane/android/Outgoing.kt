package app.nearlane.android

import android.content.ContentResolver
import android.content.Context
import android.net.Uri
import android.provider.DocumentsContract
import android.provider.DocumentsContract.Document
import android.provider.OpenableColumns
import android.system.ErrnoException
import android.system.OsConstants
import android.webkit.MimeTypeMap
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.core.content.edit
import java.io.File
import java.io.IOException
import java.util.UUID
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/** What the user is about to send. */
class Draft {
    val files = mutableStateListOf<DraftFile>()
    val message = TextFieldState()

    val isEmpty get() = files.isEmpty() && message.text.isBlank()

    /** Whether there is something to send, and all of it was copied. */
    val isReady get() = !isEmpty && files.all { it.copy != null }

    fun write(text: CharSequence) {
        message.edit {
            if (length > 0) append("\n")
            append(text)
        }
    }
}

/** A file or folder in the draft, which is still being copied while [copy] is null. */
class DraftFile {
    /** The folder that holds the copy. */
    val place = UUID.randomUUID().toString()
    var name by mutableStateOf("")
    var isFolder by mutableStateOf(false)
    var progress by mutableStateOf<Float?>(null)
    var copy by mutableStateOf<File?>(null)
    var job: Job? = null
}

/**
 * Copies of what the user sends. What other apps hand over is not a file, and can be read only for
 * a while. The copies stay until their transfer is done, even across restarts, so that it can be
 * repeated.
 */
class Outgoing(context: Context, private val scope: CoroutineScope) {
    private val resolver = context.contentResolver
    // Not the cache, which the system may empty while a transfer waits for its device.
    private val folder = File(context.filesDir, "outgoing")
    private val used = context.getSharedPreferences("outgoing", Context.MODE_PRIVATE)
    private var isFirst = true

    init {
        delete(folder.list().orEmpty().toSet() - used.all.keys.flatMap(::places).toSet())
    }

    /**
     * Copies [source] into [file], and fails with an [IOException]. Returns false if something in a
     * folder could not be read and is missing.
     */
    suspend fun copy(source: Uri, file: DraftFile): Boolean = withContext(Dispatchers.IO) {
        reading {
            val place = File(folder, file.place)
            if (!place.mkdirs()) throw IOException("cannot create $place")
            val document = resolver.describe(source)
            file.isFolder = document.isFolder
            file.name = document.name
            val target = File(place, document.name)
            val isComplete = if (document.isFolder) {
                copyFolder(source, document.id, target)
            } else {
                copyFile(source, document, target) { done -> if (document.size > 0) file.progress = done.toFloat() / document.size }
                true
            }
            file.copy = target
            isComplete
        }
    }

    private suspend fun copyFolder(tree: Uri, id: String, target: File): Boolean {
        val children = resolver.children(tree, id)
        if (!target.mkdir()) throw IOException("cannot create $target")
        var isComplete = true
        for (child in children) {
            val copy = unusedFile(target, child.name)
            try {
                reading {
                    if (child.isFolder) isComplete = copyFolder(tree, child.id, copy) && isComplete
                    else copyFile(DocumentsContract.buildDocumentUriUsingTree(tree, child.id), child, copy) {}
                }
            } catch (err: IOException) {
                if (err.isStorageFull) throw err
                copy.deleteRecursively()
                isComplete = false
            }
        }
        return isComplete
    }

    /** Other apps may refuse or be broken, and then fail in their own ways. */
    private inline fun <T> reading(block: () -> T): T = try {
        block()
    } catch (err: CancellationException) {
        throw err
    } catch (err: RuntimeException) {
        throw IOException(err)
    }

    private suspend fun copyFile(source: Uri, document: SourceDocument, target: File, onProgress: (Long) -> Unit) {
        val input = resolver.openInputStream(source) ?: throw IOException("cannot open $source")
        input.use {
            target.outputStream().use { output ->
                val buffer = ByteArray(256 * 1024)
                var done = 0L
                while (true) {
                    currentCoroutineContext().ensureActive()
                    val count = input.read(buffer)
                    if (count < 0) break
                    output.write(buffer, 0, count)
                    done += count
                    onProgress(done)
                }
            }
        }
        if (document.modifiedMs > 0) target.setLastModified(document.modifiedMs)
    }

    fun transferUses(transfer: String, files: List<DraftFile>) {
        used.edit { putStringSet(transfer, files.mapTo(mutableSetOf()) { it.place }) }
    }

    /** Removes the copy of something that is not sent after all. */
    fun discard(file: DraftFile) {
        file.job?.cancel()
        delete(setOf(file.place), after = file.job)
    }

    fun clean(before: List<Transfer>, after: List<Transfer>) {
        val done = finished(used.all.keys, before, after, isFirst)
        isFirst = false
        if (done.isEmpty()) return
        delete(done.flatMapTo(mutableSetOf(), ::places))
        used.edit { done.forEach(::remove) }
    }

    private fun places(transfer: String): Set<String> = used.getStringSet(transfer, null).orEmpty()

    private fun delete(places: Set<String>, after: Job? = null) {
        if (places.isEmpty()) return
        scope.launch(Dispatchers.IO) {
            after?.join()
            places.forEach { File(folder, it).deleteRecursively() }
        }
    }
}

internal val IOException.isStorageFull get() = (cause as? ErrnoException)?.errno == OsConstants.ENOSPC

/** The transfers in [used] that will not read their files again. */
internal fun finished(used: Set<String>, before: List<Transfer>, after: List<Transfer>, isFirst: Boolean): Set<String> {
    val left = after.associateBy { it.id }
    val known = before.mapTo(mutableSetOf()) { it.id }
    return used.filterTo(mutableSetOf()) { id ->
        val transfer = left[id]
        // One that was started just now may be missing in a snapshot from before.
        if (transfer == null) isFirst || id in known else transfer.status == Transfer.Status.Completed || (transfer.isOver && !transfer.canRetry)
    }
}

private class SourceDocument(val id: String, val name: String, val isFolder: Boolean, val size: Long, val modifiedMs: Long)

private fun ContentResolver.describe(uri: Uri): SourceDocument {
    // Another app could name one of our own files, which it cannot read itself.
    if (uri.scheme != ContentResolver.SCHEME_CONTENT) throw IOException("not shared by an app: $uri")
    if (DocumentsContract.isTreeUri(uri)) {
        val id = DocumentsContract.getTreeDocumentId(uri)
        return documents(DocumentsContract.buildDocumentUriUsingTree(uri, id))?.firstOrNull() ?: throw IOException("no such folder: $uri")
    }
    return documents(uri)?.firstOrNull() ?: SourceDocument("", fileName(uri.lastPathSegment, getType(uri)), false, 0, 0)
}

private fun ContentResolver.children(tree: Uri, id: String): List<SourceDocument> =
    documents(DocumentsContract.buildChildDocumentsUriUsingTree(tree, id)) ?: throw IOException("cannot list $id")

private fun ContentResolver.documents(uri: Uri): List<SourceDocument>? {
    // Without a list of columns, because some apps fail when asked for one they do not have.
    val cursor = query(uri, null, null, null, null) ?: return null
    return cursor.use {
        fun text(column: String) = it.getColumnIndex(column).takeIf { index -> index >= 0 }?.let(it::getString)
        fun number(column: String) = it.getColumnIndex(column).takeIf { index -> index >= 0 }?.let(it::getLong) ?: 0
        buildList {
            while (it.moveToNext()) {
                val type = text(Document.COLUMN_MIME_TYPE) ?: getType(uri)
                add(
                    SourceDocument(
                        id = text(Document.COLUMN_DOCUMENT_ID).orEmpty(),
                        name = fileName(text(OpenableColumns.DISPLAY_NAME), type),
                        isFolder = type == Document.MIME_TYPE_DIR,
                        size = number(OpenableColumns.SIZE),
                        modifiedMs = number(Document.COLUMN_LAST_MODIFIED),
                    ),
                )
            }
        }
    }
}

private const val MAX_NAME_BYTES = 255

/** A name for a file on this device, from one that another app chose. */
internal fun fileName(name: String?, type: String? = null): String {
    val plain = name.orEmpty().trim().map { if (it == '/' || it.isISOControl()) '_' else it }.joinToString("")
    if (plain.any { it != '.' && it != '_' }) return shorten(plain, "")
    val extension = MimeTypeMap.getSingleton().getExtensionFromMimeType(type)
    return listOfNotNull(type?.substringBefore('/')?.takeIf { it.all(Char::isLetter) && it.isNotEmpty() } ?: "file", extension).joinToString(".")
}

/** Makes room for [addition] in front of the extension. */
private fun shorten(name: String, addition: String): String {
    val extension = name.substringAfterLast('.', "").takeIf { it.length in 1..16 && it.length < name.length - 1 }?.let { ".$it" }.orEmpty()
    var stem = name.removeSuffix(extension)
    while ((stem + addition + extension).toByteArray().size > MAX_NAME_BYTES) {
        stem = stem.dropLast(if (stem.last().isLowSurrogate()) 2 else 1)
    }
    return stem + addition + extension
}

/** Some apps have several files with the same name in one folder. */
internal fun unusedFile(folder: File, name: String): File =
    generateSequence(1) { it + 1 }.map { File(folder, if (it == 1) name else shorten(name, " ($it)")) }.first { !it.exists() }
