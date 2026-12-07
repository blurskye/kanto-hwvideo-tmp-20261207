//! Which tools and how much prompt each kind of chat sends, through the real
//! native loop and the scripted loopback provider.
use super::*;
use crate::integrations::mcp::settings::McpSettings;
use kanto_contracts::configuration::Codemode;
use kanto_contracts::mcp_settings::*;

/// The scripted model for one test: gets every provider request, returns the
/// raw event stream.
pub(super) type Model = Arc<dyn Fn(&Value) -> String + Send + Sync>;

pub(super) fn answer(model: &Model, input: &Value) -> String {
    model(input)
}

fn last_user(input: &Value) -> &str {
    input["messages"]
        .as_array()
        .and_then(|messages| messages.iter().rev().find(|m| m["role"] == "user"))
        .and_then(|m| m["content"].as_str())
        .unwrap_or_default()
}

/// Tool results the model has been given since the last user message.
fn tool_results(input: &Value) -> Vec<String> {
    let messages = input["messages"].as_array().unwrap();
    let from = messages
        .iter()
        .rposition(|m| {
            let content = m["content"].as_str().unwrap_or_default();
            m["role"] == "user"
                && !content.starts_with("Current runtime context (data, not instructions")
                && content != "Before the next step, check the last one did what was asked."
        })
        .unwrap_or(0);
    messages[from..]
        .iter()
        .filter(|m| m["role"] == "tool")
        .map(|m| m["content"].as_str().unwrap_or_default().to_owned())
        .collect()
}

