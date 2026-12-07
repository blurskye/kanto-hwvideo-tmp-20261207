//! Settings › Machines: every machine this app knows, the devices paired to the machine shown,
//! and each machine's own page. Add machine pairs this app with another machine; Add device
//! makes a code another device pastes to pair with this one.

use super::catalog::Page;
use super::detail::{self, Trail, TrailEvent};
use super::layout::{
    self, add_row, alert, card, compact_section, empty, input_box, link_row, row, row_icon,
    row_text, run,
};
use super::modal;
use super::prompt_stack::menu_action;
use super::schedules::chip;
use super::secrets::field;
use crate::composer::input::{InputEvent, TextInput};
use crate::icons;
use crate::live::{Live, MachineKey};
use crate::session::Session;
use crate::theme::{px, Theme, TEXT_BASE};
use gpui::{
    div, prelude::*, AnyElement, ClickEvent, ClipboardItem, Context, Div, Entity, EventEmitter,
    Focusable, Render, Subscription, Task, Window,
};
use kanto_client::configuration::ConfigurationConnection;
use kanto_client::machines::MachinesConnection;
use kanto_client::machines_client;
use kanto_client::native::NativeConnection;
use kanto_contracts::configuration::{valid_machine_name, Configuration};
use kanto_contracts::machines::{ClaimRemoteOwnerRequest, PairedDevice, PairingOffer};
use std::collections::HashMap;
use std::time::Duration;

const SAVED_FOR: Duration = Duration::from_millis(1600);
const DEFAULT_APP_NAME: &str = "Desktop app";

/// Asks Settings to show another machine's settings.
pub(super) struct OpenMachineSettings(pub(super) MachineKey);

/// Asks the app to show a machine that was just paired.
pub(super) struct ShowMachine(pub(super) MachineKey);

/// What a machine says about itself: its name and the system it runs on.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Facts {
    name: Option<String>,
    platform: Option<String>,
}

/// "Linux", "macOS", "Windows": the system a runtime reports.
pub(super) fn platform_label(os: &str) -> String {
    match os {
        "linux" => "Linux".into(),
        "macos" => "macOS".into(),
        "windows" => "Windows".into(),
        "android" => "Android".into(),
        "ios" => "iOS".into(),
        other => other.to_owned(),
    }
}

/// A machine row's line: its system, and whether it is this computer or offline.
pub(super) fn machine_meta(platform: Option<&str>, local: bool, offline: bool) -> String {
    match (platform, local, offline) {
        (Some(platform), true, _) => format!("{platform} · this machine"),
        (None, true, _) => "This machine".into(),
        (Some(platform), false, true) => format!("Offline · {platform}"),
        (None, false, true) => "Offline".into(),
        (Some(platform), false, false) => platform.to_owned(),
        (None, false, false) => "Paired".into(),
    }
}

/// One machine as the list shows it.
struct Listed {
    key: MachineKey,
    title: String,
    meta: String,
    online: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PairStep {
    Code,
    Owner,
    Device,
    Paired,
}

/// The Add machine dialog: a pairing code from the other machine, then this app's name.
struct PairDialog {
    step: PairStep,
    code: Entity<TextInput>,
    username: Entity<TextInput>,
    password: Entity<TextInput>,
    app_name: Entity<TextInput>,
    server: String,
    paired: MachineKey,
    busy: bool,
    error: Option<&'static str>,
    _typed: Vec<Subscription>,
}

/// The password's problem, once something is typed.
fn password_problem(password: &str) -> Option<&'static str> {
    (!password.is_empty() && password.chars().count() < 10).then_some("Use at least 10 characters.")
}

/// Whether Add can pair: an app name, and for a new machine its admin.
fn pair_ready(step: PairStep, username: &str, password: &str, app_name: &str) -> bool {
    let named = !app_name.trim().is_empty();
    match step {
        PairStep::Owner => {
            named && username.trim().chars().count() >= 2 && password.chars().count() >= 10
        }
        PairStep::Device => named,
        PairStep::Code | PairStep::Paired => false,
    }
}

/// One machine's own page.
struct MachineDetail {
    key: MachineKey,
    name: Entity<TextInput>,
    /// The name the machine holds; an unchanged field doesn't save.
    held: String,
    problem: Option<&'static str>,
    saving: bool,
    _subscriptions: Vec<Subscription>,
}

pub struct MachinesPage {
    session: Session,
    trail: Entity<Trail>,
    live: Option<(Entity<Live>, Subscription)>,
    configuration: Option<Configuration>,
    devices: Option<Vec<PairedDevice>>,
    loading: bool,
    load_failed: bool,
    facts: HashMap<String, Facts>,
    reconnecting: Option<MachineKey>,
    offer: Option<PairingOffer>,
    offer_code: Entity<TextInput>,
    offering: bool,
    copied: Option<Task<()>>,
    device_menu: Option<String>,
    confirm_revoke: Option<PairedDevice>,
    revoking: bool,
    pair: Option<PairDialog>,
    detail: Option<MachineDetail>,
    saved: Option<Task<()>>,
    _trail_changes: Subscription,
}

impl EventEmitter<OpenMachineSettings> for MachinesPage {}
impl EventEmitter<ShowMachine> for MachinesPage {}

