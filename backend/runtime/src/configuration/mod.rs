//! Owns saved machine settings, model and media preferences, and outbound HTTP settings.
//! `service::load` and `service::save_verified` read and update configuration with
//! revision checks; `default_machine_name` supplies the initial host label.
//! It does not store provider secrets or start the runtime; `credentials` and the
//! daemon own those jobs.

pub(crate) mod chat_budget;
pub mod prompts;
pub mod service;
#[cfg(any(test, feature = "test-support"))]
pub use chat_budget::queue_saved_chat_fixture;
pub mod media_settings;
pub mod network;

/// Initial label belongs to the daemon host, not the frontend device.
/// Keep the existing deployment override; renaming in Kanto takes precedence.
pub fn default_machine_name() -> String {
    fn valid(candidate: Option<String>) -> Option<String> {
        let candidate = candidate?;
        let name = candidate.trim();
        kanto_contracts::configuration::valid_machine_name(name).then(|| name.to_owned())
    }

    valid(std::env::var("KANTO_SERVER_NAME").ok())
        .or_else(|| valid(std::fs::read_to_string("/proc/sys/kernel/hostname").ok()))
        .or_else(|| valid(std::env::var("HOSTNAME").ok()))
        .or_else(|| valid(std::env::var("COMPUTERNAME").ok()))
        .unwrap_or_else(|| "Kanto Bot".into())
}