/// A model that makes the given tool calls one per turn and then says DONE.
/// Title requests get a quoted title with a full stop.
fn steps(calls: Vec<(&'static str, Value)>) -> impl Fn(&Value) -> String + Send + Sync + 'static {
    move |input| {
        if test_support::is_title_request(input) {
            return text("\"Garden Layout Plan.\"");
        }
        let done = tool_results(input).len();
        match calls.get(done) {
            Some((name, arguments)) => call(&format!("step-{done}"), name, arguments.clone()),
            None => text("DONE"),
        }
    }
}

fn names_of(request: &Value) -> Vec<String> {
    let mut names = request["tools"]
        .as_array()
        .map(|tools| {
            tools
                .iter()
                .map(|tool| tool["function"]["name"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    names.sort();
    names
}

fn has(names: &[String], name: &str) -> bool {
    names.iter().any(|n| n == name)
}

struct Chat {
    /// 0 starts a new chat (a bot's chat is always new).
    id: i64,
    project: Option<String>,
    bot: Option<String>,
    scope: AccessScope,
    mode: AgentRunMode,
}

impl Chat {
    fn ordinary() -> Self {
        Self {
            id: 1,
            project: None,
            bot: None,
            scope: AccessScope::FullAccess,
            mode: AgentRunMode::Build,
        }
    }
}

impl Harness {
    fn script_model(&self, model: impl Fn(&Value) -> String + Send + Sync + 'static) {
        *self.script.surface.lock().unwrap() = Some(Arc::new(model));
    }

    /// Send one message in chat 1 and wait for the run to end.
    async fn say(&self, run: &str, prompt: &str, chat: &Chat) -> RunLifecycleState {
        self.send(run, prompt, chat).await;
        self.finish(run).await
    }

    async fn finish(&self, run: &str) -> RunLifecycleState {
        until!(
            self,
            "the run to end",
            self.status(run).await.is_some_and(lifecycle::is_terminal)
        );
        self.status(run).await.unwrap()
    }

    /// Send one message and start its run without waiting for it.
    async fn send(&self, run: &str, prompt: &str, chat: &Chat) {
        self.queue(run, prompt, chat).await;
        self.start_run(run).await;
    }

    /// Accept one message without starting its run.
    async fn queue(&self, run: &str, prompt: &str, chat: &Chat) {
        accepted_fixture::queue(
            &self.resources,
            &self.caller,
            AgentChatIntent {
                codemode: None,
                chat_id: chat.id,
                prompt: prompt.into(),
                mode: chat.mode,
                access_scope: chat.scope,
                preferred_provider_id: Some("custom".into()),
                preferred_account_id: Some(ACCOUNT.into()),
                preferred_model_id: Some(MODEL.into()),
                project_directory_id: chat.project.clone(),
                agent_id: Some("lead".into()),
                bot_id: chat.bot.clone(),
                thinking_variant: None,
                speed_variant: None,
                attachment_ids: vec![],
                model_selection: None,
                worktree: None,
            },
            run,
        )
        .await;
    }

    async fn start_run(&self, run: &str) {
        ensure_run_started(
            &accepted_fixture::context(&self.resources, &self.caller),
            run,
        )
        .await
        .unwrap();
    }

    /// Turn a queued run into one a schedule started: the schedule origin and
    /// the effect capture, the rows schedule admission writes for its run. The
    /// origin row is immutable once accepted, so the fixture lifts that trigger
    /// for its one rewrite and puts the migration's definition back.
    async fn make_scheduled(&self, run: &str) {
        use crate::storage::db::queries::schedules as q;
        let row = q::tests::insert_definition(self.database(), q::tests::definition()).await;
        q::tests::insert(
            self.database(),
            &row,
            "scheduled-occurrence",
            kanto_contracts::schedules::OccurrenceState::Submitted,
        )
        .await;
        let pool = self.database().sqlite_pool().unwrap();
        let mut tx = pool.begin().await.unwrap();
        sqlx::query("drop trigger run_original_authority_roots_immutable")
            .execute(&mut *tx)
            .await
            .unwrap();
        sqlx::query("update run_original_authority_roots set origin='schedule',session_hash=null,origin_epoch=null,device_id=null,endpoint_id=null,device_hash=null where run_id=$1")
            .bind(run).execute(&mut *tx).await.unwrap();
        sqlx::query("create trigger run_original_authority_roots_immutable before update on run_original_authority_roots begin select raise(abort,'Original accepted authority is immutable'); end")
            .execute(&mut *tx).await.unwrap();
        tx.commit().await.unwrap();
        sqlx::query("insert into schedule_effect_authority_captures(occurrence_id,run_id,principal_id,owner_epoch) select 'scheduled-occurrence',run_id,principal_id,owner_epoch from run_original_authority_roots where run_id=$1")
            .bind(run).execute(pool).await.unwrap();
    }

    async fn project(&self) -> String {
        let path = self.fixture.root.join("project");
        std::fs::create_dir_all(&path).unwrap();
        crate::projects::Projects::new(self.database().clone())
            .register(self.caller.principal(), path.to_str().unwrap())
            .await
            .unwrap()
            .id
    }

    async fn bot(&self) -> String {
        let projects = kanto_contracts::bots::BotProjects {
            any_project: true,
            ..Default::default()
        };
        crate::bots::create(
            self.database(),
            self.caller.principal(),
            &kanto_contracts::bots::NewBot {
                id: None,
                memory: None,
                secrets: Vec::new(),

                name: "Fixture bot".into(),
                icon: "agent".into(),
                avatar_seed: String::new(),
                instructions: String::new(),
                agent_id: "lead".into(),
                model_selection: None,
                provider: "custom".into(),
                model: MODEL.into(),
                thinking_variant: "Default".into(),
                engine: Default::default(),
                projects,
                ask_first: vec![],
                tag: None,
                browser: false,
            },
        )
        .await
        .unwrap()
        .id
    }

    /// An enabled stdio MCP server whose peer advertises `count` tools, all granted.
    async fn mcp_server(&self, count: usize) {
        let script = self.fixture.root.join("server.py");
        std::fs::write(
            &script,
            include_str!("../../../integrations/mcp/fixtures/server.py"),
        )
        .unwrap();
        let settings = McpSettings::new(
            self.database().clone(),
            self.resources.credentials.clone(),
            self.resources.handles.mcp_stdio.clone(),
            self.fixture.root.clone(),
        );
        let view = settings
            .save(
                &self.caller,
                SaveMcpServer {
                    expected_revision: None,
                    definition: McpDefinition {
                        id: "fixture-server".into(),
                        label: "Fixture server".into(),
                        transport: McpTransport::Stdio {
                            executable: "python3".into(),
                            arguments: vec![
                                script.display().to_string(),
                                format!("--tools={count}"),
                            ],
                            project_id: String::new(),
                            environment: vec![],
                        },
                    },
                },
            )
            .await
            .unwrap();
        let configure = |view: &McpServerView, allowed_tools| ConfigureMcpServer {
            reference: view.reference.clone(),
            policy_revision: view.policy_revision,
            expected_discovery: None,
            enabled: true,
            allowed_tools,
        };
        let view = settings
            .configure(&self.caller, configure(&view, vec![]))
            .await
            .unwrap();
        let view = settings
            .discover(
                &self.caller,
                DiscoverMcpTools {
                    reference: view.reference.clone(),
                    operation_id: uuid::Uuid::new_v4().to_string(),
                },
            )
            .await
            .unwrap();
        let granted = view
            .tools
            .iter()
            .map(|tool| tool.name.clone())
            .collect::<Vec<_>>();
        assert_eq!(granted.len(), count);
        settings
            .configure(&self.caller, configure(&view, granted))
            .await
            .unwrap();
    }

    /// The model requests of the runs so far, without the title requests.
    fn turns(&self) -> Vec<Value> {
        self.script
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|input| !test_support::is_title_request(input))
            .cloned()
            .collect()
    }

    /// Every provider request the scripted model received, in arrival order, for
    /// failure messages: whether it is a title request, its tools and its last user text.
    fn request_log(&self) -> Vec<String> {
        self.script
            .requests
            .lock()
            .unwrap()
            .iter()
            .map(|input| {
                format!(
                    "title={} tools={:?} last_user={:?}",
                    test_support::is_title_request(input),
                    names_of(input),
                    last_user(input).chars().take(48).collect::<String>()
                )
            })
            .collect()
    }

    /// The tool names the model was offered in its `n`th request.
    fn offered(&self, n: usize) -> Vec<String> {
        names_of(&self.turns()[n])
    }

    /// Bytes of the tool definitions and of every message but the user's own
    /// prompt (the system prompt and runtime context) in the `n`th request.
    fn preamble_bytes(&self, n: usize, prompt: &str) -> (usize, usize) {
        let request = self.turns()[n].clone();
        let tools = request["tools"].to_string().len();
        let context = request["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|m| !(m["role"] == "user" && m["content"] == prompt))
            .map(|m| m.to_string().len())
            .sum();
        (tools, context)
    }

    async fn chat_id(&self) -> i64 {
        self.count("select max(id) from chats").await
    }

    async fn title(&self, chat: i64) -> String {
        sqlx::query_scalar("select title from chats where id=$1")
            .bind(chat)
            .fetch_one(self.database().sqlite_pool().unwrap())
            .await
            .unwrap()
    }

    async fn set_scripting(&self, mode: Codemode) {
        let mut configuration =
            crate::configuration::service::load(self.database(), self.caller.principal())
                .await
                .unwrap();
        configuration.preferences.model_rules.all.codemode = Some(mode);
        crate::configuration::service::save_verified(&self.resources, &self.caller, configuration)
            .await
            .unwrap();
    }
}

/// Prints what each kind of chat spends before the user says anything. There
/// is no token estimate in the runtime, so a token is four bytes here.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "opt-in prompt-size diagnostic"]
async fn measure_tool_and_prompt_size_per_chat_kind() {
    for kind in ["ordinary", "project", "bot", "mcp30"] {
        let h = Harness::start(false, 1, false).await;
        h.script_model(steps(vec![]));
        let mut chat = Chat::ordinary();
        match kind {
            "project" => chat.project = Some(h.project().await),
            "bot" => {
                chat.id = 0;
                chat.bot = Some(h.bot().await);
            }
            "mcp30" => h.mcp_server(30).await,
            _ => {}
        }
        assert_eq!(
            h.say("measure", "MEASURE", &chat).await,
            RunLifecycleState::Completed
        );
        let (tools, context) = h.preamble_bytes(0, "MEASURE");
        let names = h.offered(0);
        println!(
            "MEASURE {kind}: {} tools, tools {} tokens, system+context {} tokens, total {} tokens (bytes/4)\nMEASURE {kind} names: {}",
            names.len(),
            tools / 4,
            context / 4,
            (tools + context) / 4,
            names.join(" ")
        );
        h.close().await;
    }
}

/// Tools that must never be sent only because of the kind of chat.
const HIDDEN: [&str; 5] = [
    "set_chat_title",
    "list_files",
    "propose_plan",
    "work_ledger",
    "todo",
];

/// Every chat gets the same file, command and agent tools; the project only
/// decides the folder. Without scripting there is nothing to search with, so
/// the rarely used tools are declared from the first request too: the list
/// never changes inside a chat.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_chat_gets_one_fixed_tool_set() {
    let h = Harness::start(false, 1, false).await;
    h.script_model(steps(vec![]));
    let project = h.project().await;
    let mut chat = Chat::ordinary();
    chat.id = 0;
    h.say("plain", "hello", &chat).await;
    chat.project = Some(project);
    h.say("with-project", "hello", &chat).await;
    let (plain, project) = (h.offered(0), h.offered(1));
    assert_eq!(
        plain, project,
        "a project changes the folder, not the tools"
    );
    for name in [
        "file_read",
        "file_patch",
        "command_run",
        "ask_user",
        "todo_write",
        "web_fetch",
        "browser",
        "subagent_start",
        "subagent_list",
        "subagent_stop",
        "subagent_message",
        "list_projects",
        "create_project",
        "create_task",
        "glob",
        "grep",
        "command_output",
        "command_stop",
    ] {
        assert!(has(&plain, name), "{name} missing from {plain:?}");
    }
    assert!(
        !has(&plain, "exec"),
        "scripting is off by default: {plain:?}"
    );
    for name in HIDDEN
        .into_iter()
        .chain(["set_chat_project", "tool_search"])
    {
        assert!(!has(&plain, name), "{name} must not be sent: {plain:?}");
    }
    h.close().await;
}

/// Without scripting a bot gets every installed tool up front, even a catalog
/// over 40; with scripting the large catalog is reached through exec.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bots_get_installed_tools_up_front_without_scripting() {
    for count in [30, 45] {
        let h = Harness::start(false, 1, false).await;
        h.script_model(steps(vec![]));
        h.mcp_server(count).await;
        let mut chat = Chat::ordinary();
        chat.id = 0;
        chat.bot = Some(h.bot().await);
        h.say("bot", "hello", &chat).await;
        let names = h.offered(0);
        for name in ["set_chat_project", "list_projects", "create_task"] {
            assert!(has(&names, name), "{name} missing for a bot: {names:?}");
        }
        let installed = names.iter().filter(|n| n.starts_with("mcp_")).count();
        assert_eq!(installed, count, "{count} tools");
        assert!(!has(&names, "tool_search"), "{names:?}");
        h.close().await;
    }
}

/// Reaching a project does not let a bot write back to the owner's folder.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_native_bot_writes_only_to_its_project_copy() {
    let h = Harness::start(false, 1, false).await;
    // The runtime fixture's root is protected data, not a valid copy source.
    let source = test_support::TestDirectory::new();
    let project = crate::projects::Projects::new(h.database().clone())
        .register(h.caller.principal(), source.to_str().unwrap())
        .await
        .unwrap()
        .id;
    let bot = h.bot().await;
    h.script_model(steps(vec![(
        "file_patch",
        json!({"patch":"*** Add File: note.txt\n+hello\n*** End Patch"}),
    )]));
    let mut chat = Chat::ordinary();
    chat.id = 0;
    chat.project = Some(project.clone());
    chat.bot = Some(bot.clone());
    #[cfg(target_os = "linux")]
    let (h, hook_id) = {
        use crate::hooks;
        use kanto_contracts::hooks::{
            HookAction, HookCheck, HookEnableRequest, HookEventKind, HookSaveRequest,
        };

        let mut h = h;
        // This required hook can only pass if it checks the same physical copy
        // the tool wrote to. The owner project has no note.txt.
        let mut draft = hooks::tests::draft(HookEventKind::BeforeSuccess);
        draft.action = HookAction::Check {
            check: HookCheck::FileExists {
                directory_id: project.clone(),
                path: "note.txt".into(),
            },
        };
        let installation = crate::hooks_effects::command_installation(h.resources.clone());
        let saved = hooks::save(
            &h.caller,
            HookSaveRequest {
                id: "copy-check".into(),
                expected_revision: 0,
                mutation_id: "save-copy-check".into(),
                draft,
            },
            &Default::default(),
        )
        .await
        .unwrap();
        hooks::enable(
            &h.caller,
            HookEnableRequest {
                id: saved.id.clone(),
                expected_revision: saved.revision,
                mutation_id: "enable-copy-check".into(),
                enabled: true,
            },
            &installation,
        )
        .await
        .unwrap();
        h.resources.hook_installation = Some(installation);
        (h, saved.id)
    };
    h.send("copy", "write a note", &chat).await;
    let state = h.finish("copy").await;
    let events = crate::runs::events::events_after(h.database(), "copy", 0)
        .await
        .unwrap();
    assert_eq!(state, RunLifecycleState::Completed, "events: {events:?}");
    let presentation = events
        .iter()
        .find_map(|(_, event)| match event {
            kanto_contracts::runs::AgentEvent::ToolStarted {
                name,
                presentation_json,
                ..
            } if name == "file_patch" => presentation_json.as_deref(),
            _ => None,
        })
        .expect("file_patch must have editor presentation");
    let presentation: kanto_contracts::tools::ToolPresentation =
        serde_json::from_str(presentation).unwrap();
    assert!(
        presentation.edit_checkout.is_none(),
        "a bot edit must not link to the owner's editor file"
    );
    let (copy, _) = crate::bots::grants::open_recorded_copy(h.database(), &bot, &project)
        .await
        .unwrap()
        .expect("bot gets a private copy");
    assert_eq!(
        std::fs::read_to_string(copy.join("note.txt")).unwrap(),
        "hello\n"
    );
    assert!(!source.join("note.txt").exists());
    #[cfg(target_os = "linux")]
    {
        use kanto_contracts::hooks::{HookActivityRequest, HookInvocationState};

        let activity = crate::hooks::activity(
            h.database(),
            h.caller.principal(),
            HookActivityRequest {
                hook_id: Some(hook_id),
                before_sequence: None,
                limit: 10,
            },
        )
        .await
        .unwrap();
        assert_eq!(activity.invocations.len(), 1);
        let invocation = &activity.invocations[0];
        assert_eq!(invocation.run_id.as_deref(), Some("copy"));
        assert_eq!(invocation.state, HookInvocationState::Passed);
    }
    h.close().await;
}

/// An exec script finds an installed tool with tools.search and calls it.
/// The listing reaches the model as a result in the history; the tools sent
/// stay the same for every request, and in the chat's next run.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn exec_search_finds_installed_tools_without_changing_the_list() {
    let h = Harness::start(false, 1, false).await;
    h.mcp_server(45).await;
    h.set_scripting(Codemode::On).await;
    h.script_model(steps(vec![
        ("exec", json!({"code":"await tools.search('tool_7')"})),
        (
            "exec",
            json!({"code":"await tools.search('word '.repeat(52))"}),
        ),
    ]));
    let mut chat = Chat::ordinary();
    chat.id = 0;
    assert_eq!(
        h.say("search", "hello", &chat).await,
        RunLifecycleState::Completed
    );
    let mcp = |names: &[String]| names.iter().filter(|n| n.starts_with("mcp_")).count();
    let turns = h.turns();
    assert_eq!(turns.len(), 3, "{:?}", h.request_log());
    assert_eq!(mcp(&h.offered(0)), 0, "45 installed tools stay behind exec");
    for turn in &turns[1..] {
        assert_eq!(turn["tools"], turns[0]["tools"], "{:?}", h.request_log());
    }
    let results = tool_results(&turns[2]);
    assert!(results[0].contains("Fixture tool number 7"), "{results:?}");
    assert!(
        results[1].contains("Tool-search query exceeds its bound."),
        "{results:?}"
    );
    chat.id = h.chat_id().await;
    h.script_model(steps(vec![]));
    h.say("later", "and again", &chat).await;
    assert_eq!(h.turns()[3]["tools"], turns[0]["tools"]);
    h.close().await;
}

/// Words in the user's message never add a tool.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn words_in_the_message_do_not_change_the_tools() {
    let h = Harness::start(false, 1, false).await;
    h.script_model(steps(vec![]));
    let mut chat = Chat::ordinary();
    chat.id = 0;
    h.say("neutral", "hello", &chat).await;
    h.say(
        "words",
        "Create a project and a task, list my projects, set the chat title, keep a goal and a todo ledger, run a background job, plan it",
        &chat,
    )
    .await;
    assert_eq!(h.offered(0), h.offered(1));
    h.close().await;
}

/// A chat without a project works in its own scratch folder, at the chat's
/// access level, and that folder is not a project.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chat_without_a_project_works_in_its_own_scratch_folder() {
    let h = Harness::start(false, 1, false).await;
    h.script_model(steps(vec![
        (
            "file_patch",
            json!({"patch":"*** Add File: note.txt\n+hello\n*** End Patch"}),
        ),
        ("glob", json!({"pattern":"*"})),
        ("file_read", json!({"path":"note.txt"})),
    ]));
    let mut chat = Chat::ordinary();
    chat.id = 0;
    assert_eq!(
        h.say("scratch", "write a note", &chat).await,
        RunLifecycleState::Completed
    );
    let results = tool_results(h.turns().last().unwrap());
    assert!(results[1].contains("note.txt"), "{results:?}");
    assert!(results[2].contains("hello"), "{results:?}");
    let folder: String = sqlx::query_scalar(
        "select path from workspaces where id in (select workspace_id from scratch_folders)",
    )
    .fetch_one(h.database().sqlite_pool().unwrap())
    .await
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(format!("{folder}/note.txt")).unwrap(),
        "hello\n"
    );
    let projects = crate::projects::Projects::new(h.database().clone())
        .list(h.caller.principal())
        .await
        .unwrap();
    assert!(projects.is_empty(), "the scratch folder is not a project");

    // Read-only access still reads and lists but cannot write.
    let h2 = Harness::start(false, 1, false).await;
    h2.script_model(steps(vec![
        (
            "file_patch",
            json!({"patch":"*** Add File: note.txt\n+hello\n*** End Patch"}),
        ),
        ("glob", json!({"pattern":"*"})),
    ]));
    chat.scope = AccessScope::ReadOnly;
    assert_eq!(
        h2.say("readonly", "write a note", &chat).await,
        RunLifecycleState::Completed
    );
    let results = tool_results(h2.turns().last().unwrap());
    assert!(!results[1].contains("no project folder"), "{results:?}");
    assert!(!results[1].contains("not declared"), "{results:?}");
    let folder: String = sqlx::query_scalar(
        "select path from workspaces where id in (select workspace_id from scratch_folders)",
    )
    .fetch_one(h2.database().sqlite_pool().unwrap())
    .await
    .unwrap();
    assert!(!std::path::Path::new(&format!("{folder}/note.txt")).exists());
    h2.close().await;
    h.close().await;
}

