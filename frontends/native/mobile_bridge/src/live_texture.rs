//! The app textures the live picture is drawn on, by Flutter texture id. On Android the
//! app hands each texture's surface over through JNI and the decoder draws on it. On iOS
//! the app registers a texture that takes the newest CVPixelBuffer when Flutter paints.
//! Elsewhere (host tests) there is no texture: pictures stay in memory.

use crate::live::Live;
use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex, MutexGuard, Weak},
};

#[derive(Default)]
struct Texture {
    /// Bumped whenever what the decoder draws on changes, which restarts it.
    generation: u64,
    /// The browser screen drawing on this texture.
    owner: Weak<Live>,
    #[cfg(target_os = "android")]
    window: Option<kanto_video::Window>,
    #[cfg(any(target_os = "ios", target_os = "macos"))]
    apple: apple::Slot,
}

impl Texture {
    /// Nothing refers to it any more.
    fn unused(&self) -> bool {
        #[cfg(target_os = "android")]
        if self.window.is_some() {
            return false;
        }
        #[cfg(any(target_os = "ios", target_os = "macos"))]
        if self.apple.notify.is_some() {
            return false;
        }
        self.owner.strong_count() == 0
    }
}

static TEXTURES: LazyLock<Mutex<HashMap<i64, Texture>>> = LazyLock::new(Default::default);

fn textures() -> MutexGuard<'static, HashMap<i64, Texture>> {
    TEXTURES
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Lets `owner` draw on `texture`: a change of its surface restarts the owner's decoder.
pub(crate) fn bind(texture: i64, owner: Weak<Live>) {
    if texture != 0 {
        textures().entry(texture).or_default().owner = owner;
    }
}

/// `owner` no longer draws on `texture`.
pub(crate) fn unbind(texture: i64, owner: &Live) {
    let mut textures = textures();
    let Some(entry) = textures.get_mut(&texture) else {
        return;
    };
    if std::ptr::eq(entry.owner.as_ptr(), owner) {
        entry.owner = Weak::new();
    }
    if entry.unused() {
        textures.remove(&texture);
    }
}

/// Changes `texture` with `change` and tells its owner, outside the lock, so its decoder
/// starts again on what it draws on now. Returns what `change` gave back, dropped by the
/// caller only after the old decoder stopped.
fn change<T>(texture: i64, change: impl FnOnce(&mut Texture) -> T) -> T {
    let (owner, result) = {
        let mut textures = textures();
        let entry = textures.entry(texture).or_default();
        let result = change(entry);
        entry.generation += 1;
        let owner = entry.owner.clone();
        if entry.unused() {
            textures.remove(&texture);
        }
        (owner, result)
    };
    if let Some(live) = owner.upgrade() {
        live.output_changed();
    }
    result
}

/// What the decoder for `texture` draws on, with the texture's generation. None while it
/// has nothing to draw on.
pub(crate) fn output(texture: i64) -> Option<(u64, kanto_live::Output)> {
    #[cfg(target_os = "android")]
    {
        let textures = textures();
        let entry = textures.get(&texture)?;
        let window = entry.window.clone()?;
        Some((entry.generation, kanto_live::Output::Surface(window)))
    }
    #[cfg(target_os = "ios")]
    {
        let textures = textures();
        let entry = textures.get(&texture)?;
        entry.apple.notify.is_some().then_some((
            entry.generation,
            kanto_live::Output::Native(Default::default()),
        ))
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        let _ = texture;
        Some((0, kanto_live::Output::Bgra))
    }
}

/// Shows a BGRA picture on `texture`. Only iOS draws these (its software decoder); the
/// Android decoders draw on the surface themselves.
#[cfg_attr(not(target_os = "ios"), allow(unused_variables))]
pub(crate) fn present_bgra(texture: i64, width: u32, height: u32, pixels: &[u8]) {
    #[cfg(target_os = "ios")]
    if let Some(buffer) = apple::from_bgra(width, height, pixels) {
        apple::show(&mut textures(), texture, buffer);
    }
}

/// Shows a decoded CVPixelBuffer on `texture`.
#[cfg(any(target_os = "macos", target_os = "ios"))]
pub(crate) fn present(texture: i64, buffer: &kanto_video::PixelBuffer) {
    apple::show(&mut textures(), texture, apple::Retained::of(buffer));
}

#[cfg(target_os = "android")]
mod android {
    use std::ffi::c_void;

