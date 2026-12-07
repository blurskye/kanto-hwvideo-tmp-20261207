package bot.kanto.flutter

import android.content.Context
import android.media.AudioAttributes
import android.media.AudioFocusRequest
import android.media.AudioFormat
import android.media.AudioManager
import android.media.AudioTrack
import android.os.Build
import io.flutter.plugin.common.BinaryMessenger
import io.flutter.plugin.common.MethodChannel

private const val PCM_FRAME_BYTES = 4

/** Bounded live PCM output. It never plays after focus or foreground is lost. */
class BrowserAudio(context: Context, messenger: BinaryMessenger) {
    private val manager = context.getSystemService(Context.AUDIO_SERVICE) as AudioManager
    private val routes = AudioRoutes(manager, false)
    private var preferredOutput: String? = null
    private var track: AudioTrack? = null
    private var pending: ByteArray? = null
    private val attributes = AudioAttributes.Builder()
        .setUsage(AudioAttributes.USAGE_MEDIA)
        .setContentType(AudioAttributes.CONTENT_TYPE_MOVIE).build()
    private val listener = AudioManager.OnAudioFocusChangeListener { change ->
        if (change != AudioManager.AUDIOFOCUS_GAIN) stop()
    }
    private var focus: AudioFocusRequest? = null

    init {
        MethodChannel(messenger, "bot.kanto.flutter/browser_audio").setMethodCallHandler { call, result ->
            try {
                when (call.method) {
                    "routes" -> result.success(routes.snapshot(track?.routedDevice))
                    "selectRoute" -> {
                        preferredOutput = (call.arguments as? String)?.takeIf { it.length <= 256 }
                        track?.setPreferredDevice(routes.find(preferredOutput))
                        result.success(routes.snapshot(track?.routedDevice))
                    }
                    "start" -> {
                        preferredOutput = call.argument<String>("preferredRoute")?.takeIf { it.length <= 256 }
                        stop()
                        val granted = if (Build.VERSION.SDK_INT >= 26) {
                            focus = AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN)
                                .setAudioAttributes(attributes).setOnAudioFocusChangeListener(listener).build()
                            manager.requestAudioFocus(focus!!)
                        } else {
                            @Suppress("DEPRECATION")
                            manager.requestAudioFocus(listener, AudioManager.STREAM_MUSIC, AudioManager.AUDIOFOCUS_GAIN)
                        }
                        check(granted == AudioManager.AUDIOFOCUS_REQUEST_GRANTED) { "Audio focus is unavailable." }
                        val format = AudioFormat.Builder().setSampleRate(48000)
                            .setChannelMask(AudioFormat.CHANNEL_OUT_STEREO)
                            .setEncoding(AudioFormat.ENCODING_PCM_16BIT).build()
                        track = AudioTrack.Builder().setAudioAttributes(attributes).setAudioFormat(format)
                            .setBufferSizeInBytes(maxOf(19200, AudioTrack.getMinBufferSize(48000,
                                AudioFormat.CHANNEL_OUT_STEREO, AudioFormat.ENCODING_PCM_16BIT)))
                            .setTransferMode(AudioTrack.MODE_STREAM).build()
                        check(track!!.state == AudioTrack.STATE_INITIALIZED) { "Audio output is unavailable." }
                        track!!.setPreferredDevice(routes.find(preferredOutput))
                        track!!.play()
                        result.success(routes.snapshot(track?.routedDevice))
                    }
                    "push" -> {
                        val output = checkNotNull(track) { "Audio stopped. Press Unmute to resume." }
                        val bytes = call.arguments as ByteArray
                        require(bytes.size <= 192000 && bytes.size % PCM_FRAME_BYTES == 0) {
                            "Invalid browser audio."
                        }
                        push(output, bytes)
                        result.success(null)
                    }
                    "flush" -> {
                        pending = null
                        track?.let { it.pause(); it.flush(); it.play() }
                        result.success(null)
                    }
                    "stop" -> { stop(); result.success(null) }
                    else -> result.notImplemented()
                }
            } catch (error: Exception) {
                stop()
                result.error("browser_audio", error.message, null)
            }
        }
    }

    private fun push(output: AudioTrack, bytes: ByteArray) {
        val capacity = output.bufferSizeInFrames * PCM_FRAME_BYTES
        val previous = pending
        pending = null
        val fresh = when {
            bytes.size > capacity -> bytes.copyOfRange(bytes.size - capacity, bytes.size)
            previous == null || bytes.size == capacity -> bytes
            else -> {
                val keep = minOf(previous.size, capacity - bytes.size)
                previous.copyOfRange(previous.size - keep, previous.size) + bytes
            }
        }
        if (fresh.isEmpty()) return
        val written = write(output, fresh)
        if (written < fresh.size) {
            // The queue is behind. Flush, then offer the newest frames again, including any
            // prefix just flushed. A flush need not make the full capacity writable yet.
            output.pause()
            output.flush()
            val recovered = write(output, fresh)
            if (recovered < fresh.size) pending = fresh.copyOfRange(recovered, fresh.size)
            output.play()
        }
    }

    private fun write(output: AudioTrack, bytes: ByteArray): Int {
        val written = output.write(bytes, 0, bytes.size, AudioTrack.WRITE_NON_BLOCKING)
        check(written in 0..bytes.size && written % PCM_FRAME_BYTES == 0) {
            "Browser audio could not be played."
        }
        return written
    }

    fun stop() {
        pending = null
        track?.let { it.pause(); it.flush(); it.release() }
        track = null
        if (Build.VERSION.SDK_INT >= 26) focus?.let { manager.abandonAudioFocusRequest(it) }
        else {
            @Suppress("DEPRECATION")
            manager.abandonAudioFocus(listener)
        }
        focus = null
    }
}
