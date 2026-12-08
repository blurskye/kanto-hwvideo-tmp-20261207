use super::*;
use crate::tui::{editor::Editor, projection::UiIntent};
use crossterm::event::{KeyEvent, KeyModifiers};
use kanto_client::{
    connection::{ClientError, ResourceContext},
    http::HttpConnection,
};
use kanto_contracts::{
    attachments::{Attachment, StoredAttachment},
    bots::Bot,
    configuration::StoredAgent,
    conversations::{
        browse::{ChatCursor, ChatGroup, ChatPage},
        sessions::{StoredChatSummary, StoredProject},
    },
    projects::{ProjectDirectory, ProjectTarget},
    providers::{
        accounts::ProviderAccountView,
        catalog::{
            AccountCatalog, CapabilityStatus, CatalogModelView, ModelCapabilities,
            ModelLifecycleStatus, ModelProtocol, ReasoningCapabilities, ReasoningWireFormat,
        },
        ThinkingVariant,
    },
};

fn session() -> Session {
    Session::new(
        HttpConnection::new("http://localhost:8192", "fixture-token")
            .unwrap()
            .into(),
        ResourceContext {
            runtime_id: "fixture".into(),
            principal_id: "user".into(),
            project_directory_id: Some("project".into()),
        },
    )
}
fn owner(session: &Session) -> RequestOwner {
    RequestOwner::capture(TabId(1), session, 3, 11, 7)
}
fn context() -> PickerContext {
    PickerContext {
        project: Some("project".into()),
        provider_ids: vec!["provider".into(), "offline-provider".into()],
        model: Some(pin()),
        available_commands: ShortcutAction::REQUIRED_APP_ACTIONS.to_vec(),
        ..Default::default()
    }
}
fn key(code: KeyCode) -> Event {
    Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
}
fn project(id: &str, label: &str) -> ProjectDirectory {
    ProjectDirectory {
        id: id.into(),
        label: label.into(),
        path: format!("/runtime/{id}"),
        record_id: None,
    }
}
fn account(id: &str) -> ProviderAccountView {
    ProviderAccountView {
        region: String::new(),
        connection_message: None,
        method: String::new(),
        revision: None,
        operation_id: None,
        id: id.into(),
        provider_id: "provider".into(),
        label: format!("Account {id}"),
        enabled: true,
        credential_present: true,
        claim_required: false,
        signed_in_as: None,
        plan: None,
    }
}
fn model(id: &str, modalities: &[&str]) -> CatalogModelView {
    CatalogModelView {
        family: None,
        id: id.into(),
        label: format!("Model {id}"),
        protocol: ModelProtocol::OpenAiResponses,
        speed_variants: Vec::new(),
        supports_forced_tool_choice: true,
        operations: vec![kanto_contracts::providers::operations::ProviderOperation::Conversation],
        capabilities: ModelCapabilities {
            output_modalities: CapabilityStatus::available(
                modalities.iter().map(|m| (*m).into()).collect(),
            ),
            reasoning: CapabilityStatus::available(ReasoningCapabilities {
                supported: true,
                variants: vec![
                    ThinkingVariant::Default,
                    ThinkingVariant::Low,
                    ThinkingVariant::XHigh,
                ],
                wire_format: CapabilityStatus::available(
                    ReasoningWireFormat::OpenAiResponsesEffort,
                ),
            }),
            ..Default::default()
        },
        selection_notice: None,
        cached_at: 123,
    }
}
fn models(id: &str, revision: i64, models: Vec<CatalogModelView>) -> AccountModels {
    AccountModels {
        account: account(id),
        catalog: Ok(AccountCatalog {
            provider_id: "provider".into(),
            account_id: id.into(),
            revision,
            models,
            usage: None,
        }),
    }
}
pub(in crate::tui) fn scene_models() -> ModelData {
    let mut example = model("opencode-zen/deepseek-v4.1-flash", &["text"]);
    example.label = "DeepSeek V4.1 Flash".into();
    example.capabilities.context_window = CapabilityStatus::available(200_000);
    let mut account = models("a", 2, vec![example]);
    account.account.provider_id = "opencode-zen".into();
    account.account.label = "Work".into();
    account.catalog.as_mut().unwrap().provider_id = "opencode-zen".into();
    ModelData {
        accounts: vec![account],
        errors: Vec::new(),
    }
}

fn pin() -> ModelPin {
    ModelPin {
        provider_id: "provider".into(),
        account_id: "a".into(),
        model_id: "real".into(),
        catalog_revision: 2,
        protocol: ModelProtocol::OpenAiResponses,
    }
}
fn attachment() -> Attachment {
    Attachment {
        file: StoredAttachment {
            id: "actual-file".into(),
            name: "report.txt".into(),
            content_type: "text/plain".into(),
            size: 40,
        },
        project_directory_id: "project".into(),
        chat_id: None,
        sha256: "captured-hash".into(),
        retired: false,
    }
}

struct Fixture {
    palette: Palette,
    session: Session,
}
impl Default for Fixture {
    fn default() -> Self {
        Self {
            palette: Palette::default(),
            session: session(),
        }
    }
}
impl std::ops::Deref for Fixture {
    type Target = Palette;
    fn deref(&self) -> &Palette {
        &self.palette
    }
}
impl std::ops::DerefMut for Fixture {
    fn deref_mut(&mut self) -> &mut Palette {
        &mut self.palette
    }
}
impl Fixture {
    fn open(&mut self, scope: impl Into<PickerScope>) -> Option<PickerRequest> {
        self.scoped(scope, context())
    }
    fn scoped(
        &mut self,
        scope: impl Into<PickerScope>,
        context: PickerContext,
    ) -> Option<PickerRequest> {
        self.palette
            .open(scope.into(), owner(&self.session), context)
    }
    fn event(&mut self, event: Event) -> PaletteInput {
        self.palette
            .handle_event(&event, TabId(1), &self.session, 3, 7)
    }
    fn key(&mut self, code: KeyCode) -> PaletteInput {
        self.event(key(code))
    }
    fn paste(&mut self, text: &str) -> PaletteInput {
        self.event(Event::Paste(text.into()))
    }
    fn reply(
        &mut self,
        ticket: PickerTicket,
        result: Result<PickerData, kanto_client::connection::ClientError>,
    ) -> bool {
        self.palette.apply(
            PickerReply { ticket, result },
            TabId(1),
            &self.session,
            3,
            7,
        )
    }
    fn load(&mut self, request: PickerRequest, data: PickerData) -> bool {
        self.reply(request.ticket, Ok(data))
    }
    fn take(&mut self, pick: CapturedPick) -> Option<PaletteAction> {
        self.palette
            .take_pick(pick, TabId(1), &self.session, 3, 7)
            .map(|pick| pick.action)
    }
    fn choose(&mut self) -> Option<PaletteAction> {
        let result = self.key(KeyCode::Enter);
        result.pick.and_then(|pick| self.take(pick))
    }
    fn slash(&mut self, token: &str, revision: u64) {
        self.palette
            .open_slash(owner(&self.session), context(), token, revision);
    }
    fn projects(&mut self) {
        let request = self.open(PickerKind::Projects).unwrap();
        assert!(self.load(
            request,
            PickerData::Projects(vec![project("alpha", "Alpha"), project("beta", "Beta")])
        ));
    }
    fn click(&mut self, stamp: &PaletteStamp, row: usize) -> PaletteInput {
        self.palette
            .click_row(stamp, row, TabId(1), &self.session, 3, 7)
    }
}

