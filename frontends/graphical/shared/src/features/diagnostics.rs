//! Bounded, redacted runtime diagnostic bundle through existing typed ingress,
//! copied as a report with the installed builds.
use crate::primitives::controls::Button;
use crate::{
    features::{storage::maintenance::RequestStamp, update_metadata::Updates},
    models::AppState,
    platform::clipboard::Clipboard,
};
use dioxus::prelude::*;
use kanto_contracts::{data_maintenance::DiagnosticsView, update_metadata::InstalledBuild};

async fn observe(
    stamp: &RequestStamp,
    generation: Signal<u64>,
) -> Result<DiagnosticsView, kanto_client::connection::ClientError> {
    let owner = super::settings_services::RequestOwner::runtime(stamp.source.clone());
    owner
        .revalidate()
        .await
        .map_err(|_| kanto_client::connection::ClientError::StaleContext)?;
    if !stamp.current(generation()) {
        return Err(kanto_client::connection::ClientError::StaleContext);
    }
    let result = owner.endpoint()?.diagnostics_bundle().await;
    owner
        .revalidate()
        .await
        .map_err(|_| kanto_client::connection::ClientError::StaleContext)?;
    if !owner.current() || !stamp.current(generation()) {
        return Err(kanto_client::connection::ClientError::StaleContext);
    }
    result
}
#[cfg(all(test, target_os = "linux", not(target_arch = "wasm32")))]
mod paired_tests;

#[component]
pub(crate) fn DiagnosticsSettingsPanel(
    app: Signal<AppState>,
    #[props(default = true)] active: bool,
    #[props(default = true)] compact: bool,
) -> Element {
    let bundle = use_signal(|| None::<DiagnosticsView>);
    let source = use_signal(|| None::<RequestStamp>);
    let generation = use_signal(|| 0u64);
    let busy = use_signal(|| false);
    if !compact {
        return rsx! { DesktopDiagnostics { app, active, bundle, source, generation, busy } };
    }
    rsx! { PhoneDiagnostics { app, active, bundle, source, generation, busy } }
}

/// The report sent with a bug: the machine's redacted bundle plus what is installed.
fn report_text(value: &DiagnosticsView, updates: Option<Updates>) -> Option<String> {
    let mut report = serde_json::to_value(value).ok()?;
    let (app, server) = installed(updates);
    let object = report.as_object_mut()?;
    object.insert(
        "app".into(),
        serde_json::json!({
            "version": app.as_ref().map_or(env!("CARGO_PKG_VERSION"), |b| b.version.as_str()),
            "build": app.as_ref().map(|b| b.build_id.clone()),
            "installed": app.as_ref().and_then(|b| b.installed_at.clone()),
        }),
    );
    if let Some(server) = server {
        object.insert(
            "server".into(),
            serde_json::json!({ "version": server.version, "build": server.build_id, "runs_on": runs_on(&server.target) }),
        );
    }
    serde_json::to_string_pretty(&report).ok()
}

/// This app's build and the server's, as far as they are known.
fn installed(updates: Option<Updates>) -> (Option<InstalledBuild>, Option<InstalledBuild>) {
    let Some(updates) = updates else {
        return (None, None);
    };
    let app = updates.frontend.try_peek().ok().and_then(|b| (*b).clone());
    let server = updates
        .metadata
        .try_peek()
        .ok()
        .and_then(|m| (*m).as_ref().map(|m| m.daemon.clone()))
        .filter(|_| updates.current());
    (app, server)
}

/// "x86_64-unknown-linux-gnu" reads "Linux x86-64".
fn runs_on(target: &str) -> String {
    let parts: Vec<&str> = target.split('-').collect();
    let system = if parts.contains(&"linux") {
        "Linux"
    } else if parts.contains(&"darwin") || parts.contains(&"apple") {
        "macOS"
    } else if parts.contains(&"windows") {
        "Windows"
    } else {
        return target.to_owned();
    };
    let arch = match parts.first().copied() {
        Some("x86_64") => "x86-64",
        Some("aarch64") => "ARM64",
        Some(other) => other,
        None => "",
    };
    format!("{system} {arch}").trim_end().to_owned()
}

