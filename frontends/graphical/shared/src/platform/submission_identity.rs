//! Platform entropy for new requests. Retries retain the original identity.
use kanto_contracts::runs::submissions::ComposerSubmissionReference;

pub(crate) fn new_reference(runtime_id: &str) -> Result<ComposerSubmissionReference, String> {
    let reference = ComposerSubmissionReference {
        runtime_id: runtime_id.to_owned(),
        nonce: opaque_id()
            .ok_or_else(|| "Couldn't send: this device's identity isn't available.".to_owned())?,
    };
    if !reference.is_valid() {
        return Err("Connect to the machine before sending.".into());
    }
    Ok(reference)
}
#[cfg(target_arch = "wasm32")]
pub(crate) fn opaque_id() -> Option<String> {
    let crypto = web_sys::window()?.crypto().ok()?;
    let mut bytes = [0_u8; 32];
    crypto.get_random_values_with_u8_array(&mut bytes).ok()?;
    Some(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn opaque_id() -> Option<String> {
    kanto_platform::request_identity::opaque_request_id().ok()
}

pub(crate) fn nonce() -> Result<String, String> {
    opaque_id().ok_or_else(|| "Couldn't send: this device's identity isn't available.".into())
}
