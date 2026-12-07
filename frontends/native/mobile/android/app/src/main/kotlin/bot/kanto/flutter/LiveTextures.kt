package bot.kanto.flutter

import io.flutter.plugin.common.BinaryMessenger
import io.flutter.plugin.common.MethodChannel
import io.flutter.view.TextureRegistry

/**
 * Textures the live browser picture is drawn on. Each texture's surface goes to the Rust
 * bridge, whose decoder draws on it; a new surface (after the app comes back from the
 * background) goes there again and the decoder starts over on it.
 */
class LiveTextures(private val textures: TextureRegistry, messenger: BinaryMessenger) {
    private val producers = mutableMapOf<Long, TextureRegistry.SurfaceProducer>()

    init {
        MethodChannel(messenger, "bot.kanto.flutter/browser_live").setMethodCallHandler { call, result ->
            when (call.method) {
                "create" -> result.success(create())
                "release" -> {
                    (call.arguments as? Number)?.toLong()?.let(::release)
                    result.success(null)
                }
                else -> result.notImplemented()
            }
        }
    }

    private fun create(): Long {
        val producer = textures.createSurfaceProducer()
        val id = producer.id()
        producer.setCallback(object : TextureRegistry.SurfaceProducer.Callback {
            override fun onSurfaceAvailable() = KantoNative.attachLive(id, producer.surface)

            override fun onSurfaceCleanup() = KantoNative.detachLive(id)
        })
        producers[id] = producer
        KantoNative.attachLive(id, producer.surface)
        return id
    }

    private fun release(id: Long) {
        val producer = producers.remove(id) ?: return
        producer.setCallback(null)
        KantoNative.detachLive(id)
        producer.release()
    }

    fun dispose() {
        producers.keys.toList().forEach(::release)
    }
}