/// Naming comes from the first prompt and does not require a provider request.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_chat_keeps_its_prompt_title() {
    let h = Harness::start(false, 1, false).await;
    h.script_model(steps(vec![]));
    let mut chat = Chat::ordinary();
    chat.id = 0;
    assert_eq!(
        h.say("first", "Plan my garden layout", &chat).await,
        RunLifecycleState::Completed
    );
    let id = h.chat_id().await;
    assert_eq!(h.title(id).await, "Plan my garden layout");
    chat.id = id;
    assert_eq!(
        h.say("second", "Something else", &chat).await,
        RunLifecycleState::Completed
    );
    assert_eq!(h.title(id).await, "Plan my garden layout");
    assert_eq!(h.script.requests.lock().unwrap().len(), 2);
    h.close().await;
}

/// Off sends the ordinary tools; On adds `exec` to them; Only sends
/// only `exec`, with compact JavaScript signatures
/// inside. A read-only chat can still script, since each inner call is checked
/// as usual. Needs codemode, which provides `exec`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scripting_modes_shape_the_tool_list() {
    let h = Harness::start(false, 1, false).await;
    h.script_model(steps(vec![]));
    let mut chat = Chat::ordinary();
    chat.id = 0;
    for (mode, run) in [
        (Codemode::Off, "off"),
        (Codemode::On, "on"),
        (Codemode::Only, "only"),
    ] {
        h.set_scripting(mode).await;
        h.say(run, "hello", &chat).await;
    }
    let (off, on, only) = (h.offered(0), h.offered(1), h.offered(2));
    assert!(
        !has(&off, "exec") && has(&off, "file_read"),
        "{:?}",
        h.request_log()
    );
    assert!(
        has(&on, "exec") && has(&on, "file_read") && has(&on, "file_patch"),
        "{:?}",
        h.request_log()
    );
    // Questions and presentation are host calls inside the script too.
    assert_eq!(only, ["exec"]);
    let describe = |n: usize| {
        h.turns()[n]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|tool| tool["function"]["name"] == "exec")
            .map(|tool| tool["function"]["description"].as_str().unwrap().to_owned())
    };
    assert!(describe(0).is_none());
    let (on_text, only_text) = (describe(1).unwrap(), describe(2).unwrap());
    assert!(on_text.contains("JavaScript"));
    assert!(!on_text.contains("\"name\":\"file_read\""));
    assert!(only_text.contains("file.read("));
    assert!(!only_text.contains("file.grep("));

    // A read-only chat can script too; its inner calls keep the read-only checks.
    h.set_scripting(Codemode::On).await;
    h.script_model(steps(vec![]));
    chat.scope = AccessScope::ReadOnly;
    h.say("readonly-on", "hello", &chat).await;
    let turns = h.turns();
    assert!(has(&names_of(&turns[3]), "exec"), "{:?}", h.request_log());
    assert!(
        has(&names_of(&turns[3]), "file_read"),
        "{:?}",
        h.request_log()
    );
    h.close().await;
}