/// The phone layout: one health row with its check and copy, the checks it
/// read, and the installed builds behind a row.
#[component]
fn PhoneDiagnostics(
    app: Signal<AppState>,
    active: bool,
    bundle: Signal<Option<DiagnosticsView>>,
    source: Signal<Option<RequestStamp>>,
    generation: Signal<u64>,
    busy: Signal<bool>,
) -> Element {
    let clipboard = try_consume_context::<Clipboard>().unwrap_or_default();
    let updates = try_consume_context::<Updates>();
    let mut copied = use_signal(|| false);
    let mut details = use_signal(|| false);
    let mut generation = generation;
    let mut busy = busy;
    let mut bundle = bundle;
    let mut source = source;
    let _context = app.read().runtime.selection_epoch.clone();
    let current = source
        .read()
        .as_ref()
        .is_some_and(|s| s.current(generation()));
    let refresh = move |_| {
        if !active || busy() {
            return;
        }
        generation += 1;
        let stamp = RequestStamp::capture(app, generation());
        busy.set(true);
        copied.set(false);
        spawn(async move {
            let response = observe(&stamp, generation).await;
            if stamp.generation == generation() {
                busy.set(false);
            }
            if !stamp.current(generation()) {
                return;
            }
            match response {
                Ok(value) => {
                    bundle.set(Some(value));
                    source.set(Some(stamp));
                }
                Err(_) => crate::features::notice::show(app, "Couldn't reach the machine."),
            }
        });
    };
    let copy = move |_| {
        if !active || busy() {
            return;
        }
        let Some(stamp) = source.peek().clone().filter(|s| s.current(generation())) else {
            return;
        };
        let Some(value) = bundle() else {
            return;
        };
        let owner = super::settings_services::RequestOwner::runtime(stamp.source.clone());
        let clipboard = clipboard.clone();
        spawn(async move {
            if owner.revalidate().await.is_err() || !owner.current() || !stamp.current(generation())
            {
                return;
            }
            let Some(text) = report_text(&value, updates) else {
                crate::features::notice::show(app, "Couldn't create the report.");
                return;
            };
            let result = clipboard.write(text).await;
            if !stamp.current(generation()) {
                return;
            }
            match result {
                Ok(_) => {
                    copied.set(true);
                }
                Err(_) => crate::features::notice::show(app, "Couldn't copy the report."),
            }
        });
    };
    let shown = bundle().filter(|_| current);
    let now = crate::platform::clock::now_seconds();
    let offset = crate::platform::clock::utc_offset_minutes(now);
    let meta = shown.as_ref().map_or_else(String::new, |value| {
        format!(
            "Checked {}",
            crate::features::workspace::dashboard::today::day_and_time(
                value.observed_at,
                now,
                offset
            )
        )
    });
    let copied = copied() && current;
    use crate::features::settings::kit::{SkCard, SkIcon, SkRow, SkSection};
    rsx! {
        SkSection { title: "Diagnostics",
            SkCard {
                SkRow { title: "Server health", icon: "activity", meta,
                    end: rsx! {
                        if shown.is_some() {
                            Button { r#type: "button", class: "sk-btn", disabled: !active || busy(), onclick: copy,
                                SkIcon { name: if copied { "check" } else { "copy" }, size: 13 }
                                if copied { "Copied" } else { "Copy report" }
                            }
                        }
                        Button { r#type: "button", class: "sk-btn", disabled: !active || busy(), onclick: refresh,
                            if busy() { "Checking…" } else if shown.is_some() { "Check again" } else { "Run check" } }
                    } }
                if let Some(value) = shown.clone() {
                    for check in value.checks {
                        SkRow { key: "{check.name}", title: check.name.clone(), icon: "monitor", meta: check.explanation.clone(),
                            end: rsx! { if trouble(&check.state) { span { class: "sk-chip bad", "{check.state}" } } } }
                    }
                }
                SkRow { title: "Installation details", icon: "info", onclick: move |_| details.set(true) }
            }
        }
        if active && details() {
            InstallationDetails { on_close: move |_| details.set(false) }
        }
    }
}