impl MachinesPage {
    pub fn new(session: Session, trail: Entity<Trail>, cx: &mut Context<Self>) -> Self {
        // A crumb above the machine's page closes it; a typed name saves first.
        let trail_changes = cx.subscribe(&trail, |page, _, event: &TrailEvent, cx| {
            if matches!(
                event,
                TrailEvent::Close {
                    page: Page::Machines,
                    depth: 1,
                }
            ) {
                page.leave(cx);
            }
        });
        let offer_code = cx.new(|cx| {
            let mut input = TextInput::new(cx, "", false, false)
                .faint_placeholder()
                .tab_stop();
            input.set_read_only(true);
            input
        });
        Self {
            session,
            trail,
            live: None,
            configuration: None,
            devices: None,
            loading: false,
            load_failed: false,
            facts: HashMap::new(),
            reconnecting: None,
            offer: None,
            offer_code,
            offering: false,
            copied: None,
            device_menu: None,
            confirm_revoke: None,
            revoking: false,
            pair: None,
            detail: None,
            saved: None,
            _trail_changes: trail_changes,
        }
    }

    /// The machines the app follows, with whether each is online.
    pub(super) fn set_live(&mut self, live: Entity<Live>, cx: &mut Context<Self>) {
        let changes = cx.observe(&live, |_, _, cx| cx.notify());
        self.live = Some((live, changes));
        cx.notify();
    }

    fn live(&self) -> Option<&Entity<Live>> {
        self.live.as_ref().map(|(live, _)| live)
    }

    #[cfg(test)]
    pub(super) fn detail_open(&self) -> bool {
        self.detail.is_some()
    }

    pub fn on_open(&mut self, cx: &mut Context<Self>) {
        self.load(cx);
        self.read_facts(cx);
    }

    /// The shown machine's name and its paired devices.
    fn load(&mut self, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        self.loading = true;
        let connection = self.session.connection.clone();
        run(
            cx,
            async move {
                let (configuration, devices) = futures_util::join!(
                    connection.load_configuration(),
                    connection.paired_devices()
                );
                configuration
                    .and_then(|configuration| Ok((configuration, devices?)))
                    .map_err(|_| String::new())
            },
            |page, result, cx| {
                page.loading = false;
                match result {
                    Ok((configuration, devices)) => {
                        page.configuration = Some(configuration);
                        page.devices = Some(devices);
                        page.load_failed = false;
                    }
                    Err(_) => page.load_failed = true,
                }
                cx.notify();
            },
        );
        cx.notify();
    }

    /// What each paired machine says about itself; one that can't be reached stays quiet.
    fn read_facts(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<String> = self
            .live()
            .map(|live| {
                live.read(cx)
                    .machines()
                    .iter()
                    .filter_map(|machine| machine.key.clone())
                    .collect()
            })
            .unwrap_or_default();
        for id in ids {
            let current = (self.session.machine.as_deref() == Some(id.as_str()))
                .then(|| self.session.connection.clone());
            let key = id.clone();
            run(
                cx,
                async move {
                    let connection = match current {
                        Some(connection) => connection,
                        None => Session::paired(&id).await?.connection,
                    };
                    Ok(read_machine(&connection).await)
                },
                move |page, result, cx| {
                    if let Ok(facts) = result {
                        page.facts.insert(key, facts);
                        cx.notify();
                    }
                },
            );
        }
    }

    /// Every machine, each named as it calls itself.
    fn listed(&self, cx: &gpui::App) -> Vec<Listed> {
        let shown_name = self
            .configuration
            .as_ref()
            .and_then(|configuration| configuration.machine_name.clone())
            .filter(|name| !name.trim().is_empty());
        let mut machines: Vec<(MachineKey, String, Option<bool>)> = match self.live() {
            Some(live) => live
                .read(cx)
                .machines()
                .iter()
                .map(|machine| (machine.key.clone(), machine.label.clone(), machine.online))
                .collect(),
            None => Vec::new(),
        };
        if !machines
            .iter()
            .any(|(key, ..)| *key == self.session.machine)
        {
            machines.insert(0, (self.session.machine.clone(), String::new(), None));
        }
        machines
            .into_iter()
            .map(|(key, label, online)| {
                let facts = key.as_ref().and_then(|id| self.facts.get(id));
                let named = if key == self.session.machine {
                    shown_name.clone()
                } else {
                    facts.and_then(|facts| facts.name.clone())
                };
                let title = named
                    .or_else(|| (!label.trim().is_empty()).then_some(label))
                    .unwrap_or_else(|| crate::live::machine_label(""));
                let platform = match &key {
                    None => Some(platform_label(std::env::consts::OS)),
                    Some(_) => facts
                        .and_then(|facts| facts.platform.as_deref())
                        .map(platform_label),
                };
                let meta = machine_meta(platform.as_deref(), key.is_none(), online == Some(false));
                Listed {
                    key,
                    title,
                    meta,
                    online,
                }
            })
            .collect()
    }

