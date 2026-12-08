//! Domain schemas and upgrades for existing SQLite databases.
//! Domains invoke their named migration; historical version records are retained.

mod access_levels;
pub(crate) mod attention;
pub(crate) mod bookkeeping;
mod bot_asks;
pub mod bots;
pub mod canonical;
pub(crate) mod chat_seen;
pub mod chat_settings;
mod company_providers;
pub mod composer_drafts;
pub(crate) mod configuration_operations;
pub mod connectors;
mod context_replay;
mod credential_vault;
pub mod data_maintenance;
pub(crate) mod device_notifications;
mod device_profiles;
pub mod git_operations;
pub mod hooks;
pub(crate) mod installation_updates;
pub(crate) mod installed_tool_settings;
mod message_run_attribution;
mod model_serving;
pub mod named_secrets;
pub(crate) mod projects;
pub(crate) mod prompts;
pub(crate) mod provider_http_identity;
pub(crate) mod provider_operations;
pub mod provider_pools;
pub mod provider_usage;
mod remembered_access;
mod retired_model_controls;
pub mod runs;
pub mod schedules;
pub(crate) mod secret_lists;
pub(crate) mod setup;
pub mod tasks;
mod tool_names;
mod transcript_tools;
pub(crate) mod workflows;

pub use bookkeeping::{applied, record, record_in};

pub(crate) mod conversation_calls;

pub(crate) mod browser;
pub(crate) mod media;
pub(crate) mod memory;

#[cfg(test)]
mod upgrade_tests;