#[test]
fn saved_query_captures_the_composer_project_not_the_attachment_project() {
    let session = session();
    let mut palette = Palette::default();
    let request = palette
        .open(
            PickerKind::Attachments.into(),
            owner(&session),
            PickerContext {
                project: Some("chat-project".into()),
                ..context()
            },
        )
        .unwrap();
    assert!(
        matches!(request.query, PickerQuery::Attachments { ref project, .. } if project == "chat-project")
    );
    assert_eq!(request.ticket.project.as_deref(), Some("chat-project"));
    let mut saved = attachment();
    saved.project_directory_id = "chat-project".into();
    assert!(palette.apply(
        PickerReply {
            ticket: request.ticket,
            result: Ok(PickerData::Attachments(vec![saved]))
        },
        TabId(1),
        &session,
        3,
        7
    ));
}

#[test]
fn access_picker_uses_approved_labels_and_details_without_changing_the_pick() {
    use crate::tui::{
        projection::{ShellGeometry, ShellMode},
        views::shell,
    };
    use kanto_contracts::runs::access::AccessScope;
    use ratatui::{backend::TestBackend, Terminal};
    for (width, height) in [(80, 24), (160, 48)] {
        for no_color in [false, true] {
            let mut ui = Fixture::default();
            ui.open(PickerKind::Access);
            for (label, detail) in [
                ("Read only", "Reads files. Changes nothing"),
                ("Workspace write", "Asks outside the project"),
                ("Auto-review", "Reviewed"),
                ("Full access", "Never asks"),
            ] {
                let rows = ui.rows();
                let projection = ui.projection(&rows).unwrap();
                assert_eq!(rows[projection.selected].label, label);
                assert_eq!(rows[projection.selected].detail, detail);
                let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
                terminal
                    .draw(|frame| {
                        let area = ShellGeometry::calculate(frame.area(), ShellMode::Home).overlay;
                        shell::draw_overlay(frame, area, &projection, no_color);
                    })
                    .unwrap();
                let text = terminal
                    .backend()
                    .buffer()
                    .content
                    .chunks(width as usize)
                    .map(|line| line.iter().map(|cell| cell.symbol()).collect::<String>())
                    .collect::<Vec<_>>()
                    .join("\n");
                assert!(text.contains(label) && text.contains(detail), "{text}");
                println!("Access picker {label} {width}x{height} NO_COLOR={no_color}\n{text}");
                if label != "Full access" {
                    ui.key(KeyCode::Down);
                }
            }
            assert_eq!(
                ui.choose(),
                Some(PaletteAction::SelectAccess(crate::access::NextRunAccess {
                    chat_id: 7,
                    requested: Some(AccessScope::FullAccess),
                }))
            );
        }
    }
}

#[test]
fn composer_project_choices_render_at_both_terminal_sizes_including_no_color() {
    use crate::tui::{
        projection::{ShellGeometry, ShellMode},
        views::shell,
    };
    use ratatui::{backend::TestBackend, Terminal};
    for (width, height) in [(80, 24), (160, 48)] {
        for no_color in [false, true] {
            let mut ui = Fixture::default();
            ui.projects();
            for detail in ["", "/runtime/alpha", "/runtime/beta"] {
                let rows = ui.rows();
                let projection = ui.projection(&rows).unwrap();
                let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
                terminal
                    .draw(|frame| {
                        let area = ShellGeometry::calculate(frame.area(), ShellMode::Home).overlay;
                        shell::draw_overlay(frame, area, &projection, no_color);
                    })
                    .unwrap();
                let text: String = terminal
                    .backend()
                    .buffer()
                    .content
                    .iter()
                    .map(|cell| cell.symbol())
                    .collect();
                for label in ["Let the agent pick", "Alpha", "Beta", detail] {
                    assert!(text.contains(label), "{width}×{height}: {label}");
                }
                ui.key(KeyCode::Down);
            }
        }
    }
}

#[test]
fn filtered_enter_selects_the_actual_project_not_the_unfiltered_index() {
    let mut ui = Fixture::default();
    ui.projects();
    ui.paste("bEtA");
    let rows = ui.rows();
    assert_eq!(ui.projection(&rows).unwrap().query, "bEtA");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].label, "Beta");
    let result = ui.key(KeyCode::Enter);
    assert!(!result.closed && result.consumed);
    let pick = result.pick.unwrap();
    assert_eq!(pick.ticket.owner.source_chat, 7);
    assert_eq!(pick.ticket.owner.session.context(), ui.session.context());
    assert_eq!(
        ui.take(pick),
        Some(PaletteAction::SelectProject(ProjectTarget::Registered(
            "beta".into()
        )))
    );
}

#[test]
fn opening_canceling_and_selecting_never_replaces_the_draft_or_its_undo() {
    let mut editor = Editor::default();
    editor.insert("kept 👩‍💻");
    editor.insert(" draft");
    editor.left();
    let address = &editor as *const Editor;
    let cursor = editor.cursor_byte();
    let revision = editor.revision();
    let mut ui = Fixture::default();
    for _ in 0..8 {
        ui.open(PickerKind::Commands);
        ui.paste("model");
        ui.key(KeyCode::Down);
        assert!(ui.key(KeyCode::Esc).closed);
    }
    ui.open(PickerKind::Access);
    ui.key(KeyCode::Down);
    assert!(matches!(ui.choose(), Some(PaletteAction::SelectAccess(_))));
    assert_eq!(&editor as *const Editor, address);
    assert_eq!(editor.cursor_byte(), cursor);
    assert_eq!(editor.revision(), revision);
    assert_eq!(editor.text(), "kept 👩‍💻 draft");
    editor.undo();
    assert_eq!(editor.text(), "kept 👩‍💻");
    editor.redo();
    assert_eq!(editor.text(), "kept 👩‍💻 draft");
}

#[test]
fn drawing_a_pending_section_reread_preserves_its_actual_selection_until_rows_arrive() {
    let mut ui = Fixture::default();
    ui.projects();
    ui.key(KeyCode::End);
    let request = ui.open(PickerKind::Projects).unwrap();
    for rows in [17, 2, 1, 17] {
        ui.set_visible_rows(rows);
    }
    assert!(
        ui.rows().is_empty(),
        "a pending fresh read must not display an old catalog"
    );
    assert!(ui.load(
        request,
        PickerData::Projects(vec![project("alpha", "Alpha"), project("beta", "Beta")])
    ));
    let rows = ui.rows();
    assert_eq!(rows[ui.projection(&rows).unwrap().selected].label, "Beta");
    assert_eq!(
        ui.choose(),
        Some(PaletteAction::SelectProject(ProjectTarget::Registered(
            "beta".into()
        )))
    );
}

#[test]
fn tiny_visible_window_scrolls_to_real_selection_and_empty_search_is_safe() {
    let mut ui = Fixture::default();
    let request = ui.open(PickerKind::Projects).unwrap();
    let projects = (0..30)
        .map(|id| project(&format!("p{id}"), &format!("Project {id}")))
        .collect();
    assert!(ui.load(request, PickerData::Projects(projects)));
    ui.set_visible_rows(0);
    ui.key(KeyCode::End);
    let rows = ui.rows();
    let projection = ui.projection(&rows).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(projection.selected, 0);
    assert_eq!(rows[0].label, "Project 29");
    assert_eq!(projection.count, Some((31, 31)));
    ui.set_visible_rows(3);
    ui.key(KeyCode::PageUp);
    let rows = ui.rows();
    assert!(ui.projection(&rows).unwrap().selected < rows.len());
    ui.paste("no such project");
    assert!(ui.choose().is_none());
    let rows = ui.rows();
    assert!(rows.is_empty());
    assert_eq!(ui.projection(&rows).unwrap().count, Some((0, 31)));
    ui.key(KeyCode::Down);
    assert_eq!(ui.choose(), Some(PaletteAction::OpenFolder));
}