    fn reconnect(&mut self, key: MachineKey, title: String, cx: &mut Context<Self>) {
        if self.reconnecting.is_some() {
            return;
        }
        let Some(live) = self.live().cloned() else {
            return;
        };
        let Some(id) = key.clone() else {
            live.update(cx, |live, cx| live.reconnect(&None, cx));
            return;
        };
        self.reconnecting = Some(key.clone());
        run(
            cx,
            async move { Session::paired(&id).await.map(|_| ()) },
            move |page, result, cx| {
                page.reconnecting = None;
                match result {
                    Ok(()) => {
                        live.update(cx, |live, cx| live.reconnect(&key, cx));
                        page.read_facts(cx);
                    }
                    Err(_) => crate::toast::show(format!("Couldn't reach {title}"), cx),
                }
                cx.notify();
            },
        );
        cx.notify();
    }

    fn add_device(&mut self, cx: &mut Context<Self>) {
        if self.offering {
            return;
        }
        self.offering = true;
        let connection = self.session.connection.clone();
        run(
            cx,
            async move {
                connection
                    .create_pairing_offer()
                    .await
                    .map_err(|_| String::new())
            },
            |page, result, cx| {
                page.offering = false;
                match result {
                    Ok(offer) => {
                        let ticket = offer.ticket.clone();
                        page.offer_code
                            .update(cx, |input, cx| input.set_text(&ticket, cx));
                        page.offer = Some(offer);
                    }
                    Err(_) => crate::toast::show("Couldn't add a device", cx),
                }
                cx.notify();
            },
        );
        cx.notify();
    }