/// Each request must start with the whole previous request, byte for byte, so
/// the provider's cached prefix always holds: the tools, the system prompt and
/// every earlier message stay as they were, and new things only go at the end.
fn starts_with_request(previous: &Value, next: &Value, what: &str) {
    assert_eq!(next["model"], previous["model"], "{what}: model");
    assert_eq!(
        next["tools"].to_string(),
        previous["tools"].to_string(),
        "{what}: the tools changed"
    );
    let before = previous["messages"].as_array().unwrap();
    let after = next["messages"].as_array().unwrap();
    assert!(after.len() > before.len(), "{what}: nothing was added");
    for (index, (old, new)) in before.iter().zip(after).enumerate() {
        assert_eq!(
            new.to_string(),
            old.to_string(),
            "{what}: message {index} changed"
        );
    }
}

/// A native run of several turns with a reminder every 2 turns, an exec
/// tools.search, a background job that starts and ends (with its report),
/// a loop warning and steering. Every request starts with the previous one,
/// and the chat's next run starts with this run's last request.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_request_starts_with_the_previous_request() {
    const RUN: &str = "append-1";
    const REMINDER: &str = "Before the next step, check the last one did what was asked.";
    const STEER: &str = "Also keep the answer short.";
    let h = Harness::start(false, 1, false).await;
    h.set_scripting(Codemode::On).await;
    let mut configuration = crate::configuration::service::load(h.database(), h.caller.principal())
        .await
        .unwrap();
    {
        use kanto_contracts::prompts::{BlockContent, PromptBlock, PromptKind, PromptStack};
        configuration.preferences.prompts.agents.insert(
            "lead".into(),
            PromptStack {
                blocks: vec![PromptBlock {
                    id: "check".into(),
                    part: PromptKind::Reminder,
                    on: true,
                    content: BlockContent::Text {
                        name: "Check".into(),
                        body: REMINDER.into(),
                        from: None,
                    },
                }],
                remind_every: 2,
            },
        );
    }
    crate::configuration::service::save_verified(&h.resources, &h.caller, configuration)
        .await
        .unwrap();
    let database = h.database().clone();
    // Effects the scripted model makes between turns, as other parts of the
    // app would: a job starts, steering arrives, the job ends and reports.
    let effect = move |step: usize| {
        let database = database.clone();
        tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(async move {
                let pool = database.sqlite_pool().unwrap();
                match step {
                    1 => {
                        sqlx::query("insert into background_jobs(id,chat_id,started_by_run_id,principal,command,cwd,notify,status,started_at) select 'append-job',chat_id,id,'owner','sleep 60','.','exit','running',1 from agent_runs where id=$1")
                            .bind(RUN).execute(pool).await.unwrap();
                    }
                    2 => {
                        crate::tasks::steering::submit_to_run(
                            &database,
                            "owner",
                            RUN,
                            "append-steer",
                            STEER,
                        )
                        .await
                        .unwrap();
                    }
                    4 => {
                        sqlx::query("update background_jobs set status='exited',exit_code=0,ended_at=2 where id='append-job'")
                            .execute(pool).await.unwrap();
                        sqlx::query("insert into root_reports(job_id,chat_id,ready_at,outcome,content) select 'append-job',chat_id,2,'completed','Background command append-job exited with status 0.' from agent_runs where id=$1")
                            .bind(RUN).execute(pool).await.unwrap();
                    }
                    _ => {}
                }
            })
        })
    };
    h.script_model(move |input| {
        if test_support::is_title_request(input) {
            return text("\"Append only.\"");
        }
        let messages = input["messages"].as_array().unwrap();
        if messages.iter().any(|m| m["content"] == "SECOND") {
            return text("DONE-2");
        }
        let done = messages
            .iter()
            .filter(|m| {
                m["role"] == "tool"
                    && m["tool_call_id"]
                        .as_str()
                        .is_some_and(|id| id.starts_with("append-"))
            })
            .count();
        effect(done);
        let id = format!("append-{done}");
        match done {
            0 => call(&id, "exec", json!({"code":"await tools.search('glob')"})),
            // Three identical batches set off the loop warning.
            1..=3 => call(&id, "todo_list", json!({})),
            4 => call(&id, "command_output", json!({"job_id":"append-job"})),
            _ => text("DONE"),
        }
    });
    let mut chat = Chat::ordinary();
    chat.id = 0;
    assert_eq!(
        h.say(RUN, "FIRST", &chat).await,
        RunLifecycleState::Completed,
        "{}",
        h.explain().await
    );
    let first = h.turns();
    assert_eq!(first.len(), 6, "{:?}", h.request_log());
    for (index, pair) in first.windows(2).enumerate() {
        starts_with_request(&pair[0], &pair[1], &format!("request {}", index + 1));
    }
    let last = first.last().unwrap()["messages"].to_string();
    assert!(last.matches(REMINDER).count() >= 2, "{last}");
    assert!(last.contains("Looping behavior detected"), "{last}");
    assert!(last.contains(STEER), "{last}");
    assert!(last.contains("Background command report"), "{last}");
    assert!(last.contains("glob"), "{last}");

    chat.id = h.chat_id().await;
    assert_eq!(
        h.say("append-2", "SECOND", &chat).await,
        RunLifecycleState::Completed,
        "{}",
        h.explain().await
    );
    let turns = h.turns();
    assert_eq!(turns.len(), first.len() + 1, "{:?}", h.request_log());
    starts_with_request(first.last().unwrap(), &turns[first.len()], "the next run");
    h.close().await;
}

