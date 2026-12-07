//! Kanto's native desktop client, built with GPUI. It talks to the installed
//! runtime through kanto-client, the same calls the Dioxus desktop app makes.

mod app;
mod avatar;
mod call;
mod chat;
mod composer;
mod dashboard;
mod dropdown;
mod editor;
mod git_picker;
mod icons;
mod live;
mod local_file;
mod motion;
mod navigation;
mod net;
mod panes;
mod recorder;
mod search;
mod session;
mod settings;
mod sidebar;
mod single_line;
mod theme;
mod toast;
mod tooltip;
mod workspace;

use gpui::{
    px, size, App, AppContext, Application, Bounds, TitlebarOptions, WindowBounds, WindowOptions,
};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};

/// Set when the window's close is accepted. GPUI returns from `run` after the last window closes,
/// and also when the display connection breaks; then it only logs the error and returns normally.
/// This flag tells a normal quit from a broken connection.
static CLOSE_ACCEPTED: AtomicBool = AtomicBool::new(false);

fn main() -> ExitCode {
    // Packaged on Linux, a library both the app and the GPU driver load is the newer of the
    // app's copy (lib/newer-wins/) and the system's; using the app's starts it again first.
    #[cfg(target_os = "linux")]
    let libraries = kanto_platform::newer_wins::restart_with_newer();
    // Before any thread starts: it sets an environment variable.
    #[cfg(target_os = "linux")]
    kanto_video::use_system_va_drivers();
    // The shared crates log through tracing: their info lines say which decoder draws the
    // live picture and when one falls back. Nothing else is listening this early.
    let _ = tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_max_level(tracing_subscriber::filter::LevelFilter::INFO)
        .try_init();
    #[cfg(target_os = "linux")]
    {
        // Only ours over a copy the system has is worth a line: on an old system.
        for decision in &libraries.choice.decisions {
            if decision.replaces_system() {
                eprintln!("kanto: library {decision}");
            }
        }
        if let Some(error) = &libraries.restart_failed {
            eprintln!("kanto: the system's libraries are used, the restart failed: {error}");
        }
    }
    // One tokio runtime serves every request for the life of the process.
    // `Application::run` returns only when the app quits, so it stays alive.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("the Kanto client runtime starts");
    let handle = runtime.handle().clone();
    let _device_name_delivery = runtime.spawn(kanto_client::machines_client::profile::maintain());

    Application::new()
        .with_assets(icons::Assets)
        .run(move |cx: &mut App| {
            cx.set_global(net::Runtime(handle));
            settings::prefs::init(cx);
            #[cfg(target_os = "linux")]
            settings::prefs::watch_system_motion(cx);
            theme::install_fonts(cx.text_system());
            cx.bind_keys(composer::input::key_bindings());
            cx.bind_keys(editor::input::key_bindings());
            // The web app's desktop reference size, so the two can be compared pixel for pixel.
            let bounds = Bounds::centered(None, size(px(1440.), px(900.)), cx);
            let _window = cx
                .open_window(
                    WindowOptions {
                        window_bounds: Some(WindowBounds::Windowed(bounds)),
                        titlebar: Some(TitlebarOptions {
                            title: Some("Kanto".into()),
                            ..Default::default()
                        }),
                        app_id: Some("kanto".into()),
                        ..Default::default()
                    },
                    |window, cx| {
                        // Wayland ignores the titlebar title at creation, so set it on the window.
                        window.set_window_title("Kanto");
                        // The close request is answered before the window goes away, so a return from
                        // `run` after it is a normal quit.
                        window.on_window_should_close(cx, |window, cx| {
                            let accepted =
                                window.root::<app::AppView>().flatten().is_none_or(|app| {
                                    app.update(cx, |app, cx| app.can_close_window(window, cx))
                                });
                            if accepted {
                                let handle = window.window_handle();
                                if settings::prefs::defer_close(cx, move |cx| {
                                    let _ = handle.update(cx, |_, window, cx| {
                                        CLOSE_ACCEPTED.store(true, Ordering::SeqCst);
                                        window.remove_window();
                                        cx.quit();
                                    });
                                }) {
                                    return false;
                                }
                            }
                            CLOSE_ACCEPTED.store(accepted, Ordering::SeqCst);
                            accepted
                        });
                        // The system's light or dark setting can arrive after the first frame, and
                        // GPUI does not redraw for it on its own. Redraw so the theme follows it.
                        window
                            .observe_window_appearance(|window, _cx| window.refresh())
                            .detach();
                        cx.new(app::AppView::new)
                    },
                )
                .expect("the Kanto window opens");
            cx.activate(true);
            #[cfg(target_os = "linux")]
            {
                let motion = net::spawn(cx, settings::prefs::load_system_motion());
                cx.spawn(async move |cx| {
                    if motion.await {
                        _window.update(cx, |_, window, _| window.refresh()).ok();
                    }
                })
                .detach();
            }
        });
    drop(runtime);
    if CLOSE_ACCEPTED.load(Ordering::SeqCst) {
        ExitCode::SUCCESS
    } else {
        eprintln!("Kanto lost its connection to the desktop and stopped.");
        ExitCode::FAILURE
    }
}
