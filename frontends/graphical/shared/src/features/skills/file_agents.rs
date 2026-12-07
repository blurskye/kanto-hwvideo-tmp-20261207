//! Agents that come from markdown files (Claude Code format). They are listed
//! next to the saved agents but are edited as files, never here.
use crate::{
    features::settings::kit::SkSection,
    features::{run_view, session, settings_services::retry_read},
    models::AppState,
    primitives::controls::Button,
};
use dioxus::prelude::*;
use kanto_client::skills::SkillsConnection;
use kanto_contracts::skills::{FileAgent, SkillScope};

#[component]
pub(crate) fn FileAgentsSection(app: Signal<AppState>, active: bool) -> Element {
    session::provide();
    let mut agents = use_signal(Vec::<FileAgent>::new);
    let mut load_failed = use_signal(|| false);
    let mut retry = use_signal(|| false);
    let mut request = use_signal(crate::features::draft::Edit::default);
    let identity = use_memo(move || {
        let state = app.read();
        (
            state.projects.selected_id.clone(),
            state.ui.project_selection_view.clone(),
            state.auth.selection_epoch.clone(),
            state.runtime.selection_epoch.clone(),
            state.chat_sessions.authority.clone(),
        )
    });
    use_effect(move || {
        let _ = identity();
        agents.set(Vec::new());
        load_failed.set(false);
    });
    use_effect(use_reactive!(|active| {
        let retrying = retry();
        let (project, project_edit, ..) = identity();
        let edit = crate::features::draft::Edit::default();
        request.set(edit.clone());
        if !active {
            return;
        }
        let source = run_view::capture(app);
        spawn(async move {
            let current = || {
                source.current()
                    && app
                        .try_peek()
                        .is_ok_and(|s| s.ui.project_selection_view == project_edit)
                    && request.try_peek().is_ok_and(|r| *r == edit)
                    && retry.try_peek().is_ok_and(|r| *r == retrying)
            };
            let result = retry_read(current, || async {
                source.endpoint()?.list_file_agents(project.clone()).await
            })
            .await;
            if current() {
                match result {
                    Ok(list) => {
                        agents.set(list);
                        load_failed.set(false);
                    }
                    Err(_) => load_failed.set(true),
                }
            }
        });
    }));
    let list = agents();
    let failed = load_failed();
    if list.is_empty() && !failed {
        return rsx! {};
    }
    rsx! {
        SkSection { title: "Project agents",
            if failed {
                p { class: "sk-alert", role: "alert", "Couldn't load file agents." }
                Button { r#type: "button", class: "sk-btn", disabled: !active,
                    onclick: move |_| {
                        load_failed.set(false);
                        let next = !*retry.peek();
                        retry.set(next);
                    },
                    "Try again" }
            }
            for agent in list {
                details { key: "{agent.path}", class: "rounded-lg border border-kanto-border px-3 py-2",
                    summary { class: "cursor-pointer text-[13px] text-kanto-primary",
                        "{agent.name} "
                        span { class: "text-[11px] text-kanto-muted", {scope_label(agent.scope)} }
                    }
                    p { class: "mb-1 mt-2 text-xs text-kanto-secondary", "{agent.description}" }
                    p { class: "m-0 break-all text-[11px] text-kanto-muted", "{agent.path}" }
                    p { class: "m-0 mt-1 text-[11px] text-kanto-muted",
                        "Tools: " {agent.tools.as_ref().map_or("all".to_owned(), |tools| tools.join(", "))}
                        " · Model: " {agent.model.clone().unwrap_or_else(|| "same as the chat".into())}
                    }
                }
            }
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests;

fn scope_label(scope: SkillScope) -> &'static str {
    match scope {
        SkillScope::Personal => "File · Personal",
        SkillScope::Project => "File · this project",
    }
}
