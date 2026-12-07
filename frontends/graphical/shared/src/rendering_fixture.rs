//! Test-only real shell/transcript composition. No backend or provider is started.
//! F6 appends output, F7 extends it, F8 switches empty/docked with the draft retained,
//! F9/F10/F11 drive synthetic streaming, F12 presents the plan document state and
//! F13–F16 drive the long multilingual reasoning stream/settle/reload/collapse matrix.
use crate::features::conversations::state::ChatMessage;
use crate::features::conversations::state::MessageRole;
use crate::models::AppState;
use dioxus::prelude::*;

const CSS: &str = include_str!("../assets/tailwind.css");

mod editors;
mod organize;
mod stream;

fn message(id: usize, content: String) -> ChatMessage {
    ChatMessage {
        plan_request: false,
        attachments: Vec::new(),
        id,
        role: if id % 2 == 0 {
            MessageRole::Assistant
        } else {
            MessageRole::User
        },
        content,
        tool: None,
        persisted: true,
        reminder_names: Vec::new(),
    }
}

fn messages() -> Vec<ChatMessage> {
    (1..=32).map(|id| message(id, if id == 32 {
        "FIXTURE NEWEST 32 — This final message must be reachable above the composer.".into()
    } else if id % 4 == 0 {
        format!("### Fixture response {id}\n\nMeasured transcript text should wrap and remain selectable.\n\n- Inspect real shared components\n- Preserve manual scrolling\n\n```rust\nlet result = inspect_layout();\nassert!(result.is_ok());\n```\n\nEnd of response {id}.")
    } else {
        format!("Fixture message {id}. {}", "This conversation belongs only to the renderer test. Long content must not escape the transcript viewport. ".repeat(3))
    })).collect()
}

fn plan_messages() -> Vec<ChatMessage> {
    vec![
        message(1, "/plan Add a deliberate approval step before implementation".into()),
        message(2, "# Approval-gated implementation\n\n## Approach\n\nKeep planning and execution as separate run modes. The plan remains read-only and becomes the review surface for the user.\n\n## Changes\n\n1. **Preserve plan identity** in durable transcript metadata so the document treatment survives reloads.\n2. **Render the complete response** in a dedicated plan document with readable hierarchy and copy support.\n3. **Require explicit approval** through the Execute plan action, which starts a normal build run using the accepted plan in context.\n4. **Verify the boundary** with focused UI, persistence, and authority tests.\n\n## Safety\n\nThe button never edits directly. It submits a normal build request, so project authorization, checked edits, cancellation, and verification remain unchanged.".into()),
    ]
}

/// In-memory goal transport for the renderer fixture: the same typed
/// `ServiceConnection` path the real client uses, with no backend process.
#[cfg(not(target_arch = "wasm32"))]
fn fixture_goal_connection() -> kanto_client::in_process::InProcessConnection {
    use kanto_client::connection::ClientError;
    use kanto_client::in_process::{InProcessBody, InProcessConnection};
    use kanto_contracts::conversations::ChatGoal;
    use std::cell::RefCell;
    use std::rc::Rc;
    type GoalState = Rc<RefCell<Option<ChatGoal>>>;
    let state: GoalState = Rc::new(RefCell::new(None));
    InProcessConnection::from_dispatch(move |path, body, _streaming| {
        let state = state.clone();
        // The dispatch future must be 'static; own the borrowed request parts.
        let path = path.to_owned();
        Box::pin(async move {
            let chat_id = body
                .get("chat_id")
                .and_then(serde_json::Value::as_i64)
                .unwrap_or(0);
            let goal = match path.as_str() {
                "/api/conversations/goal" => {
                    if chat_id <= 0 {
                        return Err(ClientError::InvalidRequest);
                    }
                    state
                        .borrow()
                        .clone()
                        .filter(|goal| goal.chat_id == chat_id)
                        .unwrap_or(ChatGoal {
                            chat_id,
                            revision: 0,
                            value: None,
                        })
                }
                "/api/conversations/goal/create" => {
                    let goal = ChatGoal {
                        chat_id: 1,
                        revision: 1,
                        value: body
                            .get("value")
                            .and_then(|v| v.as_str())
                            .map(str::to_owned),
                    };
                    *state.borrow_mut() = Some(goal.clone());
                    goal
                }
                "/api/conversations/goal/save" => {
                    let expected = body
                        .get("expected_revision")
                        .and_then(serde_json::Value::as_u64)
                        .ok_or(ClientError::InvalidRequest)?;
                    let current = state
                        .borrow()
                        .clone()
                        .filter(|goal| goal.chat_id == chat_id)
                        .unwrap_or(ChatGoal {
                            chat_id,
                            revision: 0,
                            value: None,
                        });
                    if current.revision != expected {
                        return Err(ClientError::Conflict);
                    }
                    let goal = ChatGoal {
                        chat_id,
                        revision: expected + 1,
                        value: body
                            .get("value")
                            .and_then(|v| v.as_str())
                            .map(str::to_owned),
                    };
                    *state.borrow_mut() = Some(goal.clone());
                    goal
                }
                _ => return Err(ClientError::Forbidden),
            };
            let bytes = serde_json::to_vec(&goal).map_err(|_| ClientError::InvalidResponse)?;
            Ok(InProcessBody::from_bytes(bytes))
        })
    })
}