/// What is installed on this device and on the machine.
#[component]
fn InstallationDetails(on_close: EventHandler<()>) -> Element {
    use crate::features::settings::kit::{SkCard, SkRow, SkSection};
    let updates = try_consume_context::<Updates>();
    // Read so the rows follow a reload of the installation.
    let _ = updates.map(|u| ((u.frontend)(), (u.metadata)()));
    let (app, server) = installed(updates);
    let version = app.as_ref().map_or_else(
        || env!("CARGO_PKG_VERSION").to_owned(),
        |b| b.version.clone(),
    );
    rsx! {
        crate::features::dialogs::SettingsDialog { title: "Installation details", sheet: true, on_close: move |_| on_close.call(()),
            div { class: "sk-form",
                SkSection { title: "Kanto app",
                    SkCard {
                        SkRow { title: "Version", meta: version }
                        if let Some(app) = app.clone() {
                            SkRow { title: "Build", meta: app.build_id }
                            if let Some(at) = app.installed_at { SkRow { title: "Installed", meta: at } }
                        }
                    }
                }
                if let Some(server) = server {
                    SkSection { title: "Kanto server",
                        SkCard {
                            SkRow { title: "Version", meta: server.version }
                            SkRow { title: "Build", meta: server.build_id }
                            SkRow { title: "Runs on", meta: runs_on(&server.target) }
                        }
                    }
                }
            }
        }
    }
}

/// Checks that are fine or only informative; anything else is shown.
fn trouble(state: &str) -> bool {
    !matches!(
        state,
        "available" | "present" | "not observed" | "not tested" | "unavailable"
    )
}

/// The wide layout: one button reads the machine and copies the report. Only
/// checks that need attention are listed.
#[component]
fn DesktopDiagnostics(
    app: Signal<AppState>,
    active: bool,
    bundle: Signal<Option<DiagnosticsView>>,
    source: Signal<Option<RequestStamp>>,
    generation: Signal<u64>,
    busy: Signal<bool>,
) -> Element {
    let clipboard = try_consume_context::<Clipboard>().unwrap_or_default();
    let updates = try_consume_context::<Updates>();
    let mut copied = use_signal(|| false);
    let mut generation = generation;
    let mut busy = busy;
    let mut bundle = bundle;
    let mut source = source;
    let current = source
        .read()
        .as_ref()
        .is_some_and(|s| s.current(generation()));
    let mut copy = move |_: ()| {
        if !active || busy() {
            return;
        }
        generation += 1;
        let stamp = RequestStamp::capture(app, generation());
        busy.set(true);
        copied.set(false);
        let clipboard = clipboard.clone();
        spawn(async move {
            let response = observe(&stamp, generation).await;
            if !stamp.current(generation()) {
                if stamp.generation == generation() {
                    busy.set(false);
                }
                return;
            }
            let value = match response {
                Ok(value) => value,
                Err(_) => {
                    busy.set(false);
                    crate::features::notice::show(app, "Couldn't read the machine.");
                    return;
                }
            };
            bundle.set(Some(value.clone()));
            source.set(Some(stamp.clone()));
            let Some(text) = report_text(&value, updates) else {
                busy.set(false);
                crate::features::notice::show(app, "Couldn't create the diagnostics report.");
                return;
            };
            let result = clipboard.write(text).await;
            if stamp.generation == generation() {
                busy.set(false);
            }
            if !stamp.current(generation()) {
                return;
            }
            match result {
                Ok(_) => copied.set(true),
                Err(_) => crate::features::notice::show(app, "Couldn't copy diagnostics."),
            }
        });
    };
    let copied = copied() && current;
    let problems: Vec<_> = bundle()
        .filter(|_| current)
        .map(|value| {
            value
                .checks
                .into_iter()
                .filter(|c| trouble(&c.state))
                .collect()
        })
        .unwrap_or_default();
    use crate::features::settings::kit::{SkCard, SkRow, SkSection};
    let blocked = !active || busy();
    rsx! {
        SkSection { title: "Help",
            SkCard {
                SkRow { title: if copied { "Copied" } else if busy() { "Checking…" } else { "Copy diagnostics" },
                    icon: if copied { "check" } else { "copy" }, meta: "A report to send with a bug", disabled: blocked,
                    onclick: move |_| if !blocked { copy(()) } }
                for check in problems {
                    SkRow { key: "{check.name}", title: check.name.clone(), icon: "error", meta: check.explanation.clone(),
                        end: rsx! { span { class: "sk-chip bad", "{check.state}" } } }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_target_reads_as_the_system_and_chip() {
        assert_eq!(super::runs_on("x86_64-unknown-linux-gnu"), "Linux x86-64");
        assert_eq!(super::runs_on("aarch64-apple-darwin"), "macOS ARM64");
        assert_eq!(super::runs_on("x86_64-pc-windows-msvc"), "Windows x86-64");
        assert_eq!(
            super::runs_on("wasm32-unknown-unknown"),
            "wasm32-unknown-unknown"
        );
    }
}
