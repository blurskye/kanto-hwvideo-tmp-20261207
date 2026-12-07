//! General: your name, this device's profile, how the app starts and a few behaviours. The
//! profile dialog holds the device name, who is signed in and the owner password that a browser
//! elsewhere signs in with; it uses the identity and device profile calls the web makes.

use super::layout::{
    alert, card, footer, group, input_box, link_row, note, outline_button, page, primary_button,
    primary_button_off, row, row_icon, row_text, run, seg, select_with_hint, switch, CONTROL,
};
use super::{modal, prefs};
use crate::composer::input::{InputEvent, TextInput};
use crate::icons;
use crate::session::Session;
use crate::theme::{px, Theme};
use gpui::{
    div, prelude::*, ClickEvent, Context, Div, Entity, EventEmitter, FontWeight, Render,
    SharedString, Subscription, Task, Window,
};
use kanto_client::configuration::ConfigurationConnection;
use kanto_client::connection::ClientError;
use kanto_client::identity::IdentityConnection;
use kanto_client::machines_client::profile;
use kanto_contracts::{device_preferences::StartupMachine, runs::access::AccessScope};
use kanto_frontend_shared::presentation::owner_password::{
    check_new_password, save_failure_message, SaveFailure, UNREADABLE,
};
use std::time::Duration;

const SAVE_ERROR: &str = "Couldn't save the general settings.";

/// Startup › Run setup again: Settings closes and setup starts at its welcome.
pub(super) struct RunSetup;

impl EventEmitter<RunSetup> for GeneralPage {}

/// Why the daemon refused a new password, from the error it returned.
fn save_failure(error: ClientError) -> SaveFailure {
    match error {
        ClientError::Unauthorized => SaveFailure::WrongCurrent,
        ClientError::Rejected(429) => SaveFailure::TooManyAttempts,
        ClientError::Forbidden => SaveFailure::NotOwner,
        _ => SaveFailure::Other,
    }
}

/// How long "Your name" waits after the last keystroke before it saves.
const NAME_PAUSE: Duration = Duration::from_millis(800);

async fn write_display_name(
    connection: &impl ConfigurationConnection,
    name: &str,
    saved: &str,
) -> Result<(), ClientError> {
    for retry in [false, true] {
        let result = match connection.load_configuration().await {
            Ok(mut configuration) => {
                let current = &mut configuration.preferences.display_name;
                if current == name {
                    return Ok(());
                }
                // Never replace a name that changed since the editor read it.
                if current != saved {
                    return Err(ClientError::Conflict);
                }
                *current = name.to_owned();
                connection
                    .save_configuration(configuration)
                    .await
                    .map(|_| ())
            }
            Err(error) => Err(error),
        };
        if retry
            || !matches!(
                result,
                Err(ClientError::Offline
                    | ClientError::Conflict
                    | ClientError::InvalidResponse
                    | ClientError::Rejected(408 | 429 | 500..=599))
            )
        {
            return result;
        }
        tokio::time::sleep(NAME_PAUSE).await;
    }
    unreachable!()
}

fn finish_device_name<E>(
    result: Result<Result<profile::DeviceProfile, E>, tokio::task::JoinError>,
) -> Result<profile::DeviceProfile, String> {
    match result {
        Ok(Ok(saved)) => Ok(saved),
        _ => Err("Couldn't save the device name. Reopen the profile and try again.".to_owned()),
    }
}

/// Your name changed elsewhere: it has to be reloaded before it saves again.
const NAME_CONFLICT: &str = "Your name changed elsewhere. Reload before saving.";

enum DisplayNameFeedback {
    Reload,
    SaveDraft,
}