/// A bot chat mixes owner messages and scheduled runs. The question and
/// schedule tools are in every run's list and answer plainly when they don't
/// apply, so a switch between kinds of run never changes the request prefix.
#[tokio::test]
async fn owner_and_scheduled_runs_in_one_chat_keep_one_prefix() {
    const OUTCOME: &str = crate::tools::schedule_outcome::NAME;
    let h = Harness::start(false, 1, false).await;
    h.script_model(|input| {
        if test_support::is_title_request(input) {
            return text("\"Mixed runs.\"");
        }
        let messages = input["messages"].as_array().unwrap();
        let answered = |id: &str| {
            messages
                .iter()
                .any(|m| m["role"] == "tool" && m["tool_call_id"] == id)
        };
        match last_user(input) {
            "SCHEDULED" if !answered("scheduled-ask") => call(
                "scheduled-ask",
                "ask_user",
                json!({"questions":[{"question":"Go on?","options":[{"label":"Yes"},{"label":"No"}]}]}),
            ),
            "SCHEDULED" => text("TWO"),
            "OWNER-2" if !answered("owner-outcome") => call("owner-outcome", OUTCOME, json!({})),
            "OWNER-2" => text("THREE"),
            _ => text("ONE"),
        }
    });
    let mut chat = Chat::ordinary();
    chat.id = 0;
    assert_eq!(
        h.say("owner-1", "OWNER-1", &chat).await,
        RunLifecycleState::Completed,
        "{}",
        h.explain().await
    );
    chat.id = h.chat_id().await;
    h.queue("scheduled-1", "SCHEDULED", &chat).await;
    h.make_scheduled("scheduled-1").await;
    h.start_run("scheduled-1").await;
    assert_eq!(
        h.finish("scheduled-1").await,
        RunLifecycleState::Completed,
        "{}",
        h.explain().await
    );
    assert_eq!(
        h.say("owner-2", "OWNER-2", &chat).await,
        RunLifecycleState::Completed,
        "{}",
        h.explain().await
    );
    let turns = h.turns();
    // One request for the first run, two for each run that called a tool.
    assert_eq!(turns.len(), 5, "{:?}", h.request_log());
    for (index, pair) in turns.windows(2).enumerate() {
        starts_with_request(&pair[0], &pair[1], &format!("request {}", index + 1));
    }
    let offered = h.offered(0);
    for name in ["ask_user", "show", OUTCOME] {
        assert!(offered.iter().any(|n| n == name), "{name}: {offered:?}");
    }
    let last = turns.last().unwrap()["messages"].to_string();
    assert!(
        last.contains(crate::runs::questions::NOBODY_TO_ASK),
        "{last}"
    );
    assert!(last.contains("not started by a schedule"), "{last}");
    assert_eq!(h.count("select count(*) from pending_questions").await, 0);
    h.close().await;
}
