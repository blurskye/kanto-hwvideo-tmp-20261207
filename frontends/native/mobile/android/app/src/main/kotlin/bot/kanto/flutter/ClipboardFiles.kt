package bot.kanto.flutter

import android.app.Activity
import android.content.ClipData
import android.content.ClipboardManager
import android.content.ContentResolver
import android.content.Context
import android.content.res.AssetFileDescriptor
import android.os.CancellationSignal
import android.os.Handler
import android.os.Looper
import android.provider.OpenableColumns
import android.webkit.MimeTypeMap
import io.flutter.plugin.common.BinaryMessenger
import io.flutter.plugin.common.MethodChannel
import java.io.ByteArrayOutputStream
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicReference

/** Only entered directly from a composer Paste gesture. */
internal class ClipboardFiles(activity: Activity, messenger: BinaryMessenger) {
    init {
        MethodChannel(messenger, "bot.kanto.flutter/clipboard_files").setMethodCallHandler { call, result ->
            if (call.method != "paste") {
                result.notImplemented()
            } else if (!activity.hasWindowFocus()) {
                result.error("clipboard_unavailable", null, null)
            } else {
                val clip = try {
                    (activity.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager).primaryClip
                } catch (_: Exception) {
                    result.error("clipboard_unavailable", null, null)
                    return@setMethodCallHandler
                }
                if (clip == null) {
                    result.success(null)
                    return@setMethodCallHandler
                }
                var hasUri = false
                var explicitText: CharSequence? = null
                for (index in 0 until clip.itemCount) {
                    val item = clip.getItemAt(index)
                    if (item.uri != null) hasUri = true
                    if (explicitText == null) explicitText = item.text
                    if (hasUri && explicitText != null) break
                }
                if (!hasUri) {
                    result.success(null)
                    return@setMethodCallHandler
                }
                val text = explicitText?.take(1_000_000)?.toString()
                when {
                    clip.itemCount > MAX_ITEMS -> result.success(pasteReply(text, error = "clipboard_rejected"))
                    active != null || outstanding >= MAX_READERS ->
                        result.success(pasteReply(text, error = "clipboard_busy"))
                    else -> Paste(result, text).start(activity.applicationContext.contentResolver, clip)
                }
            }
        }
    }

    private class Paste(
        private var reply: MethodChannel.Result?,
        private val text: String?,
    ) {
        private val signal = CancellationSignal()
        private val expired = AtomicBoolean()
        private val descriptor = AtomicReference<AssetFileDescriptor?>()
        // Only the main thread changes these or completes the channel.
        private var reading = true
        private var cancelling = false
        private val timeout = Runnable {
            expired.set(true)
            finish(pasteReply(text, error = "clipboard_timeout"))
            cancelling = true
            Thread {
                try {
                    try {
                        descriptor.getAndSet(null)?.close()
                    } finally {
                        signal.cancel()
                    }
                } catch (_: Exception) {
                    // A provider may ignore cancellation or already have closed.
                } finally {
                    main.post {
                        cancelling = false
                        if (!reading) outstanding--
                    }
                }
            }.start()
        }

        private fun finish(value: Map<String, Any?>) {
            if (active === this) active = null
            reply?.success(value)
            reply = null
        }

        fun start(resolver: ContentResolver, clip: ClipData) {
            active = this
            outstanding++
            main.postDelayed(timeout, 5000L)
            Thread {
                val value = try {
                    pasteReply(text, files = read(resolver, clip))
                } catch (_: Exception) {
                    pasteReply(text, error = "clipboard_rejected")
                }
                main.post {
                    main.removeCallbacks(timeout)
                    reading = false
                    if (!cancelling) outstanding--
                    finish(value)
                }
            }.start()
        }

        private fun read(resolver: ContentResolver, clip: ClipData): List<Map<String, Any>> {
            val content = (0 until clip.itemCount).mapNotNull { clip.getItemAt(it).uri }
                .filter { it.scheme == ContentResolver.SCHEME_CONTENT }
                .distinct()
            require(content.isNotEmpty())
            val description = clip.description
            // A single concrete type describes a homogeneous clip. Otherwise
            // use each file's name without calling the provider again.
            val clipMime = (0 until description.mimeTypeCount).asSequence()
                .map { description.getMimeType(it).substringBefore(';').trim().lowercase() }
                .filter {
                    it != "text/uri-list" && it != UNKNOWN_MIME &&
                        (text == null || it != "text/plain") &&
                        it.length <= 128 && MIME_TYPE.matches(it)
                }
                .distinct()
                .singleOrNull()
            val files = mutableListOf<Map<String, Any>>()
            var remaining = 12 * 1024 * 1024
            for (uri in content) {
                check(!expired.get())
                val name = resolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null, signal)
                    ?.use { cursor -> if (cursor.moveToFirst()) cursor.getString(0) else null }
                    ?.substringAfterLast('/')?.substringAfterLast('\\')?.trim()?.take(240)
                    ?.takeIf { it.isNotEmpty() && it != "." && it != ".." && it.none(Char::isISOControl) }
                    ?: throw IllegalArgumentException()
                check(!expired.get())
                val opened = resolver.openAssetFileDescriptor(uri, "r", signal)
                    ?: throw IllegalArgumentException()
                descriptor.set(opened)
                val out = ByteArrayOutputStream()
                try {
                    check(!expired.get())
                    opened.createInputStream().use { stream ->
                        val chunk = ByteArray(8192)
                        while (true) {
                            check(!expired.get())
                            val count = stream.read(chunk)
                            if (count <= 0) break
                            require(count <= remaining)
                            remaining -= count
                            out.write(chunk, 0, count)
                        }
                    }
                } finally {
                    descriptor.getAndSet(null)?.close()
                }
                val mime = clipMime ?: MimeTypeMap.getSingleton()
                    .getMimeTypeFromExtension(name.substringAfterLast('.', "").lowercase())
                    ?: UNKNOWN_MIME
                files.add(mapOf("name" to name, "mime" to mime, "bytes" to out.toByteArray()))
            }
            return files
        }
    }

    companion object {
        private const val MAX_ITEMS = 8
        private const val MAX_READERS = 2
        private const val UNKNOWN_MIME = "application/octet-stream"
        private val MIME_TYPE = Regex("[a-z0-9][a-z0-9!#$&^_.+-]*/[a-z0-9][a-z0-9!#$&^_.+-]*")
        private val main = Handler(Looper.getMainLooper())
        // Main-thread state shared across Activity recreations. A timed-out
        // reader still occupies a slot until both its read and cleanup finish.
        private var active: Paste? = null
        private var outstanding = 0

        private fun pasteReply(
            text: String?,
            files: List<Map<String, Any>> = emptyList(),
            error: String? = null,
        ): Map<String, Any?> = mapOf("text" to text, "files" to files, "fileError" to error)
    }
}