#[test]
fn overlay_esc_and_control_c_have_focus_priority_over_stop_or_draft_clear() {
    for event in [
        key(KeyCode::Esc),
        Event::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
    ] {
        let mut ui = Fixture::default();
        ui.open(PickerKind::Access);
        let result = ui.event(event);
        assert!(result.consumed && result.closed);
        assert!(result.pick.is_none());
        assert!(!ui.is_open());
    }
}

#[test]
fn real_chat_server_search_keeps_body_matches_and_replaces_bounded_pages() {
    let mut ui = Fixture::default();
    let old = ui.open(PickerKind::Chats).unwrap();
    let current = ui.paste("body match").request.unwrap();
    assert!(
        matches!(&current.query, PickerQuery::Chats(request) if request.query == "body match" && request.limit == 10)
    );
    assert!(!ui.load(old, PickerData::Chats(ChatPage::default())));
    let cursor = ChatCursor {
        bucket: 0,
        position: 0,
        updated_at: "today".into(),
        id: 9,
        revision: 2,
    };
    assert!(ui.load(
        current,
        PickerData::Chats(ChatPage {
            project_count: None,
            solo_threads: Vec::new(),
            chats: vec![StoredChatSummary {
                started_by: None,
                running_since: None,
                queued: false,
                unread: 0,
                order: None,
                id: 9,
                title: "Title does not contain query".into(),
                updated_at: "today".into(),
                seen_through: None,
                last_message_id: None,
                project_id: None,
                bot_ids: Vec::new(),
                limited: false,
                resets_at: None,
                stop: None,
            }],
            next: Some(cursor.clone()),
            revision: 2,
        })
    ));
    assert_eq!(
        ui.rows().len(),
        1,
        "server body matches must not be locally filtered away"
    );
    let next = ui.key(KeyCode::Tab).request.unwrap();
    assert!(
        matches!(&next.query, PickerQuery::Chats(request) if request.after.as_ref() == Some(&cursor))
    );
    assert!(
        ui.rows().is_empty(),
        "bounded page replaces previous results while loading"
    );
    assert!(ui.load(
        next,
        PickerData::Chats(ChatPage {
            project_count: None,
            solo_threads: Vec::new(),
            chats: vec![StoredChatSummary {
                started_by: None,
                running_since: None,
                queued: false,
                unread: 0,
                order: None,
                id: 10,
                title: "Next page".into(),
                updated_at: "now".into(),
                seen_through: None,
                last_message_id: None,
                project_id: None,
                bot_ids: Vec::new(),
                limited: false,
                resets_at: None,
                stop: None,
            }],
            next: None,
            revision: 2,
        })
    ));
    assert_eq!(ui.rows()[0].label, "Next page");
    assert_eq!(
        ui.choose(),
        Some(PaletteAction::Intent(UiIntent::OpenChat(10)))
    );
}

#[test]
fn stale_a_b_a_and_errors_are_ignored_before_any_visible_state_mutation() {
    for error in [false, true] {
        let mut ui = Fixture::default();
        let stale = ui.open(PickerKind::Projects).unwrap();
        let original = ui.session.context().clone();
        ui.session = Session::new(
            ui.session.connection().clone(),
            ResourceContext {
                runtime_id: "other".into(),
                ..original.clone()
            },
        );
        ui.open(PickerKind::Projects);
        ui.session = Session::new(ui.session.connection().clone(), original);
        let fresh = ui.open(PickerKind::Projects).unwrap();
        let before = ui.hint.clone();
        let result = if error {
            Err(kanto_client::connection::ClientError::Offline)
        } else {
            Ok(PickerData::Projects(vec![project(
                "private",
                "Old private result",
            )]))
        };
        assert!(!ui.reply(stale.ticket, result));
        assert_eq!(ui.hint, before);
        assert!(ui.rows().is_empty());
        assert!(ui.load(
            fresh,
            PickerData::Projects(vec![project("current", "Current")])
        ));
    }
}

#[test]
fn closed_reopened_queries_and_queued_picks_cannot_apply_to_the_new_overlay() {
    let mut ui = Fixture::default();
    let old = ui.open(PickerKind::Projects).unwrap();
    ui.close();
    let fresh = ui.open(PickerKind::Projects).unwrap();
    assert!(!ui.load(old, PickerData::Projects(vec![project("old", "Old")])));
    assert!(ui.load(fresh, PickerData::Projects(vec![project("real", "Real")])));
    let pick = ui.key(KeyCode::Enter).pick.unwrap();
    ui.open(PickerKind::Access);
    assert!(ui.take(pick).is_none());
}

#[test]
fn result_and_pick_reject_different_originating_tab_chat_or_selection_generation() {
    for (tab, selection, chat) in [(TabId(2), 3, 7), (TabId(1), 4, 7), (TabId(1), 3, 8)] {
        let mut ui = Fixture::default();
        let request = ui.open(PickerKind::Projects).unwrap();
        assert!(!ui.palette.apply(
            PickerReply {
                ticket: request.ticket.clone(),
                result: Err(kanto_client::connection::ClientError::Offline)
            },
            tab,
            &ui.session,
            selection,
            chat
        ));
        assert!(ui.load(request, PickerData::Projects(vec![project("p", "Project")])));
        let pick = ui.key(KeyCode::Enter).pick.unwrap();
        assert!(ui
            .palette
            .take_pick(pick, tab, &ui.session, selection, chat)
            .is_none());
    }
}

#[test]
fn provider_account_catalog_and_model_identity_are_never_silently_substituted() {
    let mut ui = Fixture::default();
    let request = ui.open(PickerKind::Models).unwrap();
    assert!(ui.load(
        request,
        PickerData::Models(ModelData {
            accounts: vec![
                models("b", 8, vec![model("same", &["text"])]),
                models(
                    "a",
                    3,
                    vec![model("same", &["text"]), model("decision", &["decision"])]
                )
            ],
            errors: Vec::new(),
        })
    ));
    assert_eq!(ui.rows().len(), 2, "decision-only catalog item is excluded");
    ui.paste("Account b same");
    assert_eq!(ui.rows().len(), 1);
    assert_eq!(
        ui.choose(),
        Some(PaletteAction::SelectModel(ModelPin {
            provider_id: "provider".into(),
            account_id: "b".into(),
            model_id: "same".into(),
            catalog_revision: 8,
            protocol: ModelProtocol::OpenAiResponses,
        }))
    );
}

#[test]
fn unavailable_accounts_models_and_unknown_capabilities_have_honest_reasons() {
    let mut ui = Fixture::default();
    let request = ui.open(PickerKind::Models).unwrap();
    let mut unknown = model("unknown", &["text"]);
    unknown.capabilities.output_modalities = CapabilityStatus::Unavailable;
    let mut retired = model("retired", &["text"]);
    retired.capabilities.lifecycle_status =
        CapabilityStatus::available(ModelLifecycleStatus::Retired);
    assert!(ui.load(
        request,
        PickerData::Models(ModelData {
            accounts: vec![models("a", 2, vec![unknown, retired])],
            errors: vec![(
                "offline-provider".into(),
                kanto_client::connection::ClientError::Offline
            )],
        })
    ));
    assert!(ui.rows().iter().all(|row| !row.available));
    assert!(ui.choose().is_none());
    assert_eq!(ui.rows().len(), 2, "no discovery-failure row");
    assert!(!ui.hint.contains(&ClientError::Offline.to_string()));
}

