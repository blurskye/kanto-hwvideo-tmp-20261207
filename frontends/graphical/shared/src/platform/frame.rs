//! Scoped animation clock. Browser rAF is owned and canceled on disposal;
//! other builds use the existing Rust timer, never an application script.
pub(crate) fn now() -> f64 {
    #[cfg(target_arch = "wasm32")]
    {
        web_sys::window()
            .and_then(|w| w.performance())
            .map(|p| p.now())
            .unwrap_or(0.0)
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
        START
            .get_or_init(std::time::Instant::now)
            .elapsed()
            .as_secs_f64()
            * 1000.0
    }
}

pub(crate) async fn next() {
    #[cfg(target_arch = "wasm32")]
    {
        use wasm_bindgen::{closure::Closure, JsCast};
        struct Frame {
            window: web_sys::Window,
            id: i32,
            _callback: Closure<dyn FnMut(f64)>,
        }
        impl Drop for Frame {
            fn drop(&mut self) {
                let _ = self.window.cancel_animation_frame(self.id);
            }
        }
        if let Some(window) = web_sys::window() {
            let (tx, rx) = futures_channel::oneshot::channel();
            let mut tx = Some(tx);
            let callback = Closure::wrap(Box::new(move |_: f64| {
                if let Some(tx) = tx.take() {
                    let _ = tx.send(());
                }
            }) as Box<dyn FnMut(f64)>);
            if let Ok(id) = window.request_animation_frame(callback.as_ref().unchecked_ref()) {
                let _frame = Frame {
                    window,
                    id,
                    _callback: callback,
                };
                let _ = rx.await;
                return;
            }
        }
    }
    futures_timer::Delay::new(std::time::Duration::from_millis(16)).await;
}
