//! Namespaces for secrets ("Acme"): the ones you make on Settings › Secrets and give whole to
//! bots and projects. A bot's or project's own namespace comes with it and is never named here.
//! This holds the reads the Secrets, Bots and Projects pages share, the name rule, and the Rename
//! dialog. New ones are made from the Secrets page's New (`secrets::NewSecretDialog`).

use super::{layout, modal, secrets::field};
use crate::{
    composer::input::TextInput,
    net,
    session::Session,
    theme::{px, Theme},
};
use gpui::{
    div, prelude::*, App, ClickEvent, Context, Entity, EventEmitter, Focusable, Render, Window,
};
use kanto_client::{
    connection::ClientError, native::NativeConnection, secrets::SecretSpacesConnection,
};
use kanto_contracts::secrets::{SecretOwner, SecretSpace, SecretState, SecretView};

/// Every secret in one namespace, page by page.
pub(super) async fn space_secrets(
    connection: &NativeConnection,
    id: &str,
) -> Result<Vec<SecretView>, ClientError> {
    let mut secrets = Vec::new();
    let mut after = None;
    loop {
        let page = connection.list_space_secrets(id.to_owned(), after).await?;
        secrets.extend(page.items);
        match page.next_after {
            Some(next) => after = Some(next),
            None => return Ok(secrets),
        }
    }
}

/// The namespaces you made, each with how many live secrets it holds ("Namespace · 2 secrets").
pub(super) async fn read_spaces(
    connection: &NativeConnection,
) -> Result<Vec<(SecretSpace, usize)>, ClientError> {
    let spaces = connection.list_secret_spaces().await?;
    let mut counted = Vec::with_capacity(spaces.len());
    for space in spaces {
        let count = space_secrets(connection, &space.id)
            .await?
            .iter()
            .filter(|secret| secret.state != SecretState::Revoked)
            .count();
        counted.push((space, count));
    }
    Ok(counted)
}

/// Whether a secret lives in this namespace.
pub(super) fn in_space(secret: &SecretView, id: &str) -> bool {
    matches!(&secret.definition.owner, SecretOwner::Space { id: owner } if owner == id)
}

/// What stops a namespace name: none, "This machine", or another namespace's name in any case.
pub(super) fn name_problem(
    name: &str,
    spaces: &[SecretSpace],
    except: Option<&str>,
) -> Option<&'static str> {
    let name = name.trim().to_lowercase();
    if name.is_empty() {
        return Some("Give it a name.");
    }
    let taken = name == "this machine"
        || spaces.iter().any(|space| {
            Some(space.id.as_str()) != except && space.name.trim().to_lowercase() == name
        });
    taken.then_some("That name is taken.")
}

/// "A, B" or "A, B +2": who a namespace was given to.
pub(super) fn list_names(names: &[String]) -> String {
    match names {
        [one, two, rest @ ..] if !rest.is_empty() => format!("{one}, {two} +{}", rest.len()),
        names => names.join(", "),
    }
}

/// What the Rename dialog tells the page.
pub(super) enum RenameEvent {
    Renamed,
    Closed,
}

/// Rename namespace: one Name field. The ID stays, so every grant keeps it.
pub(super) struct RenameDialog {
    session: Session,
    id: String,
    name: Entity<TextInput>,
    /// Every namespace, so a name isn't used twice.
    spaces: Vec<SecretSpace>,
    tried: bool,
    saving: bool,
}

impl EventEmitter<RenameEvent> for RenameDialog {}

impl RenameDialog {
    pub(super) fn new(
        session: Session,
        space: &SecretSpace,
        spaces: Vec<SecretSpace>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let name = cx.new(|cx| {
            let mut input = TextInput::new(cx, "e.g. Acme", false, false)
                .faint_placeholder()
                .tab_stop();
            input.set_text(&space.name, cx);
            input
        });
        cx.observe(&name, |_, _, cx| cx.notify()).detach();
        window.focus(&name.read(cx).focus_handle(cx));
        Self {
            session,
            id: space.id.clone(),
            name,
            spaces,
            tried: false,
            saving: false,
        }
    }

    fn problem(&self, cx: &App) -> Option<&'static str> {
        name_problem(self.name.read(cx).text(), &self.spaces, Some(&self.id))
    }

    fn rename(&mut self, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        self.tried = true;
        if self.problem(cx).is_some() {
            return cx.notify();
        }
        self.saving = true;
        let (connection, id) = (self.session.connection.clone(), self.id.clone());
        let name = self.name.read(cx).text().trim().to_owned();
        net::run(
            cx,
            async move {
                connection
                    .save_secret_space(Some(id), name)
                    .await
                    .map(|_| ())
                    .map_err(|_| String::new())
            },
            |dialog, result, cx| {
                match result {
                    Ok(()) => cx.emit(RenameEvent::Renamed),
                    Err(_) => {
                        dialog.saving = false;
                        crate::toast::show("Couldn't rename the namespace.", cx);
                    }
                }
                cx.notify();
            },
        );
        cx.notify();
    }

    pub(super) fn close(&mut self, cx: &mut Context<Self>) {
        if !self.saving {
            cx.emit(RenameEvent::Closed);
        }
    }
}

impl Render for RenameDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(window.appearance());
        let problem = self.tried.then(|| self.problem(cx)).flatten();
        let body = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .on_key_down(cx.listener(|dialog, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "enter" {
                    dialog.rename(cx);
                    cx.stop_propagation();
                }
            }))
            .child(field(
                "Name",
                layout::input_box(self.name.clone(), theme),
                None,
                theme,
            ))
            .children(problem.map(|problem| layout::alert(problem.to_owned(), theme)));
        let footer = layout::footer()
            .child(
                layout::ghost_button("space-rename-cancel", "Cancel", theme)
                    .on_click(cx.listener(|dialog, _: &ClickEvent, _, cx| dialog.close(cx))),
            )
            .child(
                layout::primary_action("space-rename-save", "Rename", self.saving, theme)
                    .on_click(cx.listener(|dialog, _: &ClickEvent, _, cx| dialog.rename(cx))),
            );
        modal::render(
            "Rename namespace",
            body,
            footer,
            theme,
            window,
            cx,
            Self::close,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_namespace_name_is_unique_ignoring_case_and_this_machine_is_kept() {
        let spaces = [SecretSpace {
            id: "acme".into(),
            name: "Acme".into(),
        }];
        assert_eq!(name_problem("  ", &spaces, None), Some("Give it a name."));
        assert_eq!(
            name_problem("This Machine ", &spaces, None),
            Some("That name is taken.")
        );
        assert_eq!(
            name_problem("ACME ", &spaces, None),
            Some("That name is taken.")
        );
        assert_eq!(name_problem("acme", &spaces, Some("acme")), None);
        assert_eq!(name_problem("Home", &spaces, None), None);
        let names = |list: &[&str]| {
            list.iter()
                .map(|name| (*name).to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(list_names(&names(&["Forge"])), "Forge");
        assert_eq!(list_names(&names(&["Forge", "Kanto"])), "Forge, Kanto");
        assert_eq!(list_names(&names(&["A", "B", "C", "D"])), "A, B +2");
    }
}
