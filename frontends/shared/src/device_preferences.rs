//! One-time upgrades for device preference records, before typed decoding.

use serde_json::Value;

/// Move the saved choice to its current key, leaving an existing choice alone.
pub fn move_notification_approval(document: &mut Value) -> bool {
    let Some(notifications) = document
        .get_mut("notifications")
        .and_then(Value::as_object_mut)
    else {
        return false;
    };
    let Some(approval) = notifications.remove("approval") else {
        return false;
    };
    notifications.entry("bot_ask").or_insert(approval);
    true
}

/// Return replacement JSON only for records written with the old choice.
pub fn upgrade_saved_notification_approval(raw: &str) -> serde_json::Result<Option<String>> {
    // The old writers emitted the key literally. Keep ordinary loads on the
    // typed path without building an untyped copy of the whole document.
    if !raw.contains("\"approval\"") {
        return Ok(None);
    }
    let mut document = serde_json::from_str(raw)?;
    if !move_notification_approval(&mut document) {
        return Ok(None);
    }
    serde_json::to_string(&document).map(Some)
}
