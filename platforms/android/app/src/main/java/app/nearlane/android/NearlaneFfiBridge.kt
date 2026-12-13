package app.nearlane.android

import android.content.ContentResolver
import android.net.Uri
import android.os.ParcelFileDescriptor

/**
 * JNI bridge to the Rust `nearlane-ffi` native library (`libnearlane_ffi.so`) (§4.3, §7.2).
 *
 * Uses `ParcelFileDescriptor.detachFd()` to pass file descriptors directly to Rust without
 * copying into app cache, falling back to streaming when a ContentProvider does not support random access.
 */
object NearlaneFfiBridge {
    init {
        runCatching { System.loadLibrary("nearlane_ffi") }
    }

    external fun nativeStart(dataDir: String, deviceName: String, enableMdns: Boolean): Long
    external fun nativeStop(handle: Long)
    external fun nativeStatusJson(handle: Long): String
    external fun nativePairOpen(handle: Long): String
    external fun nativeSendFiles(
        handle: Long,
        targetAddr: String,
        fleetSpkiHex: String?,
        pathsJson: String
    ): String

    /**
     * Detach a raw POSIX file descriptor from a Content URI for zero-copy Rust reading (§7.2).
     * Returns `-1` if the provider only supports non-seekable streams (caller falls back to stream read).
     */
    fun detachFdOrNull(resolver: ContentResolver, uri: Uri): Int? {
        val pfd: ParcelFileDescriptor = resolver.openFileDescriptor(uri, "r") ?: return null
        return if (pfd.statSize >= 0) {
            pfd.detachFd()
        } else {
            pfd.close()
            null
        }
    }
}
