//! The Kanto web app: one Dioxus UI with a wide layout and a phone layout.

#![recursion_limit = "256"]

mod app;
mod components;
mod features;
mod models;
mod platform;
mod primitives;
pub(crate) mod routes;

pub use app::KantoBotApp;
pub use platform::viewport::Viewport;

/// Server rendering: inject the daemon composition's authenticated in-process
/// client before the application mounts. Browser and remote builds build their
/// own transports and never call this.
#[cfg(feature = "server")]
pub fn provide_in_process_client(
    connection: Result<
        kanto_client::in_process::InProcessConnection,
        kanto_client::connection::ClientError,
    >,
) {
    features::session::provide_injected(connection);
}

// Dioxus keeps one converter per process. Hold the guard through dispatch.
#[cfg(test)]
fn install_test_event_converter(
    converter: impl dioxus::html::HtmlEventConverter + 'static,
) -> std::sync::MutexGuard<'static, ()> {
    static CONVERTER: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let guard = CONVERTER
        .lock()
        .expect("test event converter lock poisoned");
    dioxus::html::set_event_converter(Box::new(converter));
    guard
}

#[cfg(all(test, any(target_os = "linux", target_arch = "wasm32")))]
mod rendering_fixture;

// Only the harness=false test executable uses this entry point; it is absent
// from normal library/client/server builds and cannot change their bootstrap.
#[cfg(all(test, any(target_os = "linux", target_arch = "wasm32")))]
fn main() {
    rendering_fixture::run();
}
