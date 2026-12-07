//! Owns saved event hooks, their validation, dispatch and recovery.
//! `list`, `save`, `enable` and `test` manage hooks, while `recover` handles
//! interrupted hook work and the adapter traits define how effects are performed.
//! It does not schedule agent prompts or run an agent loop; `schedules` and `runs`
//! own those jobs.
mod configuration;
pub(crate) mod dispatch;
mod filters;
pub(crate) mod native;
#[cfg(target_os = "linux")]
mod shell;
mod validation;
pub use configuration::{
    activity, delete, duplicate, enable, import, list, preview_test, require_admin, save,
    HookWriteError,
};
#[cfg(unix)]
pub(crate) use dispatch::effect_directory;
#[cfg(unix)]
pub use dispatch::HookSandbox;
pub(crate) use dispatch::{
    dispatch, for_run, freeze_delegated, freeze_prepared, HookBudgetReservation, HookContext,
    HookEvent,
};
pub use dispatch::{
    needs_you, recover, require_notification_effect, require_notification_effect_in, test,
    HookInstallation, TestRefused,
};
pub use dispatch::{
    CommandAdapter, FormatterAdapter, HookCommandDispatch, HookConnectorBinding, HookEffectFuture,
    HookEffectResult, HookFormatterDispatch, HookNotificationDispatch, NotificationAdapter,
};
pub use native::{installed_events, run_capture_id, NATIVE_EVENTS};
#[cfg(target_os = "linux")]
pub use shell::{NativeCommandAdapter, NativeCommandDispatch, NativeCommandFuture};
pub use validation::support;

#[cfg(test)]
pub(crate) mod tests;
