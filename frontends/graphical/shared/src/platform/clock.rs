//! Wall-clock timestamps for every target.
//!
//! `std::time::SystemTime::now()` panics on wasm32-unknown-unknown ("time not
//! implemented on this platform"), so browser builds read the JS clock instead.

/// Unix seconds.
#[cfg(target_arch = "wasm32")]
pub(crate) fn now_seconds() -> i64 {
    (js_sys::Date::now() / 1000.0) as i64
}
/// Unix seconds.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn now_seconds() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|value| value.as_secs() as i64)
        .unwrap_or(0)
}

/// Unix milliseconds, for clocks that tick faster than a second.
#[cfg(target_arch = "wasm32")]
pub(crate) fn now_millis() -> f64 {
    js_sys::Date::now()
}
/// Unix milliseconds, for clocks that tick faster than a second.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn now_millis() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|value| value.as_secs_f64() * 1000.0)
        .unwrap_or(0.0)
}

/// Monotonic-ish nanosecond stamp for identifiers.
#[cfg(target_arch = "wasm32")]
pub(crate) fn now_nanos() -> u128 {
    (js_sys::Date::now() as u128) * 1_000_000
}
/// Monotonic-ish nanosecond stamp for identifiers.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn now_nanos() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|value| value.as_nanos())
        .unwrap_or(0)
}

/// Minutes the local clock is ahead of UTC at `at` (unix seconds). Zero where
/// the platform gives no time zone (server rendering, tests).
#[cfg(target_arch = "wasm32")]
pub(crate) fn utc_offset_minutes(at: i64) -> i32 {
    let date = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(at as f64 * 1000.0));
    -(date.get_timezone_offset() as i32)
}
/// Minutes the local clock is ahead of UTC; unknown here, so zero.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn utc_offset_minutes(_at: i64) -> i32 {
    0
}

/// Start of the local calendar date containing the timestamp.
#[cfg(target_arch = "wasm32")]
pub(crate) fn local_day_start(at: i64) -> i64 {
    let date = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(at as f64 * 1000.0));
    let midnight = js_sys::Date::new_with_year_month_day(
        date.get_full_year(),
        date.get_month() as i32,
        date.get_date() as i32,
    );
    (midnight.get_time() / 1000.0) as i64
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn local_day_start(at: i64) -> i64 {
    at.div_euclid(86_400) * 86_400
}

pub(crate) fn local_day_end(start: i64) -> i64 {
    // This lands safely inside the following local date across a clock change.
    local_day_start(start + 36 * 3_600)
}

/// This device's time zone ("Europe/Berlin"); UTC where the platform gives none.
#[cfg(target_arch = "wasm32")]
pub(crate) fn local_time_zone() -> String {
    date_format(&js_sys::Object::new())
        .and_then(|format| call(&format, "resolvedOptions", None))
        .and_then(|options| js_sys::Reflect::get(&options, &"timeZone".into()).ok())
        .and_then(|zone| zone.as_string())
        .filter(|zone| !zone.is_empty())
        .unwrap_or_else(|| "UTC".to_owned())
}
/// This device's time zone; unknown here, so UTC.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn local_time_zone() -> String {
    "UTC".to_owned()
}

/// Every time zone the platform knows, by IANA name.
#[cfg(target_arch = "wasm32")]
pub(crate) fn time_zones() -> Vec<String> {
    intl()
        .and_then(|intl| call(&intl, "supportedValuesOf", Some(&"timeZone".into())))
        .map(|zones| {
            js_sys::Array::from(&zones)
                .iter()
                .filter_map(|zone| zone.as_string())
                .collect()
        })
        .unwrap_or_default()
}
/// Every time zone the platform knows; none here.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn time_zones() -> Vec<String> {
    Vec::new()
}

/// The wall clock ("2026-12-03T09:00") at `at` (unix seconds) in `zone`.
#[cfg(target_arch = "wasm32")]
pub(crate) fn wall_clock(at: i64, zone: &str) -> Option<String> {
    let options = js_sys::Object::new();
    for (key, value) in [
        ("timeZone", zone),
        ("year", "numeric"),
        ("month", "2-digit"),
        ("day", "2-digit"),
        ("hour", "2-digit"),
        ("minute", "2-digit"),
        ("hourCycle", "h23"),
    ] {
        js_sys::Reflect::set(&options, &key.into(), &value.into()).ok()?;
    }
    let format = date_format(&options)?;
    let date = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(at as f64 * 1000.0));
    let parts = call(&format, "formatToParts", Some(&date.into()))?;
    let mut fields = std::collections::HashMap::new();
    for part in js_sys::Array::from(&parts).iter() {
        let kind = js_sys::Reflect::get(&part, &"type".into())
            .ok()?
            .as_string()?;
        let value = js_sys::Reflect::get(&part, &"value".into())
            .ok()?
            .as_string()?;
        fields.insert(kind, value);
    }
    let field = |name: &str| fields.get(name).cloned();
    Some(format!(
        "{}-{}-{}T{}:{}",
        field("year")?,
        field("month")?,
        field("day")?,
        field("hour")?,
        field("minute")?
    ))
}
/// The wall clock at `at`; zones are unknown here, so UTC.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn wall_clock(at: i64, _zone: &str) -> Option<String> {
    let (year, month, day) =
        kanto_frontend_shared::presentation::relative_time::civil_from_days(at.div_euclid(86_400));
    let seconds = at.rem_euclid(86_400);
    Some(format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}",
        seconds / 3600,
        seconds % 3600 / 60
    ))
}

#[cfg(target_arch = "wasm32")]
fn intl() -> Option<wasm_bindgen::JsValue> {
    js_sys::Reflect::get(&js_sys::global(), &"Intl".into())
        .ok()
        .filter(|intl| !intl.is_undefined())
}

/// `Intl.DateTimeFormat("en-US", options)`; None for a zone the platform doesn't know.
#[cfg(target_arch = "wasm32")]
fn date_format(options: &js_sys::Object) -> Option<wasm_bindgen::JsValue> {
    use wasm_bindgen::JsCast;
    let intl = intl()?;
    js_sys::Reflect::get(&intl, &"DateTimeFormat".into())
        .ok()?
        .dyn_into::<js_sys::Function>()
        .ok()?
        .call2(&intl, &"en-US".into(), options)
        .ok()
}

/// `target.name(argument)`, or None when it is missing or throws.
#[cfg(target_arch = "wasm32")]
fn call(
    target: &wasm_bindgen::JsValue,
    name: &str,
    argument: Option<&wasm_bindgen::JsValue>,
) -> Option<wasm_bindgen::JsValue> {
    use wasm_bindgen::JsCast;
    let method = js_sys::Reflect::get(target, &name.into())
        .ok()?
        .dyn_into::<js_sys::Function>()
        .ok()?;
    match argument {
        Some(argument) => method.call1(target, argument),
        None => method.call0(target),
    }
    .ok()
}