/// The General page. It reads the sign-in state, your name and the device name when it opens.
pub struct GeneralPage {
    session: Session,
    username: Option<String>,
    /// Whether the owner has a password; `None` until it is read.
    has_password: Option<bool>,
    password_unreadable: bool,
    device_name: Entity<TextInput>,
    /// The profile as last read or saved, including its name revision.
    saved_device_profile: Option<profile::DeviceProfile>,
    device_name_busy: bool,
    name_message: Option<(bool, String)>,
    editing_profile: bool,
    profile_ready: bool,
    profile_visit: u64,
    /// "Your name": the name the machine calls you, saved a moment after typing stops.
    display_name: Entity<TextInput>,
    saved_display_name: Option<String>,
    display_name_edited: bool,
    display_name_busy: bool,
    display_name_feedback: Option<DisplayNameFeedback>,
    display_name_read: Option<Task<()>>,
    startup_picker: bool,
    startup_machine: StartupMachine,
    startup_machines: Vec<(String, String)>,
    _display_name_pause: Option<Task<()>>,
    _display_name_changes: Subscription,
    editing_password: bool,
    current: Entity<TextInput>,
    next: Entity<TextInput>,
    repeat: Entity<TextInput>,
    password_busy: bool,
    password_message: Option<(bool, String)>,
    _device_name_changes: Subscription,
}

impl GeneralPage {
    /// Reads the page's daemon data again. The settings window calls this each time the page opens.
    pub fn on_open(&mut self, cx: &mut Context<Self>) {
        self.startup_picker = false;
        self.startup_machine = prefs::startup_machine();
        self.startup_machines = kanto_client::machines_client::list_machines()
            .unwrap_or_default()
            .into_iter()
            .map(|entry| (entry.profile.id, entry.profile.label))
            .collect();
        self.reload(cx);
    }