#[test]
fn model_read_failures_keep_choices_unselectable_and_retry_once() {
    for failure in 0..3 {
        let mut ui = Fixture::default();
        let request = ui.open(PickerKind::Models).unwrap();
        let ticket = request.ticket.clone();
        assert!(ui.load(
            request,
            PickerData::Models(ModelData {
                accounts: vec![models("a", 2, vec![model("real", &["text"])])],
                errors: Vec::new(),
            })
        ));
        let mut data = ModelData::default();
        if failure == 1 {
            data.errors.push(("provider".into(), ClientError::Offline));
        } else {
            let mut account = models("a", 2, Vec::new());
            account.catalog = Err(ClientError::Offline);
            data.accounts.push(account);
        }
        let result = if failure == 0 {
            Err(ClientError::Offline)
        } else {
            Ok(PickerData::Models(data))
        };
        assert!(ui.reply(ticket, result));
        assert_eq!(ui.rows().len(), 1);
        assert!(!ui.rows()[0].available);
        assert!(ui.choose().is_none());
        assert!(ui.status().is_empty());
        let retry = ui.take_read_retry().unwrap();
        assert!(ui.reply(retry.ticket.clone(), Err(ClientError::Offline)));
        assert!(ui.take_read_retry().is_none());
        assert_eq!(ui.rows().len(), 1);
        assert!(ui.load(
            retry,
            PickerData::Models(ModelData {
                accounts: vec![models("a", 9, vec![model("real", &["text"])])],
                errors: Vec::new(),
            })
        ));
        assert!(
            matches!(ui.choose(), Some(PaletteAction::SelectModel(pin)) if pin.catalog_revision == 9)
        );
    }
}

#[test]
fn effort_uses_exact_capability_variants_and_never_saves_an_unknown_default() {
    let mut ui = Fixture::default();
    let request = ui
        .scoped(
            PickerKind::Effort,
            PickerContext {
                model: Some(pin()),
                ..context()
            },
        )
        .unwrap();
    assert!(ui.load(
        request,
        PickerData::Effort {
            pin: pin(),
            data: models("a", 2, vec![model("real", &["text"])])
        }
    ));
    assert_eq!(
        ui.rows().iter().map(|row| row.label).collect::<Vec<_>>(),
        vec!["Low", "XHigh"]
    );
    assert!(ui.rows().iter().all(|row| row.detail == "Model real"));
    ui.key(KeyCode::Down);
    assert_eq!(
        ui.choose(),
        Some(PaletteAction::SelectEffort {
            model: pin(),
            effort: ThinkingVariant::XHigh
        })
    );
}

#[test]
fn changed_catalog_missing_model_or_missing_reasoning_wire_is_not_a_generic_carousel() {
    for mode in 0..3 {
        let mut ui = Fixture::default();
        let request = ui
            .scoped(
                PickerKind::Effort,
                PickerContext {
                    model: Some(pin()),
                    ..context()
                },
            )
            .unwrap();
        let mut discovered = vec![model("real", &["text"])];
        if mode == 1 {
            discovered.clear();
        }
        if mode == 2 {
            if let CapabilityStatus::Available { value } = &mut discovered[0].capabilities.reasoning
            {
                value.wire_format = CapabilityStatus::Unavailable;
            }
        }
        assert!(ui.load(
            request,
            PickerData::Effort {
                pin: pin(),
                data: models("a", if mode == 0 { 3 } else { 2 }, discovered)
            }
        ));
        assert!(ui.rows().iter().all(|row| !row.available));
        assert!(ui.choose().is_none());
    }
}

#[test]
fn backend_agent_and_bot_rows_are_distinct_real_identities_not_fixture_labels() {
    let mut ui = Fixture::default();
    let mut agent: StoredAgent = serde_json::from_value(serde_json::json!({
        "id":"actual-agent", "name":"Runtime profile", "is_main_agent":false, "is_subagent":true,
        "description":"Worker only", "icon":"", "provider":"provider", "model":"real", "default_thinking_variant":"Low", "prompt":"private"
    })).unwrap();
    let request = ui.open(PickerKind::Agents).unwrap();
    assert!(ui.load(request, PickerData::Agents(vec![agent.clone()])));
    assert!(!ui.rows()[0].available);
    assert!(ui.choose().is_none());
    agent.is_main_agent = true;
    let request = ui.open(PickerKind::Agents).unwrap();
    assert!(ui.load(request, PickerData::Agents(vec![agent])));
    assert_eq!(
        ui.choose(),
        Some(PaletteAction::SelectAgent("actual-agent".into()))
    );
    let request = ui.open(PickerScope::Bots).unwrap();
    assert!(ui.load(
        request,
        PickerData::Bots(vec![Bot {
            id: "actual-bot".into(),
            name: "Saved teammate".into(),
            icon: "".into(),
            avatar_seed: String::new(),
            instructions: "private".into(),
            agent_id: "actual-agent".into(),
            model_selection: None,
            provider: "provider".into(),
            model: "real".into(),
            thinking_variant: "Low".into(),
            engine: Default::default(),
            ask_first: vec![kanto_contracts::bots::BotScope::Commands],
            tag: None,
            browser: false,
            secrets: Vec::new(),

            projects: Default::default(),
            memory: kanto_contracts::memory::MemoryLayers::bot_default(),
            revision: 1,
            created_at: 123,
        }])
    ));
    assert_eq!(
        ui.choose(),
        Some(PaletteAction::OpenBot("actual-bot".into()))
    );
}

#[test]
fn attachment_pick_retains_project_and_upload_provenance_without_inventing_claims() {
    let mut ui = Fixture::default();
    let mut retired = attachment();
    retired.file.id = "retired".into();
    retired.retired = true;
    let mut other = attachment();
    other.file.id = "other-chat".into();
    other.chat_id = Some(99);
    let request = ui.open(PickerKind::Attachments).unwrap();
    assert!(ui.load(
        request,
        PickerData::Attachments(vec![attachment(), retired, other])
    ));
    let rows = ui.rows();
    assert!(!rows[0].available, "upload must not be fabricated");
    assert!(rows[1].available);
    assert!(!rows[2].available, "retired content is unavailable");
    assert!(
        rows[3].available,
        "another upload chat is provenance, not a grant restriction"
    );
    assert!(rows[3].detail.contains("uploaded in chat 99"));
    ui.key(KeyCode::Down);
    assert_eq!(ui.choose(), Some(PaletteAction::Attach(attachment())));
}

#[test]
fn errors_and_wrong_data_types_do_not_become_empty_success() {
    let mut ui = Fixture::default();
    let request = ui.open(PickerKind::Projects).unwrap();
    assert!(ui.reply(
        request.ticket,
        Err(kanto_client::connection::ClientError::Forbidden)
    ));
    assert_eq!(
        ui.projection(&[]).unwrap().action_error,
        Some(PROJECT_LOAD_FAILED)
    );
    let request = ui.paste("garden").request.unwrap();
    assert!(ui.load(request, PickerData::Agents(Vec::new())));
    assert_eq!(
        ui.projection(&[]).unwrap().action_error,
        Some(PROJECT_LOAD_FAILED)
    );
    let request = ui.open(PickerKind::Models).unwrap();
    // The client refuses misbound catalogs before the picker receives them.
    let mut wrong = models("a", 2, vec![model("real", &["text"])]);
    wrong.catalog = Err(ClientError::InvalidResponse);
    assert!(ui.load(
        request,
        PickerData::Models(ModelData {
            accounts: vec![wrong],
            errors: Vec::new()
        })
    ));
    assert!(ui.rows().is_empty());
    assert!(ui.status().is_empty());
    assert!(ui.choose().is_none());
}