    /// The surface of Flutter texture `texture` is ready to draw on (created, or back after
    /// the app returned to the foreground).
    #[unsafe(no_mangle)]
    pub extern "system" fn Java_bot_kanto_flutter_KantoNative_attachLive(
        env: *mut c_void,
        _class: *mut c_void,
        texture: i64,
        surface: *mut c_void,
    ) {
        // SAFETY: JNI calls this with the calling thread's environment and a local
        // reference to a live android.view.Surface; ANativeWindow_fromSurface takes its own
        // reference to the window.
        let window = unsafe { kanto_video::Window::from_surface(env, surface) };
        let old = super::change(texture, |entry| {
            std::mem::replace(&mut entry.window, window)
        });
        drop(old);
    }

    /// The surface of `texture` is about to go away. The decoder drawing on it has stopped
    /// when this returns.
    #[unsafe(no_mangle)]
    pub extern "system" fn Java_bot_kanto_flutter_KantoNative_detachLive(
        _env: *mut c_void,
        _class: *mut c_void,
        texture: i64,
    ) {
        let old = super::change(texture, |entry| entry.window.take());
        drop(old);
    }
}

#[cfg(any(target_os = "ios", target_os = "macos"))]
mod apple {
    use super::Texture;
    use std::{collections::HashMap, ffi::c_void};

    #[derive(Default)]
    pub(super) struct Slot {
        /// Tells the app's texture a new picture is ready.
        pub notify: Option<Notifier>,
        /// The newest picture, until the texture takes it.
        pub latest: Option<Retained>,
    }

    pub(super) struct Notifier {
        call: extern "C" fn(*mut c_void),
        context: *mut c_void,
    }

    // SAFETY: the app's callback and its context may be used from any thread; the app
    // keeps the context alive until it unregisters, and calls happen under the lock that
    // unregistering takes.
    unsafe impl Send for Notifier {}

    /// One reference to a CVPixelBufferRef.
    pub(super) struct Retained(*mut c_void);

    // SAFETY: CVPixelBuffer reference counting is thread safe, and the buffer is not
    // written once decoded.
    unsafe impl Send for Retained {}

    impl Retained {
        pub fn of(buffer: &kanto_video::PixelBuffer) -> Self {
            let pointer = buffer.as_ptr();
            // SAFETY: the decoder's buffer is a valid CVPixelBufferRef; this takes our own
            // reference to it.
            unsafe { CFRetain(pointer) };
            Self(pointer)
        }

        /// Hands the reference to the caller.
        fn into_raw(self) -> *mut c_void {
            let pointer = self.0;
            std::mem::forget(self);
            pointer
        }
    }

    impl Drop for Retained {
        fn drop(&mut self) {
            // SAFETY: this owns one reference to a valid CVPixelBufferRef.
            unsafe { CFRelease(self.0) };
        }
    }

    /// Keeps `buffer` as the newest picture of `texture` and tells the app's texture.
    pub(super) fn show(textures: &mut HashMap<i64, Texture>, texture: i64, buffer: Retained) {
        let Some(entry) = textures.get_mut(&texture) else {
            return;
        };
        let Some(notify) = &entry.apple.notify else {
            return;
        };
        let old = entry.apple.latest.replace(buffer);
        (notify.call)(notify.context);
        drop(old);
    }

    /// A Metal-compatible, IOSurface-backed 32BGRA CVPixelBuffer holding `pixels`.
    #[cfg(target_os = "ios")]
    pub(super) fn from_bgra(width: u32, height: u32, pixels: &[u8]) -> Option<Retained> {
        const BGRA: u32 = u32::from_be_bytes(*b"BGRA");
        let (width, height) = (usize::try_from(width).ok()?, usize::try_from(height).ok()?);
        let row = width.checked_mul(4)?;
        if width == 0 || height == 0 || pixels.len() != row.checked_mul(height)? {
            return None;
        }
        // SAFETY: every CoreFoundation object made here is released before returning, the
        // buffer is written only between its lock and unlock, and each row copy stays inside
        // both the source and the buffer's row (bytes per row is at least width * 4).
        unsafe {
            let empty = CFDictionaryCreate(
                kCFAllocatorDefault,
                std::ptr::null(),
                std::ptr::null(),
                0,
                std::ptr::addr_of!(kCFTypeDictionaryKeyCallBacks),
                std::ptr::addr_of!(kCFTypeDictionaryValueCallBacks),
            );
            let keys = [
                kCVPixelBufferIOSurfacePropertiesKey,
                kCVPixelBufferMetalCompatibilityKey,
            ];
            let values = [empty, kCFBooleanTrue];
            let attributes = CFDictionaryCreate(
                kCFAllocatorDefault,
                keys.as_ptr(),
                values.as_ptr(),
                2,
                std::ptr::addr_of!(kCFTypeDictionaryKeyCallBacks),
                std::ptr::addr_of!(kCFTypeDictionaryValueCallBacks),
            );
            let mut buffer = std::ptr::null_mut();
            let made = CVPixelBufferCreate(
                kCFAllocatorDefault,
                width,
                height,
                BGRA,
                attributes,
                &mut buffer,
            );
            CFRelease(attributes);
            CFRelease(empty);
            if made != 0 || buffer.is_null() {
                return None;
            }
            let buffer = Retained(buffer);
            if CVPixelBufferLockBaseAddress(buffer.0, 0) != 0 {
                return None;
            }
            let base = CVPixelBufferGetBaseAddress(buffer.0).cast::<u8>();
            let stride = CVPixelBufferGetBytesPerRow(buffer.0);
            if !base.is_null() && stride >= row {
                for (index, source) in pixels.chunks_exact(row).enumerate() {
                    std::ptr::copy_nonoverlapping(source.as_ptr(), base.add(index * stride), row);
                }
            }
            CVPixelBufferUnlockBaseAddress(buffer.0, 0);
            (!base.is_null() && stride >= row).then_some(buffer)
        }
    }