    pub fn new(session: Session, cx: &mut Context<Self>) -> Self {
        let device_name = cx.new(|cx| {
            TextInput::new(cx, "Device name", false, false)
                .faint_placeholder()
                .tab_stop()
        });
        let device_name_changes = cx.subscribe(
            &device_name,
            |_this: &mut Self, _input, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Changed) {
                    cx.notify();
                }
            },
        );
        let display_name = cx.new(|cx| TextInput::new(cx, "", false, false).faint_placeholder());
        let display_name_changes = cx.subscribe(
            &display_name,
            |this: &mut Self, _input, event: &InputEvent, cx| match event {
                InputEvent::Changed => {
                    this.display_name_edited = true;
                    if !this.display_name_needs_action() {
                        this.display_name_feedback = None;
                        this.pause_display_name(cx);
                    }
                    cx.notify();
                }
                InputEvent::Submit => this.save_display_name(cx),
                _ => {}
            },
        );
        let current = cx.new(|cx| {
            TextInput::new(cx, "Current password", false, true)
                .faint_placeholder()
                .tab_stop()
        });
        let next = cx.new(|cx| {
            TextInput::new(cx, "New password", false, true)
                .faint_placeholder()
                .tab_stop()
        });
        let repeat = cx.new(|cx| {
            TextInput::new(cx, "Repeat new password", false, true)
                .faint_placeholder()
                .tab_stop()
        });
        Self {
            session,
            username: None,
            has_password: None,
            password_unreadable: false,
            device_name,
            saved_device_profile: None,
            device_name_busy: false,
            name_message: None,
            editing_profile: false,
            profile_ready: false,
            profile_visit: 0,
            display_name,
            saved_display_name: None,
            display_name_edited: false,
            display_name_busy: false,
            display_name_feedback: None,
            display_name_read: None,
            startup_picker: false,
            startup_machine: StartupMachine::default(),
            startup_machines: Vec::new(),
            _display_name_pause: None,
            _display_name_changes: display_name_changes,
            editing_password: false,
            current,
            next,
            repeat,
            password_busy: false,
            password_message: None,
            _device_name_changes: device_name_changes,
        }
    }

    /// Reads who is signed in and whether a password is set, then the saved device name.
    fn reload(&mut self, cx: &mut Context<Self>) {
        self.load_display_name(false, cx);
        self.load_sign_in(cx);
        if !self.editing_profile && !self.device_name_busy {
            self.reload_device_profile(cx);
        }
    }

    fn display_name_needs_action(&self) -> bool {
        matches!(
            self.display_name_feedback,
            Some(DisplayNameFeedback::Reload | DisplayNameFeedback::SaveDraft)
        )
    }

    fn load_display_name(&mut self, keep_draft: bool, cx: &mut Context<Self>) {
        if self.display_name_busy || (!keep_draft && self.display_name_needs_action()) {
            return;
        }
        let connection = self.session.connection.clone();
        let pending = crate::net::spawn(cx, async move { connection.load_configuration().await });
        self.display_name_busy = keep_draft;
        self.display_name_read = Some(cx.spawn(async move |this, cx| {
            let result = pending.await;
            this.update(cx, |page, cx| {
                if keep_draft {
                    page.display_name_busy = false;
                    page.display_name_feedback = match result {
                        Ok(configuration) => {
                            let name = configuration.preferences.display_name;
                            let needs_save =
                                page.display_name.read(cx).text().trim() != name.as_str();
                            page.saved_display_name = Some(name);
                            needs_save.then_some(DisplayNameFeedback::SaveDraft)
                        }
                        Err(_) => {
                            crate::toast::show("Couldn't reload your name.", cx);
                            Some(DisplayNameFeedback::Reload)
                        }
                    };
                    cx.notify();
                } else if let Ok(configuration) = result {
                    let name = configuration.preferences.display_name;
                    let draft = page.display_name.read(cx).text().trim();
                    match &page.saved_display_name {
                        None if page.display_name_edited => {
                            let needs_save = draft != name.as_str();
                            page.saved_display_name = Some(name);
                            if needs_save && page._display_name_pause.is_none() {
                                page.pause_display_name(cx);
                            }
                        }
                        Some(saved) if draft != saved.as_str() => {
                            // Keep the baseline the draft was made against.
                        }
                        _ => {
                            page.display_name
                                .update(cx, |input, cx| input.set_text(&name, cx));
                            page.saved_display_name = Some(name);
                            page._display_name_pause = None;
                        }
                    }
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    fn load_sign_in(&mut self, cx: &mut Context<Self>) {
        let connection = self.session.connection.clone();
        run(
            cx,
            async move {
                connection
                    .auth_status()
                    .await
                    .map(|status| (status.username, status.has_password))
                    .map_err(|error| error.to_string())
            },
            |page, result, cx| {
                match result {
                    Ok((username, has_password)) => {
                        if let Some(name) = &username {
                            let name = name.clone();
                            page.display_name
                                .update(cx, |input, cx| input.set_placeholder(name, cx));
                        }
                        page.username = username;
                        page.has_password = Some(has_password);
                        page.password_unreadable = false;
                    }
                    Err(_) => page.password_unreadable = true,
                }
                cx.notify();
            },
        );
        if !self.editing_profile {
            self.reload_device_profile(cx);
        }
    }

    fn reload_device_profile(&mut self, cx: &mut Context<Self>) {
        let visit = self.profile_visit;
        let editing = self.editing_profile;
        run(
            cx,
            async move {
                let saved = tokio::task::spawn_blocking(profile::load_for_edit)
                    .await
                    .map_err(|error| error.to_string())?
                    .map_err(|error| error.to_string())?;
                Ok::<_, String>(saved)
            },
            move |page, result, cx| {
                if page.profile_visit != visit || page.editing_profile != editing {
                    return;
                }
                match result {
                    Ok(saved) => {
                        let name = saved.as_ref().map_or("", |profile| profile.name.as_str());
                        page.device_name
                            .update(cx, |input, cx| input.set_text(name, cx));
                        page.saved_device_profile = saved;
                        page.profile_ready = editing;
                    }
                    Err(_) if editing => {
                        page.name_message =
                            Some((false, "Couldn't read the device profile.".into()));
                    }
                    Err(_) => {}
                }
                cx.notify();
            },
        );
    }

    fn pause_display_name(&mut self, cx: &mut Context<Self>) {
        self._display_name_pause = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(NAME_PAUSE).await;
            this.update(cx, |page, cx| page.save_display_name(cx)).ok();
        }));
    }

    fn save_display_name(&mut self, cx: &mut Context<Self>) {
        self._display_name_pause = None;
        if self.display_name_busy
            || matches!(
                self.display_name_feedback,
                Some(DisplayNameFeedback::Reload)
            )
        {
            return;
        }
        let Some(saved) = self.saved_display_name.clone() else {
            return;
        };
        let name = self.display_name.read(cx).text().trim().to_owned();
        if name == saved {
            if self.display_name_feedback.take().is_some() {
                cx.notify();
            }
            return;
        }
        self.display_name_read = None;
        self.display_name_busy = true;
        self.display_name_feedback = None;
        cx.notify();
        let connection = self.session.connection.clone();
        let saving = name.clone();
        let pending = crate::net::spawn(cx, async move {
            write_display_name(&connection, &saving, &saved).await
        });
        cx.spawn(async move |this, cx| {
            let result = pending.await;
            this.update(cx, |page, cx| {
                page.display_name_busy = false;
                let newer_draft = page.display_name.read(cx).text().trim() != name.as_str();
                match result {
                    Ok(()) => page.saved_display_name = Some(name),
                    Err(ClientError::Conflict) => {
                        page._display_name_pause = None;
                        page.display_name_feedback = Some(DisplayNameFeedback::Reload);
                    }
                    Err(_) if !newer_draft => {
                        crate::toast::show("Couldn't save your name.", cx);
                    }
                    Err(_) => {}
                }
                if newer_draft
                    && page._display_name_pause.is_none()
                    && !page.display_name_needs_action()
                {
                    page.pause_display_name(cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Saves the device name on this device. Paired machines pick it up from there.
    fn save_device_name(&mut self, cx: &mut Context<Self>) {
        if self.device_name_busy || !self.profile_ready {
            return;
        }
        let submitted = self.device_name.read(cx).text().to_owned();
        let name = submitted.trim().to_owned();
        if name.is_empty() {
            self.name_message = Some((false, "Enter a device name.".to_owned()));
            cx.notify();
            return;
        }
        self.device_name_busy = true;
        self.name_message = None;
        cx.notify();
        let expected = self.saved_device_profile.clone();
        let visit = self.profile_visit;
        let pending = crate::net::spawn(cx, async move {
            tokio::task::spawn_blocking(move || {
                profile::save_edits(expected.as_ref(), Some(name), None)
            })
            .await
        });
        cx.spawn(async move |this, cx| {
            let result = pending.await;
            this.update(cx, |page, cx| {
                page.device_name_busy = false;
                let current = page.editing_profile && page.profile_visit == visit;
                match finish_device_name(result) {
                    Ok(saved) if current || !page.editing_profile => {
                        page.saved_device_profile = Some(saved);
                        if current && page.device_name.read(cx).text() == submitted.as_str() {
                            page.close_profile(cx);
                        } else if !page.editing_profile {
                            page.reset_device_name(cx);
                        }
                    }
                    Err(error) if current => crate::toast::show(error, cx),
                    _ => {}
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn start_password(&mut self, cx: &mut Context<Self>) {
        self.password_message = None;
        self.editing_password = true;
        cx.notify();
    }

    /// Sets the owner's password, or replaces it when one is set, the same way the web's form does.
    fn save_password(&mut self, cx: &mut Context<Self>) {
        if self.password_busy {
            return;
        }
        let visit = self.profile_visit;
        let replacing = self.has_password == Some(true);
        let current = self.current.read(cx).text().to_owned();
        let next = self.next.read(cx).text().to_owned();
        let repeat = self.repeat.read(cx).text().to_owned();
        if let Err(message) = check_new_password(&next, &repeat) {
            self.password_message = Some((false, message.to_owned()));
            cx.notify();
            return;
        }
        self.password_busy = true;
        self.password_message = None;
        let connection = self.session.connection.clone();
        let current_password = replacing.then_some(current);
        run(
            cx,
            async move {
                connection
                    .set_password(next, current_password)
                    .await
                    .map_err(|error| save_failure_message(save_failure(error)).to_owned())
            },
            move |page, result, cx| {
                page.password_busy = false;
                let current_visit = page.editing_profile && page.profile_visit == visit;
                match result {
                    Ok(()) => {
                        page.has_password = Some(true);
                        if current_visit {
                            page.clear_password(cx);
                            page.password_message = Some((true, "Password saved.".to_owned()));
                        }
                    }
                    Err(error) => {
                        crate::toast::show(error, cx);
                        // Another client may have changed whether a password is set.
                        page.load_sign_in(cx);
                    }
                }
                cx.notify();
            },
        );
    }

    fn device_section(&self, theme: Theme) -> impl IntoElement {
        let mut block = div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .pb(px(16.))
            .child(field_label("Device name", theme))
            .when(self.profile_ready, |block| {
                block.child(input_box(self.device_name.clone(), theme))
            })
            .child(note(
                "Saved on this device and shared with paired machines.",
                theme,
            ));
        if let Some((ok, text)) = self.name_message.clone() {
            block = block.child(message(ok, text, theme));
        }
        block
    }

    fn password_section(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        // Until the machine says whether a password is set, the button keeps the web's
        // "Set password" with the spinner in it.
        let label = match self.has_password {
            Some(true) => "Change password",
            _ => "Set password",
        };
        let mut body = div().flex().flex_col().gap(px(12.));
        let mut toolbar = div().flex().flex_row();
        if self.password_unreadable {
            toolbar = toolbar.child(
                div()
                    .text_size(px(12.))
                    .text_color(theme.danger)
                    .child(UNREADABLE),
            );
        } else {
            let open = super::layout::outline_action(
                "password-open",
                label,
                self.has_password.is_none(),
                theme,
            )
            .focus_hover()
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                if this.has_password.is_some() && !this.password_busy {
                    this.start_password(cx);
                }
            }));
            toolbar = toolbar.child(open);
        }
        body = body.child(toolbar);
        if self.editing_password {
            // The current password is asked for only when one is set, as the web's form does.
            if self.has_password == Some(true) {
                body = body.child(self.password_field("Current password", &self.current, theme));
            }
            body = body
                .child(self.password_field("New password", &self.next, theme))
                .child(self.password_field("Repeat new password", &self.repeat, theme));
            let save = super::layout::outline_action(
                "password-save",
                "Save password",
                self.password_busy,
                theme,
            )
            .when(!self.password_busy, |button| {
                button
                    .focus_hover()
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.save_password(cx)))
            });
            body = body.child(div().flex().flex_row().child(save));
        }
        if let Some((ok, text)) = self.password_message.clone() {
            body = body.child(message(ok, text, theme));
        }
        group("Password", body)
    }

    fn password_field(
        &self,
        label: &'static str,
        input: &Entity<TextInput>,
        theme: Theme,
    ) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(field_label(label, theme))
            .child(input_box(input.clone(), theme))
    }

    fn startup_machine_row(&self, theme: Theme, cx: &mut Context<Self>) -> Div {
        let mut machines = vec![StartupMachine::PlatformDefault];
        let mut labels: Vec<SharedString> = vec!["Last used".into()];
        for (id, label) in &self.startup_machines {
            machines.push(StartupMachine::Pinned(id.clone()));
            labels.push(label.clone().into());
        }
        let mut unavailable = None;
        let selected = machines
            .iter()
            .position(|machine| machine == &self.startup_machine)
            .unwrap_or_else(|| {
                let index = machines.len();
                unavailable = Some(index);
                labels.push("Machine unavailable".into());
                index
            });
        let picker = select_with_hint(
            "startup-machine",
            CONTROL,
            &labels,
            Some(selected),
            self.startup_picker,
            false,
            "",
            unavailable,
            crate::settings::layout::SelectMenu::Floating,
            theme,
            cx,
            |page, open, cx| {
                page.startup_picker = open;
                cx.notify();
            },
            move |page, index, cx| {
                if let Some(machine) = machines.get(index) {
                    if prefs::set_startup_machine(machine).is_ok() {
                        page.startup_machine = machine.clone();
                    } else {
                        crate::toast::show("Couldn't save the startup machine.", cx);
                    }
                    cx.notify();
                }
            },
        );
        row(theme, false)
            .child(row_text("Startup machine", "", theme))
            .child(picker)
    }

    fn value_row(&self, title: &'static str, value: String, theme: Theme) -> Div {
        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .min_h(px(44.))
            .border_t_1()
            .border_b_1()
            .border_color(theme.line)
            .mb(px(16.))
            .child(
                div()
                    .text_size(px(13.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.text)
                    .child(title),
            )
            .child(
                div()
                    .text_size(px(13.))
                    .text_color(theme.secondary)
                    .child(value),
            )
    }

    pub(super) fn dismiss_dialog(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.editing_profile {
            return false;
        }
        self.close_profile(cx);
        true
    }

    fn close_profile(&mut self, cx: &mut Context<Self>) {
        self.editing_profile = false;
        self.profile_ready = false;
        self.profile_visit += 1;
        self.name_message = None;
        self.reset_device_name(cx);
        self.clear_password(cx);
        cx.notify();
    }

    fn reset_device_name(&self, cx: &mut Context<Self>) {
        let saved = self
            .saved_device_profile
            .as_ref()
            .map_or("", |saved| saved.name.as_str());
        self.device_name
            .update(cx, |input, cx| input.set_text(saved, cx));
    }

    fn clear_password(&mut self, cx: &mut Context<Self>) {
        self.editing_password = false;
        self.password_message = None;
        for input in [&self.current, &self.next, &self.repeat] {
            input.update(cx, |input, cx| input.set_text("", cx));
        }
    }

    /// "Your name" as a Field: its label above the input, the page's width.
    fn display_name_field(&self, cx: &mut Context<Self>, theme: Theme) -> Div {
        let field = div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(field_label("Your name", theme))
            .child(input_box(self.display_name.clone(), theme));
        let Some(feedback) = &self.display_name_feedback else {
            return field;
        };
        let (label, message) = match feedback {
            DisplayNameFeedback::Reload => ("Reload", alert(NAME_CONFLICT.to_owned(), theme)),
            DisplayNameFeedback::SaveDraft => {
                let name = self.saved_display_name.as_deref().unwrap_or_default();
                let message = if name.is_empty() {
                    "No name is saved.".to_owned()
                } else {
                    format!("Saved name: {name}")
                };
                ("Save", note(message, theme))
            }
        };
        let reload = matches!(feedback, DisplayNameFeedback::Reload);
        field.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .child(message)
                .child(
                    outline_button("display-name-action", label, theme).on_click(cx.listener(
                        move |this, _: &ClickEvent, _, cx| {
                            if reload {
                                this.load_display_name(true, cx);
                            } else {
                                this.save_display_name(cx);
                            }
                        },
                    )),
                ),
        )
    }
}

impl Render for GeneralPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(window.appearance());
        let current = prefs::current();
        let open_with = [
            prefs::OpenWith::LastChat,
            prefs::OpenWith::NewChat,
            prefs::OpenWith::Dashboard,
        ];
        let access = [
            AccessScope::ReadOnly,
            AccessScope::WorkspaceWrite,
            AccessScope::AutoReview,
            AccessScope::FullAccess,
        ];
        let startup = card(theme)
            .child(
                row(theme, false)
                    .child(row_text("Open with", "", theme))
                    .child(seg(
                        "open-with",
                        &["Last chat", "New chat", "Dashboard"],
                        open_with.iter().position(|c| *c == current.open_with),
                        theme,
                        cx,
                        move |_: &mut Self, index, cx| {
                            save(
                                SAVE_ERROR,
                                move |prefs| prefs.open_with = open_with[index],
                                cx,
                            )
                        },
                    )),
            )
            .child(self.startup_machine_row(theme, cx))
            .child(
                row(theme, false)
                    .child(row_text("New chats start with", "", theme))
                    .child(seg(
                        "new-chat-access",
                        &["Read only", "Workspace write", "Auto-review", "Full access"],
                        access.iter().position(|scope| *scope == current.access),
                        theme,
                        cx,
                        move |_: &mut Self, index, cx| {
                            save(
                                "Couldn't change the access level.",
                                move |prefs| prefs.access = access[index],
                                cx,
                            )
                        },
                    )),
            )
            .child(
                link_row(
                    "run-setup",
                    row_icon(icons::KIT_REFRESH, theme).into_any_element(),
                    "Run setup again",
                    "",
                    None,
                    true,
                    theme,
                )
                .on_click(cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(RunSetup))),
            );
        let behaviour = card(theme)
            .child(preference_row(
                "Confirm before delete",
                false,
                current.confirm_delete,
                theme,
                cx,
                |p, value| p.confirm_delete = value,
            ))
            .child(preference_row(
                "Response stats",
                true,
                current.response_stats,
                theme,
                cx,
                |p, value| p.response_stats = value,
            ))
            .child(preference_row(
                "Show context sent to the model",
                true,
                current.show_context,
                theme,
                cx,
                |p, value| p.show_context = value,
            ));
        // Profile: "Your name" as a Field. This computer's name lives under Machines.
        let profile = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(self.display_name_field(cx, theme));
        let mut page = page()
            .child(group("Profile", profile))
            .child(group("Startup", startup))
            .child(group("Behaviour", behaviour));
        if self.editing_profile {
            let signed_in = self
                .username
                .clone()
                .unwrap_or_else(|| "Not available".to_owned());
            let body = div()
                .flex()
                .flex_col()
                .child(self.device_section(theme))
                .child(self.value_row("Signed in as", signed_in, theme))
                .child(self.password_section(theme, cx));
            let save = if self.device_name_busy {
                super::layout::primary_action("profile-save", "Save", true, theme)
                    .into_any_element()
            } else if !self.profile_ready {
                primary_button_off("profile-save", "Save", theme).into_any_element()
            } else {
                primary_button("profile-save", "Save", theme)
                    .focus_hover()
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.save_device_name(cx)))
                    .into_any_element()
            };
            let footer = footer()
                .child(
                    outline_button("profile-cancel", "Cancel", theme)
                        .focus_hover()
                        .on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| this.close_profile(cx)),
                        ),
                )
                .child(save);
            page = page.child(modal::render(
                "Edit device profile",
                body,
                footer,
                theme,
                window,
                cx,
                Self::close_profile,
            ));
        }
        page
    }
}

pub(super) fn save<T: 'static>(
    error: &'static str,
    change: impl FnOnce(&mut prefs::Prefs) + Send + 'static,
    cx: &mut Context<T>,
) {
    prefs::set(cx, change, move |_, result, cx| {
        if let Err(failure) = result {
            crate::toast::show(
                match failure {
                    prefs::SaveError::Storage => error,
                    prefs::SaveError::QuietHours => "Start and end can't be the same.",
                },
                cx,
            );
        }
        cx.notify();
    });
}

fn preference_row(
    title: &'static str,
    last: bool,
    on: bool,
    theme: Theme,
    cx: &mut Context<GeneralPage>,
    change: fn(&mut prefs::Prefs, bool),
) -> Div {
    row(theme, last)
        .child(row_text(title, "", theme))
        .child(
            switch(title, on, theme).on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                save(SAVE_ERROR, move |prefs| change(prefs, !on), cx);
            })),
        )
}

