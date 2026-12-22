package app.nearlane.android

import android.app.DownloadManager
import android.content.ActivityNotFoundException
import android.content.ClipData
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Environment
import android.provider.DocumentsContract
import androidx.core.content.FileProvider
import java.io.File

// Hands over to other apps what was received.

private fun Context.link(file: File): Uri = FileProvider.getUriForFile(this, "$packageName.files", file)

/** Opens a file in its app, or shows a folder. Several files are shown in their folder. */
private fun Context.openIntent(saved: List<String>): Intent {
    val file = File(saved.first())
    if (saved.size > 1) return folderIntent(file.parentFile)
    if (file.isDirectory) return folderIntent(file)
    val link = link(file)
    return Intent(Intent.ACTION_VIEW)
        .setDataAndType(link, contentResolver.getType(link))
        .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK)
}

/** There is no official way to show a folder, but the system's own app for files understands this. */
fun folderIntent(folder: File?): Intent {
    val storage = Environment.getExternalStorageDirectory()
    val document = DocumentsContract.buildDocumentUri(
        "com.android.externalstorage.documents",
        "primary:${folder?.relativeToOrNull(storage)?.path ?: Environment.DIRECTORY_DOWNLOADS}",
    )
    return Intent(Intent.ACTION_VIEW)
        .setDataAndType(document, DocumentsContract.Document.MIME_TYPE_DIR)
        .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
}

/** Returns whether something could be shown. */
fun Context.open(saved: List<String>): Boolean {
    if (saved.none { File(it).exists() }) return false
    if (!launch(openIntent(saved))) showFolder(File(saved.first()).parentFile)
    return true
}

fun Context.showFolder(folder: File?) {
    if (!launch(folderIntent(folder))) launch(Intent(DownloadManager.ACTION_VIEW_DOWNLOADS))
}

fun Context.share(saved: List<String>) {
    val links = saved.map(::File).filter { it.isFile }.map(::link)
    if (links.isEmpty()) return
    val send = if (links.size == 1) {
        Intent(Intent.ACTION_SEND).putExtra(Intent.EXTRA_STREAM, links.first()).setType(contentResolver.getType(links.first()))
    } else {
        Intent(Intent.ACTION_SEND_MULTIPLE).putParcelableArrayListExtra(Intent.EXTRA_STREAM, ArrayList(links)).setType("*/*")
    }
    // The permission to read goes along only with what is in here.
    send.clipData = ClipData.newRawUri(null, links.first()).apply { links.drop(1).forEach { addItem(ClipData.Item(it)) } }
    launch(Intent.createChooser(send.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION), null))
}

fun Context.launch(intent: Intent): Boolean = try {
    startActivity(intent)
    true
} catch (_: ActivityNotFoundException) {
    false
} catch (_: SecurityException) {
    // An app that offers itself for this but may not be started.
    false
}

fun Context.showReceived(model: AppModel) {
    model.thisDevice?.let { showFolder(File(it.receiveDir)) }
}
