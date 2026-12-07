//! The bot's Access tab: the projects it has (made and given), Any project, and its secrets. A
//! bot always works in its own copy of a project, so a project has no level, resume or ask.
//! Its secrets are its own, this machine's it was given one at a time, and those of each of its
//! projects, which come with the project.
use super::*;
use crate::settings::layout::{add_row, remove_button, row, row_icon, row_text, switch};
use crate::settings::pick::{PickDialog, PickEvent, PickItem, PickSection};
use crate::settings::secrets::{secret_line, Kind, NewSecretDialog, NewSecretEvent, Owner};
use gpui::KeyDownEvent;
#[cfg(test)]
use kanto_contracts::bots::BotProjects;
use kanto_contracts::bots::{ProjectGrant, SecretGrant};
use kanto_contracts::secrets::{ChangeSecretRequest, SecretState, SecretView};

/// Which Add list is open over the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Picking {
    Project,
    Secret,
}

/// The Add secret list's value for a new secret of its own; any other value is a machine
/// secret's id.
const NEW_SECRET: &str = "\u{1d}new";

/// A secret's icon, by what it holds.
fn secret_icon(secret: &SecretView) -> &'static str {
    Kind::of(secret.definition.metadata.as_ref()).icon()
}

impl Editor {
    fn grant_project(&mut self, id: &str) {
        let rows = &mut self.draft.projects.rows;
        if !rows.iter().any(|g| g.project_id == id) {
            // It always works in its own copy.
            rows.push(ProjectGrant::new(id.into()));
        }
    }

    fn remove_project(&mut self, id: &str) {
        self.draft.projects.rows.retain(|g| g.project_id != id);
    }

    /// "Any project": it copies whichever project it needs.
    pub(super) fn any_project(&self) -> bool {
        self.draft.projects.any_project
    }

    fn set_any_project(&mut self, on: bool) {
        self.draft.projects.any_project = on;
    }

    /// Whether this machine's secret with this id was given to it.
    fn has_secret(&self, id: &str) -> bool {
        self.draft.secrets.iter().any(|grant| grant.id == id)
    }

    fn grant_secret(&mut self, id: &str) {
        if !self.has_secret(id) {
            self.draft.secrets.push(SecretGrant { id: id.into() });
        }
    }

    fn remove_secret(&mut self, id: &str) {
        self.draft.secrets.retain(|grant| grant.id != id);
    }

    /// The folders of every project it has: the ones it made, then the ones it was given.
    fn project_ids(&self) -> Vec<String> {
        let mut ids = self.made_projects.clone();
        for grant in &self.draft.projects.rows {
            if !ids.contains(&grant.project_id) {
                ids.push(grant.project_id.clone());
            }
        }
        ids
    }
}

impl BotsPage {
    fn project_name(&self, id: &str) -> Option<&str> {
        self.project_names.get(id).map(String::as_str)
    }

    /// Add project: every project it hasn't got, found by name or path.
    fn project_sections(&self) -> Vec<PickSection> {
        let Some(editor) = &self.editor else {
            return Vec::new();
        };
        let has = editor.project_ids();
        let items = self
            .projects
            .iter()
            .flatten()
            .filter(|project| !has.contains(&project.id))
            .map(|project| {
                PickItem::new(project.id.clone(), project.label.clone())
                    .meta(project.path.clone())
                    .icon(crate::icons::KIT_FOLDER)
            })
            .collect::<Vec<_>>();
        vec![PickSection::new("Projects", items)]
    }

    /// Add secret: a new one of its own (once the bot is saved), then this machine's, greyed
    /// with "Added" once given. There are no namespaces on bots.
    fn secret_sections(&self) -> Vec<PickSection> {
        let Some(editor) = &self.editor else {
            return Vec::new();
        };
        let mut sections = Vec::new();
        if editor.original.is_some() {
            sections.push(PickSection::new(
                "Its own",
                vec![PickItem::new(NEW_SECRET, "New secret")
                    .meta("Only this bot can use it")
                    .icon(crate::icons::KIT_PLUS)],
            ));
        }
        let machine = self
            .machine_secrets
            .iter()
            .map(|secret| {
                let id = &secret.reference.id;
                let added = editor.has_secret(id);
                PickItem::new(id.clone(), secret.definition.name.clone())
                    .meta(if added {
                        "Added".to_owned()
                    } else {
                        secret_line(&secret.definition)
                    })
                    .icon(secret_icon(secret))
                    .disabled(added)
            })
            .collect::<Vec<_>>();
        sections.push(PickSection::new("This machine", machine));
        sections.retain(|section| !section.items.is_empty());
        sections
    }