/// The label above a dialog field.
fn field_label(label: &'static str, theme: Theme) -> Div {
    crate::settings::layout::field_label(label, theme)
}

/// A line of feedback under a control: green-grey when it worked, red when it did not.
fn message(ok: bool, text: String, theme: Theme) -> impl IntoElement {
    div()
        .text_size(px(12.))
        .text_color(if ok { theme.muted } else { theme.danger })
        .child(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_contracts::configuration::Configuration;
    use std::cell::{Cell, RefCell};

    #[tokio::test]
    async fn device_name_worker_failure_hides_panic_text() {
        let worker = tokio::task::spawn_blocking(|| -> Result<profile::DeviceProfile, ()> {
            panic!("private filesystem detail");
        });
        assert_eq!(
            finish_device_name(worker.await).unwrap_err(),
            "Couldn't save the device name. Reopen the profile and try again."
        );
    }

    #[tokio::test]
    async fn temporary_display_name_failure_reloads_and_saves_the_same_edit() {
        #[derive(Default)]
        struct Machine {
            state: RefCell<Configuration>,
            writes: Cell<u8>,
        }
        impl ConfigurationConnection for Machine {
            async fn load_configuration(&self) -> Result<Configuration, ClientError> {
                Ok(self.state.borrow().clone())
            }

            async fn save_configuration(
                &self,
                configuration: Configuration,
            ) -> Result<Configuration, ClientError> {
                self.writes.set(self.writes.get() + 1);
                if self.writes.get() == 1 {
                    self.state.borrow_mut().revision += 1;
                    return Err(ClientError::Offline);
                }
                assert_eq!(configuration.revision, self.state.borrow().revision);
                self.state.replace(configuration.clone());
                Ok(configuration)
            }
        }

        let machine = Machine::default();
        assert_eq!(write_display_name(&machine, "Sam", "").await, Ok(()));
        assert_eq!(machine.state.borrow().preferences.display_name, "Sam");
        assert_eq!(machine.writes.get(), 2);
    }
}