#[test]
fn search_is_bounded_grapheme_aware_independent_and_cleared_on_new_principal() {
    let mut ui = Fixture::default();
    ui.open(PickerKind::Commands);
    ui.paste("界e\u{301}👩‍💻");
    ui.key(KeyCode::Backspace);
    assert_eq!(ui.state().unwrap().query, "界e\u{301}");
    ui.close();
    ui.open(PickerKind::Access);
    assert_eq!(ui.state().unwrap().query, "");
    ui.close();
    ui.open(PickerKind::Commands);
    assert_eq!(ui.state().unwrap().query, "界e\u{301}");
    ui.paste(&"界".repeat(500));
    assert!(ui.state().unwrap().query.len() <= QUERY_BYTES);
    ui.session = Session::new(
        ui.session.connection().clone(),
        ResourceContext {
            principal_id: "other".into(),
            ..ui.session.context().clone()
        },
    );
    ui.open(PickerKind::Commands);
    assert_eq!(ui.state().unwrap().query, "");
}

#[test]
fn slash_suggestions_keep_the_draft_until_a_pick_is_taken() {
    let mut ui = Fixture::default();
    let mut editor = Editor::default();
    editor.insert("/m");
    ui.slash(editor.text(), editor.revision());
    assert!(ui
        .rows()
        .iter()
        .any(|row| row.label == "/models" && row.trailing == "F4"));
    assert_eq!(editor.text(), "/m");
    editor.set("/pl");
    ui.slash(editor.text(), editor.revision());
    let pick = ui.key(KeyCode::Tab).pick.unwrap();
    assert!(matches!(
        ui.take(pick),
        Some(PaletteAction::CompleteSlash { name: "/plan", .. })
    ));
    assert_eq!(editor.text(), "/pl");
}

#[test]
fn navigation_project_pick_browses_real_chat_group_without_changing_project_selection() {
    let mut ui = Fixture::default();
    let request = ui
        .scoped(
            PickerKind::Projects,
            PickerContext {
                navigation: true,
                ..context()
            },
        )
        .unwrap();
    assert!(matches!(&request.query, PickerQuery::ProjectRecords));
    assert!(ui.load(
        request,
        PickerData::ProjectRecords(vec![StoredProject {
            made_by: None,
            id: 51,
            title: "Actual project".into(),
            location: Some("/runtime/project".into())
        }])
    ));
    ui.key(KeyCode::Home);
    assert_eq!(
        ui.choose(),
        Some(PaletteAction::BrowseChats(ChatGroup::Project(51)))
    );
    assert_eq!(
        ui.session.context().project_directory_id.as_deref(),
        Some("project")
    );
}

#[test]
fn group_queries_are_independent_and_ephemeral_query_retention_is_bounded() {
    let mut ui = Fixture::default();
    let scoped = PickerContext {
        chat_group: ChatGroup::Project(51),
        ..context()
    };
    ui.scoped(PickerKind::Chats, scoped.clone());
    ui.paste("project query");
    ui.open(PickerKind::Chats);
    assert_eq!(ui.state().unwrap().query, "");
    ui.paste("all query");
    ui.scoped(PickerKind::Chats, scoped);
    assert_eq!(ui.state().unwrap().query, "project query");
    for id in 100..140 {
        ui.scoped(
            PickerKind::Chats,
            PickerContext {
                chat_group: ChatGroup::Project(id),
                ..context()
            },
        );
    }
    assert_eq!(ui.searches.len(), SEARCH_SCOPES);
}

#[test]
fn saved_attachment_next_page_uses_actual_after_id_without_unbounded_append() {
    let mut ui = Fixture::default();
    let request = ui.open(PickerKind::Attachments).unwrap();
    let mut saved = attachment();
    saved.file.id = "last-id".into();
    assert!(ui.load(request, PickerData::Attachments(vec![saved])));
    let next = ui.key(KeyCode::Tab).request.unwrap();
    assert!(
        matches!(&next.query, PickerQuery::Attachments { project, after } if project == "project" && after.as_deref() == Some("last-id"))
    );
    assert!(ui.rows().is_empty());
    assert!(ui.load(next, PickerData::Attachments(Vec::new())));
    assert_eq!(
        ui.rows().len(),
        1,
        "only honest upload guidance remains at EOF"
    );
    assert!(ui.key(KeyCode::Tab).request.is_none());
}

#[test]
fn painted_click_uses_filtered_rows_and_rejects_new_query_selection_or_owner() {
    let mut ui = Fixture::default();
    ui.projects();
    let stale = ui.stamp().unwrap();
    ui.paste("Beta");
    assert!(ui.click(&stale, 0).pick.is_none());
    let stamp = ui.stamp().unwrap();
    for (tab, selection, chat) in [(TabId(2), 3, 7), (TabId(1), 4, 7), (TabId(1), 3, 8)] {
        assert!(ui
            .palette
            .click_row(&stamp, 0, tab, &ui.session, selection, chat)
            .pick
            .is_none());
    }
    assert!(
        ui.click(&stamp, 1).pick.is_none(),
        "no invisible row fallback"
    );
    let pick = ui.click(&stamp, 0).pick.unwrap();
    assert_eq!(
        ui.take(pick),
        Some(PaletteAction::SelectProject(ProjectTarget::Registered(
            "beta".into()
        )))
    );
}

#[test]
fn query_change_while_navigation_catalog_loads_recaptures_once_and_rejects_old_reply() {
    let mut ui = Fixture::default();
    let old = ui
        .scoped(
            PickerKind::Projects,
            PickerContext {
                navigation: true,
                ..context()
            },
        )
        .unwrap();
    let current = ui.paste("Alpha").request.unwrap();
    assert!(matches!(&current.query, PickerQuery::ProjectRecords));
    assert!(!ui.load(old, PickerData::ProjectRecords(Vec::new())));
    assert!(ui.load(
        current,
        PickerData::ProjectRecords(vec![StoredProject {
            made_by: None,
            id: 51,
            title: "Alpha".into(),
            location: None
        }])
    ));
    assert_eq!(ui.rows().len(), 1);
    let stamp = ui.stamp().unwrap();
    ui.key(KeyCode::Down);
    assert!(ui.click(&stamp, 0).pick.is_none());
    assert!(
        ui.paste(" missing").request.is_none(),
        "loaded catalogs filter without an automatic read loop"
    );
    assert!(ui.rows().is_empty());
}

#[test]
fn slash_sidebar_is_discoverable_with_its_key() {
    let mut ui = Fixture::default();
    ui.slash("/sidebar", 12);
    assert_eq!(ui.rows()[0].label, "/sidebar");
    assert_eq!(ui.rows()[0].trailing, "Ctrl+B");
    assert_eq!(
        ui.choose(),
        Some(PaletteAction::CompleteSlash {
            name: "/sidebar",
            source_revision: 12
        })
    );
}

