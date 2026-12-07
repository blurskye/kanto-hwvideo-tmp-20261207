package bot.kanto.flutter

import android.app.Dialog
import android.content.Context
import android.graphics.Color
import android.os.Bundle
import android.view.Gravity
import android.view.Surface
import android.view.WindowManager
import android.widget.FrameLayout
import android.widget.ImageButton
import android.widget.MediaController
import android.widget.VideoView
import io.flutter.embedding.android.FlutterActivity
import io.flutter.embedding.engine.FlutterEngine
import io.flutter.plugin.common.MethodChannel
import java.io.File

/** Native entry points of the Kanto bridge library. */
object KantoNative {
    init {
        System.loadLibrary("kanto_mobile_bridge")
    }

    /** Hands the application context to the Rust crates that need it. */
    @JvmStatic
    external fun initialize(context: Context)

    /** The live browser picture of texture [texture] is drawn on [surface] from now on. */
    @JvmStatic
    external fun attachLive(texture: Long, surface: Surface)

    /** The surface of texture [texture] goes away; nothing draws on it once this returns. */
    @JvmStatic
    external fun detachLive(texture: Long)
}

class MainActivity : FlutterActivity() {
    companion object {
        private var videoCacheSwept = false
        private var mediaCacheSwept = false
        private var videoCacheOwner: MainActivity? = null
    }

    private var notifications: PhoneNotifications? = null
    private var browserAudio: BrowserAudio? = null
    private var liveTextures: LiveTextures? = null
    private var dictation: Dictation? = null
    private var videoDialog: Dialog? = null
    private var videoView: VideoView? = null
    private var resumed = false
    private val mediaCache by lazy {
        File(cacheDir, "kanto-media").apply {
            if (!mediaCacheSwept) {
                deleteRecursively()
                mediaCacheSwept = true
            }
            mkdirs()
        }
    }
    private val videoCache by lazy { File(mediaCache, "video").apply { mkdirs() } }

    override fun onResume() {
        super.onResume()
        resumed = true
        dictation?.resume()
    }

    override fun onPause() {
        resumed = false
        browserAudio?.stop()
        dictation?.pause()
        videoView?.pause()
        super.onPause()
    }