fn initial_state() -> AppState {
    let mut state = AppState::default();
    state.auth.binding = Some(organize::binding());
    state.chat.messages = messages();
    state.chat.next_message_id = 33;
    state
}

#[component]
fn Fixture() -> Element {
    let appearance = crate::features::appearance::provide();
    crate::platform::viewport::provide_viewport(appearance.scale);
    crate::platform::clipboard::provide();
    let mut app = use_signal(initial_state);
    let mut refresh_error = use_signal(|| None::<String>);
    use_context_provider(|| crate::features::bootstrap::notice::RefreshStatus {
        error: refresh_error,
        retry: None,
    });
    // The test driver mutates the actual feature state through root contexts.
    use_hook(|| {
        dioxus::core::provide_root_context(app);
        dioxus::core::provide_root_context(appearance);
    });
    #[cfg(target_arch = "wasm32")]
    organize::provide();
    #[cfg(target_arch = "wasm32")]
    crate::features::goal::provide(
        kanto_client::browser::BrowserConnection::same_origin(),
        String::new(),
    );
    #[cfg(not(target_arch = "wasm32"))]
    crate::features::goal::provide(Ok(fixture_goal_connection()), String::new());
    crate::features::conversations::transcript::provide(app);
    crate::features::conversations::menu::provide(app);
    #[cfg(not(target_arch = "wasm32"))]
    let viewport = use_context::<crate::Viewport>();
    #[cfg(not(target_arch = "wasm32"))]
    use_effect(move || {
        let state = app.read();
        let size = viewport.0();
        // Test-only semantic acknowledgments, not a timer or production telemetry.
        eprintln!(
            "KANTO_FIXTURE_STATE {}",
            serde_json::json!({
                "draft": state.chat.input,
                "draft_length": state.chat.input.chars().count(),
                "message_count": state.chat.messages.len(),
                "last_message_id": state.chat.messages.last().map(|message| message.id),
                "last_message_length": state.chat.messages.last().map(|message| message.content.len()),
                "viewport_width": size.0,
                "timestamp": std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs_f64(),
            })
        );
    });
    rsx! {
        document::Style { "{CSS}" }
        crate::features::appearance::AppearanceStyle {}
        div { class: "h-full w-full font-sans",
            "data-fixture-source": app.read().chat.messages.last().map(|m| m.content.clone()).unwrap_or_default(),
            "data-fixture-producing": app.read().chat.pending_run_chat_id.is_some().to_string(),
            "data-fixture-chat":app.read().chat.selected_chat.to_string(),
            "data-fixture-project":app.read().chat.pinned_project_id.map(|id|id.to_string()).unwrap_or_default(),
            "data-fixture-order":app.read().projects.chats.iter().map(|c|c.id.to_string()).collect::<Vec<_>>().join(","),
            onkeydown: move |event| {
                match event.key() {
                    Key::F4 => refresh_error.set(Some("The fixture is offline.".into())),
                    Key::F5 => organize::seed(app),
                    Key::F6 => {
                        let mut state = app.write();
                        let id = state.chat.next_message_id;
                        state.chat.next_message_id += 1;
                        state.chat.messages.push(message(id, format!("FIXTURE NEWEST {id} — appended output.")));
                    }
                    Key::F7 => {
                        if let Some(last) = app.write().chat.messages.last_mut() {
                            last.content.push_str("\n\nAdditional streamed fixture content. This must follow only while the reader follows the latest output.");
                        }
                    }
                    Key::F9 => stream::start(app),
                    Key::F10 => stream::finish(app),
                    Key::F13 => stream::start_thinking(app),
                    Key::F14 => stream::settle_thinking(app),
                    Key::F15 => stream::reload_thinking(app),
                    Key::F16 => stream::toggle_reasoning(app),
                    Key::F11 => {
                        stream::finish(app);
                        if let Some(last) = app.write().chat.messages.last_mut() {
                            last.content = "Replacement **snapshot** — no old queued text may return.".into();
                        }
                    },
                    Key::F12 => {
                        let mut state = app.write();
                        state.chat.messages = plan_messages();
                        state.chat.next_message_id = 3;
                    }
                    Key::F8 => {
                        let mut state = app.write();
                        state.chat.messages = if state.chat.messages.is_empty() { messages() } else { Vec::new() };
                    }
                    _ => return,
                }
                event.prevent_default();
                event.stop_propagation();
            },
            Router::<crate::routes::AppRoute> {}
            crate::features::conversations::menu::Host {}
        }
    }
}

