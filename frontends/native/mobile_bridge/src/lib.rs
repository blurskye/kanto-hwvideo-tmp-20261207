//! Flutter's bridge to Kanto's remote client. Pairing, connections and runtime
//! calls stay in `kanto-client`; this crate maps them to the plain functions and
//! values the Flutter app uses. Dart keeps only UI state.

mod accounts;
mod agents;
#[cfg(target_os = "android")]
mod android;
pub mod api;
mod attachments;
mod attention;
mod backup_settings;
mod bots;
mod browser;
mod chats;
mod composer;
mod connectors;
mod context_memory;
mod dashboard_usage;
mod desktop;
mod devices;
mod diagnostics;
mod editor_settings;
mod events;
mod extensions;
mod frb_generated;
mod general;
mod hooks;
mod job_output;
mod live;
mod live_texture;
mod machines;
mod mcp;
mod media;
mod model_rules;
mod model_serving;
mod network_settings;
mod pools;
mod preferences;
mod prompts;
mod quota;
mod resets;
mod runs;
mod runtime;
mod saved_files;
mod schedules;
mod secrets;
mod shortcuts;
mod skills;
mod storage_settings;
mod tool_policy;
mod transcript;
mod update_settings;
mod workspace;