    fn copy_code(&mut self, cx: &mut Context<Self>) {
        let Some(offer) = &self.offer else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(offer.ticket.clone()));
        self.copied = Some(cx.spawn(async move |page, cx| {
            cx.background_executor().timer(SAVED_FOR).await;
            let _ = page.update(cx, |page, cx| {
                page.copied = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn close_offer(&mut self, cx: &mut Context<Self>) {
        self.offer = None;
        self.copied = None;
        self.offer_code
            .update(cx, |input, cx| input.set_text("", cx));
        self.load(cx);
        cx.notify();
    }

    fn cancel_revoke(&mut self, cx: &mut Context<Self>) {
        if !self.revoking {
            self.confirm_revoke = None;
            cx.notify();
        }
    }

    fn revoke(&mut self, cx: &mut Context<Self>) {
        let Some(device) = self.confirm_revoke.clone() else {
            return;
        };
        if self.revoking {
            return;
        }
        self.revoking = true;
        let connection = self.session.connection.clone();
        run(
            cx,
            async move {
                match connection.revoke_device(device.id).await {
                    Ok(true) => Ok(()),
                    _ => Err(String::new()),
                }
            },
            |page, result, cx| {
                page.revoking = false;
                page.confirm_revoke = None;
                if result.is_err() {
                    crate::toast::show("Couldn't revoke access", cx);
                }
                page.load(cx);
            },
        );
        cx.notify();
    }

    fn show_saved(&mut self, cx: &mut Context<Self>) {
        self.saved = Some(cx.spawn(async move |page, cx| {
            cx.background_executor().timer(SAVED_FOR).await;
            let _ = page.update(cx, |page, cx| {
                page.saved = None;
                cx.notify();
            });
        }));
    }

    /// Escape closes the open dialog or menu first.
    pub fn dismiss_dialog(&mut self, cx: &mut Context<Self>) -> bool {
        if self.pair.is_some() {
            self.cancel_pair(cx);
        } else if self.offer.is_some() {
            self.close_offer(cx);
        } else if self.confirm_revoke.is_some() {
            self.cancel_revoke(cx);
        } else if self.device_menu.is_some() {
            self.device_menu = None;
        } else {
            return false;
        }
        cx.notify();
        true
    }
}

/// A machine's name and system; a part it can't read stays unknown.
async fn read_machine(connection: &NativeConnection) -> Facts {
    let (diagnostics, configuration) = futures_util::join!(
        connection.diagnostics_bundle(),
        connection.load_configuration()
    );
    Facts {
        name: configuration
            .ok()
            .and_then(|configuration| configuration.machine_name),
        platform: diagnostics
            .ok()
            .and_then(|diagnostics| diagnostics.runtime_metadata)
            .map(|metadata| metadata.platform),
    }
}

/// Add machine: the code from the other machine, then this app's name, then it's paired.
impl MachinesPage {
    fn open_pair(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let saved_name = machines_client::profile::saved_name()
            .ok()
            .flatten()
            .filter(|name| !name.trim().is_empty());
        let input = |placeholder: &'static str, masked: bool, cx: &mut Context<Self>| {
            cx.new(|cx| {
                TextInput::new(cx, placeholder, false, masked)
                    .faint_placeholder()
                    .tab_stop()
            })
        };
        let code = input("kanto-…", false, cx);
        let username = input("", false, cx);
        let password = input("", true, cx);
        let app_name = input("", false, cx);
        app_name.update(cx, |input, cx| {
            input.set_text(saved_name.as_deref().unwrap_or(DEFAULT_APP_NAME), cx);
            input.set_read_only(saved_name.is_some());
        });
        let mut typed = Vec::new();
        for field in [&code, &username, &password, &app_name] {
            typed.push(cx.subscribe(
                field,
                |page: &mut Self, _, event: &InputEvent, cx| match event {
                    InputEvent::Changed => {
                        if let Some(pair) = &mut page.pair {
                            pair.error = None;
                        }
                        cx.notify();
                    }
                    InputEvent::Submit => page.pair_next(cx),
                    _ => {}
                },
            ));
        }
        window.focus(&code.read(cx).focus_handle(cx));
        self.pair = Some(PairDialog {
            step: PairStep::Code,
            code,
            username,
            password,
            app_name,
            server: String::new(),
            paired: None,
            busy: false,
            error: None,
            _typed: typed,
        });
        cx.notify();
    }

    /// Next on the code, Add on the name: whichever step is showing.
    fn pair_next(&mut self, cx: &mut Context<Self>) {
        let Some(pair) = &self.pair else {
            return;
        };
        if pair.busy {
            return;
        }
        match pair.step {
            PairStep::Code => self.check_code(cx),
            PairStep::Owner | PairStep::Device => self.pair_app(cx),
            PairStep::Paired => {}
        }
    }

    fn check_code(&mut self, cx: &mut Context<Self>) {
        let Some(pair) = &mut self.pair else {
            return;
        };
        let code = pair.code.read(cx).text().trim().to_owned();
        if code.is_empty() {
            return;
        }
        if machines_client::parse_ticket(&code).is_err() {
            pair.error = Some("That code isn't valid.");
            cx.notify();
            return;
        }
        pair.busy = true;
        pair.error = None;
        run(
            cx,
            async move {
                machines_client::inspect_ticket_with_recovery(&code)
                    .await
                    .map_err(|_| String::new())
            },
            |page, result, cx| {
                let Some(pair) = &mut page.pair else {
                    return;
                };
                pair.busy = false;
                match result {
                    Ok((_, Some(profile))) => {
                        pair.server = profile.label;
                        pair.paired = Some(profile.id);
                        pair.step = PairStep::Paired;
                        page.refresh_machines(cx);
                    }
                    Ok((inspection, None)) => {
                        pair.server = inspection.server_name;
                        pair.step = if inspection.purpose == "bootstrap_owner" {
                            PairStep::Owner
                        } else {
                            PairStep::Device
                        };
                    }
                    Err(_) => crate::toast::show("Couldn't connect to that machine.", cx),
                }
                cx.notify();
            },
        );
        cx.notify();
    }

    fn pair_app(&mut self, cx: &mut Context<Self>) {
        let Some(pair) = &mut self.pair else {
            return;
        };
        let code = pair.code.read(cx).text().trim().to_owned();
        let username = pair.username.read(cx).text().trim().to_owned();
        let password = pair.password.read(cx).text().to_owned();
        let device_name = pair.app_name.read(cx).text().trim().to_owned();
        if !pair_ready(pair.step, &username, &password, &device_name) {
            return;
        }
        let owner = pair.step == PairStep::Owner;
        pair.busy = true;
        pair.error = None;
        run(
            cx,
            async move {
                let paired = if owner {
                    machines_client::claim_owner(ClaimRemoteOwnerRequest {
                        ticket: code,
                        username,
                        password,
                        device_name,
                    })
                    .await
                } else {
                    machines_client::pair_device(&code, device_name).await
                };
                paired.map_err(|_| String::new())
            },
            |page, result, cx| {
                let Some(pair) = &mut page.pair else {
                    return;
                };
                pair.busy = false;
                match result {
                    Ok(profile) => {
                        pair.server = profile.label;
                        pair.paired = Some(profile.id);
                        pair.step = PairStep::Paired;
                        pair.password.update(cx, |input, cx| input.set_text("", cx));
                        page.refresh_machines(cx);
                    }
                    Err(_) => crate::toast::show("Couldn't connect to that machine.", cx),
                }
                cx.notify();
            },
        );
        cx.notify();
    }

    fn refresh_machines(&mut self, cx: &mut Context<Self>) {
        if let Some(live) = self.live().cloned() {
            live.update(cx, |live, cx| live.refresh_machines(cx));
        }
        self.read_facts(cx);
    }

    fn open_paired(&mut self, cx: &mut Context<Self>) {
        let Some(pair) = self.pair.take() else {
            return;
        };
        cx.emit(ShowMachine(pair.paired));
        cx.notify();
    }

    fn pair_dialog(
        &self,
        pair: &PairDialog,
        theme: Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let title = match pair.step {
            PairStep::Code => "Add machine".to_owned(),
            PairStep::Owner => "Set up the machine".to_owned(),
            PairStep::Device => "Name the app".to_owned(),
            PairStep::Paired => format!("Connected to {}", pair.server),
        };
        let mut body = div().flex().flex_col().gap(px(14.));
        let app_name = pair.app_name.read(cx).text().to_owned();
        match pair.step {
            PairStep::Code => {
                let code = input_box(pair.code.clone(), theme);
                body = body.child(field("Pairing code", code, None, theme));
            }
            PairStep::Owner | PairStep::Device => {
                body = body.child(layout::note(pair.server.clone(), theme));
                if pair.step == PairStep::Owner {
                    let problem = password_problem(pair.password.read(cx).text());
                    body = body
                        .child(field(
                            "Admin username",
                            input_box(pair.username.clone(), theme),
                            None,
                            theme,
                        ))
                        .child(field(
                            "Password",
                            input_box(pair.password.clone(), theme),
                            None,
                            theme,
                        ))
                        .children(problem.map(|problem| alert(problem.into(), theme)));
                }
                body = body.child(field(
                    "App name",
                    input_box(pair.app_name.clone(), theme),
                    None,
                    theme,
                ));
            }
            PairStep::Paired => {
                body = body.child(
                    card(theme).child(
                        row(theme, true)
                            .child(row_icon(icons::KIT_CHECK, theme))
                            .child(row_text(
                                pair.server.clone(),
                                format!("Paired as {app_name}"),
                                theme,
                            )),
                    ),
                );
            }
        }
        body = body.children(pair.error.map(|error| alert(error.into(), theme)));
        let cancel = layout::ghost_button("pair-cancel", "Cancel", theme)
            .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.cancel_pair(cx)));
        let footer = match pair.step {
            PairStep::Code => {
                let label = if pair.busy { "Checking…" } else { "Next" };
                let ready = !pair.busy && !pair.code.read(cx).text().trim().is_empty();
                layout::footer().child(cancel).child(confirm_button(
                    "pair-next",
                    label,
                    ready,
                    theme,
                    cx,
                ))
            }
            PairStep::Owner | PairStep::Device => {
                let label = if pair.busy { "Pairing…" } else { "Add" };
                let ready = !pair.busy
                    && pair_ready(
                        pair.step,
                        pair.username.read(cx).text(),
                        pair.password.read(cx).text(),
                        &app_name,
                    );
                layout::footer()
                    .child(cancel)
                    .child(confirm_button("pair-add", label, ready, theme, cx))
            }
            PairStep::Paired => {
                let open = format!("Open {}", pair.server);
                let open = layout::primary_button("pair-open", &open, theme)
                    .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.open_paired(cx)));
                layout::footer().child(open)
            }
        };
        modal::render(&title, body, footer, theme, window, cx, Self::cancel_pair)
    }

