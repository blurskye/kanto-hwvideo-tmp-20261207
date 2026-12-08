//! Device-local read-through cache for server payloads (bootstrap, transcripts).
//! Entries never leave the device: they carry a format version, are bounded by
//! a payload budget, and are only ever read back into local view state.

#[cfg(any(target_arch = "wasm32", test))]
const MAX_BYTES: usize = 2 * 1024 * 1024;
#[cfg(any(target_arch = "wasm32", test))]
const VERSION: u32 = 1;

#[cfg(any(target_arch = "wasm32", test))]
#[derive(serde::Serialize, serde::Deserialize)]
struct Envelope {
    version: u32,
    payload: String,
}

#[cfg(target_arch = "wasm32")]
fn entry_key(scope: &str) -> String {
    format!("kanto.cache.{scope}")
}

#[cfg(any(target_arch = "wasm32", test))]
fn encode(scope: &str, payload: String) -> Result<String, String> {
    if payload.len() > MAX_BYTES {
        return Err(format!("The {scope} cache is too large for this device."));
    }
    serde_json::to_string(&Envelope {
        version: VERSION,
        payload,
    })
    .map_err(|_| "Could not encode the cache entry.".to_owned())
}

#[cfg(any(target_arch = "wasm32", test))]
fn decode(raw: &str) -> Option<String> {
    let envelope: Envelope = serde_json::from_str(raw).ok()?;
    (envelope.version == VERSION && envelope.payload.len() <= MAX_BYTES).then_some(envelope.payload)
}

#[cfg(target_arch = "wasm32")]
fn storage() -> Result<web_sys::Storage, String> {
    web_sys::window()
        .ok_or("No browser window.")?
        .local_storage()
        .map_err(|_| "Device storage access was denied.".to_owned())?
        .ok_or_else(|| "Device storage is unavailable.".to_owned())
}

#[cfg(target_arch = "wasm32")]
pub(crate) async fn load(scope: &str) -> Result<Option<String>, String> {
    let value = storage()?
        .get_item(&entry_key(scope))
        .map_err(|_| "Could not read the device cache.".to_owned())?;
    Ok(value.as_deref().and_then(decode))
}

#[cfg(target_arch = "wasm32")]
pub(crate) async fn save(scope: &str, payload: String) -> Result<(), String> {
    let raw = encode(scope, payload)?;
    storage()?
        .set_item(&entry_key(scope), &raw)
        .map_err(|_| "Could not save to the device cache.".to_owned())
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) async fn load(_: &str) -> Result<Option<String>, String> {
    Ok(None)
}
#[cfg(not(target_arch = "wasm32"))]
pub(crate) async fn save(_: &str, _: String) -> Result<(), String> {
    Err("The server renderer has no device cache.".into())
}

#[cfg(test)]
mod tests {
    use super::{decode, encode, MAX_BYTES};

    #[test]
    fn envelope_round_trips_and_rejects_stale_or_oversized_payloads() {
        let raw = encode("bootstrap", "{\"a\":1}".to_owned()).unwrap();
        assert_eq!(decode(&raw).as_deref(), Some("{\"a\":1}"));
        assert_eq!(decode("{\"version\":0,\"payload\":\"x\"}"), None);
        assert_eq!(decode("not-json"), None);
        assert!(encode("bootstrap", "x".repeat(MAX_BYTES + 1)).is_err());
    }
}
