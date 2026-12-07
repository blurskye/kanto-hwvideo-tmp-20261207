// The live browser texture's C ABI, exported by the Rust bridge
// (frontends/native/mobile_bridge/src/live_texture.rs).
#ifndef KANTO_LIVE_H
#define KANTO_LIVE_H

#include <stdint.h>

/// Texture `texture` takes the live picture; `notify` runs with `context` on the
/// decoding thread whenever a newer picture is ready.
void kanto_live_texture_register(int64_t texture, void (*notify)(void *), void *context);

/// Texture `texture` goes away; nothing reaches it once this returns.
void kanto_live_texture_unregister(int64_t texture);

/// The newest picture of texture `texture` as a retained CVPixelBufferRef, once;
/// NULL when there is none newer.
void *kanto_live_texture_take(int64_t texture);

#endif