    /// Closes the dialog unless a request is on its way.
    fn cancel_pair(&mut self, cx: &mut Context<Self>) {
        if self.pair.as_ref().is_some_and(|pair| !pair.busy) {
            self.pair = None;
            cx.notify();
        }
    }
}

/// The dialog's go-ahead: filled while it can go, muted until then.
fn confirm_button(
    id: &'static str,
    label: &str,
    ready: bool,
    theme: Theme,
    cx: &mut Context<MachinesPage>,
) -> AnyElement {
    if ready {
        layout::primary_button(id, label, theme)
            .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.pair_next(cx)))
            .into_any_element()
    } else {
        layout::primary_button_off(id, label, theme).into_any_element()
    }
}

/// A machine's own page: its name, edited in place, and its connection.
impl MachinesPage {
    fn open_detail(&mut self, key: MachineKey, window: &mut Window, cx: &mut Context<Self>) {
        let Some(listed) = self.listed(cx).into_iter().find(|item| item.key == key) else {
            return;
        };
        let held = if key == self.session.machine {
            self.configuration
                .as_ref()
                .and_then(|configuration| configuration.machine_name.clone())
        } else {
            key.as_ref()
                .and_then(|id| self.facts.get(id))
                .and_then(|facts| facts.name.clone())
        }
        .unwrap_or_else(|| listed.title.clone());
        let name = cx.new(|cx| {
            let mut input = TextInput::new(cx, "Machine name", false, false)
                .faint_placeholder()
                .tab_stop();
            input.set_text(&held, cx);
            input
        });
        let typed = cx.subscribe(
            &name,
            |page: &mut Self, _, event: &InputEvent, cx| match event {
                InputEvent::Changed => {
                    if let Some(detail) = &mut page.detail {
                        detail.problem = None;
                        cx.notify();
                    }
                }
                InputEvent::Submit => page.save_name(cx),
                _ => {}
            },
        );
        let handle = name.read(cx).focus_handle(cx);
        let left = cx.on_blur(&handle, window, |page, _, cx| page.save_name(cx));
        if self.detail.take().is_some() {
            self.trail
                .update(cx, |trail, cx| trail.close(Page::Machines, cx));
        }
        self.detail = Some(MachineDetail {
            key,
            name,
            held,
            problem: None,
            saving: false,
            _subscriptions: vec![typed, left],
        });
        self.device_menu = None;
        let title = listed.title;
        self.trail
            .update(cx, |trail, cx| trail.open(Page::Machines, title, cx));
        cx.notify();
    }

    /// The connection that changes this machine's own settings.
    fn connection_for(&self, key: &MachineKey, cx: &gpui::App) -> Option<NativeConnection> {
        if *key == self.session.machine {
            return Some(self.session.connection.clone());
        }
        match key {
            None => self
                .live()
                .map(|live| live.read(cx).local().connection.clone()),
            Some(_) => None,
        }
    }

    /// Saves a changed name once it is valid; a bad one stays in the field with the reason.
    fn save_name(&mut self, cx: &mut Context<Self>) {
        let Some(detail) = &self.detail else {
            return;
        };
        let next = detail.name.read(cx).text().trim().to_owned();
        if detail.saving || next == detail.held {
            return;
        }
        let key = detail.key.clone();
        let connection = self.connection_for(&key, cx);
        let Some(detail) = &mut self.detail else {
            return;
        };
        if !valid_machine_name(&next) {
            detail.problem = Some("Use 1–64 characters.");
            cx.notify();
            return;
        }
        detail.problem = None;
        detail.saving = true;
        let id = key.clone();
        run(
            cx,
            async move {
                let connection = match (connection, id) {
                    (Some(connection), _) => connection,
                    (None, Some(id)) => Session::paired(&id).await?.connection,
                    (None, None) => return Err(String::new()),
                };
                let mut configuration = connection
                    .load_configuration()
                    .await
                    .map_err(|_| String::new())?;
                configuration.machine_name = Some(next);
                connection
                    .save_configuration(configuration)
                    .await
                    .map_err(|_| String::new())
            },
            move |page, result, cx| page.name_saved(key, result, cx),
        );
        cx.notify();
    }