    fn open_picker(&mut self, which: Picking, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy || self.editor.as_ref().is_none_or(|e| e.picking.is_some()) {
            return;
        }
        let (title, placeholder, empty, sections) = match which {
            Picking::Project => (
                "Add project",
                "Search projects",
                "Every project is already here",
                self.project_sections(),
            ),
            Picking::Secret => (
                "Add secret",
                "Search secrets",
                "No secrets to add",
                self.secret_sections(),
            ),
        };
        let dialog = cx.new(|cx| PickDialog::new(title, placeholder, empty, sections, window, cx));
        let events = cx.subscribe_in(
            &dialog,
            window,
            move |page: &mut Self, _, event: &PickEvent, window, cx| {
                if let Some(editor) = &mut page.editor {
                    editor.picking = None;
                }
                if let PickEvent::Picked(value) = event {
                    page.picked(which, value, window, cx);
                }
                cx.notify();
            },
        );
        if let Some(editor) = &mut self.editor {
            editor.model_menu = None;
            editor.picking = Some((which, dialog, events));
        }
        cx.notify();
    }

    fn picked(&mut self, which: Picking, value: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if which == Picking::Secret && value == NEW_SECRET {
            return self.open_new_secret(window, cx);
        }
        if let Some(editor) = &mut self.editor {
            match which {
                Picking::Project => editor.grant_project(value),
                Picking::Secret => editor.grant_secret(value),
            }
        }
        cx.notify();
    }

    /// New secret, for one only this bot can use.
    fn open_new_secret(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = &self.editor else {
            return;
        };
        let Some((id, _)) = editor.original.clone() else {
            return;
        };
        if editor.new_secret.is_some() {
            return;
        }
        let name = editor.name.read(cx).text().trim().to_owned();
        let subtitle = if name.is_empty() {
            "Only this bot can use it".to_owned()
        } else {
            format!("Only {name} can use it")
        };
        let session = self.session.clone();
        let secrets = editor.own_secrets.clone();
        let dialog = cx.new(|cx| {
            NewSecretDialog::new(
                session,
                Owner::Bot(id),
                Vec::new(),
                Some(subtitle),
                secrets,
                window,
                cx,
            )
        });
        let events = cx.subscribe(&dialog, |page: &mut Self, _, event: &NewSecretEvent, cx| {
            if let Some(editor) = &mut page.editor {
                editor.new_secret = None;
            }
            if matches!(event, NewSecretEvent::Added) {
                page.load_own_secrets(cx);
            }
            cx.notify();
        });
        if let Some(editor) = &mut self.editor {
            editor.new_secret = Some((dialog, events));
        }
        cx.notify();
    }

    /// The secrets only this bot can use, read when its page opens and after one is added or
    /// deleted. Quiet on failure: the rows it had stay.
    pub(super) fn load_own_secrets(&mut self, cx: &mut Context<Self>) {
        let Some((id, _)) = self.editor.as_ref().and_then(|e| e.original.clone()) else {
            return;
        };
        let connection = self.session.connection.clone();
        let bot = id.clone();
        let task = crate::net::run_owned(
            cx,
            async move {
                use kanto_client::secrets::SecretsConnection;
                let mut secrets = Vec::new();
                let mut after = None;
                loop {
                    let page = connection.list_bot_secrets(bot.clone(), after).await?;
                    secrets.extend(page.items.into_iter().filter(|secret| {
                        secret.state != SecretState::Revoked
                            && secret.definition.owner.bot_id() == Some(bot.as_str())
                    }));
                    match page.next_after {
                        Some(next) => after = Some(next),
                        None => break,
                    }
                }
                Ok::<_, ClientError>(secrets)
            },
            move |page: &mut Self, result, cx| {
                let Some(editor) = page.editor.as_mut().filter(|editor| {
                    editor
                        .original
                        .as_ref()
                        .is_some_and(|(open, _)| *open == id)
                }) else {
                    return;
                };
                editor._own_secrets = None;
                if let Ok(secrets) = result {
                    editor.own_secrets = secrets;
                    cx.notify();
                }
            },
        );
        if let Some(editor) = &mut self.editor {
            editor._own_secrets = Some(task);
        }
    }