#[test]
fn command_catalog_has_only_real_contextual_actions_and_searchable_metadata() {
    for running in [false, true] {
        let rows = catalog::command_choices(&PickerContext {
            run_active: running,
            ..context()
        });
        assert!(rows.iter().all(|row| row.action.is_some()));
        assert!(!rows
            .iter()
            .any(|row| matches!(row.label.as_str(), "Close" | "All commands")));
        assert_eq!(
            rows.iter().any(|row| row.label == "Stop generating"),
            running
        );
        let settings = rows.iter().find(|row| row.label == "Settings").unwrap();
        assert_eq!(
            settings.action,
            Some(PaletteAction::Shortcut(ShortcutAction::OpenSettings))
        );
        for word in ["settings", "navigation", "open", "app.settings.open"] {
            assert!(settings.search.contains(word));
        }
        assert!(rows.iter().all(|row| row.label != "Model options"));
    }
    assert!(catalog::command_choices(&PickerContext::default())
        .iter()
        .all(|row| !matches!(row.label.as_str(), "Settings" | "Model options")));
    let rows = catalog::slash_choices(
        &PickerContext {
            available_commands: vec![ShortcutAction::ToggleSidebar],
            ..PickerContext::default()
        },
        12,
    );
    assert!(rows.iter().all(|row| row.action.is_some()));
    assert!(!rows.iter().any(|row| row.label == "/models"));
    assert!(rows
        .iter()
        .any(|row| row.label == "/sidebar" && row.trailing == "Ctrl+B"));
    let mut app = crate::tui::TuiApp::new(crate::tui::TuiState {
        connection: session(),
        runtime: None,
        no_color: false,
        access: None,
        codemode: kanto_contracts::configuration::Codemode::Only,
    });
    app.handle_event(Event::Key(KeyEvent::new(
        KeyCode::F(23),
        KeyModifiers::NONE,
    )))
    .unwrap();
    assert_eq!(app.selected().transcript.status, "idle");
}

#[test]
fn shortcut_reference_filters_metadata_without_dispatching_or_marking_rows_unavailable() {
    let mut ui = Fixture::default();
    ui.open(PickerScope::Shortcuts);
    for query in [
        "Choose Main agent",
        "enabled Main",
        "Runtime mainAgent",
        "app.runtime.mainAgent.select",
    ] {
        while !ui.state().unwrap().query.is_empty() {
            ui.key(KeyCode::Backspace);
        }
        ui.paste(query);
        assert_eq!(ui.rows().len(), 1);
        assert_eq!(ui.rows()[0].label, "Choose Main agent");
        assert!(ui.rows()[0].available);
        assert!(ui.choose().is_none());
        assert!(ui.palette.is_open());
        assert!(ui.hint.is_empty());
    }
}

#[test]
fn settings_and_help_prefixes_offer_and_complete_the_supported_commands() {
    let mut ui = Fixture::default();
    for (prefix, name) in [("/sett", "/settings"), ("/he", "/help")] {
        let mut editor = Editor::default();
        editor.insert(prefix);
        ui.slash(prefix, editor.revision());
        assert!(ui.rows().iter().any(|row| row.label == name));
        let Some(PaletteAction::CompleteSlash {
            name: picked,
            source_revision,
        }) = ui.choose()
        else {
            panic!()
        };
        assert!(crate::tui::prompt::complete_slash(
            &mut editor,
            picked,
            source_revision
        ));
        assert_eq!(editor.text(), format!("{name} "));
    }
}

#[test]
fn slash_footer_distinguishes_selecting_from_running() {
    for (query, enter_hint) in [("/plan", "Enter select"), ("/goal", "Enter run")] {
        let mut ui = Fixture::default();
        ui.slash(query, 1);
        let rows = ui.rows();
        let popup = ui.projection(&rows).unwrap();
        assert_eq!(rows[popup.selected].label, query);
        assert_eq!(
            popup
                .hints
                .iter()
                .find(|(hint, _)| hint.starts_with("Enter ")),
            Some(&(enter_hint, 0))
        );
    }
}

#[test]
fn commands_open_with_an_empty_search_after_slash_suggestions() {
    let mut ui = Fixture::default();
    ui.slash("/", 1);
    ui.key(KeyCode::Esc);
    ui.open(PickerKind::Commands);
    assert_eq!(ui.state().unwrap().query, "");
    assert!(ui.rows().len() > 3);
}

#[test]
fn model_group_keys_wrap_tabs_bound_arrows_and_leave_other_pickers_alone() {
    let mut ui = Fixture::default();
    let disabled = AccountModels {
        account: ProviderAccountView {
            provider_id: "z-provider".into(),
            enabled: false,
            ..account("b")
        },
        catalog: Err(ClientError::Forbidden),
    };
    let request = ui
        .scoped(
            PickerKind::Models,
            PickerContext {
                provider_ids: vec!["provider".into(), "z-provider".into()],
                ..context()
            },
        )
        .unwrap();
    assert!(ui.load(
        request,
        PickerData::Models(ModelData {
            accounts: vec![models("a", 2, vec![model("real", &["text"])]), disabled],
            errors: Vec::new(),
        })
    ));
    ui.key(KeyCode::Left);
    assert_eq!(ui.state().unwrap().provider, None, "Favorites is first");
    ui.key(KeyCode::Left);
    assert_eq!(ui.state().unwrap().provider, None, "left edge is bounded");
    ui.key(KeyCode::Right);
    ui.key(KeyCode::Right);
    assert_eq!(ui.state().unwrap().provider.as_deref(), Some("z-provider"));
    ui.key(KeyCode::Right);
    assert_eq!(ui.rows().len(), 1);
    ui.key(KeyCode::Tab);
    assert_eq!(ui.state().unwrap().provider, None, "Tab wraps to Favorites");
    ui.event(Event::Key(KeyEvent::new(KeyCode::Tab, KeyModifiers::SHIFT)));
    assert_eq!(ui.state().unwrap().provider.as_deref(), Some("z-provider"));
    ui.key(KeyCode::BackTab);
    ui.key(KeyCode::Right);
    ui.paste("real");
    let stamp = ui.stamp().unwrap();
    ui.key(KeyCode::Right);
    assert_eq!(ui.state().unwrap().query, "real");
    assert_eq!(ui.rows().len(), 1, "search spans providers");
    ui.key(KeyCode::Tab);
    assert_eq!(ui.state().unwrap().query, "");
    assert!(!ui.matches_stamp(&stamp, TabId(1), &ui.session, 3, 7));
    ui.key(KeyCode::Right);
    ui.key(KeyCode::Right);
    ui.key(KeyCode::Home);
    ui.key(KeyCode::End);
    assert!(
        ui.key(KeyCode::Enter).pick.is_none(),
        "offline account cannot be picked"
    );
    assert!(ui.key(KeyCode::Esc).closed);

    for kind in [
        PickerKind::Commands,
        PickerKind::Chats,
        PickerKind::Projects,
        PickerKind::Agents,
        PickerKind::Effort,
        PickerKind::Access,
        PickerKind::Attachments,
        PickerKind::Machines,
    ] {
        ui.open(kind);
        for code in [
            KeyCode::Tab,
            KeyCode::BackTab,
            KeyCode::Left,
            KeyCode::Right,
        ] {
            assert!(ui.key(code).pick.is_none());
            assert!(ui.state().unwrap().provider.is_none());
        }
        assert!(ui
            .event(Event::Key(KeyEvent::new(
                KeyCode::Char('1'),
                KeyModifiers::CONTROL
            )))
            .pick
            .is_none());
        assert_eq!(ui.state().unwrap().query, "");
    }
}

