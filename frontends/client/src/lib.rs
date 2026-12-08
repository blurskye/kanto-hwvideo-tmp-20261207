//! Typed backend operations and context-safe connections for Kanto's frontends.

pub mod attachments;
pub mod attention;
#[cfg(feature = "audio-capture")]
pub mod audio_capture;
pub mod background_jobs;
pub mod bots;
#[cfg(all(feature = "browser-client", target_arch = "wasm32"))]
pub mod browser;
pub mod browser_layers;
#[cfg(all(feature = "live-browser", not(target_arch = "wasm32")))]
pub mod browser_live;
pub mod browser_scroll;
pub mod browser_sessions;
pub mod calls;
pub mod captured_syntax;
pub mod catalog;
pub mod configuration;
pub mod connection;
pub mod connectors;
pub mod context_memory;
pub mod conversations;
pub mod data_maintenance;
pub mod desktops;
pub mod device_notifications;
pub mod device_profile;
pub mod events;
pub mod extension_settings;
pub mod hooks;
#[cfg(all(feature = "native-client", not(target_arch = "wasm32")))]
pub mod http;
pub mod identity;
#[cfg(feature = "in-process-client")]
pub mod in_process;
#[cfg(feature = "iroh-client")]
pub mod iroh;
#[cfg(all(any(unix, windows), feature = "local-client"))]
pub mod local;
pub mod machines;
#[cfg(any(feature = "native-files", feature = "iroh-client"))]
pub use kanto_platform::private_file;
#[cfg(feature = "iroh-client")]
pub mod machines_client;
pub mod mcp_settings;
pub mod media_settings;
pub mod model_serving;
#[cfg(all(
    feature = "native-client",
    feature = "iroh-client",
    not(target_arch = "wasm32")
))]
pub mod native;
pub mod network_settings;
pub mod permissions_settings;
pub mod project_editor;
pub mod project_files;
pub mod projects;
pub mod prompts;
pub mod provider_accounts;
pub mod providers;
pub mod runs;
pub mod schedules;
pub mod secrets;
pub mod service;
pub mod settings;
pub mod setup;
pub mod skills;
pub mod tasks;
pub mod terminal;
pub mod update_metadata;
pub mod workflows;