    fn confirm_delete_secret(&mut self, secret: SecretView, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if let Some(editor) = &mut self.editor {
            editor.deleting = Some(secret);
        }
        cx.notify();
    }

    fn cancel_delete_secret(&mut self, cx: &mut Context<Self>) {
        if let Some(editor) = &mut self.editor {
            editor.deleting = None;
        }
        cx.notify();
    }

    fn delete_secret(&mut self, cx: &mut Context<Self>) {
        let Some(secret) = self.editor.as_mut().and_then(|e| e.deleting.take()) else {
            return;
        };
        let connection = self.session.connection.clone();
        let request = ChangeSecretRequest {
            reference: secret.reference,
        };
        crate::net::run(
            cx,
            async move {
                use kanto_client::secrets::SecretsConnection;
                connection
                    .delete_secret(request)
                    .await
                    .map(|_| ())
                    .map_err(|_| String::new())
            },
            |page: &mut Self, result, cx| {
                if result.is_err() {
                    crate::toast::show("Couldn't delete the secret.", cx);
                }
                page.load_own_secrets(cx);
                cx.notify();
            },
        );
        cx.notify();
    }

    fn set_any_project(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if let Some(editor) = &mut self.editor {
            editor.set_any_project(on);
        }
        cx.notify();
    }

    fn remove_grant(&mut self, project: bool, value: &str, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if let Some(editor) = &mut self.editor {
            if project {
                editor.remove_project(value);
            } else {
                editor.remove_secret(value);
            }
        }
        cx.notify();
    }

