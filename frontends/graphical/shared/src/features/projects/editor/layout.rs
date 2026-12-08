//! The Explorer's width, remembered per viewer. A device-local record, never
//! project data or authority.
use crate::platform::preferences::{self, Preference};
use serde::{Deserialize, Serialize};

pub(super) const DEFAULT_WIDTH: f64 = 260.0;
pub(super) const MIN_WIDTH: f64 = 170.0;
pub(super) const MAX_WIDTH: f64 = 600.0;
const VERSION: u8 = 1;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    version: u8,
    side_width: f64,
}

pub(super) fn clamp(width: f64) -> f64 {
    if width.is_finite() {
        width.clamp(MIN_WIDTH, MAX_WIDTH)
    } else {
        DEFAULT_WIDTH
    }
}

/// The saved width, or `None` when the record is missing, stale or out of range.
pub(super) fn decode(raw: &str) -> Option<f64> {
    let record: Record = serde_json::from_str(raw).ok()?;
    (record.version == VERSION && (MIN_WIDTH..=MAX_WIDTH).contains(&record.side_width))
        .then_some(record.side_width)
}

fn encode(width: f64) -> String {
    serde_json::to_string(&Record {
        version: VERSION,
        side_width: clamp(width),
    })
    .unwrap_or_default()
}

/// Reads the viewer's saved width. Any failure keeps the default width.
pub(super) async fn load() -> Option<f64> {
    let raw = preferences::load(Preference::Editor).await.ok().flatten()?;
    decode(&raw)
}

/// Saving is best effort: the drag already moved the panel.
pub(super) async fn save(width: f64) {
    let _ = preferences::save(Preference::Editor, encode(width)).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn widths_are_clamped_to_the_explorer_range() {
        assert_eq!(clamp(10.0), MIN_WIDTH);
        assert_eq!(clamp(9000.0), MAX_WIDTH);
        assert_eq!(clamp(f64::NAN), DEFAULT_WIDTH);
        assert_eq!(clamp(300.0), 300.0);
    }

    #[test]
    fn only_a_current_in_range_record_restores_the_width() {
        assert_eq!(decode(&encode(412.0)), Some(412.0));
        assert_eq!(decode(&encode(9000.0)), Some(MAX_WIDTH));
        assert_eq!(decode(r#"{"version":1,"side_width":9999}"#), None);
        assert_eq!(decode(r#"{"version":2,"side_width":300}"#), None);
        assert_eq!(
            decode(r#"{"version":1,"side_width":300,"session_id":"x"}"#),
            None
        );
        assert_eq!(decode("not json"), None);
    }
}
