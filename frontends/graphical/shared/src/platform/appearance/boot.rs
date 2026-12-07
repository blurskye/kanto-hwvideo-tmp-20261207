//! Before-paint preferences without scripts: native records are read before the
//! first VDOM build; web SSR receives a non-sensitive theme cookie and transports
//! that same initial value through Dioxus hydration. Storage remains authoritative.
use crate::features::appearance::{DeviceAppearance, Theme};

fn cookie_theme(cookie: &str) -> Option<Theme> {
    cookie
        .split(';')
        .find_map(|part| match part.trim().strip_prefix("kanto.theme=")? {
            "dark" => Some(Theme::Dark),
            "light" => Some(Theme::Light),
            "system" => Some(Theme::System),
            _ => None,
        })
}

pub(crate) fn initial() -> DeviceAppearance {
    #[cfg(any(target_arch = "wasm32", feature = "server"))]
    {
        let theme: Option<String> = dioxus::prelude::use_server_cached(|| {
            #[cfg(feature = "server")]
            {
                let context = dioxus::fullstack::FullstackContext::current()?;
                let parts = context.parts_mut();
                return cookie_theme(parts.headers.get("cookie")?.to_str().ok()?)
                    .map(|v| v.as_str().to_owned());
            }
            #[cfg(all(target_arch = "wasm32", not(feature = "server")))]
            {
                use wasm_bindgen::JsCast;
                let document = web_sys::window()?
                    .document()?
                    .dyn_into::<web_sys::HtmlDocument>()
                    .ok()?;
                cookie_theme(&document.cookie().ok()?).map(|v| v.as_str().to_owned())
            }
        });
        return DeviceAppearance {
            theme: theme
                .as_deref()
                .and_then(|s| cookie_theme(&format!("kanto.theme={s}")))
                .unwrap_or_default(),
            ..Default::default()
        };
    }
    #[cfg(all(not(target_arch = "wasm32"), not(feature = "server")))]
    DeviceAppearance::default()
}

pub(crate) fn remember(theme: Theme) {
    #[cfg(target_arch = "wasm32")]
    {
        use wasm_bindgen::JsCast;
        if let Some(document) = web_sys::window()
            .and_then(|w| w.document())
            .and_then(|d| d.dyn_into::<web_sys::HtmlDocument>().ok())
        {
            let _ = document.set_cookie(&format!(
                "kanto.theme={}; Path=/; SameSite=Lax; Max-Age=31536000",
                theme.as_str()
            ));
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    let _ = theme;
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "server")]
    #[test]
    fn ssr_reads_the_request_projection_before_any_client_effect() {
        use dioxus::prelude::*;
        fn view(cookie: String) -> Element {
            use_context_provider(|| {
                let (parts, _) = dioxus::fullstack::http::Request::builder()
                    .header("cookie", cookie)
                    .body(())
                    .unwrap()
                    .into_parts();
                dioxus::fullstack::FullstackContext::new(parts)
            });
            let value = initial();
            rsx! { div { "data-boot-theme": value.theme.as_str() } }
        }
        for (cookie, expected) in [
            ("kanto.theme=dark", "dark"),
            ("kanto.theme=light", "light"),
            ("kanto.theme=invalid", "system"),
        ] {
            let mut dom = VirtualDom::new_with_props(view, cookie.to_owned());
            dom.rebuild_in_place();
            assert!(dioxus::ssr::render(&dom).contains(&format!("data-boot-theme=\"{expected}\"")));
        }
    }

    #[test]
    fn cookie_projection_accepts_only_closed_theme_values() {
        assert_eq!(
            cookie_theme("other=1; kanto.theme=dark; session=private"),
            Some(Theme::Dark)
        );
        assert_eq!(cookie_theme("kanto.theme=system"), Some(Theme::System));
        assert_eq!(cookie_theme("notkanto.theme=dark"), None);
        assert_eq!(cookie_theme("kanto.theme=dark<script>"), None);
    }
}
