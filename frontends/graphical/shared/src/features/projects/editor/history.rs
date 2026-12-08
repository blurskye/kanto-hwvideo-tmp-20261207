//! Read-only project history in the Editor's Explorer switch.
use super::store::EditorScope;
use crate::{models::AppState, primitives::controls::Button};
use dioxus::prelude::*;
use kanto_client::{connection::ClientError, projects::git::GitConnection};
use kanto_contracts::projects::git::{
    GitHistoryCursor, GitQuery, GitQueryRequest, GitQueryResult, GitScope,
};

#[component]
pub(super) fn History(app: Signal<AppState>, scope: EditorScope, active: bool) -> Element {
    let mut cursor = use_signal(|| None::<(EditorScope, GitHistoryCursor)>);
    let current_scope = scope.clone();
    // Each showing reads the history again; Older commits pages on from there.
    let page = use_resource(use_reactive((&scope, &active), move |(scope, active)| {
        let cursor = cursor()
            .filter(|(owner, _)| owner == &scope)
            .map(|(_, cursor)| cursor);
        let source = crate::features::run_view::capture(app);
        async move {
            if !active || !scope.current(&app.peek()) {
                return None;
            }
            let result = async {
                source.revalidate().await?;
                let reply = source
                    .endpoint()?
                    .git_query(GitQueryRequest {
                        scope: GitScope {
                            runtime_id: scope.binding.runtime_id.clone(),
                            project_directory_id: scope.project_directory_id.clone(),
                            chat_id: None,
                        },
                        query: GitQuery::Graph { cursor, limit: 50 },
                        expected_state: None,
                    })
                    .await?;
                source.revalidate().await?;
                match reply {
                    GitQueryResult::Graph(page) => Ok(page),
                    _ => Err(ClientError::InvalidResponse),
                }
            }
            .await;
            Some((scope, result))
        }
    }));
    let result = page()
        .flatten()
        .filter(|(scope, _)| active && scope == &current_scope && scope.current(&app.peek()));
    rsx! {
        ol { class: "kanto-history", aria_label: "Commits",
            match result {
                None => rsx! { li { class: "kanto-history-empty", crate::components::shared::loading::Loading { label: "Loading history" } } },
                Some((_, Err(_))) => rsx! { li { class: "kanto-history-empty kanto-editor-error", role: "alert", "Couldn't load history" } },
                Some((page_scope, Ok(page))) => rsx! {
                    if page.commits.is_empty() { li { class: "kanto-history-empty", "No commits yet" } }
                    for commit in page.commits {
                        {
                            let hash: String = commit.object_id.chars().take(7).collect();
                            let date = crate::features::formatting::month_day(
                                commit.timestamp,
                                crate::platform::clock::utc_offset_minutes(commit.timestamp),
                            );
                            rsx! {
                                li { key: "{commit.object_id}", class: "kanto-history-row",
                                    span { class: "kanto-history-message", title: "{commit.message}", "{commit.subject}" }
                                    span { class: "kanto-history-meta", "{hash} · {date}" }
                                }
                            }
                        }
                    }
                    if let Some(next) = page.next_cursor {
                        li {
                            Button { r#type: "button", class: "kanto-history-more", disabled: !active,
                                onclick: move |_| cursor.set(Some((page_scope.clone(), next.clone()))), "Older commits" }
                        }
                    }
                },
            }
        }
    }
}
