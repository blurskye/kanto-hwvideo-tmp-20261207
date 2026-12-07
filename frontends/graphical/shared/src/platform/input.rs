//! Import browser input that predates hydration (typing or restored values).
use dioxus::prelude::*;
pub(crate) mod insertion;

pub(crate) fn shortcut_platform() -> kanto_frontend_shared::commands::shortcuts::ShortcutPlatform {
    let mac = cfg!(any(target_os = "macos", target_os = "ios"));
    #[cfg(target_arch = "wasm32")]
    let mac = web_sys::window().is_some_and(|window| {
        let navigator = window.navigator();
        let platform = navigator.platform().unwrap_or_default();
        let agent = navigator.user_agent().unwrap_or_default();
        ["Mac", "iPhone", "iPad", "iPod"]
            .iter()
            .any(|name| platform.contains(name))
            || agent.contains("Mac OS")
    }) || mac;
    if mac {
        kanto_frontend_shared::commands::shortcuts::ShortcutPlatform::MacOs
    } else {
        kanto_frontend_shared::commands::shortcuts::ShortcutPlatform::WindowsLinux
    }
}

pub(crate) fn restore_value(event: MountedEvent, value: Signal<String>) {
    #[cfg(target_arch = "wasm32")]
    {
        use dioxus::web::WebEventExt;
        use wasm_bindgen::JsCast;
        let current = event.try_as_web_event().and_then(|element| {
            element
                .dyn_ref::<web_sys::HtmlInputElement>()
                .map(|input| input.value())
                .or_else(|| {
                    element
                        .dyn_ref::<web_sys::HtmlTextAreaElement>()
                        .map(|input| input.value())
                })
        });
        if let Some(current) = current {
            let mut value = value;
            if *value.peek() != current {
                value.set(current);
            }
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    let _ = (event, value);
}