#[cfg(all(feature = "server", not(target_arch = "wasm32")))]
#[test]
fn server_transcript_renders_without_a_window_context() {
    let mut vdom = VirtualDom::new(Fixture);
    vdom.rebuild_in_place();
    let mut renderer = dioxus::ssr::Renderer::new();
    renderer.pre_render = true;
    let html = renderer.render(&vdom);
    assert!(html.contains("FIXTURE NEWEST 32"));
    assert!(html.contains("chat-scroll-0"));
    for id in ["kanto-appearance-policy", "kanto-appearance-metrics"] {
        let after_id = html
            .split_once(&format!("id=\"{id}\""))
            .expect("appearance style")
            .1;
        let contents = after_id
            .split_once('>')
            .unwrap()
            .1
            .split_once("</style>")
            .unwrap()
            .0;
        assert!(contents.starts_with(":root{"));
        assert!(
            !contents.contains("<!--"),
            "raw-text CSS cannot contain hydration node markers"
        );
    }
}

pub(super) fn run() {
    #[cfg(target_arch = "wasm32")]
    {
        let editors = web_sys::window()
            .and_then(|window| window.location().search().ok())
            .is_some_and(|query| query.contains("editors"));
        dioxus::LaunchBuilder::web().launch(if editors { editors::Fixture } else { Fixture });
    }
    #[cfg(not(target_arch = "wasm32"))]
    run_host();
}

#[cfg(all(feature = "server", not(target_arch = "wasm32")))]
fn export_web() {
    // The pinned SDK produces real SSR markup and hydration data. No listener,
    // application API router, backend initialization or authentication override.
    use dioxus::server::{
        axum::{
            body::{to_bytes, Body},
            extract::State,
        },
        http::Request,
        FullstackState, ServeConfig,
    };
    let output = std::env::args().nth(2).expect("owned output HTML path");
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let root = if std::env::args().nth(1).as_deref() == Some("--export-web-editors") {
                editors::Fixture
            } else {
                Fixture
            };
            let state = FullstackState::new(ServeConfig::new(), root);
            let response = FullstackState::render_handler(
                State(state),
                Request::builder().uri("/").body(Body::empty()).unwrap(),
            )
            .await;
            assert_eq!(response.status(), 200);
            let html = to_bytes(response.into_body(), 8 * 1024 * 1024)
                .await
                .unwrap();
            std::fs::write(output, html).unwrap();
        });
}

#[cfg(not(target_arch = "wasm32"))]
fn run_host() {
    #[cfg(feature = "server")]
    match std::env::args().nth(1).as_deref() {
        Some("--export-web" | "--export-web-editors") => export_web(),
        _ => panic!("expected --export-web or --export-web-editors"),
    }
    #[cfg(not(feature = "server"))]
    panic!("The host rendering fixture exports SSR markup; build it with the server feature.");
}
