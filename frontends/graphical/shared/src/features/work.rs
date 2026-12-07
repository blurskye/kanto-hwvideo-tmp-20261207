//! Work feature: background tasks and delegated workers.
//!
//! Task and worker views inspect durable backend work; they never own execution
//! or stop it by being closed. Their state, actions, components and tests live
//! beside this module.
pub(crate) mod jobs;
pub(crate) mod tasks;
pub(crate) mod workers;