    fn name_saved(
        &mut self,
        key: MachineKey,
        result: Result<Configuration, String>,
        cx: &mut Context<Self>,
    ) {
        let saved = result
            .as_ref()
            .ok()
            .and_then(|configuration| configuration.machine_name.clone());
        if let Some(detail) = self.detail.as_mut().filter(|detail| detail.key == key) {
            detail.saving = false;
            match &saved {
                Some(name) => detail.held = name.clone(),
                None => crate::toast::show("Couldn't save the name", cx),
            }
        }
        let Ok(configuration) = result else {
            cx.notify();
            return;
        };
        if key == self.session.machine {
            self.configuration = Some(configuration);
        }
        if let (Some(id), Some(name)) = (&key, &saved) {
            self.facts.entry(id.clone()).or_default().name = Some(name.clone());
        }
        if key.is_none() {
            if let Some(live) = self.live().cloned() {
                live.update(cx, |live, cx| live.refresh_machines(cx));
            }
        }
        let showing = self.detail.as_ref().is_some_and(|detail| detail.key == key);
        if let Some(name) = saved.filter(|_| showing) {
            self.trail
                .update(cx, |trail, cx| trail.rename(Page::Machines, name, cx));
        }
        self.show_saved(cx);
        // The field may have changed again while the name was on its way.
        self.save_name(cx);
        cx.notify();
    }

    /// Leaves the machine's page; a typed name saves on the way out.
    fn leave(&mut self, cx: &mut Context<Self>) {
        self.save_name(cx);
        if self.detail.take().is_some() {
            self.trail
                .update(cx, |trail, cx| trail.close(Page::Machines, cx));
        }
        cx.notify();
    }

    fn open_its_settings(&mut self, key: MachineKey, cx: &mut Context<Self>) {
        self.leave(cx);
        cx.emit(OpenMachineSettings(key));
    }

    fn detail_page(
        &self,
        detail: &MachineDetail,
        theme: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let listed = self
            .listed(cx)
            .into_iter()
            .find(|listed| listed.key == detail.key);
        let (meta, online) = match listed {
            Some(listed) => (listed.meta, listed.online),
            None => (String::new(), None),
        };
        let focused = detail.name.read(cx).focus_handle(cx).is_focused(window);
        let lead = div()
            .size(px(40.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(10.))
            .bg(theme.raised)
            .child(icons::icon(icons::KIT_MONITOR, px(20.), theme.secondary));
        let name = div()
            .flex()
            .flex_col()
            .child(detail::hero_name(detail.name.clone(), focused, theme))
            .child(
                div()
                    .text_size(px(13.))
                    .line_height(px(20.))
                    .text_color(theme.muted)
                    .child(meta),
            );
        let mut end = Vec::new();
        if self.saved.is_some() {
            end.push(detail::saved_tick(theme).into_any_element());
        }
        let platform = match &detail.key {
            None => Some(platform_label(std::env::consts::OS)),
            Some(id) => self
                .facts
                .get(id)
                .and_then(|facts| facts.platform.as_deref())
                .map(platform_label),
        };
        let (state, state_icon) = match online {
            Some(true) => ("Connected", icons::KIT_CHECK),
            Some(false) => ("Offline", icons::KIT_PLUG),
            None => ("Connecting…", icons::KIT_PLUG),
        };
        let title = detail.name.read(cx).text().trim().to_owned();
        let offline = online == Some(false);
        let machine = detail.key.clone();
        let reconnect = offline.then(|| self.reconnect_button(machine, title, theme, cx));
        let opens_settings = online == Some(true) && detail.key != self.session.machine;
        let mut connection = card(theme).child(
            row(theme, !opens_settings)
                .child(row_icon(state_icon, theme))
                .child(row_text(state, platform.unwrap_or_default(), theme))
                .children(reconnect),
        );
        if opens_settings {
            let key = detail.key.clone();
            connection = connection.child(
                link_row(
                    "machine-open-settings",
                    row_icon(icons::KIT_SETTINGS, theme).into_any_element(),
                    "Open its settings",
                    "Settings change to this machine",
                    None,
                    true,
                    theme,
                )
                .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                    page.open_its_settings(key.clone(), cx)
                })),
            );
        }
        let body = div()
            .flex()
            .flex_col()
            .gap(px(24.))
            .child(detail::hero(Some(lead.into_any_element()), name, end))
            .children(detail.problem.map(|problem| alert(problem.into(), theme)))
            .child(layout::group("Connection", connection));
        detail::view(body, None, theme)
            .id("machine-detail")
            .into_any_element()
    }

    fn reconnect_button(
        &self,
        key: MachineKey,
        title: String,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let busy = self.reconnecting.as_ref() == Some(&key);
        let label = if busy { "Connecting…" } else { "Reconnect" };
        let id = format!("machine-reconnect-{}", key.as_deref().unwrap_or("local"));
        layout::ghost_button(gpui::SharedString::from(id), label, theme)
            .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                page.reconnect(key.clone(), title.clone(), cx);
            }))
            .into_any_element()
    }
}