    /// A row that opens its project's page.
    fn project_row(
        &self,
        id: gpui::ElementId,
        project: String,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> crate::motion::Feedback {
        crate::motion::feedback(
            row(theme, false).id(id).cursor_pointer(),
            gpui::transparent_black(),
            theme.hover,
            theme.hover,
            theme.motion,
        )
        .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
            if !page.busy {
                cx.emit(super::super::OpenProject(project.clone()));
            }
        }))
    }

    /// A × that takes a grant back, from the mouse or the keyboard.
    fn remove_control(
        id: gpui::ElementId,
        project: bool,
        value: String,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let key_value = value.clone();
        remove_button(id, theme)
            .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                page.remove_grant(project, &value, cx)
            }))
            .on_key_down(cx.listener(move |page, event: &KeyDownEvent, _, cx| {
                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    page.remove_grant(project, &key_value, cx);
                    cx.stop_propagation();
                }
            }))
    }

    /// Projects: the ones it made, the ones it was given, Add project and Any project.
    pub(super) fn projects_section(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let editor = self.editor.as_ref().unwrap();
        let fixed = &editor.made_projects;
        let mut list = card(theme);
        let bot = editor
            .original
            .as_ref()
            .and_then(|(id, _)| self.bots.iter().flatten().find(|bot| &bot.id == id));
        for (index, id) in fixed.iter().enumerate() {
            let title = self.project_name(id).unwrap_or("Unavailable project");
            let lead = crate::settings::projects::badged_folder(16., bot, theme.panel, theme);
            let meta = bot.map_or_else(String::new, |bot| format!("Made by {}", bot.name));
            list = list.child(
                self.project_row(("bot-made-project", index).into(), id.clone(), theme, cx)
                    .child(lead)
                    .child(row_text(title, meta, theme)),
            );
        }
        let chosen = editor
            .draft
            .projects
            .rows
            .iter()
            .filter(|grant| !fixed.contains(&grant.project_id));
        for (index, grant) in chosen.enumerate() {
            let name = self.project_name(&grant.project_id);
            let meta = if name.is_none() {
                grant.project_id.as_str()
            } else {
                ""
            };
            list = list.child(
                self.project_row(
                    ("bot-project", index).into(),
                    grant.project_id.clone(),
                    theme,
                    cx,
                )
                .child(row_icon(crate::icons::KIT_FOLDER, theme))
                .child(row_text(name.unwrap_or("Unavailable project"), meta, theme))
                .child(Self::remove_control(
                    ("bot-project-remove", index).into(),
                    true,
                    grant.project_id.clone(),
                    theme,
                    cx,
                )),
            );
        }
        list = list.child(
            add_row("bot-add-project", "Add project", theme)
                .when(self.busy, |s| s.opacity(0.5).cursor_default())
                .on_click(cx.listener(|page, _: &ClickEvent, window, cx| {
                    page.open_picker(Picking::Project, window, cx)
                })),
        );
        let any = editor.any_project();
        list = list.child(
            row(theme, true)
                .child(row_icon(crate::icons::KIT_LAYERS, theme))
                .child(row_text(
                    "Any project",
                    "Copies any project it needs",
                    theme,
                ))
                .child(switch("bot-any-project", any, theme).on_click(
                    cx.listener(move |page, _: &ClickEvent, _, cx| page.set_any_project(!any, cx)),
                )),
        );
        let mut body = div().flex().flex_col().gap(px(8.)).child(list);
        if self.projects_error.is_some() {
            body = body.child(Self::read_failure(
                "retry-bot-projects",
                "Couldn't load projects.",
                Self::load_projects,
                theme,
                cx,
            ));
        }
        compact_section("Projects", div(), body, theme).into_any_element()
    }

    /// Secrets: its own, this machine's it was given, then every secret of its projects,
    /// read-only, with the project's name.
    pub(super) fn secrets_section(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let editor = self.editor.as_ref().unwrap();
        let mut list = card(theme);
        let mut rows = 0;
        for (index, secret) in editor.own_secrets.iter().enumerate() {
            let doomed = secret.clone();
            let key_doomed = secret.clone();
            list = list.child(
                row(theme, false)
                    .child(row_icon(secret_icon(secret), theme))
                    .child(row_text(
                        secret.definition.name.clone(),
                        secret_line(&secret.definition),
                        theme,
                    ))
                    .child(
                        remove_button(("bot-own-secret-delete", index), theme)
                            .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                                page.confirm_delete_secret(doomed.clone(), cx)
                            }))
                            .on_key_down(cx.listener(move |page, event: &KeyDownEvent, _, cx| {
                                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                                    page.confirm_delete_secret(key_doomed.clone(), cx);
                                    cx.stop_propagation();
                                }
                            })),
                    ),
            );
            rows += 1;
        }
        for (index, grant) in editor.draft.secrets.iter().enumerate() {
            let saved = self
                .machine_secrets
                .iter()
                .find(|secret| secret.reference.id == grant.id);
            let icon = saved.map_or(crate::icons::KIT_KEY, secret_icon);
            let name = saved.map_or("Unavailable secret", |secret| {
                secret.definition.name.as_str()
            });
            list = list.child(
                row(theme, false)
                    .child(row_icon(icon, theme))
                    .child(row_text(name.to_owned(), "This machine", theme))
                    .child(Self::remove_control(
                        ("bot-secret-remove", index).into(),
                        false,
                        grant.id.clone(),
                        theme,
                        cx,
                    )),
            );
            rows += 1;
        }
        for id in editor.project_ids() {
            let from = self.project_name(&id).unwrap_or("Unavailable project");
            for secret in self.project_secrets.get(&id).into_iter().flatten() {
                list = list.child(
                    row(theme, false)
                        .child(row_icon(secret_icon(secret), theme))
                        .child(row_text(secret.definition.name.clone(), from, theme)),
                );
                rows += 1;
            }
        }
        if rows == 0 {
            list = list.child(
                crate::settings::layout::empty("No secrets yet", theme)
                    .pl(px(40.))
                    .border_b_1()
                    .border_color(theme.line),
            );
        }
        list = list.child(
            add_row("bot-add-secret", "Add secret", theme)
                .when(self.busy, |s| s.opacity(0.5).cursor_default())
                .on_click(cx.listener(|page, _: &ClickEvent, window, cx| {
                    page.open_picker(Picking::Secret, window, cx)
                })),
        );
        let mut body = div().flex().flex_col().gap(px(8.)).child(list);
        if self.secrets_error.is_some() {
            body = body.child(Self::read_failure(
                "retry-bot-secrets",
                "Couldn't load secrets.",
                Self::load_machine_secrets,
                theme,
                cx,
            ));
        }
        compact_section("Secrets", div(), body, theme).into_any_element()
    }

    /// The Add list, New secret or Delete secret over the Access tab, when one is open.
    pub(super) fn access_dialog(
        &self,
        theme: Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let editor = self.editor.as_ref()?;
        if let Some((_, dialog, _)) = &editor.picking {
            return Some(dialog.clone().into_any_element());
        }
        if let Some((dialog, _)) = &editor.new_secret {
            return Some(dialog.clone().into_any_element());
        }
        let secret = editor.deleting.as_ref()?;
        let footer = div()
            .flex()
            .justify_end()
            .gap(px(8.))
            .child(
                button("bot-secret-delete-cancel", "Cancel", false, false, theme)
                    .focus_hover()
                    .on_click(
                        cx.listener(|page, _: &ClickEvent, _, cx| page.cancel_delete_secret(cx)),
                    ),
            )
            .child(
                crate::settings::layout::danger_button("bot-secret-delete", "Delete", theme)
                    .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.delete_secret(cx))),
            );
        let name = editor.baseline.name.trim();
        let who = if name.is_empty() { "It" } else { name };
        Some(crate::settings::modal::render(
            &format!("Delete {}?", secret.definition.name),
            note(format!("{who} stops using it right away."), theme),
            footer,
            theme,
            window,
            cx,
            Self::cancel_delete_secret,
        ))
    }

    /// Escape closes the Add list, New secret or Delete secret first.
    pub(super) fn dismiss_access_dialog(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(editor) = &mut self.editor else {
            return false;
        };
        if editor.picking.take().is_some() {
            cx.notify();
            return true;
        }
        if let Some((dialog, _)) = &editor.new_secret {
            dialog.update(cx, |dialog, cx| dialog.dismiss(cx));
            return true;
        }
        if editor.deleting.take().is_some() {
            cx.notify();
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secret(name: &str, owner: SecretOwner) -> SecretView {
        serde_json::from_value(serde_json::json!({
            "reference": {"id": format!("id-{name}"), "revision": 1},
            "definition": {"name": name, "owner": owner, "consumers": []},
            "state": "configured",
            "updated_at": 0
        }))
        .unwrap()
    }

    #[gpui::test]
    fn project_rows_keep_cached_names_on_error(cx: &mut gpui::TestAppContext) {
        let page = cx.add_window(|_, cx| {
            let trail = cx.new(|_| Trail::default());
            BotsPage::new(crate::settings::tests::session(), trail, cx)
        });
        page.update(cx, |page, _, cx| {
            assert_eq!(page.project_name("private-id"), None);
            page.on_projects(
                Ok(vec![kanto_contracts::projects::ProjectDirectory {
                    id: "private-id".into(),
                    label: "Garden".into(),
                    path: "/garden".into(),
                    record_id: None,
                }]),
                cx,
            );
            assert_eq!(page.project_name("private-id"), Some("Garden"));
            page.on_projects(Err(ClientError::Offline), cx);
            assert_eq!(page.project_name("private-id"), Some("Garden"));
            page.on_projects(Ok(Vec::new()), cx);
            assert_eq!(page.project_name("private-id"), None);
        })
        .unwrap();
    }

    #[gpui::test]
    fn a_given_project_is_a_copy_and_any_project_is_one_switch(cx: &mut gpui::TestAppContext) {
        let _runtime = crate::settings::tests::net_runtime(cx);
        let page = cx.add_window(|_, cx| {
            let trail = cx.new(|_| Trail::default());
            BotsPage::new(crate::settings::tests::session(), trail, cx)
        });
        page.update(cx, |page, window, cx| {
            page.open(None, window, cx);
            page.picked(Picking::Project, "project", window, cx);
            page.picked(Picking::Project, "project", window, cx);
            let editor = page.editor.as_ref().unwrap();
            assert_eq!(
                editor.draft.projects,
                BotProjects::chosen(vec![ProjectGrant::new("project".into())])
            );
            assert!(!editor.any_project());
            page.set_any_project(true, cx);
            assert!(page.editor.as_ref().unwrap().draft.projects.any_project);
            page.set_any_project(false, cx);
            page.remove_grant(true, "project", cx);
            assert_eq!(
                page.editor.as_ref().unwrap().draft.projects,
                BotProjects::default()
            );
        })
        .unwrap();
    }

    #[gpui::test]
    fn add_secret_offers_this_machines_and_greys_what_it_has(cx: &mut gpui::TestAppContext) {
        let _runtime = crate::settings::tests::net_runtime(cx);
        let page = cx.add_window(|_, cx| {
            let trail = cx.new(|_| Trail::default());
            BotsPage::new(crate::settings::tests::session(), trail, cx)
        });
        page.update(cx, |page, window, cx| {
            page.machine_secrets = vec![
                secret("API_KEY", SecretOwner::You),
                secret("DEPLOY", SecretOwner::You),
            ];
            page.open(None, window, cx);
            page.picked(Picking::Secret, "id-API_KEY", window, cx);
            page.picked(Picking::Secret, "id-API_KEY", window, cx);
            assert_eq!(
                page.editor.as_ref().unwrap().draft.secrets,
                [SecretGrant {
                    id: "id-API_KEY".into()
                }]
            );
            // A bot that isn't saved yet has no secrets of its own to make.
            let sections = page.secret_sections();
            assert_eq!(sections.len(), 1);
            assert_eq!(sections[0].title, "This machine");
            let rows: Vec<_> = sections[0]
                .items
                .iter()
                .map(|item| (item.label.as_str(), item.meta.as_str(), item.disabled))
                .collect();
            assert_eq!(
                rows,
                [("API_KEY", "Added", true), ("DEPLOY", "Token", false)]
            );
            page.remove_grant(false, "id-API_KEY", cx);
            assert!(page.editor.as_ref().unwrap().draft.secrets.is_empty());
        })
        .unwrap();
    }

    #[test]
    fn only_this_machines_live_secrets_can_be_given() {
        assert!(machine_secret(&secret("A", SecretOwner::You)));
        assert!(!machine_secret(&secret(
            "B",
            SecretOwner::Project { id: "p".into() }
        )));
        assert!(!machine_secret(&secret(
            "C",
            SecretOwner::Bot { id: "b".into() }
        )));
    }

    #[gpui::test]
    fn saved_draft_carries_both_without_changing_other_fields(cx: &mut gpui::TestAppContext) {
        crate::settings::tests::runtime(cx);
        let page = cx.add_window(|_, cx| {
            let trail = cx.new(|_| Trail::default());
            BotsPage::new(crate::settings::tests::session(), trail, cx)
        });
        page.update(cx, |page, window, cx| {
            page.bots = Some(vec![serde_json::from_value(serde_json::json!({
                "id":"bot", "revision":7, "created_at":1, "name":"Reviewer", "icon":"agent",
                "instructions":"Read carefully", "agent_id":"coding", "provider":"p", "model":"pinned", "thinking_variant":"High"
            })).unwrap()]);
            page.open(Some(0), window, cx);
            let mut expected = page.editor.as_ref().unwrap().request(cx);
            page.picked(Picking::Project, "project", window, cx);
            page.picked(Picking::Secret, "id-API_KEY", window, cx);
            let grant = ProjectGrant::new("project".into());
            expected.projects = BotProjects::chosen(vec![grant]);
            expected.secrets = vec![SecretGrant {
                id: "id-API_KEY".into(),
            }];
            let editor = page.editor.as_ref().unwrap();
            assert!(editor.can_save(false, cx));
            let sent = editor.update_request(cx).unwrap();
            assert_eq!((sent.expected_revision, sent.draft), (7, expected));
        }).unwrap();
    }
}
