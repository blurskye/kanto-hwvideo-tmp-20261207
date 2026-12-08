//! Settings › Machines on the wide layout: the machines this one knows (it
//! first, opening as its own page with name, connection and owner password),
//! Add machine, and the devices paired with it. A browser can't open another
//! machine's chats or settings (no relay), so those rows only reconnect. The
//! phone keeps its own page.
use super::kit::{DetailPage, SkAddRow, SkCard, SkField, SkIcon, SkPage, SkRow, SkSection};
use crate::{
    models::AppState,
    primitives::controls::{Button, Input},
};
use dioxus::prelude::*;
use kanto_client::machines::KnownMachinesConnection as _;
use kanto_contracts::machines::KnownMachine;
use std::time::Duration;

#[component]
pub(super) fn DesktopMachinesPanel(app: Signal<AppState>, active: bool) -> Element {
    let mut opened = use_signal(|| false);
    let mut draft = use_signal(String::new);
    let known = use_signal(|| None::<Vec<KnownMachine>>);
    let mut reconnecting = use_signal(|| None::<String>);
    let mut adding = use_signal(|| false);
    use_effect(use_reactive!(|active| {
        if active {
            load(app, known);
        }
    }));
    let name = machine_name(&app.read());
    let no_configuration = app.read().configuration.is_none();
    let list = known().unwrap_or_default();
    let here = here_meta(list.first().and_then(|here| here.os.as_deref()));
    let others: Vec<KnownMachine> = list.into_iter().skip(1).collect();
    let mut reconnect = move |machine: KnownMachine| {
        let Some(id) = machine.id.clone() else { return };
        if reconnecting.peek().is_some() {
            return;
        }
        reconnecting.set(Some(id.clone()));
        let source = crate::features::run_view::capture(app);
        source.clone().spawn(async move {
            let result = async {
                source.revalidate_runtime().await?;
                source.endpoint()?.reconnect_machine(id.clone()).await
            }
            .await;
            reconnecting.set(None);
            if !source.runtime_current() {
                return;
            }
            match result {
                Ok(found) => {
                    let online = found.online;
                    keep(known, found);
                    if !online {
                        crate::features::notice::show(
                            app,
                            format!("Couldn't reach {}.", machine.name),
                        );
                    }
                }
                Err(_) => {
                    crate::features::notice::show(app, format!("Couldn't reach {}.", machine.name))
                }
            }
        });
    };
    rsx! {
        style { dangerous_inner_html: super::MACHINE_DATA_STYLE }
        SkPage { label: "Machines",
            SkSection { title: "Machines",
                SkCard {
                    SkRow { title: name.clone(), meta: here.clone(), icon: "monitor",
                        onclick: (!no_configuration).then(|| {
                            let name = name.clone();
                            EventHandler::new(move |_| { draft.set(name.clone()); opened.set(true); })
                        }) }
                    for machine in others {
                        SkRow { key: "{machine.id.clone().unwrap_or_default()}", title: machine.name.clone(), meta: remote_meta(&machine), icon: "monitor",
                            end: (!machine.online).then(|| {
                                let busy = reconnecting().is_some();
                                let connecting = reconnecting() == machine.id;
                                let machine = machine.clone();
                                rsx! {
                                    Button { r#type: "button", class: "sk-btn ghost", disabled: busy || !active,
                                        onclick: move |_| reconnect(machine.clone()),
                                        if connecting { "Connecting…" } else { "Reconnect" } }
                                }
                            }) }
                    }
                    SkAddRow { label: "Add machine", disabled: !active, on_click: move |_| adding.set(true) }
                }
            }
            super::access::PairedDevices { app, active }
        }
        if opened() && active {
            MachinePage { app, active, draft, subtitle: here.clone(), on_close: move |_| opened.set(false) }
        }
        if adding() && active {
            AddMachine { app, on_close: move |_| adding.set(false),
                on_added: move |machine: KnownMachine| { keep(known, machine); adding.set(false); } }
        }
    }
}

/// Reads the known machines again; a failed read keeps what is shown.
fn load(app: Signal<AppState>, mut known: Signal<Option<Vec<KnownMachine>>>) {
    let source = crate::features::run_view::capture(app);
    source.clone().spawn(async move {
        let result = async {
            source.revalidate_runtime().await?;
            source.endpoint()?.known_machines().await
        }
        .await;
        if source.runtime_current() {
            if let Ok(machines) = result {
                known.set(Some(machines));
            }
        }
    });
}

/// Puts a paired machine in the list: in its place if it is there, else last.
fn keep(mut known: Signal<Option<Vec<KnownMachine>>>, machine: KnownMachine) {
    let mut known = known.write();
    let list = known.get_or_insert_with(Vec::new);
    match list
        .iter_mut()
        .find(|row| row.id.is_some() && row.id == machine.id)
    {
        Some(row) => *row = machine,
        None => list.push(machine),
    }
}

