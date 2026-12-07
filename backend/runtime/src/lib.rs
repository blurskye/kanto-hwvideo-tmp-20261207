//! Backend domain rules. Frontends and transport adapters invoke these owners.

#[cfg(test)]
#[path = "tools/project/effect_tests/accepted_fixture.rs"]
mod accepted_fixture;

pub(crate) mod agent_files;
pub mod attachments;
pub mod attention;
pub mod bots;
pub mod browser;
pub(crate) mod codemode;
pub mod configuration;
pub mod conversations;
pub mod credentials;
#[cfg(target_os = "linux")]
pub mod desktops;
pub mod device_notifications;
pub mod execution;
pub mod extensions;
pub(crate) mod frontmatter;
#[cfg(target_os = "linux")]
#[path = "harness_mcp/mod.rs"]
pub mod harness_mcp;
pub mod hooks;
#[cfg(target_os = "linux")]
pub mod hooks_effects;
pub mod identity;
pub mod installation_updates;
pub(crate) mod instructions;
pub mod integrations;
pub mod machines;
pub mod memory;
pub mod model_serving;
pub mod policy;
pub mod projects;
pub mod providers;
mod registry;
pub mod resources;
pub mod runs;
pub mod schedules;
pub mod setup;
pub mod skills;
pub mod storage;
pub mod tasks;
pub(crate) mod todos;
pub mod tools;
pub mod workflows;
