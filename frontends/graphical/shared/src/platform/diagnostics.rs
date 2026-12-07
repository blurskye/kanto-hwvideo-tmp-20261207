//! Bounded, content-free diagnostics for native interaction failures.
pub(crate) fn media(message: impl AsRef<str>) {
    let message = message.as_ref();
    dioxus::logger::tracing::info!(target: "kanto_media", "{message}");
}
