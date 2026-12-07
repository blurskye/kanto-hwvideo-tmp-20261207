package bot.kanto.flutter

import android.media.AudioDeviceInfo
import android.media.AudioManager
import android.os.Build

/** Route identities stay on the phone. Never report a requested route as the routed device. */
internal class AudioRoutes(private val manager: AudioManager, private val input: Boolean) {
    val supported: Boolean get() = !input || Build.VERSION.SDK_INT >= 28
    private fun key(device: AudioDeviceInfo): String {
        val address = if (Build.VERSION.SDK_INT >= 28) device.address else ""
        return "${device.type}:${address.ifBlank { device.productName.toString() }}".take(256)
    }

    private fun devices(): Map<String, AudioDeviceInfo> {
        if (!supported) return emptyMap()
        val flags = if (input) AudioManager.GET_DEVICES_INPUTS else AudioManager.GET_DEVICES_OUTPUTS
        // Identical, address-less devices cannot be selected reliably by a saved identifier.
        return manager.getDevices(flags).groupBy(::key)
            .mapNotNull { (id, values) -> values.singleOrNull()?.let { id to it } }
            .take(64).toMap()
    }

    fun find(id: String?): AudioDeviceInfo? = id?.let { devices()[it] }

    private fun describe(id: String, device: AudioDeviceInfo): Map<String, Any> = mapOf(
        "id" to id, "name" to device.productName.toString().take(160),
        "input" to device.isSource, "output" to device.isSink,
    )

    fun snapshot(actual: AudioDeviceInfo?): Map<String, Any?> {
        val devices = devices()
        val active = actual?.let { current ->
            devices.entries.find { it.value.id == current.id }?.key
        }
        return mapOf("routes" to devices.map { (id, device) -> describe(id, device) }, "active" to active)
    }
}