#[test]
fn control_numbers_pick_only_visible_models_with_exact_pins_and_reject_unavailable_accounts() {
    let mut ui = Fixture::default();
    let request = ui.open(PickerKind::Models).unwrap();
    let mut unavailable = models("a", 1, vec![model("same", &["text"])]);
    unavailable.account.enabled = false;
    assert!(ui.load(
        request,
        PickerData::Models(ModelData {
            accounts: vec![
                unavailable,
                models(
                    "b",
                    8,
                    (0..12)
                        .map(|index| model(&format!("model-{index}"), &["text"]))
                        .collect()
                )
            ],
            errors: Vec::new(),
        })
    ));
    ui.set_visible_rows(3);
    assert!(ui
        .event(Event::Key(KeyEvent::new(
            KeyCode::Char('1'),
            KeyModifiers::CONTROL
        )))
        .pick
        .is_none());
    assert!(ui.is_open());
    assert!(ui
        .event(Event::Key(KeyEvent::new(
            KeyCode::Char('9'),
            KeyModifiers::CONTROL
        )))
        .pick
        .is_none());
    ui.key(KeyCode::PageDown);
    assert!(ui.state().unwrap().first > 0);
    let first = ui.state().unwrap().first;
    let expected = match &ui.active.as_ref().unwrap().choices[first].action {
        Some(PaletteAction::SelectModel(pin)) => pin.clone(),
        _ => panic!("visible available model"),
    };
    let pick = ui
        .event(Event::Key(KeyEvent::new(
            KeyCode::Char('1'),
            KeyModifiers::CONTROL,
        )))
        .pick
        .unwrap();
    assert_eq!(pick.label, format!("Model {}", expected.model_id));
    assert_eq!(expected.provider_id, "provider");
    assert_eq!(expected.account_id, "b");
    assert_eq!(expected.catalog_revision, 8);
    assert_eq!(ui.take(pick), Some(PaletteAction::SelectModel(expected)));
}

#[test]
fn control_d_saves_the_highlighted_model_and_filters_favorites_through_the_live_catalog() {
    struct TempDir(std::path::PathBuf);
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    let dir = (0_u64..)
        .find_map(|slot| {
            let path = std::env::temp_dir().join(format!(
                "kanto-picker-favorites-{}-{slot}",
                std::process::id()
            ));
            match std::fs::create_dir(&path) {
                Ok(()) => Some(TempDir(path)),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => None,
                Err(error) => panic!("cannot create favorites fixture: {error}"),
            }
        })
        .expect("allocate a temporary favorites directory");
    let mut ui = Fixture::default();
    ui.favorites = super::super::device_preferences::DeviceSettings::load_path(Some(
        dir.0.join("terminal-preferences.json"),
    ))
    .favorites;
    let request = ui
        .scoped(
            PickerKind::Models,
            PickerContext {
                model: None,
                ..context()
            },
        )
        .unwrap();
    let favorite_key = Event::Key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL));
    ui.event(favorite_key.clone()); // No pending catalog row can be saved.
    assert!(ui.load(
        request,
        PickerData::Models(ModelData {
            accounts: vec![
                models("a", 2, vec![model("real", &["text"])]),
                models("b", 3, vec![model("real", &["text"])])
            ],
            errors: Vec::new(),
        })
    ));
    assert!(ui.rows().is_empty());
    assert_eq!(
        ui.status(),
        "No favorites yet. Press Ctrl+D on a model to add it."
    );
    ui.key(KeyCode::Right);
    let stamp = ui.stamp().unwrap();
    let result = ui.event(favorite_key.clone());
    assert!(result.consumed && result.pick.is_none() && !result.closed);
    assert!(!ui.matches_stamp(&stamp, TabId(1), &ui.session, 3, 7));
    ui.key(KeyCode::Left);
    assert_eq!(ui.rows().len(), 1);
    assert!(ui.rows()[0].detail.contains("Account a"));
    ui.paste("real"); // Search still spans accounts, even from Favorites.
    assert_eq!(ui.rows().len(), 2);
    ui.event(favorite_key.clone());
    assert_eq!(ui.rows().len(), 2);
    ui.event(Event::Key(KeyEvent::new(
        KeyCode::Char('u'),
        KeyModifiers::CONTROL,
    )));
    assert!(
        ui.rows().is_empty(),
        "unfavoriting really changed the saved filter"
    );
    ui.key(KeyCode::Right);
    ui.event(favorite_key.clone());
    ui.close();
    ui.palette = Palette {
        favorites: super::super::device_preferences::DeviceSettings::load_path(Some(
            dir.0.join("terminal-preferences.json"),
        ))
        .favorites,
        ..Default::default()
    };
    let request = ui
        .scoped(
            PickerKind::Models,
            PickerContext {
                model: None,
                ..context()
            },
        )
        .unwrap();
    assert!(ui.load(
        request,
        PickerData::Models(ModelData {
            accounts: vec![models("a", 9, vec![model("real", &["text"])])],
            errors: Vec::new(),
        })
    ));
    assert!(
        matches!(ui.choose(), Some(PaletteAction::SelectModel(pin)) if pin.account_id == "a" && pin.catalog_revision == 9)
    );
    let request = ui.open(PickerKind::Models).unwrap();
    let mut disabled = models("a", 10, vec![model("real", &["text"])]);
    disabled.account.enabled = false;
    assert!(ui.load(
        request,
        PickerData::Models(ModelData {
            accounts: vec![disabled],
            errors: Vec::new()
        })
    ));
    assert!(ui.rows().is_empty());
    ui.key(KeyCode::Right);
    ui.event(favorite_key.clone());
    assert!(ui.choose().is_none(), "disabled accounts stay unselectable");
    assert!(ui.favorites.borrow().contains(&ModelFavorite {
        machine: "fixture".into(),
        provider: "provider".into(),
        account: "a".into(),
        model: "real".into()
    }));
    let current = ui.session.clone();
    ui.palette
        .handle_event(&favorite_key, TabId(2), &current, 3, 7);
    assert!(!ui.is_open(), "stale dispatch cannot change a favorite");
}