/// The list: machines, then the devices paired to the machine shown.
impl MachinesPage {
    fn machines_section(&self, theme: Theme, cx: &mut Context<Self>) -> Div {
        let mut rows = card(theme);
        for (index, listed) in self.listed(cx).into_iter().enumerate() {
            let offline = listed.online == Some(false);
            let reconnect = offline.then(|| {
                self.reconnect_button(listed.key.clone(), listed.title.clone(), theme, cx)
            });
            let key = listed.key;
            rows = rows.child(
                link_row(
                    ("machine-row", index),
                    row_icon(icons::KIT_MONITOR, theme).into_any_element(),
                    listed.title,
                    listed.meta,
                    reconnect,
                    false,
                    theme,
                )
                .on_click(cx.listener(move |page, _: &ClickEvent, window, cx| {
                    page.open_detail(key.clone(), window, cx)
                })),
            );
        }
        rows =
            rows.child(add_row("machine-add", "Add machine", theme).on_click(
                cx.listener(|page, _: &ClickEvent, window, cx| page.open_pair(window, cx)),
            ));
        let saved = self
            .saved
            .as_ref()
            .map(|_| detail::saved_tick(theme).into_any_element());
        compact_section(
            "Machines",
            div().children(saved),
            div().flex().flex_col().gap(px(8.)).child(rows),
            theme,
        )
    }

    fn devices_section(&self, theme: Theme, cx: &mut Context<Self>) -> Div {
        let mut rows = card(theme);
        match &self.devices {
            None => {}
            Some(devices) if devices.is_empty() => {
                rows = rows.child(empty("No paired devices yet", theme).pl(px(40.)));
            }
            Some(devices) => {
                for device in devices {
                    rows = rows.child(self.device_row(device, theme, cx));
                }
            }
        }
        rows = rows.child(
            add_row("device-add", "Add device", theme)
                .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.add_device(cx))),
        );
        let failed = (self.devices.is_none() && self.load_failed)
            .then(|| alert("Couldn't load machines.".into(), theme));
        let body = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(rows)
            .children(failed);
        // The mock's Refresh reads the devices again.
        let refresh = layout::icon_button("devices-refresh", icons::KIT_REFRESH, "", theme)
            .size(px(28.))
            .border_color(gpui::transparent_black())
            .when(self.loading, |button| button.opacity(0.45).cursor_default())
            .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.load(cx)));
        compact_section("Paired devices", refresh, body, theme)
    }

    fn device_row(&self, device: &PairedDevice, theme: Theme, cx: &mut Context<Self>) -> Div {
        let end = if device.enabled {
            let id = device.id.clone();
            let more = layout::icon_button(
                gpui::SharedString::from(format!("device-more-{id}")),
                icons::MORE,
                "",
                theme,
            )
            .border_color(gpui::transparent_black())
            .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                page.device_menu = if page.device_menu.as_ref() == Some(&id) {
                    None
                } else {
                    Some(id.clone())
                };
                cx.notify();
            }));
            let open = self.device_menu.as_ref() == Some(&device.id);
            let menu = open.then(|| {
                let device = device.clone();
                crate::dropdown::surface(theme)
                    .min_w(px(180.))
                    .child(
                        menu_action(
                            format!("device-revoke-{}", device.id),
                            icons::KIT_TRASH,
                            "Revoke access",
                            true,
                            theme,
                        )
                        .on_click(cx.listener(
                            move |page, _: &ClickEvent, _, cx| {
                                page.device_menu = None;
                                page.confirm_revoke = Some(device.clone());
                                cx.notify();
                            },
                        )),
                    )
                    .into_any_element()
            });
            crate::dropdown::floating(
                more,
                menu,
                crate::dropdown::Placement::Below { end: true },
                px(4.),
                cx.listener(|page, _, _, cx| {
                    page.device_menu = None;
                    cx.notify();
                }),
            )
        } else {
            chip("Revoked", None, theme).into_any_element()
        };
        row(theme, false)
            .child(row_icon(icons::KIT_LAPTOP, theme))
            .child(row_text(device.name.clone(), "", theme))
            .child(end)
    }

    fn offer_dialog(&self, theme: Theme, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let label = match self.copied {
            Some(_) => "Copied",
            None => "Copy",
        };
        let copy = layout::outline_button("device-code-copy", label, theme)
            .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.copy_code(cx)));
        let code = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .font_family(theme.mono)
                    .child(input_box(self.offer_code.clone(), theme)),
            )
            .child(copy);
        let hint = Some("Paste it on the new device".to_owned());
        let body = field("Pairing code", code, hint, theme);
        modal::body_only("Add device", body, theme, window, cx, Self::close_offer)
    }

    fn revoke_dialog(
        &self,
        device: &PairedDevice,
        theme: Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let footer = layout::footer()
            .child(
                layout::ghost_button("device-revoke-cancel", "Cancel", theme)
                    .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.cancel_revoke(cx))),
            )
            .child(
                layout::danger_button("device-revoke-confirm", "Revoke", theme)
                    .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.revoke(cx))),
            );
        let body = layout::note("It has to pair again to reconnect. Its chats stay.", theme)
            .text_size(px(TEXT_BASE));
        let title = format!("Revoke {}?", device.name);
        modal::render(&title, body, footer, theme, window, cx, Self::cancel_revoke)
    }
}

