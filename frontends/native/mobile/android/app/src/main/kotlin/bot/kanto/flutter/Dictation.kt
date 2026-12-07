package bot.kanto.flutter

import android.Manifest
import android.app.Activity
import android.content.Context
import android.content.pm.PackageManager
import android.media.AudioManager
import android.media.MediaRecorder
import android.os.Build
import android.os.SystemClock
import io.flutter.plugin.common.BinaryMessenger
import io.flutter.plugin.common.MethodChannel
import java.io.File
import java.io.RandomAccessFile

/** One microphone recording, private to this Activity. No provider credentials. */
internal class Dictation(
    private val activity: Activity,
    messenger: BinaryMessenger,
    private val staging: File,
) {
    private var recorder: MediaRecorder? = null
    private var file: File? = null
    private var resumed = false
    private var limitAt = 0L
    private var reading = false
    private var readResult: MethodChannel.Result? = null
    private val routes = AudioRoutes(activity.getSystemService(Context.AUDIO_SERVICE) as AudioManager, true)
    private var preferredInput: String? = null
    private fun actual() = if (Build.VERSION.SDK_INT >= 28) recorder?.routedDevice else null

    private class Start(val seconds: Int, val result: MethodChannel.Result) {
        var granted = false
    }

    private var pending: Start? = null

    init {
        MethodChannel(messenger, "bot.kanto.flutter/dictation").setMethodCallHandler { call, result ->
            when (call.method) {
                "routes" -> result.success(routes.snapshot(actual()))
                "selectRoute" -> {
                    preferredInput = (call.arguments as? String)?.takeIf { it.length <= 256 }
                    if (Build.VERSION.SDK_INT >= 28) recorder?.setPreferredDevice(routes.find(preferredInput))
                    result.success(routes.snapshot(actual()))
                }
                "start" -> {
                    val seconds = (call.arguments as? Map<*, *>)?.get("captureLimitSeconds") as? Int
                    if (seconds == null || seconds !in 1..300) {
                        result.error("dictation", "Invalid recording duration.", null)
                    } else if (!resumed || file != null || pending != null || reading) {
                        result.error("dictation", "Recording is unavailable.", null)
                    } else {
                        preferredInput = call.argument<String>("preferredRoute")?.takeIf { it.length <= 256 }
                        val start = Start(seconds, result)
                        pending = start
                        try {
                            if (activity.checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED) {
                                start.granted = true
                                startPending()
                            } else {
                                activity.requestPermissions(arrayOf(Manifest.permission.RECORD_AUDIO), REQUEST)
                            }
                        } catch (error: Exception) {
                            pending = null
                            result.error("dictation", error.message, null)
                        }
                    }
                }
                "stop" -> stop(result)
                "cancel" -> {
                    cancel()
                    result.success(null)
                }
                else -> result.notImplemented()
            }
        }
    }

    @Suppress("DEPRECATION")
    private fun startCapture(seconds: Int) {
        val output = File.createTempFile("dictation-", ".m4a", staging)
        file = output
        val capture = MediaRecorder()
        recorder = capture
        capture.setAudioSource(MediaRecorder.AudioSource.MIC)
        capture.setOutputFormat(MediaRecorder.OutputFormat.MPEG_4)
        capture.setAudioEncoder(MediaRecorder.AudioEncoder.AAC)
        capture.setAudioSamplingRate(24000)
        capture.setAudioEncodingBitRate(64000)
        capture.setMaxDuration(seconds * 1000)
        // MediaRecorder can overshoot its limit slightly while finalizing.
        capture.setMaxFileSize(24L * 1024 * 1024)
        capture.setOnInfoListener { current, what, _ ->
            if (recorder === current &&
                (what == MediaRecorder.MEDIA_RECORDER_INFO_MAX_DURATION_REACHED ||
                    what == MediaRecorder.MEDIA_RECORDER_INFO_MAX_FILESIZE_REACHED)
            ) {
                try {
                    finish(current, atLimit = true)
                } catch (_: Exception) {
                    discard()
                }
            }
        }
        capture.setOutputFile(output.absolutePath)
        capture.prepare()
        if (Build.VERSION.SDK_INT >= 28) capture.setPreferredDevice(routes.find(preferredInput))
        limitAt = SystemClock.elapsedRealtime() + seconds * 1000L
        capture.start()
    }

    private fun finish(current: MediaRecorder, atLimit: Boolean) {
        recorder = null
        try {
            current.stop()
        } catch (error: RuntimeException) {
            // On a limit event the recorder may already have stopped itself.
            if (!atLimit) throw error
        } finally {
            current.release()
        }
    }

    private fun stop(result: MethodChannel.Result) {
        val output = file
        if (output == null) {
            result.error("dictation", "No recording is available.", null)
            return
        }
        try {
            recorder?.let { finish(it, atLimit = SystemClock.elapsedRealtime() >= limitAt) }
        } catch (error: Exception) {
            discard()
            result.error("dictation", error.message, null)
            return
        }
        file = null
        reading = true
        readResult = result
        Thread {
            val bytes = try {
                RandomAccessFile(output, "r").use { input ->
                    val size = input.length()
                    require(size in 0L..MAX_BYTES)
                    ByteArray(size.toInt()).also { input.readFully(it) }
                }
            } catch (_: Exception) {
                null
            } finally {
                output.delete()
            }
            activity.runOnUiThread {
                reading = false
                val reply = readResult
                readResult = null
                if (bytes == null) reply?.error("dictation", "Couldn't read the recording.", null)
                else reply?.success(bytes)
            }
        }.start()
    }

    private fun startPending() {
        val start = pending ?: return
        if (!resumed || !start.granted) return
        pending = null
        try {
            startCapture(start.seconds)
            start.result.success(routes.snapshot(actual()))
        } catch (error: Exception) {
            discard()
            start.result.error("dictation", error.message, null)
        }
    }

    fun permissionResult(requestCode: Int, results: IntArray) {
        if (requestCode != REQUEST) return
        val start = pending ?: return
        if (results.firstOrNull() != PackageManager.PERMISSION_GRANTED) {
            pending = null
            start.result.error("dictation", "Microphone permission was denied.", null)
            return
        }
        start.granted = true
        startPending()
    }

    fun resume() {
        resumed = true
        startPending()
    }

    fun pause() {
        resumed = false
        discard()
    }

    private fun discard() {
        try {
            recorder?.release()
        } finally {
            recorder = null
            file?.delete()
            file = null
            readResult?.error("dictation", "Recording cancelled.", null)
            readResult = null
        }
    }

    fun cancel() {
        discard()
        pending?.result?.error("dictation", "Recording cancelled.", null)
        pending = null
    }

    companion object {
        private const val REQUEST = 723
        private const val MAX_BYTES = 25L * 1024 * 1024
    }
}