/// This machine's line, as the mock: "Linux · this machine".
fn here_meta(os: Option<&str>) -> String {
    match os.and_then(crate::features::setup::os_label) {
        Some(os) => format!("{os} · this machine"),
        None => "This machine".to_owned(),
    }
}

/// Another machine's line: its system, after "Offline" when it can't be reached.
fn remote_meta(machine: &KnownMachine) -> String {
    let os = machine
        .os
        .as_deref()
        .and_then(crate::features::setup::os_label);
    match (machine.online, os) {
        (true, os) => os.unwrap_or_default(),
        (false, Some(os)) => format!("Offline · {os}"),
        (false, None) => "Offline".to_owned(),
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Step {
    Ticket,
    Owner,
    Device,
}

/// The desktop Add machine dialog: one pairing-code field, then the machine's
/// admin when it has none yet, then Add.
#[component]
fn AddMachine(
    app: Signal<AppState>,
    on_close: EventHandler<()>,
    on_added: EventHandler<KnownMachine>,
) -> Element {
    let mut step = use_signal(|| Step::Ticket);
    let mut ticket = use_signal(String::new);
    let mut server = use_signal(String::new);
    let mut username = use_signal(String::new);
    let mut password = use_signal(String::new);
    let mut invalid = use_signal(|| false);
    let mut busy = use_signal(|| false);
    let mut inspect = move || {
        let code = ticket.peek().trim().to_owned();
        if code.is_empty() || *busy.peek() {
            return;
        }
        invalid.set(false);
        busy.set(true);
        let source = crate::features::run_view::capture(app);
        source.clone().spawn(async move {
            let result = async {
                source.revalidate_runtime().await?;
                source.endpoint()?.inspect_machine_ticket(code).await
            }
            .await;
            busy.set(false);
            if !source.runtime_current() {
                return;
            }
            match result {
                Ok(found) => {
                    server.set(found.server_name);
                    step.set(if found.owner_configured {
                        Step::Device
                    } else {
                        Step::Owner
                    });
                }
                Err(_) => invalid.set(true),
            }
        });
    };
    let add = move |_| {
        if *busy.peek() {
            return;
        }
        let code = ticket.peek().trim().to_owned();
        let owner = (*step.peek() == Step::Owner)
            .then(|| (username.peek().trim().to_owned(), password.peek().clone()));
        busy.set(true);
        let source = crate::features::run_view::capture(app);
        source.clone().spawn(async move {
            let result = async {
                source.revalidate_runtime().await?;
                let endpoint = source.endpoint()?;
                match owner {
                    Some((username, password)) => {
                        endpoint.set_up_machine(code, username, password).await
                    }
                    None => endpoint.add_machine(code).await,
                }
            }
            .await;
            busy.set(false);
            if !source.runtime_current() {
                return;
            }
            match result {
                Ok(machine) => {
                    password.set(String::new());
                    on_added.call(machine);
                }
                Err(_) => crate::features::notice::show(app, "Couldn't connect to that machine."),
            }
        });
    };
    let short_password = !password().is_empty() && password().chars().count() < 10;
    let ready = match step() {
        Step::Ticket => !ticket().trim().is_empty(),
        Step::Owner => username().trim().chars().count() >= 2 && password().chars().count() >= 10,
        Step::Device => true,
    };
    let title = match step() {
        Step::Ticket => "Add machine",
        Step::Owner => "Set up the machine",
        Step::Device => "Add machine",
    };
    let footer = rsx! {
        span { class: "grow" }
        Button { r#type: "button", class: "sk-btn sk-cancel", onclick: move |_| on_close.call(()), "Cancel" }
        if step() == Step::Ticket {
            Button { r#type: "button", class: "sk-btn primary", disabled: busy() || !ready, onclick: move |_| inspect(),
                if busy() { "Checking…" } else { "Next" } }
        } else {
            Button { r#type: "button", class: "sk-btn primary", disabled: busy() || !ready, onclick: add,
                if busy() { "Pairing…" } else { "Add" } }
        }
    };
    rsx! {
        crate::features::dialogs::SettingsDialog { title, desktop: true, blocked: busy(), on_close: move |_| on_close.call(()), footer,
            div { class: "sk-form",
                if step() == Step::Ticket {
                    SkField { label: "Pairing code", error: invalid().then(|| "That code isn't valid.".to_owned()),
                        Input { class: "sk-input mono", autofocus: true, autocomplete: "off", spellcheck: "false", placeholder: "kanto-…",
                            value: ticket(),
                            oninput: move |event: FormEvent| { ticket.set(event.value()); invalid.set(false); },
                            onkeydown: move |event: KeyboardEvent| if event.key() == Key::Enter && !event.is_composing() { inspect(); } }
                    }
                } else {
                    p { class: "sk-note", "{server}" }
                    if step() == Step::Owner {
                        SkField { label: "Admin username",
                            Input { class: "sk-input", autocomplete: "username", value: username(),
                                oninput: move |event: FormEvent| username.set(event.value()) }
                        }
                        SkField { label: "Password", error: short_password.then(|| "Use at least 10 characters.".to_owned()),
                            Input { class: "sk-input", r#type: "password", autocomplete: "new-password", value: password(),
                                oninput: move |event: FormEvent| password.set(event.value()) }
                        }
                    }
                }
            }
        }
    }
}

/// The saved machine name, or a plain stand-in before it loads.
fn machine_name(state: &AppState) -> String {
    state
        .configuration
        .as_ref()
        .and_then(|c| c.machine_name.clone())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "This machine".into())
}

/// The machine as its own page: the name is edited in the hero and saved when
/// typing ends.
#[component]
fn MachinePage(
    mut app: Signal<AppState>,
    active: bool,
    mut draft: Signal<String>,
    subtitle: String,
    on_close: EventHandler<()>,
) -> Element {
    let mut saved = use_signal(|| false);
    let mut flash = use_signal(crate::features::draft::Edit::default);
    let title = machine_name(&app.read());
    let flush = EventHandler::new(move |()| {
        let submitted = draft.peek().trim().to_owned();
        if submitted == machine_name(&app.peek()) {
            return;
        }
        if !kanto_contracts::configuration::valid_machine_name(&submitted) {
            crate::features::notice::show(app, "Use 1–64 characters.");
            return;
        }
        if app.peek().configuration_pending || app.peek().configuration.is_none() {
            return;
        }
        app.write().machine_name = submitted;
        crate::features::configuration::edited(app);
        let receipt = crate::features::configuration::save_machine_name(app);
        spawn(async move {
            if receipt.await.is_err() {
                let status = app.peek().configuration_status.clone();
                crate::features::notice::show(app, status);
                return;
            }
            let shown = crate::features::draft::Edit::default();
            flash.set(shown.clone());
            saved.set(true);
            futures_timer::Delay::new(Duration::from_millis(1600)).await;
            if *flash.peek() == shown {
                saved.set(false);
            }
        });
    });
    let close = EventHandler::new(move |()| {
        flush.call(());
        on_close.call(());
    });
    // The connection row says the system, as the list's line does.
    let os = subtitle
        .split(" · ")
        .next()
        .filter(|_| subtitle.contains(" · "))
        .unwrap_or_default()
        .to_owned();
    let lead = rsx! { span { class: "sk-hero-icon", SkIcon { name: "monitor", size: 20 } } };
    rsx! {
        DetailPage { title, on_close: close, name: draft(), name_placeholder: "Machine name",
            on_name: EventHandler::new(move |value: String| draft.set(value)), on_flush: flush, subtitle: subtitle.clone(), lead, saved: saved(),
            SkSection { title: "Connection",
                SkCard {
                    SkRow { title: "Connected", meta: os, icon: "check" }
                    super::owner_password::OwnerPassword { app, active }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::settings::{catalog::DesktopPage, Navigation};

    #[test]
    fn machine_lines_say_the_system_and_offline() {
        let machine = |online, os: Option<&str>| KnownMachine {
            id: Some("m1".into()),
            name: "Research VPS".into(),
            os: os.map(str::to_owned),
            online,
            last_seen_at: None,
        };
        assert_eq!(here_meta(Some("linux")), "Linux · this machine");
        assert_eq!(here_meta(None), "This machine");
        assert_eq!(remote_meta(&machine(true, Some("linux"))), "Linux");
        assert_eq!(
            remote_meta(&machine(false, Some("android"))),
            "Offline · Android"
        );
        assert_eq!(remote_meta(&machine(false, None)), "Offline");
        assert_eq!(remote_meta(&machine(true, None)), "");
    }

    #[test]
    fn paired_devices_open_on_the_machines_page() {
        assert_eq!(DesktopPage::parse("devices"), Some(DesktopPage::Machines));
        assert_eq!(Navigation::new("devices", true).page, DesktopPage::Machines);
        fn scene() -> Element {
            let app = use_signal(AppState::default);
            rsx! { super::super::access::PairedDevices { app, active: false } }
        }
        let mut dom = VirtualDom::new(scene);
        dom.rebuild_in_place();
        let html = dioxus::ssr::render(&dom);
        assert!(
            html.contains("Paired devices") && html.contains("Add device"),
            "{html}"
        );
        assert!(!html.contains("<select"), "{html}");
    }
}
