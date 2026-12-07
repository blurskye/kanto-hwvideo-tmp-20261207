//! Review fields changed both in the bot draft and in the latest saved bot.

use super::*;
use kanto_contracts::bots::{BotScope, EngineConfig};
use kanto_contracts::memory::MemoryLayers;
use kanto_contracts::providers::pools::ModelSelection;

macro_rules! bot_fields {
    ($($field:ident: $label:literal => $($member:ident),+;)+) => {
        #[derive(Clone, Copy, PartialEq, Eq)]
        enum Field { $($field),+ }

        impl Field {
            const ALL: &[Self] = &[$(Self::$field),+];

            fn label(self) -> &'static str {
                match self { $(Self::$field => $label),+ }
            }

            fn same(self, left: &NewBot, right: &NewBot) -> bool {
                match self { $(Self::$field => true $(&& left.$member == right.$member)+),+ }
            }

            fn copy(self, from: &NewBot, to: &mut NewBot) {
                match self { $(Self::$field => { $(to.$member = from.$member.clone();)+ }),+ }
            }
        }
    };
}

bot_fields! {
    Name: "Name" => name;
    Tag: "Tag" => tag;
    Picture: "Picture" => icon, avatar_seed;
    Instructions: "Instructions" => instructions;
    Agent: "Agent" => agent_id;
    Model: "Model" => provider, model, model_selection;
    Thinking: "Effort" => thinking_variant;
    Engine: "Runs in" => engine;
    Approvals: "Ask before risky commands" => ask_first;
    Projects: "Projects" => projects;
    Secrets: "Secrets" => secrets;
    Browser: "Uses its browser" => browser;
    Memory: "Memory" => memory;
}

pub(super) struct Review {
    fields: Vec<Field>,
    saved_look: avatar::Look,
}

impl Editor {
    fn set_reviewed_draft(
        &mut self,
        draft: NewBot,
        saved_look: &avatar::Look,
        cx: &mut Context<BotsPage>,
    ) {
        if draft.icon != self.draft.icon || draft.avatar_seed != self.draft.avatar_seed {
            self.look = saved_look.clone();
        }
        if draft.name != self.name.read(cx).text() {
            self.name
                .update(cx, |input, cx| input.set_text(&draft.name, cx));
        }
        if draft.instructions != self.instructions.read(cx).text() {
            self.instructions
                .update(cx, |input, cx| input.set_text(&draft.instructions, cx));
        }
        if draft.tag != tag_value(self.tag.read(cx).text()) {
            let tag = draft.tag.clone().unwrap_or_default();
            self.tag.update(cx, |input, cx| input.set_text(&tag, cx));
        }
        if draft.memory != self.draft.memory {
            if let (Some(stack), Some(layers)) = (&self.stack, draft.memory) {
                stack.update(cx, |stack, cx| stack.set_memory(layers, cx));
            }
        }
        self.draft = draft;
    }
}

impl BotsPage {
    pub(super) fn review_saved_bot(&mut self, bot: &Bot, cx: &mut Context<Self>) {
        let Some(editor) = &mut self.editor else {
            return;
        };
        let mut draft = editor.request(cx);
        let saved = from_bot(bot);
        let mut fields = Vec::new();
        for &field in Field::ALL {
            if field.same(&draft, &editor.baseline) {
                field.copy(&saved, &mut draft);
            } else if !field.same(&saved, &editor.baseline) && !field.same(&saved, &draft) {
                fields.push(field);
            }
        }

        let saved_look = avatar::Look::of(bot);
        editor.set_reviewed_draft(draft, &saved_look, cx);
        editor.original = Some((bot.id.clone(), bot.revision));
        editor.baseline = saved;
        editor.save_error = None;
        editor.failed = None;
        editor.conflicts = (!fields.is_empty()).then_some(Review { fields, saved_look });
    }

    fn resolve_conflict(&mut self, field: Field, use_saved: bool, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(editor) = self.editor.as_mut().filter(|editor| !editor.picture_busy) else {
            return;
        };
        let Some(mut review) = editor.conflicts.take() else {
            return;
        };
        if let Some(index) = review.fields.iter().position(|pending| *pending == field) {
            review.fields.remove(index);
            if use_saved {
                let mut draft = editor.request(cx);
                field.copy(&editor.baseline, &mut draft);
                editor.set_reviewed_draft(draft, &review.saved_look, cx);
            }
        }
        editor.conflicts = (!review.fields.is_empty()).then_some(review);
        cx.notify();
    }