    override fun onRequestPermissionsResult(requestCode: Int, permissions: Array<out String>, grantResults: IntArray) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults)
        notifications?.permissionResult(requestCode)
        dictation?.permissionResult(requestCode, grantResults)
    }

    override fun onDestroy() {
        notifications?.dispose()
        browserAudio?.stop()
        liveTextures?.dispose()
        dictation?.cancel()
        stopVideoPreview()
        super.onDestroy()
    }

    private fun playVideo(path: String?, name: String?, result: MethodChannel.Result) {
        if (videoDialog != null) {
            result.error("video_busy", "A video is already open.", null)
            return
        }
        val file = path?.let { File(it).canonicalFile }
        if (videoCacheOwner !== this || file == null || !file.isFile ||
            !file.path.startsWith(videoCache.canonicalPath + File.separator)
        ) {
            result.error("video_path", "The video file is unavailable.", null)
            return
        }
        val dialog = Dialog(this, android.R.style.Theme_Black_NoTitleBar_Fullscreen)
        val root = FrameLayout(this).apply { setBackgroundColor(Color.BLACK) }
        val video = VideoView(this)
        val controls = MediaController(this)
        controls.setAnchorView(root)
        video.setMediaController(controls)
        root.addView(video, FrameLayout.LayoutParams(-1, -1, Gravity.CENTER))
        val close = ImageButton(this).apply {
            contentDescription = "Close preview"
            setImageResource(android.R.drawable.ic_menu_close_clear_cancel)
            setColorFilter(Color.WHITE)
            setBackgroundColor(Color.TRANSPARENT)
            setOnClickListener { dialog.dismiss() }
        }
        val touch = (48 * resources.displayMetrics.density).toInt()
        root.addView(close, FrameLayout.LayoutParams(touch, touch, Gravity.TOP or Gravity.END))
        dialog.setContentView(root)
        var error: String? = null
        dialog.setOnDismissListener {
            video.stopPlayback()
            videoDialog = null
            videoView = null
            if (error == null) result.success(null)
            else result.error("video_playback", error, null)
        }
        video.setOnErrorListener { _, _, _ ->
            error = "Android could not play this video format."
            dialog.dismiss()
            true
        }
        video.setOnPreparedListener {
            if (resumed && videoDialog === dialog) {
                video.start()
                controls.show()
            }
        }
        videoDialog = dialog
        videoView = video
        dialog.setTitle(name ?: "Video")
        dialog.show()
        dialog.window?.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        video.setVideoPath(file.path)
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        if (!videoCacheSwept) {
            videoCacheSwept = true
            // Remove old previews that predate the dedicated video cache.
            cacheDir.listFiles()
                ?.filter { it != videoCache && it.isDirectory && it.name.startsWith("video-") }
                ?.forEach { it.deleteRecursively() }
        }
        super.onCreate(savedInstanceState)
        KantoNative.initialize(applicationContext)
    }

    private fun openVideoCache(result: MethodChannel.Result) {
        val cache = videoCache
        if (videoCacheOwner == null && videoDialog == null &&
            (cache.isDirectory || cache.mkdirs())
        ) {
            // A new download may clean up files that its predecessor left behind.
            cache.listFiles()
                ?.filter { it.isDirectory && it.name.startsWith("video-") }
                ?.forEach { it.deleteRecursively() }
            if (cache.list()?.isEmpty() == true) {
                val path = cache.canonicalPath
                videoCacheOwner = this
                result.success(path)
                return
            }
        }
        result.error("video_cache", "The video cache is unavailable.", null)
    }

    private fun stopVideoPreview() {
        videoView?.stopPlayback()
        videoDialog?.dismiss()
        if (videoCacheOwner === this) videoCacheOwner = null
    }

    override fun configureFlutterEngine(flutterEngine: FlutterEngine) {
        super.configureFlutterEngine(flutterEngine)
        notifications = PhoneNotifications(this, flutterEngine.dartExecutor.binaryMessenger)
        browserAudio = BrowserAudio(applicationContext, flutterEngine.dartExecutor.binaryMessenger)
        liveTextures = LiveTextures(flutterEngine.renderer, flutterEngine.dartExecutor.binaryMessenger)
        dictation = Dictation(this, flutterEngine.dartExecutor.binaryMessenger, mediaCache)
        ClipboardFiles(this, flutterEngine.dartExecutor.binaryMessenger)
        MethodChannel(flutterEngine.dartExecutor.binaryMessenger, "bot.kanto.flutter/app")
            .setMethodCallHandler { call, result ->
                if (call.method == "version") {
                    @Suppress("DEPRECATION")
                    val info = packageManager.getPackageInfo(packageName, 0)
                    result.success(info.versionName)
                } else {
                    result.notImplemented()
                }
            }
        flutterEngine.addEngineLifecycleListener(object : FlutterEngine.EngineLifecycleListener {
            override fun onPreEngineRestart() = stopVideoPreview()

            override fun onEngineWillDestroy() = stopVideoPreview()
        })
        MethodChannel(flutterEngine.dartExecutor.binaryMessenger, "bot.kanto.flutter/media")
            .setMethodCallHandler { call, result ->
                when (call.method) {
                    "cacheDir" -> openVideoCache(result)
                    "releaseCacheDir" -> {
                        if (videoCacheOwner === this && videoDialog == null) videoCacheOwner = null
                        result.success(null)
                    }
                    "playVideo" -> playVideo(call.argument<String>("path"), call.argument<String>("name"), result)
                    "closeVideo" -> {
                        videoDialog?.dismiss()
                        result.success(null)
                    }
                    else -> result.notImplemented()
                }
            }
        // The private files directory comes from the Activity itself. Pairings and
        // saved machines are stored there, and the Rust side accepts no other path.
        MethodChannel(flutterEngine.dartExecutor.binaryMessenger, "bot.kanto.flutter/files")
            .setMethodCallHandler { call, result ->
                when (call.method) {
                    "filesDir" -> result.success(filesDir.canonicalPath)
                    "noBackupFilesDir" -> result.success(noBackupFilesDir.canonicalPath)
                    else -> result.notImplemented()
                }
            }
    }

}
