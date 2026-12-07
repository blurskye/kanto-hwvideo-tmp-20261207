//! Opaque frontend request identity, not authority. Entropy failure is a
//! pre-dispatch error, never a clock/counter fallback that can reuse an old ID.
#[cfg(unix)]
pub fn opaque_request_id() -> std::io::Result<String> {
    use rand::{rngs::SysRng, TryRng};
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut bytes = [0_u8; 32];
    SysRng
        .try_fill_bytes(&mut bytes)
        .map_err(|error| std::io::Error::other(error.to_string()))?;
    let mut id = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        id.push(char::from(HEX[usize::from(byte >> 4)]));
        id.push(char::from(HEX[usize::from(byte & 0xf)]));
    }
    Ok(id)
}
#[cfg(windows)]
pub fn opaque_request_id() -> std::io::Result<String> {
    use std::ffi::c_void;

    #[link(name = "bcrypt")]
    extern "system" {
        fn BCryptGenRandom(algorithm: *mut c_void, buffer: *mut u8, len: u32, flags: u32) -> i32;
    }

    const BCRYPT_USE_SYSTEM_PREFERRED_RNG: u32 = 0x0000_0002;
    let mut bytes = [0_u8; 32];
    // SAFETY: The system RNG flag requires a null handle; the buffer is writable for its full length.
    let status = unsafe {
        BCryptGenRandom(
            std::ptr::null_mut(),
            bytes.as_mut_ptr(),
            bytes.len() as u32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status < 0 {
        return Err(std::io::Error::other(format!(
            "System request identity generation failed ({status:#x})."
        )));
    }
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

#[cfg(not(any(unix, windows)))]
pub fn opaque_request_id() -> std::io::Result<String> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "Secure native request identity is unavailable on this platform.",
    ))
}
