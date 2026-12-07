package bot.kanto.flutter

import android.Manifest
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.provider.Settings
import io.flutter.plugin.common.BinaryMessenger
import io.flutter.plugin.common.MethodChannel

/** Android permission and delivery for the Flutter client's daemon reader. */
class PhoneNotifications(private val activity: MainActivity, messenger: BinaryMessenger) {
    private val manager = activity.getSystemService(NotificationManager::class.java)
    private var request: MethodChannel.Result? = null
    private var requestedSound = false

    init {
        if (Build.VERSION.SDK_INT >= 26) {
            manager.createNotificationChannel(
                NotificationChannel(SILENT, "Kanto (silent)", NotificationManager.IMPORTANCE_DEFAULT)
                    .apply { setSound(null, null) }
            )
            manager.createNotificationChannel(
                NotificationChannel(SOUND, "Kanto", NotificationManager.IMPORTANCE_DEFAULT)
            )
        }
        MethodChannel(messenger, "bot.kanto.flutter/notifications").setMethodCallHandler { call, result ->
            when (call.method) {
                "permission" -> result.success(permission(call.argument<Boolean>("sound") == true))
                "request" -> {
                    val sound = call.argument<Boolean>("sound") == true
                    if (Build.VERSION.SDK_INT >= 33 && activity.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
                        if (request != null) result.error("busy", "Permission request already open.", null)
                        else {
                            request = result
                            requestedSound = sound
                            activity.requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), 2401)
                        }
                    } else result.success(permission(sound))
                }
                "settings" -> {
                    val sound = call.argument<Boolean>("sound") == true
                    val intent = if (Build.VERSION.SDK_INT >= 26) {
                        val settings = if (permission(sound) == "channel_blocked") {
                            Intent(Settings.ACTION_CHANNEL_NOTIFICATION_SETTINGS)
                                .putExtra(Settings.EXTRA_CHANNEL_ID, channel(sound))
                        } else {
                            Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS)
                        }
                        settings.putExtra(Settings.EXTRA_APP_PACKAGE, activity.packageName)
                    } else {
                        Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", activity.packageName, null))
                    }
                    activity.startActivity(intent)
                    result.success(null)
                }
                "reconcile" -> {
                    val prefix = call.argument<String>("prefix")
                    if (prefix != null) {
                        val open = call.argument<List<String>>("open").orEmpty().toSet()
                        for (notice in manager.activeNotifications) {
                            val tag = notice.tag ?: continue
                            if (!tag.startsWith(prefix) || tag in open) continue
                            val event = tag.removePrefix(prefix)
                            if (event.startsWith("question:") || event.startsWith("bot-ask:") || event.startsWith("account:")) {
                                manager.cancel(tag, notice.id)
                            }
                        }
                    }
                    result.success(null)
                }
                "show" -> {
                    val sound = call.argument<Boolean>("sound") == true
                    val status = permission(sound)
                    if (status != "granted") {
                        val code = if (status == "channel_blocked") status else "denied"
                        result.error(code, "Notifications are turned off in Android settings.", null)
                    } else try {
                        val id = call.argument<String>("id") ?: throw IllegalArgumentException("Missing notification ID")
                        val intent = Intent(activity, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP or Intent.FLAG_ACTIVITY_SINGLE_TOP)
                        val pending = PendingIntent.getActivity(activity, 0, intent, PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE)
                        manager.notify(id, 0, builder(sound)
                            .setSmallIcon(android.R.drawable.ic_dialog_info)
                            .setContentTitle(call.argument<String>("title"))
                            .setContentText(call.argument<String>("body"))
                            .setContentIntent(pending).setAutoCancel(true).build())
                        result.success(null)
                    } catch (e: Exception) { result.error("delivery", e.message, null) }
                }
                else -> result.notImplemented()
            }
        }
    }

    private fun channel(sound: Boolean) = if (sound) SOUND else SILENT

    @Suppress("DEPRECATION")
    private fun builder(sound: Boolean): Notification.Builder =
        if (Build.VERSION.SDK_INT >= 26) Notification.Builder(activity, channel(sound))
        else Notification.Builder(activity)
            .setDefaults(if (sound) Notification.DEFAULT_SOUND else 0)

    private fun permission(sound: Boolean): String {
        if (manager.areNotificationsEnabled()) {
            if (Build.VERSION.SDK_INT >= 26 &&
                manager.getNotificationChannel(channel(sound))?.importance == NotificationManager.IMPORTANCE_NONE
            ) return "channel_blocked"
            return "granted"
        }
        if (Build.VERSION.SDK_INT >= 33 && (!activity.getPreferences(0).getBoolean("notification-requested", false) || activity.shouldShowRequestPermissionRationale(Manifest.permission.POST_NOTIFICATIONS))) return "denied"
        return "settings"
    }

    fun permissionResult(code: Int) {
        if (code != 2401) return
        activity.getPreferences(0).edit().putBoolean("notification-requested", true).apply()
        request?.success(permission(requestedSound))
        request = null
    }

    fun dispose() {
        request?.error("closed", "Permission request closed.", null)
        request = null
    }

    companion object {
        private const val SILENT = "kanto-silent"
        private const val SOUND = "kanto-sound"
    }
}