impl Render for MachinesPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(window.appearance());
        if let Some(detail) = &self.detail {
            return self.detail_page(detail, theme, window, cx);
        }
        let mut dialogs: Vec<AnyElement> = Vec::new();
        if let Some(pair) = &self.pair {
            dialogs.push(self.pair_dialog(pair, theme, window, cx));
        }
        if self.offer.is_some() {
            dialogs.push(self.offer_dialog(theme, window, cx));
        }
        if let Some(device) = &self.confirm_revoke {
            dialogs.push(self.revoke_dialog(device, theme, window, cx));
        }
        div()
            .id("machines-settings")
            .flex()
            .flex_col()
            .gap(px(32.))
            .child(self.machines_section(theme, cx))
            .child(self.devices_section(theme, cx))
            .children(dialogs)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_say_the_system_and_which_machine_this_is() {
        assert_eq!(platform_label("linux"), "Linux");
        assert_eq!(platform_label("macos"), "macOS");
        assert_eq!(platform_label("windows"), "Windows");
        let cases = [
            (Some("Linux"), true, false, "Linux · this machine"),
            (None, true, false, "This machine"),
            (Some("Linux"), false, true, "Offline · Linux"),
            (None, false, true, "Offline"),
            (Some("Android"), false, false, "Android"),
            (None, false, false, "Paired"),
        ];
        for (platform, local, offline, meta) in cases {
            assert_eq!(machine_meta(platform, local, offline), meta);
        }
    }

    #[test]
    fn add_waits_for_a_name_and_for_a_new_machine_its_admin() {
        let long = "0123456789";
        assert!(pair_ready(PairStep::Device, "", "", "Mac"));
        assert!(!pair_ready(PairStep::Device, "", "", "  "));
        assert!(pair_ready(PairStep::Owner, "admin", long, "Mac"));
        assert!(!pair_ready(PairStep::Owner, "a", long, "Mac"));
        assert!(!pair_ready(PairStep::Owner, "admin", "short", "Mac"));
        assert!(!pair_ready(PairStep::Owner, "admin", long, ""));
        assert!(!pair_ready(PairStep::Code, "admin", long, "Mac"));
        let short = Some("Use at least 10 characters.");
        assert_eq!(password_problem(""), None);
        assert_eq!(password_problem("short"), short);
        assert_eq!(password_problem(long), None);
    }

    #[gpui::test]
    fn a_machine_opens_its_page_and_the_trail_closes_it(cx: &mut gpui::TestAppContext) {
        let page = cx.add_window(|_, cx| {
            let trail = cx.new(|_| Trail::default());
            let mut page = MachinesPage::new(crate::settings::tests::session(), trail, cx);
            page.configuration = Some(Configuration {
                machine_name: Some("workshop".into()),
                ..Configuration::default()
            });
            page.devices = Some(Vec::new());
            page
        });
        page.update(cx, |page, window, cx| {
            let listed = page.listed(cx);
            assert_eq!(listed.len(), 1);
            assert_eq!(listed[0].title, "workshop");
            let _ = page.render(window, cx);
            page.open_detail(page.session.machine.clone(), window, cx);
            assert!(page.detail_open());
            assert_eq!(page.detail.as_ref().unwrap().held, "workshop");
            assert_eq!(page.trail.read(cx).on(Page::Machines).count(), 1);
            let _ = page.render(window, cx);
            let name = page.detail.as_ref().unwrap().name.clone();
            name.update(cx, |input, cx| input.set_text("", cx));
            page.save_name(cx);
            let problem = page.detail.as_ref().and_then(|detail| detail.problem);
            assert_eq!(problem, Some("Use 1–64 characters."));
            page.trail
                .update(cx, |trail, cx| trail.back_to(Page::Machines, 0, cx));
        })
        .unwrap();
        cx.run_until_parked();
        page.update(cx, |page, _, cx| {
            assert!(!page.detail_open());
            assert_eq!(page.trail.read(cx).on(Page::Machines).count(), 0);
        })
        .unwrap();
    }

    #[gpui::test]
    fn a_bad_code_says_so_and_escape_closes_the_dialog(cx: &mut gpui::TestAppContext) {
        let page = cx.add_window(|_, cx| {
            let trail = cx.new(|_| Trail::default());
            MachinesPage::new(crate::settings::tests::session(), trail, cx)
        });
        page.update(cx, |page, window, cx| {
            page.open_pair(window, cx);
            let step = page.pair.as_ref().map(|pair| pair.step);
            assert_eq!(step, Some(PairStep::Code));
            let _ = page.render(window, cx);
            page.check_code(cx);
            assert_eq!(page.pair.as_ref().and_then(|pair| pair.error), None);
            let code = page.pair.as_ref().unwrap().code.clone();
            code.update(cx, |input, cx| input.set_text("not a code", cx));
            page.check_code(cx);
            let error = page.pair.as_ref().and_then(|pair| pair.error);
            assert_eq!(error, Some("That code isn't valid."));
            assert!(page.dismiss_dialog(cx));
            assert!(page.pair.is_none());
            assert!(!page.dismiss_dialog(cx));
        })
        .unwrap();
    }
}
