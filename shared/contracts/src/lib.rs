//! Domain-organized wire contracts shared by Kanto services and clients.
//! No UI framework, transport, persistence or execution dependencies belong here.

/// Default size limit for a JSON response read by the shared client.
pub const MAX_JSON_RESPONSE_BYTES: usize = 4 * 1024 * 1024;

pub mod attachments;
pub mod attention;
pub mod avatars;
pub mod bots;
pub mod browser;
pub mod configuration;
pub mod connectors;
pub mod conversations;
pub mod daemon;
pub mod data_maintenance;
mod decimal;
pub mod desktops;
pub mod device_notifications;
pub mod device_preferences;
pub mod device_profile;
pub mod events;
pub mod extension_settings;
pub mod extensions;
pub mod hooks;
pub mod identity;
pub mod infrastructure;
pub mod inspection;
pub mod lsp;
pub mod machines;
pub mod mcp;
pub mod mcp_settings;
pub mod media_settings;
pub mod memory;
pub mod model_serving;
pub mod network_settings;
pub mod operation_id;
pub mod plan_command;
pub mod projects;
pub mod prompts;
pub mod providers;
pub mod runs;
pub mod schedules;
pub mod secrets;
pub mod setup;
pub mod skills;
pub mod tasks;
pub mod todos;
pub mod tools;
pub mod update_metadata;
pub mod workflows;
