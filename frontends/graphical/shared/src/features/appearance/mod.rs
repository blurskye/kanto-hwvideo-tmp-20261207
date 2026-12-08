//! One appearance model, save flow and rendering policy for every GUI.
pub(crate) mod backdrop;
mod fonts;
pub(crate) mod model;
mod style;
#[cfg(all(test, not(feature = "server"), target_os = "linux"))]
mod tests;
pub(crate) use fonts::FontFaces;
pub(crate) use model::{DeviceAppearance, Motion, SystemAppearance, Theme, SCALES};
pub(crate) use style::AppearanceStyle;

/// How long Rust keeps a leaving element mounted: `--kanto-motion-base`, the
/// longest exit any shared surface uses.
pub(crate) const MOTION_EXIT: std::time::Duration = std::time::Duration::from_millis(180);

/// The effective reduced-motion choice for the current component. Without an
/// appearance owner (isolated fixtures) nothing animates.
pub(crate) fn motion_reduced() -> bool {
    try_consume_context::<Appearance>().is_none_or(|a| a.value().reduce_motion(*a.system.read()))
}
use crate::features::notice::Notices;
use dioxus::{
    core::{current_scope_id, Runtime},
    prelude::*,
};

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Setting {
    Scheme,
    Themes,
    Size,
    Density,
    Width,
    Motion,
    CodeSize,
    CodeFont,
    Wrap,
    ComposerBottom,
    LegacyPanel,
    Import,
    Reset,
}

pub(crate) const SAVE_ERROR: &str = "Couldn't save.";

#[derive(Clone, Copy)]
pub(crate) struct Appearance {
    pub(crate) value: Signal<DeviceAppearance>,
    pub(crate) scale: Memo<f64>,
    pub(crate) system: Signal<SystemAppearance>,
    pub(crate) ready: Signal<bool>,
    pub(crate) read_failed: Signal<bool>,
    pub(crate) saving: Signal<bool>,
    owner: ScopeId,
}

fn use_appearance_state(initial: DeviceAppearance) -> Appearance {
    let value = use_signal(|| initial);
    let system = use_signal(SystemAppearance::default);
    let ready = use_signal(|| false);
    let read_failed = use_signal(|| false);
    let saving = use_signal(|| false);
    let scale = use_memo(move || f64::from(value().scale) / 100.0);
    use_context_provider(|| Appearance {
        value,
        scale,
        system,
        ready,
        read_failed,
        saving,
        owner: current_scope_id(),
    })
}

/// A fixed appearance owner for component tests.
#[cfg(test)]
pub(crate) fn provide_fixed(value: DeviceAppearance) -> Appearance {
    use_appearance_state(value)
}

// A single delayed retry for an initial device read, scoped to the application
// by its caller. No periodic reads and no writes on a failed decode.
pub(crate) async fn retry_device_read<T, E, F>(mut read: impl FnMut() -> F) -> Result<T, E>
where
    F: std::future::Future<Output = Result<T, E>>,
{
    match read().await {
        Ok(value) => Ok(value),
        Err(_) => {
            futures_timer::Delay::new(std::time::Duration::from_millis(250)).await;
            read().await
        }
    }
}

pub(crate) fn provide() -> Appearance {
    use_hook(crate::platform::preferences::remove_chat_background);
    let appearance = use_appearance_state(crate::platform::appearance::boot::initial());
    crate::platform::appearance::observe_system(appearance.system);
    use_effect(move || appearance.load());
    appearance
}

impl Appearance {
    pub(crate) fn value(self) -> DeviceAppearance {
        (self.value)()
    }

    pub(crate) fn retry_read(self) {
        if *self.read_failed.peek() && !*self.saving.peek() {
            self.load();
        }
    }

    pub(crate) fn reset(self, notices: Notices) {
        self.change(DeviceAppearance::default(), notices, Setting::Reset);
    }

    fn load(mut self) {
        use crate::platform::preferences::{self, Preference};
        self.read_failed.set(false);
        Runtime::current().spawn(self.owner, async move {
            let result = retry_device_read(|| async {
                preferences::load(Preference::Appearance)
                    .await?
                    .as_deref()
                    .map(DeviceAppearance::parse)
                    .transpose()
            })
            .await;
            self.accept_read(result);
        });
    }

    fn accept_read(&mut self, result: Result<Option<DeviceAppearance>, String>) {
        // An unreadable record is not permission to overwrite it.
        if let Ok(value) = result {
            if let Some(value) = value {
                self.value.set(value);
            }
            self.ready.set(true);
        } else {
            self.read_failed.set(true);
        }
    }

    pub(crate) fn change(self, next: DeviceAppearance, notices: Notices, setting: Setting) {
        self.persist(next, notices, setting, async move {
            let raw = serde_json::to_string(&next).map_err(|_| ())?;
            crate::platform::preferences::save(
                crate::platform::preferences::Preference::Appearance,
                raw,
            )
            .await
            .map_err(|_| ())
        });
    }

    fn persist(
        mut self,
        next: DeviceAppearance,
        notices: Notices,
        setting: Setting,
        write: impl std::future::Future<Output = Result<(), ()>> + 'static,
    ) {
        let writable = if setting == Setting::Reset {
            *self.read_failed.peek()
        } else {
            *self.ready.peek()
        };
        if !writable || *self.saving.peek() {
            return;
        }
        if next.validate().is_err() {
            notices.show(SAVE_ERROR);
            return;
        }
        self.saving.set(true);
        notices.withdraw(SAVE_ERROR);
        // The app owns the write even if the form closes; a failure still
        // shows in the app's notice.
        Runtime::current().spawn(self.owner, async move {
            match write.await {
                Ok(()) => {
                    self.value.set(next);
                    if setting == Setting::Reset {
                        self.read_failed.set(false);
                        self.ready.set(true);
                    }
                }
                Err(()) => notices.show(SAVE_ERROR),
            }
            self.saving.set(false);
        });
    }
}
