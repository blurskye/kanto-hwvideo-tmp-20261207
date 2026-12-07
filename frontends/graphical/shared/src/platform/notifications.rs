//! Platform informational delivery only. Never admits inference or resets.
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Permission {
    Unknown,
    Browser(BrowserPermission),
    Unavailable,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BrowserPermission {
    Default,
    Granted,
    Denied,
    Unsupported,
}
#[cfg(any(test, target_arch = "wasm32"))]
impl BrowserPermission {
    fn from_api(value: Option<&str>) -> Self {
        match value {
            Some("default") => Self::Default,
            Some("granted") => Self::Granted,
            Some("denied") => Self::Denied,
            _ => Self::Unsupported,
        }
    }
}
impl Permission {
    pub(crate) fn deliverable(&self) -> bool {
        matches!(self, Self::Browser(BrowserPermission::Granted))
    }
    pub(crate) fn requestable(&self) -> bool {
        matches!(self, Self::Browser(BrowserPermission::Default))
    }
    pub(crate) fn unavailable(&self) -> bool {
        matches!(
            self,
            Self::Unavailable | Self::Browser(BrowserPermission::Unsupported)
        )
    }
    pub(crate) fn sound_supported(&self) -> bool {
        #[cfg(target_arch = "wasm32")]
        if matches!(self, Self::Browser(_)) {
            return browser::sound_supported();
        }
        false
    }
    pub(crate) fn description(&self) -> &'static str {
        match self {
            Self::Unknown => "Notification permission has not been checked.",
            Self::Browser(BrowserPermission::Granted) => "Allowed",
            Self::Browser(BrowserPermission::Default) => "Allow notifications",
            Self::Browser(BrowserPermission::Denied) => "Notifications are blocked",
            Self::Unavailable => "Not available on this device",
            Self::Browser(BrowserPermission::Unsupported) => Self::Unavailable.description(),
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Delivery {
    Accepted,
    Suppressed,
    Unknown,
}
#[derive(Clone)]
pub(crate) struct Permit {
    own: Arc<AtomicBool>,
    required: Vec<Arc<AtomicBool>>,
}
impl Default for Permit {
    fn default() -> Self {
        Self {
            own: Arc::new(AtomicBool::new(true)),
            required: Vec::new(),
        }
    }
}
impl Permit {
    pub(crate) fn revoke(&self) {
        self.own.store(false, Ordering::Release);
    }
    pub(crate) fn current(&self) -> bool {
        self.own.load(Ordering::Acquire) && self.required.iter().all(|p| p.load(Ordering::Acquire))
    }
    /// A queued native effect requires BOTH the captured session feed and the
    /// acknowledged device revision. Revoking a child never revokes a parent.
    pub(crate) fn intersect(&self, other: &Self) -> Self {
        let mut child = Self::default();
        child.required.push(self.own.clone());
        child.required.extend(self.required.iter().cloned());
        child.required.push(other.own.clone());
        child.required.extend(other.required.iter().cloned());
        child
    }
}
#[cfg(test)]
mod permit_tests {
    use super::*;
    #[test]
    fn browser_readiness_uses_the_actual_permission_value() {
        let read = |value| Permission::Browser(BrowserPermission::from_api(value));
        assert!(read(Some("default")).requestable());
        assert!(!read(Some("default")).deliverable());
        assert!(!read(Some("denied")).requestable());
        assert!(!read(Some("denied")).deliverable());
        assert!(read(Some("granted")).deliverable());
        assert!(read(None).unavailable());
        assert!(read(Some("unexpected")).unavailable());
    }
    #[test]
    fn dispatch_time_quiet_hours_reject_invalid_clock_and_midnight_crossing() {
        use kanto_contracts::device_preferences::QuietHours;
        let quiet = Some(QuietHours {
            start_minute: 1320,
            end_minute: 420,
        });
        assert!(quiet_hours_allow(quiet, Some(1319)));
        assert!(!quiet_hours_allow(quiet, Some(1320)));
        assert!(!quiet_hours_allow(quiet, Some(0)));
        assert!(quiet_hours_allow(quiet, Some(420)));
        assert!(!quiet_hours_allow(quiet, None));
        assert!(!quiet_hours_allow(quiet, Some(1440)));
        assert!(!quiet_hours_allow(
            Some(QuietHours {
                start_minute: 2,
                end_minute: 2
            }),
            Some(600)
        ));
        assert!(quiet_hours_allow(None, None));
        assert!(!Permission::Unknown.deliverable());
        assert!(!Permission::Browser(BrowserPermission::Default).deliverable());
    }
    #[test]
    fn queued_native_effect_requires_saved_device_and_exact_session_permits() {
        let session = Permit::default();
        let device = Permit::default();
        let queued = session.intersect(&device);
        assert!(queued.current());
        device.revoke();
        assert!(!queued.current());
        assert!(session.current());
        let new_device = Permit::default();
        let fresh = session.intersect(&new_device);
        assert!(fresh.current());
        queued.revoke();
        assert!(session.current());
        assert!(new_device.current());
        session.revoke();
        assert!(!fresh.current());
        assert!(Permit::default().intersect(&Permit::default()).current());
    }
}
#[cfg(target_arch = "wasm32")]
pub(crate) mod browser;
#[cfg(target_arch = "wasm32")]
pub(crate) use browser::{play_chat_end_sound, prepare_chat_end_sound};

/// Window-owned focus events, not a timer or authored DOM script. This
/// hook is mounted once with the notification owner and disposed with its root.
pub(crate) fn foreground() -> dioxus::prelude::Signal<u64> {
    use dioxus::prelude::*;
    let mut epoch = use_signal(|| 0u64);
    #[cfg(target_arch = "wasm32")]
    use_hook(move || browser::on_focus(epoch).map(std::rc::Rc::new));
    let _ = &mut epoch;
    epoch
}
pub(crate) async fn permission() -> Permission {
    #[cfg(target_arch = "wasm32")]
    {
        return Permission::Browser(browser::permission());
    }
    #[allow(unreachable_code)]
    Permission::Unavailable
}

/// Start browser work synchronously; only waiting for the result may be deferred.
#[cfg(target_arch = "wasm32")]
pub(crate) fn request_permission() -> impl std::future::Future<Output = Result<Permission, String>>
{
    let request = browser::request_permission();
    async move { Ok(Permission::Browser(request.await)) }
}
#[cfg(not(target_arch = "wasm32"))]
pub(crate) async fn request_permission() -> Result<Permission, String> {
    #[allow(unreachable_code)]
    Err("This platform has no supported native notification permission bridge.".into())
}
pub(crate) async fn local_minute() -> Option<u16> {
    #[cfg(target_arch = "wasm32")]
    {
        let t = js_sys::Date::new_0();
        return Some((t.get_hours() * 60 + t.get_minutes()) as u16);
    }
    #[allow(unreachable_code)]
    None
}
/// Quiet hours fail closed for invalid/missing local clock observations.
pub(crate) fn quiet_hours_allow(
    quiet: Option<kanto_contracts::device_preferences::QuietHours>,
    minute: Option<u16>,
) -> bool {
    quiet.is_none_or(|q| q.valid() && minute.is_some_and(|m| m < 1440 && !q.contains(m)))
}
pub(crate) async fn deliver(
    body: &'static str,
    sound: bool,
    quiet: Option<kanto_contracts::device_preferences::QuietHours>,
    permit: Permit,
) -> Delivery {
    if !permit.current() {
        return Delivery::Suppressed;
    }
    #[cfg(target_arch = "wasm32")]
    {
        return browser::deliver(body, quiet, permit).await;
    }
    #[allow(unreachable_code)]
    {
        let _ = (body, sound, quiet);
        Delivery::Suppressed
    }
}