#[test]
fn numbered_models_render_at_both_terminal_sizes_including_no_color() {
    use crate::tui::{
        projection::{ShellGeometry, ShellMode},
        views::shell,
    };
    use ratatui::{backend::TestBackend, Terminal};
    for (width, height) in [(80, 24), (120, 40), (160, 48)] {
        for no_color in [false, true] {
            let mut ui = Fixture::default();
            let mut account = models(
                "private-account",
                98765,
                (1..=12)
                    .map(|index| model(&index.to_string(), &["text"]))
                    .collect(),
            );
            account.account.label = "Work".into();
            account.account.provider_id = "openai".into();
            account.catalog.as_mut().unwrap().provider_id = "openai".into();
            let request = ui
                .scoped(
                    PickerKind::Models,
                    PickerContext {
                        provider_ids: vec!["openai".into(), "offline-provider".into()],
                        model: None,
                        ..context()
                    },
                )
                .unwrap();
            assert!(ui.load(
                request,
                PickerData::Models(ModelData {
                    accounts: vec![account],
                    errors: vec![(
                        "offline-provider".into(),
                        ClientError::Refused {
                            status: 500,
                            message: "raw discovery problem".into()
                        }
                    )],
                })
            ));
            ui.key(KeyCode::Tab);
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            let area = ShellGeometry::calculate(
                ratatui::layout::Rect::new(0, 0, width, height),
                ShellMode::Home,
            )
            .overlay;
            ui.set_visible_rows(crate::tui::widgets::picker_budget(area.height, true, false));
            let rows = ui.rows();
            let projection = ui.projection(&rows).unwrap();
            terminal
                .draw(|frame| shell::draw_overlay(frame, area, &projection, no_color))
                .unwrap();
            let buffer = terminal.backend().buffer();
            let text = buffer
                .content
                .chunks(width as usize)
                .map(|line| line.iter().map(|cell| cell.symbol()).collect::<String>())
                .collect::<Vec<_>>()
                .join("\n");
            for number in 1..=rows.len().min(9) {
                assert!(
                    text.lines()
                        .any(|line| line.contains(&format!("Model {number}"))
                            && line.contains(&format!("Ctrl+{number}"))),
                    "{width}×{height}: {text}"
                );
            }
            assert!(!text.contains("Ctrl+10"));
            assert!(text.contains("OpenAI · Work"));
            for hidden in [
                "private-account",
                "98765",
                "catalog",
                "raw discovery problem",
            ] {
                assert!(!text.contains(hidden), "{text}");
            }
            println!("Models {width}x{height} NO_COLOR={no_color}\n{text}");
            if !no_color {
                println!(
                    "PICKER_FRAME {}",
                    serde_json::json!({
                        "width": width, "height": height,
                        "cells": buffer.content.iter().map(|cell| serde_json::json!([
                            cell.symbol(), format!("{:?}", cell.fg), format!("{:?}", cell.bg)
                        ])).collect::<Vec<_>>()
                    })
                );
            }
            let favorite_key = Event::Key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL));
            ui.event(favorite_key.clone());
            ui.key(KeyCode::Left);
            for empty in [false, true] {
                if empty {
                    ui.event(favorite_key.clone());
                }
                let rows = ui.rows();
                let projection = ui.projection(&rows).unwrap();
                terminal
                    .draw(|frame| shell::draw_overlay(frame, area, &projection, no_color))
                    .unwrap();
                let buffer = terminal.backend().buffer();
                let text = buffer
                    .content
                    .chunks(width as usize)
                    .map(|line| line.iter().map(|cell| cell.symbol()).collect::<String>())
                    .collect::<Vec<_>>()
                    .join("\n");
                if empty {
                    assert!(
                        text.contains("No favorites yet. Press Ctrl+D on a model to add it."),
                        "{text}"
                    );
                } else {
                    assert!(
                        text.lines()
                            .any(|line| line.contains("★ Model 1") && line.contains("Ctrl+1")),
                        "{text}"
                    );
                    assert!(!text.contains("Model 2"), "{text}");
                }
                if no_color {
                    assert!(buffer.content.iter().all(|cell| !matches!(
                        cell.fg,
                        ratatui::style::Color::Rgb(..)
                    ) && !matches!(
                        cell.bg,
                        ratatui::style::Color::Rgb(..)
                    )));
                }
                println!("Favorites empty={empty} {width}x{height} NO_COLOR={no_color}\n{text}");
            }
            ui.key(KeyCode::Right);
            let number = ui.visible_rows.min(9);
            let pick = ui
                .event(Event::Key(KeyEvent::new(
                    KeyCode::Char(char::from_digit(number as u32, 10).unwrap()),
                    KeyModifiers::CONTROL,
                )))
                .pick
                .unwrap();
            assert!(
                matches!(ui.take(pick), Some(PaletteAction::SelectModel(pin))
                if pin.model_id == number.to_string() && pin.account_id == "private-account" && pin.catalog_revision == 98765)
            );
        }
    }
}

#[test]
fn saved_model_check_stays_put_while_inspecting_filtering_and_paging() {
    use crate::tui::{
        projection::{ShellGeometry, ShellMode},
        views::shell,
    };
    use ratatui::{backend::TestBackend, Terminal};
    let mut ui = Fixture::default();
    let selected_model = ModelFavorite {
        machine: "fixture".into(),
        provider: "provider".into(),
        account: "a".into(),
        model: "real".into(),
    };
    let request = ui
        .scoped(
            PickerKind::Models,
            PickerContext {
                selected_model: Some(selected_model),
                ..context()
            },
        )
        .unwrap();
    let mut long = model("real", &["text"]);
    long.label =
        "A very long model label that cannot fit inside the terminal picker row without clipping"
            .into();
    assert!(ui.load(
        request,
        PickerData::Models(ModelData {
            accounts: vec![
                models("a", 3, vec![long.clone(), model("other", &["text"])]),
                models("b", 3, vec![long])
            ],
            errors: Vec::new(),
        })
    ));
    ui.key(KeyCode::Down);
    assert_eq!(
        ui.rows()
            .iter()
            .filter(|row| row.label.contains('✓'))
            .count(),
        1
    );
    assert!(ui.rows()[0].label.starts_with("✓ A very long"));
    for (width, height) in [(80, 24), (160, 48)] {
        for no_color in [false, true] {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            let area = ShellGeometry::calculate(
                ratatui::layout::Rect::new(0, 0, width, height),
                ShellMode::Home,
            )
            .overlay;
            let rows = ui.rows();
            let projection = ui.projection(&rows).unwrap();
            terminal
                .draw(|frame| shell::draw_overlay(frame, area, &projection, no_color))
                .unwrap();
            let buffer = terminal.backend().buffer();
            let text = buffer
                .content
                .chunks(width as usize)
                .map(|line| line.iter().map(|cell| cell.symbol()).collect::<String>())
                .collect::<Vec<_>>()
                .join("\n");
            assert_eq!(text.matches('✓').count(), 1, "{text}");
            assert!(text.contains("✓ A very long"));
            assert!(buffer.content.iter().any(|cell| if no_color {
                cell.modifier.contains(ratatui::style::Modifier::REVERSED)
            } else {
                cell.bg == crate::tui::theme::SELECTED
            }));
            if no_color {
                assert!(buffer
                    .content
                    .iter()
                    .all(|cell| cell.fg == ratatui::style::Color::Reset
                        && cell.bg == ratatui::style::Color::Reset));
            }
            println!("Saved choice {width}x{height} NO_COLOR={no_color}\n{text}");
        }
    }
    ui.set_visible_rows(3); // Models reserve two rows; page away from the saved model.
    ui.key(KeyCode::PageDown);
    assert!(ui.rows().iter().all(|row| !row.label.contains('✓')));
    ui.set_visible_rows(17);
    ui.paste("other");
    assert_eq!(ui.rows().len(), 1);
    assert!(!ui.rows()[0].label.contains('✓'));
    assert_eq!(
        ui.choose(),
        Some(PaletteAction::SelectModel(ModelPin {
            model_id: "other".into(),
            catalog_revision: 3,
            ..pin()
        }))
    );
}

#[test]
fn agent_and_effort_checks_use_saved_identity_not_cursor_or_duplicate_labels() {
    let mut ui = Fixture::default();
    let agent: StoredAgent = serde_json::from_value(serde_json::json!({
        "id":"chosen", "name":"Same name", "description":"", "icon":"", "provider":"provider", "model":"real", "default_thinking_variant":"low", "prompt":""
    })).unwrap();
    let mut other = agent.clone();
    other.id = "other".into();
    let request = ui
        .scoped(
            PickerKind::Agents,
            PickerContext {
                agent: Some("chosen".into()),
                ..context()
            },
        )
        .unwrap();
    assert!(ui.load(request, PickerData::Agents(vec![agent, other])));
    ui.key(KeyCode::Down);
    assert!(ui.rows()[0].label.starts_with("✓ "));
    assert!(!ui.rows()[1].label.contains('✓'));
    assert_eq!(
        ui.choose(),
        Some(PaletteAction::SelectAgent("other".into()))
    );
    let request = ui
        .scoped(
            PickerKind::Effort,
            PickerContext {
                effort: Some(ThinkingVariant::Low),
                ..context()
            },
        )
        .unwrap();
    assert!(ui.load(
        request,
        PickerData::Effort {
            pin: pin(),
            data: models("a", 2, vec![model("real", &["text"])])
        }
    ));
    ui.key(KeyCode::Down);
    assert!(ui.rows()[0].label.starts_with("✓ Low"));
    assert!(!ui.rows()[1].label.contains('✓'));
    ui.paste("xhigh");
    assert!(ui.rows().iter().all(|row| !row.label.contains('✓')));
}