    pub(super) fn conflict_section(
        &self,
        editor: &Editor,
        review: &Review,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let draft = editor.request(cx);
        let mut body = div().flex().flex_col().gap(px(8.));
        for &field in &review.fields {
            let value = |saved: bool| {
                let (data, look, label) = if saved {
                    (&editor.baseline, &review.saved_look, "Saved")
                } else {
                    (&draft, &editor.look, "Your draft")
                };
                let column = div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(note(label, theme));
                if field == Field::Picture {
                    column.child(avatar::avatar(
                        ("bot-conflict-picture", saved as usize),
                        look.clone(),
                        44.,
                        theme,
                    ))
                } else {
                    let text = self.conflict_value(field, data);
                    let text = if text.is_empty() { "None".into() } else { text };
                    column.child(note(text, theme))
                }
            };
            body = body.child(
                card(theme)
                    .p(px(12.))
                    .gap(px(8.))
                    .child(field.label())
                    .child(
                        div()
                            .flex()
                            .gap(px(16.))
                            .child(value(false))
                            .child(value(true)),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(8.))
                            .justify_end()
                            .child(
                                outline_button(
                                    ("keep-bot-draft", field as usize),
                                    "Keep my change",
                                    theme,
                                )
                                .on_click(cx.listener(
                                    move |page, _: &ClickEvent, _, cx| {
                                        page.resolve_conflict(field, false, cx);
                                    },
                                )),
                            )
                            .child(
                                outline_button(
                                    ("use-saved-bot", field as usize),
                                    "Use saved",
                                    theme,
                                )
                                .on_click(cx.listener(
                                    move |page, _: &ClickEvent, _, cx| {
                                        page.resolve_conflict(field, true, cx);
                                    },
                                )),
                            ),
                    ),
            );
        }
        compact_section("Conflicting edits", div(), body, theme).into_any_element()
    }

    fn conflict_value(&self, field: Field, draft: &NewBot) -> String {
        let project = |id: &str| {
            let Some(name) = self.project_names.get(id) else {
                return id.to_owned();
            };
            if !self
                .project_names
                .iter()
                .any(|(other_id, other_name)| other_id != id && other_name == name)
            {
                return name.clone();
            }
            let path = self.projects.as_deref().and_then(|projects| {
                let path = &projects.iter().find(|project| project.id == id)?.path;
                (!path.is_empty()
                    && !projects
                        .iter()
                        .any(|project| project.id != id && project.path == *path))
                .then_some(path.as_str())
            });
            let detail = path.unwrap_or(id);
            format!("{name} · {detail}")
        };
        match field {
            Field::Picture => unreachable!("shown as an avatar"),
            Field::Name => draft.name.clone(),
            Field::Tag => draft.tag.clone().unwrap_or_default(),
            Field::Instructions => draft.instructions.clone(),
            Field::Agent => draft.agent_id.clone(),
            Field::Model => match &draft.model_selection {
                Some(ModelSelection::Direct {
                    provider_id,
                    account_id,
                    model_id,
                    protocol,
                }) => format!(
                    "{model_id} · {provider_id} · {account_id} · {}",
                    protocol.label()
                ),
                Some(ModelSelection::PoolAlias {
                    pool_id,
                    alias_id,
                    revision,
                }) => format!("{alias_id} · {pool_id} · Revision {revision}"),
                None if draft.provider.is_empty() && draft.model.is_empty() => {
                    "Agent default".into()
                }
                None => format!("{} · {}", draft.model, draft.provider),
            },
            Field::Thinking if draft.thinking_variant.is_empty() => "Default".into(),
            Field::Thinking => draft.thinking_variant.clone(),
            Field::Engine => engine_value(&draft.engine),
            Field::Approvals => draft
                .ask_first
                .iter()
                .map(|scope| match scope {
                    BotScope::Project(id) => format!("Project: {}", project(id)),
                    BotScope::AllProjects => "All projects".into(),
                    BotScope::Commands => "Commands".into(),
                    BotScope::Secret(name) => format!("Secret: {name}"),
                    BotScope::SecretUse(_) => "One use of a secret".into(),
                    BotScope::Messages => "Messages".into(),
                })
                .collect::<Vec<_>>()
                .join(", "),
            Field::Projects => {
                let mut rows = draft
                    .projects
                    .rows
                    .iter()
                    .map(|grant| project(&grant.project_id))
                    .collect::<Vec<_>>();
                if draft.projects.any_project {
                    rows.push("Any project".to_owned());
                }
                rows.join(", ")
            }
            Field::Secrets => draft
                .secrets
                .iter()
                .map(|grant| grant.id.as_str())
                .collect::<Vec<_>>()
                .join(", "),
            Field::Browser if draft.browser => "On".into(),
            Field::Browser => "Off".into(),
            Field::Memory => {
                let layers = draft.memory.unwrap_or(MemoryLayers::bot_default());
                let on = |on| if on { "on" } else { "off" };
                format!(
                    "Memory folder {} · Memory agent {}",
                    on(layers.file),
                    on(layers.agent)
                )
            }
        }
    }
}

fn engine_value(engine: &EngineConfig) -> String {
    let on = |on| if on { "on" } else { "off" };
    let label = super::engine::engine_label(engine);
    match engine {
        EngineConfig::Sandbox { network } => format!("{label} · Network {}", on(*network)),
        EngineConfig::Container {
            network, desktop, ..
        } => format!(
            "{label} · Network {} · Desktop {}",
            on(*network),
            on(*desktop)
        ),
        _ => label.into(),
    }
}