    /// Lets the app's texture `texture` show live pictures: `notify(context)` runs, on any
    /// thread, whenever a new one is ready to take.
    #[unsafe(no_mangle)]
    pub extern "C" fn kanto_live_texture_register(
        texture: i64,
        notify: extern "C" fn(*mut c_void),
        context: *mut c_void,
    ) {
        super::change(texture, |entry| {
            entry.apple.notify = Some(Notifier {
                call: notify,
                context,
            });
        });
    }

    /// The app's texture goes away. No `notify` runs once this returns.
    #[unsafe(no_mangle)]
    pub extern "C" fn kanto_live_texture_unregister(texture: i64) {
        let old = super::change(texture, |entry| std::mem::take(&mut entry.apple));
        drop(old);
    }

    /// The newest picture for `texture` as a CVPixelBufferRef the caller owns (Flutter's
    /// copyPixelBuffer releases it), or null when there is none since the last take.
    #[unsafe(no_mangle)]
    pub extern "C" fn kanto_live_texture_take(texture: i64) -> *mut c_void {
        super::textures()
            .get_mut(&texture)
            .and_then(|entry| entry.apple.latest.take())
            .map_or(std::ptr::null_mut(), Retained::into_raw)
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFRetain(object: *const c_void) -> *const c_void;
        fn CFRelease(object: *const c_void);
    }

    #[cfg(target_os = "ios")]
    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        static kCFAllocatorDefault: *const c_void;
        static kCFBooleanTrue: *const c_void;
        // Only their addresses are used; their layout does not matter here.
        static kCFTypeDictionaryKeyCallBacks: u8;
        static kCFTypeDictionaryValueCallBacks: u8;
        fn CFDictionaryCreate(
            allocator: *const c_void,
            keys: *const *const c_void,
            values: *const *const c_void,
            count: isize,
            key_callbacks: *const u8,
            value_callbacks: *const u8,
        ) -> *const c_void;
    }

    #[cfg(target_os = "ios")]
    #[link(name = "CoreVideo", kind = "framework")]
    extern "C" {
        static kCVPixelBufferIOSurfacePropertiesKey: *const c_void;
        static kCVPixelBufferMetalCompatibilityKey: *const c_void;
        fn CVPixelBufferCreate(
            allocator: *const c_void,
            width: usize,
            height: usize,
            format: u32,
            attributes: *const c_void,
            buffer: *mut *mut c_void,
        ) -> i32;
        fn CVPixelBufferLockBaseAddress(buffer: *mut c_void, flags: u64) -> i32;
        fn CVPixelBufferUnlockBaseAddress(buffer: *mut c_void, flags: u64) -> i32;
        fn CVPixelBufferGetBaseAddress(buffer: *mut c_void) -> *mut c_void;
        fn CVPixelBufferGetBytesPerRow(buffer: *mut c_void) -> usize;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn a_texture_is_forgotten_once_nothing_refers_to_it() {
        let live = Arc::new(Live::default());
        bind(41, Arc::downgrade(&live));
        assert!(textures().contains_key(&41));
        let generation = textures()[&41].generation;
        change(41, |_| ());
        assert_eq!(textures()[&41].generation, generation + 1);
        unbind(41, &live);
        assert!(!textures().contains_key(&41));
        // Texture 0 is no texture.
        bind(0, Arc::downgrade(&live));
        assert!(!textures().contains_key(&0));
    }

    #[test]
    fn host_pictures_stay_in_memory() {
        assert!(matches!(output(7), Some((0, kanto_live::Output::Bgra))));
    }
}
