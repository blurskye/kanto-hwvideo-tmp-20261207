CREATE TABLE accepted_settings_chat_effect_budgets (
    run_id text primary key references agent_runs(id) on delete cascade,
    principal_id text not null references users(id) on delete restrict,
    model_limit integer not null check(model_limit > 0),
    tool_limit integer not null check(tool_limit >= 0),
    deadline integer not null,
    model_used integer not null default 0 check(model_used >= 0),
    tool_used integer not null default 0 check(tool_used >= 0)
);
CREATE TABLE accepted_single_provider_operations (
    principal_id text not null references users(id) on delete restrict,
    operation_id text not null,
    intent_hash text not null,
    provider_id text not null,
    account_id text not null,
    model_id text not null,
    model_revision integer not null,
    account_revision integer not null,
    subject_key text,
    subject_revision integer,
    request_json text not null,
    input_ceiling integer not null check(input_ceiling > 0),
    output_ceiling integer not null check(output_ceiling > 0),
    deadline integer not null,
    state text not null check(state in ('accepted','dispatching','unknown','completed','not_sent')),
    cancel_requested_at integer,
    created_at integer not null,
    settled_at integer,
    primary key(principal_id,operation_id)
);
CREATE TABLE agent_run_events(run_id text not null references agent_runs(id) on delete cascade,sequence integer not null,event_json text not null,created_at text not null default current_timestamp,primary key(run_id,sequence));
CREATE TABLE agent_runs(id text primary key,chat_id integer not null references chats(id) on delete cascade,request_json text not null,status text not null check(status in ('queued','running','completed','failed')),error text,created_at text not null default current_timestamp,updated_at text not null default current_timestamp, lifecycle_status text not null default 'queued', phase text not null default 'queued', parent_run_id text references agent_runs(id) on delete cascade, root_run_id text, depth bigint not null default 0, cancel_requested_at bigint, attempt bigint not null default 0, reasoning_protocol integer not null default 0, previous_run_id text references agent_runs(id) on delete set null, workflow_paused integer not null default 0 check(workflow_paused in (0,1)));
CREATE TABLE agent_tools(agent_id text primary key references agents(id) on delete cascade,tools_json text not null);
CREATE TABLE agents (id text primary key,name text not null,is_main_agent integer not null default 1,is_subagent integer not null default 0,description text not null,icon text not null,provider text not null,model text not null,default_thinking_variant text not null,prompt text not null default '',sort_order integer not null default 0,created_at text not null default current_timestamp,updated_at text not null default current_timestamp);
CREATE TABLE app_preferences (id integer primary key check(id=1), display_name text not null default '', custom_instructions text not null default '', composer_motion integer not null default 1, updated_at text not null default current_timestamp, composer_stick_to_bottom integer not null default 0, subagents_enabled integer not null default 1);
CREATE TABLE app_setup (id integer primary key, owner_configured boolean not null default false, updated_at bigint not null default 0);
CREATE TABLE attachment_scopes(id text primary key references attachments(id),principal_id text not null,workspace_id text not null,chat_id bigint,sha256 text not null,retired integer not null default 0,run_id text);
CREATE TABLE attachments(id text primary key,name text not null,content_type text not null,original_size integer not null,compressed_data blob not null,storage_backend text,object_key text,compression text,compressed_size integer,created_at text not null default current_timestamp);
CREATE TABLE auth_attempt_limits (id text primary key, window_end bigint not null, attempts bigint not null);
CREATE TABLE auth_sessions (token_hash text primary key, user_id text not null references users(id) on delete cascade, expires_at bigint not null, created_at bigint not null);
CREATE TABLE background_jobs(id text primary key,chat_id integer not null references chats(id) on delete cascade,started_by_run_id text not null references agent_runs(id) on delete cascade,principal text not null,command text not null,cwd text not null,notify text not null check(notify in ('exit','lines')),status text not null check(status in ('running','exited','stopped','timed_out','interrupted')),exit_code integer,started_at integer not null,ended_at integer,output_path text not null,output_start integer not null default 0,read_offset integer not null default 0);
CREATE TABLE bots (id text primary key, principal_id text not null, name text not null, icon text not null, instructions text not null default '', agent_id text not null, provider text not null default '', model text not null default '', thinking_variant text not null default '', machine text not null default '', approval_policy text not null default 'ask', created_at integer not null, revision integer not null default 1 check(revision>0));
CREATE TABLE browser_downloads(
            id text primary key,
            owner_id text not null,
            profile text not null,
            run_id text,
            name text not null,
            state text not null check(state in ('downloading','ready','failed','saved')),
            size integer,
            sha256 text,
            detail text,
            attachment_id text references attachments(id),
            created_at integer not null,
            updated_at integer not null,
            check((state='saved')=(attachment_id is not null))
        );
CREATE TABLE browser_profile_grants(
            owner_id text not null,
            profile text not null,
            grant_level text not null check(grant_level in ('none','read_only','full')),
            updated_at integer not null,
            primary key(owner_id,profile)
        );
CREATE TABLE canonical_schema_migrations (version bigint primary key, name text not null, applied_at bigint not null);
-- Versions recorded by the canonical migration sequence before the
-- October 21 schema fold (4883538cc1f). Later migrations run on this fixture.
INSERT INTO canonical_schema_migrations VALUES
    (1,'chat_core',1),
    (2,'app_preferences',1),
    (3,'app_metadata',1),
    (4,'agent_runs',1),
    (5,'attachments',1),
    (6,'memory',1),
    (8,'legacy_columns',1),
    (9,'composer_stick_to_bottom',1),
    (10,'subagent_preferences',1),
    (11,'provider_message_payloads',1),
    (12,'skill_preferences',1),
    (13,'tool_presentations',1),
    (14,'agent_run_lifecycle',1),
    (15,'bot_threads',1),
    (16,'message_attachments',1),
    (17,'executable_tasks',1),
    (18,'task_controls_and_delivery',1),
    (19,'reasoning_protocol',1),
    (24,'model_settings',1),
    (25,'chat_access_scope',1),
    (26,'git_operation_journal',1),
    (31,'composer_drafts',1),
    (710041,'settings_data_maintenance_scoped_previews',1),
    (710043,'settings_media_operation_custody',1),
    (710044,'settings_chat_pool_selection',1),
    (710045,'installed_wasm_instructions_mcp_and_tool_policy',1),
    (710046,'sender_scoped_connector_admission_v1',1),
    (710047,'accepted_settings_chat_effect_budgets',1),
    (710048,'settings_reset_shared_authority',1),
    (710049,'settings_provider_http_identity',1),
    (710050,'settings_device_committed_notifications',1),
    (710051,'settings_guarded_installation_updates',1),
    (71009701,'connector_device_grant_origins_v1',1),
    (71009702,'connector_terminal_reply_capture_v1',1),
    (71009703,'schedule_effect_authority_captures_v1',1),
    (71010111,'accepted_single_provider_operations',1),
    (71010601,'composer_submission_receipts',1),
    (71012001,'configuration_original_operations',1),
    (71012002,'configuration_original_operations_owner_index',1),
    (71012101,'run_original_authority_roots_v1',1),
    (71012102,'run_original_authority_bindings_v1',1),
    (71012103,'run_original_authority_worker_checkout_v1',1),
    (71012201,'memory_original_intent_receipts_v1',1),
    (71012202,'memory_original_scope_epochs_v1',1),
    (71013201,'memory_original_exact_local_intent_v1',1),
    (71013401,'memory_provider_embedding_spaces_v1',1),
    (71014601,'engine_readable_publication_v1',1),
    (71014901,'engine_mcp_call_receipts_v1',1),
    (71015101,'bot_revisions',1),
    (71015301,'root_reports_v1',1),
    (71015421,'media_operation_cancellation',1),
    (71015601,'browser_profile_grants',1),
    (71015609,'conversation_calls',1),
    (71016801,'protected_provider_sessions_v1',1),
    (71016901,'workflow_definition_versions',1),
    (71016902,'workflow_run_pause_v1',1),
    (71019101,'media_pending_cancellations',1),
    (71019201,'browser_downloads',1),
    (71019202,'schedule_event_occurrences_v1',1),
    (71019301,'media_remote_jobs_and_original_proof_v1',1),
    (71019401,'media_operation_view_projection',1),
    (71019402,'chat_workspaces',1);
CREATE TABLE chat_context_usage (chat_id integer primary key references chats(id) on delete cascade,provider_id text not null,model_id text not null,input_tokens integer not null,output_tokens integer not null,context_window integer,input_cost real,output_cost real,cache_read_cost real,cache_write_cost real,updated_at text not null default current_timestamp);
CREATE TABLE chat_engine_sessions (chat_id integer not null references chats(id) on delete cascade, engine text not null, session_id text not null, primary key(chat_id, engine));
CREATE TABLE chat_goals (chat_id bigint primary key references chats(id) on delete cascade, revision bigint not null check(revision > 0), value text);
CREATE TABLE chat_loaded_tools (chat_id bigint not null references chats(id) on delete cascade, tool_name text not null, primary key(chat_id, tool_name));
CREATE TABLE chat_runtime_selections (chat_id integer primary key references chats(id) on delete cascade, agent_id text not null, provider_id text not null, model_id text not null, thinking_variant text not null, updated_at text not null default current_timestamp, access_scope text check(access_scope in ('read_only','project_only','full_access')), model_selection_json text);
CREATE TABLE chat_sidebar_lock(id bigint primary key check(id=1),max_chat_id bigint not null);
CREATE TABLE chat_sidebar_order(chat_id bigint primary key references chats(id) on delete cascade,position bigint not null check(position>=0));
CREATE TABLE chat_sidebar_version(id bigint primary key check(id=1),revision bigint not null);
CREATE TABLE chat_todos(chat_id integer primary key references chats(id) on delete cascade,todos_json text not null,updated_at text not null);
CREATE TABLE chat_workspace_acquisitions(principal_id text not null, operation_id text not null, origin_hash text not null, requested_chat integer not null, chat_id integer not null, primary key(principal_id,operation_id));
CREATE TABLE chats (id integer primary key autoincrement, title text not null, project_id integer references projects(id) on delete set null, created_at text not null default current_timestamp, updated_at text not null default current_timestamp, bot_id text references bots(id) on delete set null);
CREATE TABLE composer_draft_conflicts (id integer primary key autoincrement, principal_id text not null references users(id) on delete cascade, chat_id integer not null check(chat_id>=0), saved_chat_id integer references chats(id) on delete cascade, expected_revision integer not null check(expected_revision>=0), observed_revision integer not null check(observed_revision>=0), text text not null check(length(cast(text as blob)) between 1 and 262144), created_at integer not null, check((chat_id=0 and saved_chat_id is null) or (chat_id>0 and saved_chat_id is not null and saved_chat_id=chat_id)));
CREATE TABLE composer_drafts (principal_id text not null references users(id) on delete cascade, chat_id integer not null check(chat_id>=0), saved_chat_id integer references chats(id) on delete cascade, revision integer not null check(revision>0), text text not null check(length(cast(text as blob))<=262144), primary key(principal_id,chat_id), check((chat_id=0 and saved_chat_id is null) or (chat_id>0 and saved_chat_id is not null and saved_chat_id=chat_id)));
CREATE TABLE composer_submission_receipts (
    runtime_id TEXT NOT NULL CHECK(length(runtime_id) = 32),
    principal_id TEXT NOT NULL,
    nonce TEXT NOT NULL CHECK(length(nonce) BETWEEN 16 AND 128),
    fingerprint_version INTEGER NOT NULL CHECK(fingerprint_version = 1),
    intent_fingerprint BLOB NOT NULL CHECK(typeof(intent_fingerprint) = 'blob' AND length(intent_fingerprint) = 32),
    original_chat_id INTEGER NOT NULL CHECK(original_chat_id >= 0),
    -- Retain identity tombstones across ordinary resource retirement/deletion.
    -- Record queries verify live bindings; reads fail closed if resources vanish.
    -- Cascading away the identity would incorrectly allow its later reuse.
    run_id TEXT NOT NULL UNIQUE,
    chat_id INTEGER NOT NULL CHECK(chat_id > 0),
    user_message_id INTEGER NOT NULL UNIQUE CHECK(user_message_id > 0),
    original_title TEXT NOT NULL,
    accepted_at INTEGER NOT NULL CHECK(accepted_at > 0),
    -- Backend-derived capture used for current access checks, never caller grants.
    project_directory_id TEXT,
    project_record INTEGER,
    bot_id TEXT,
    draft_disposition TEXT NOT NULL CHECK(draft_disposition IN ('not_submitted', 'consumed', 'retained')),
    draft_chat_id INTEGER,
    draft_revision INTEGER,
    resulting_draft_revision INTEGER,
    PRIMARY KEY(runtime_id, principal_id, nonce),
    CHECK((draft_disposition = 'not_submitted' AND draft_chat_id IS NULL AND draft_revision IS NULL AND resulting_draft_revision IS NULL)
        OR (draft_disposition = 'retained' AND draft_chat_id IS NOT NULL AND draft_chat_id = original_chat_id AND draft_revision IS NOT NULL AND draft_revision >= 0 AND resulting_draft_revision IS NULL)
        OR (draft_disposition = 'consumed' AND draft_chat_id IS NOT NULL AND draft_chat_id = original_chat_id AND draft_revision IS NOT NULL AND draft_revision >= 0 AND resulting_draft_revision IS NOT NULL AND resulting_draft_revision = draft_revision + 1))
);
CREATE TABLE configuration_original_operations(runtime_id text not null check(length(runtime_id)=32),principal_id text not null references users(id),nonce text not null check(length(nonce)=64),fingerprint text not null check(length(fingerprint)=64),expected_revision bigint not null,original_intent text not null check(length(cast(original_intent as blob))<=1048576),outcome text not null check(length(cast(outcome as blob))<=2097152),recorded_at bigint not null,primary key(runtime_id,principal_id,nonce));
CREATE TABLE connector_activity(sequence integer primary key autoincrement, connection_id text not null references connector_connections(id), kind text not null, at integer not null, explanation text not null, work_id text);
CREATE TABLE connector_authority_epochs(kind text not null,id text not null,epoch integer not null check(epoch>0 and typeof(epoch)='integer'),primary key(kind,id));
CREATE TABLE connector_bot_bindings(bot_id text primary key, principal_id text not null, revision integer not null default 0 check(revision>=0), connection_id text unique references connector_connections(id));
CREATE TABLE connector_connections(id text primary key, principal_id text not null references users(id), revision integer not null check(revision>0), bot_id text not null, service text not null, definition text not null, credential_refs text not null, identity text, check_revision integer, scopes text not null default '[]', active integer not null default 0 check(active in (0,1)), status text not null default 'saved', explanation text not null default 'Credentials have not been checked.', last_activity_at integer, cursor text not null default '{}');
CREATE TABLE connector_conversations(conversation_key text primary key, connection_id text not null, binding_revision integer not null, chat_id integer not null references chats(id) on delete cascade);
CREATE TABLE connector_deliveries(id text primary key, principal_id text not null, connection_id text not null references connector_connections(id), connection_revision integer not null, binding_revision integer not null, bot_id text not null, payload text not null, intent_hash text not null, state text not null, external_id text, explanation text not null, created_at integer not null, updated_at integer not null);
CREATE TABLE connector_grant_devices(origin_key text primary key,device_id text not null,endpoint_id text not null,secret_hash text not null);
CREATE TABLE connector_inbound(id text primary key, connection_id text not null references connector_connections(id), connection_revision integer not null, binding_revision integer not null, event_id text not null, conversation_key text not null, sender_id text not null, payload text not null, state text not null, work_id text, explanation text not null, created_at integer not null, unique(connection_id,event_id));
CREATE TABLE connector_mutations(principal_id text not null, operation_id text not null, intent_hash text not null, result text not null, primary key(principal_id,operation_id));
CREATE TABLE connector_reply_captures(run_id text primary key references agent_runs(id) on delete cascade,after_message_id integer not null,message_id integer,text text,delivery_id text,blocked_reason text,check(message_id is null or message_id>after_message_id));
CREATE TABLE connector_schema_versions(name text primary key, applied_at integer not null);
CREATE TABLE connector_sender_grants(id text primary key,principal_id text not null,connection_id text not null references connector_connections(id),connection_revision integer not null,bot_id text not null,revision integer not null check(revision>0),enabled integer not null check(enabled in (0,1)),restrictions text not null,granting_session text not null,owner_epoch integer not null,bot_epoch integer not null,project_epoch integer,account_epoch integer not null,account_scope_epoch integer not null,session_epoch integer not null);
CREATE TABLE connector_work_admissions(event_id text primary key references connector_inbound(id),intent_hash text not null,run_id text not null unique references agent_runs(id) on delete cascade,chat_id integer not null references chats(id) on delete cascade,authority text not null,model_limit integer not null check(model_limit>0),tool_limit integer not null check(tool_limit>=0),model_used integer not null default 0,tool_used integer not null default 0,deadline integer not null);
CREATE TABLE conversation_call_refusals(id text primary key,principal_id text not null references users(id),origin_hash text not null,intent_hash text,message text not null);
CREATE TABLE conversation_calls(id text primary key, chat_id integer not null references chats(id),principal_id text not null references users(id),view_json text not null,intent_json text not null,intent_hash text not null,origin_hash text not null,state text not null,ends_at integer not null);
CREATE TABLE conversation_voice_turns(call_id text not null references conversation_calls(id),turn integer not null,sha256 text not null,duration_ms integer not null,run_id text not null references agent_runs(id),steering integer not null,message_id integer references messages(id),steering_sequence integer,transcript text,transcription_state text not null default 'not_started',transcription_usage_json text,primary key(call_id,turn));
CREATE TABLE default_runtime_selection (id integer primary key check(id = 1), agent_id text not null, provider_id text not null, model_id text not null, thinking_variant text not null, updated_at text not null default current_timestamp);
CREATE TABLE device_committed_notifications (
    cursor INTEGER PRIMARY KEY AUTOINCREMENT,
    principal_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    event_id TEXT NOT NULL CHECK(length(event_id) BETWEEN 1 AND 128),
    kind_json TEXT NOT NULL,
    UNIQUE(principal_id, event_id)
);
CREATE TABLE embedding_jobs(id text primary key,memory_id text not null,memory_version integer not null,embedding_space text not null,action text not null,state text not null default 'pending',attempts integer not null default 0,lease_expires_at text,error text,vector_generation text,created_at text not null default current_timestamp,updated_at text not null default current_timestamp, settings_revision INTEGER,foreign key(memory_id,memory_version) references memory_versions(id,version));
CREATE TABLE engine_mcp_calls(run_id text not null references engine_observation_bindings(run_id) on delete cascade,request_id text not null,call_id text not null unique,state text not null check(state in ('accepted','settled')),primary key(run_id,request_id));
CREATE TABLE engine_observation_bindings(run_id text primary key references agent_runs(id) on delete cascade,engine text not null,session_id text not null,protocol_version integer not null check(protocol_version=1));
CREATE TABLE engine_observation_cursors(run_id text not null references agent_runs(id) on delete cascade,stream_id text not null,sequence integer not null check(sequence>0),primary key(run_id,stream_id));
CREATE TABLE engine_readable_blocks(run_id text not null references agent_runs(id) on delete cascade,block_id text not null,role text not null check(role in ('assistant','thinking')),content text not null,closed integer not null check(closed in (0,1)),message_id integer references messages(id) on delete restrict,primary key(run_id,block_id),check((closed=0 and message_id is null) or closed=1));
CREATE TABLE git_operation_journal (
            sequence integer primary key autoincrement,
            runtime_id text not null, principal_id text not null,
            request_id text not null, project_directory_id text not null,
            chat_id integer, intent_json text not null, preview_summary text not null,
            owner_token text not null, state_json text not null, message text not null,
            admitted_at integer not null, updated_at integer not null,
            unique(runtime_id, principal_id, request_id)
        );
CREATE TABLE hook_captures(id text primary key,principal_id text not null,run_id text,is_test integer not null check(is_test in (0,1)),payload text not null);
CREATE TABLE hook_definitions(id text primary key,principal_id text not null,revision integer not null check(revision>0),activation integer not null check(activation>0),enabled integer not null check(enabled in (0,1)),retired integer not null default 0 check(retired in (0,1)),scope_kind text not null,scope_id text,event_kind text not null,sort_order integer not null,payload text not null);
CREATE TABLE hook_invocations(sequence integer primary key autoincrement,id text not null unique,principal_id text not null,capture_id text not null references hook_captures(id),event_id text not null,hook_id text not null references hook_definitions(id),definition_revision integer not null,event_fingerprint text not null,state text not null check(state in ('pending','running','passed','warned','blocked','failed','cancelled','unknown')),payload text not null,unique(capture_id,event_id,hook_id));
CREATE TABLE hook_mutations(principal_id text not null,id text not null,request_hash text not null,result text not null,primary key(principal_id,id));
CREATE TABLE hook_schema_migrations(name text primary key,applied_at integer not null);
CREATE TABLE infrastructure_write_gate(id integer primary key check(id=1),revision integer not null,operation_id text,principal_id text,state text not null check(state in('idle','pending','unknown')));
CREATE TABLE installation_update_operations (
    operation_id TEXT PRIMARY KEY,
    principal_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    request_json TEXT NOT NULL,
    capture_json TEXT NOT NULL,
    outcome_json TEXT NOT NULL,
    dispatched INTEGER NOT NULL DEFAULT 0 CHECK(dispatched IN (0,1))
);
CREATE TABLE installation_update_previews (
    preview_id TEXT PRIMARY KEY,
    principal_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    revision INTEGER NOT NULL,
    candidate_id TEXT NOT NULL,
    preview_json TEXT NOT NULL,
    capture_json TEXT NOT NULL
);
CREATE TABLE installed_extension_settings(id text primary key, principal_id text not null references users(id), revision integer not null check(revision>0), bundle blob not null, digest text not null, enabled boolean not null default false, granted_tools text not null default '[]', instructions_granted boolean not null default false, deleted boolean not null default false);
CREATE TABLE installed_extension_versions(id text not null references installed_extension_settings(id), revision integer not null, bundle blob not null, digest text not null, primary key(id,revision));
CREATE TABLE iroh_devices (id text primary key, endpoint_id text not null unique, user_id text not null, device_name text not null, auth_secret_hash text not null, enabled boolean not null default true, created_at bigint not null, last_seen_at bigint not null, revoked_at bigint);
CREATE TABLE iroh_invitations (id text primary key, secret_hash text not null, purpose text not null, target_user_id text, expires_at bigint not null, consumed_at bigint, consumed_by_endpoint_id text, created_by_user_id text, created_at bigint not null);
CREATE TABLE machine_configuration(id integer primary key check(id=1),revision bigint not null check(revision>0),payload text not null);
CREATE TABLE maintenance_audit(sequence integer primary key autoincrement,principal_id text not null references users(id),at integer not null,operation text not null,outcome text not null);
CREATE TABLE maintenance_bot_revisions(bot_id text primary key,revision integer not null check(revision>0));
CREATE TABLE maintenance_previews(id text primary key,principal_id text not null references users(id),kind text not null check(kind in('cleanup','import')),revision integer not null,expires_at integer not null,payload text not null,state text not null check(state in('preview','applied','cancelled')),result text);
CREATE TABLE maintenance_retention(id integer primary key check(id=1),revision integer not null check(revision>0),usage_cache_days integer not null check(usage_cache_days between 1 and 3650));
CREATE TABLE maintenance_usage_cache_revisions(provider_id text not null,account_id text not null,revision integer not null check(revision>0),primary key(provider_id,account_id));
CREATE TABLE mcp_discovery_intents(operation_id text primary key, server_id text not null references mcp_server_settings(id), principal_id text not null references users(id), revision integer not null, state text not null check(state in ('pending','confirmed','unknown')));
CREATE TABLE mcp_server_settings(id text primary key, principal_id text not null references users(id), revision integer not null check(revision>0), definition text not null, enabled boolean not null default false, granted_tools text not null default '[]', tools text not null default '[]', discovery text not null default '"never"', deleted boolean not null default false);
CREATE TABLE media_cancellations(principal_id text not null references users(id) on delete cascade,operation_id text not null,requested_at integer not null,primary key(principal_id,operation_id));
CREATE TABLE media_operation_authority(operation_id text primary key references media_operations(operation_id) on delete cascade,principal_id text not null,origin text not null check(origin in ('session','device','run')),owner_epoch integer,session_hash text,device_id text,endpoint_id text,device_hash text,origin_epoch integer,run_id text,chat_id integer,check((origin='session' and owner_epoch is not null and session_hash is not null and origin_epoch is not null and device_id is null and endpoint_id is null and device_hash is null and run_id is null) or (origin='device' and owner_epoch is not null and session_hash is null and origin_epoch is not null and device_id is not null and endpoint_id is not null and device_hash is not null and run_id is null) or (origin='run' and owner_epoch is null and session_hash is null and origin_epoch is null and device_id is null and endpoint_id is null and device_hash is null and run_id is not null)));
CREATE TABLE media_operations (operation_id text primary key, principal_id text not null references users(id), project_id text not null, revision integer not null check(revision>0), fingerprint text not null, view_json text not null, state text not null, transcript text, updated_at integer not null, cancel_requested_at integer, remote_operation text, poll_after integer, poll_deadline integer);
CREATE TABLE media_settings (principal_id text primary key references users(id), revision integer not null check(revision>0), payload text not null);
CREATE TABLE memory_embedding_initializations(operation_id text primary key,principal_id text not null,descriptor_id text not null,settings_revision integer not null,state text not null check(state in ('accepted','running','completed','failed','unknown')));
CREATE TABLE memory_embedding_requests(
 id TEXT PRIMARY KEY, principal_id TEXT NOT NULL, space_id TEXT NOT NULL REFERENCES memory_embedding_spaces(id),
 settings_revision INTEGER NOT NULL, job_id TEXT REFERENCES embedding_jobs(id),
 memory_id TEXT, memory_version INTEGER, run_id TEXT, chat_id INTEGER, source_epochs TEXT,
 state TEXT NOT NULL CHECK(state IN ('accepted','dispatching','completed','failed','unknown')),
 created_at INTEGER NOT NULL, CHECK((job_id IS NOT NULL AND memory_id IS NOT NULL AND memory_version IS NOT NULL AND run_id IS NULL)
 OR (job_id IS NULL AND memory_id IS NULL AND memory_version IS NULL AND run_id IS NOT NULL AND chat_id IS NOT NULL))
);
CREATE TABLE memory_embedding_source_principals(
 memory_id TEXT NOT NULL, memory_version INTEGER NOT NULL, principal_id TEXT NOT NULL,
 PRIMARY KEY(memory_id,memory_version),
 FOREIGN KEY(memory_id,memory_version) REFERENCES memory_versions(id,version)
);
CREATE TABLE memory_embedding_spaces(
 id TEXT PRIMARY KEY, principal_id TEXT NOT NULL, provider_id TEXT NOT NULL,
 account_id TEXT NOT NULL, model_id TEXT NOT NULL, protocol TEXT NOT NULL,
 dimensions INTEGER NOT NULL CHECK(dimensions BETWEEN 1 AND 3072),
 consented_revision INTEGER NOT NULL CHECK(consented_revision>0),
 settings_operation_id TEXT NOT NULL REFERENCES memory_original_operations(operation_id),
 binding_json TEXT NOT NULL
);
CREATE TABLE memory_mutations(mutation_id text primary key,request_hash text not null,memory_id text not null,version integer not null,created_at text not null default current_timestamp,foreign key(memory_id,version) references memory_versions(id,version));
CREATE TABLE memory_original_operations(
 operation_id TEXT PRIMARY KEY, principal_id TEXT NOT NULL,
 fingerprint TEXT NOT NULL CHECK(length(fingerprint)=64),
 kind TEXT NOT NULL CHECK(kind IN ('settings','correct','delete','remember','lifecycle')),
 chat_id INTEGER, scope_epoch INTEGER, intent_key TEXT NOT NULL UNIQUE,
 owner_epoch INTEGER NOT NULL, origin TEXT NOT NULL CHECK(origin IN ('session','device')),
 origin_hash TEXT NOT NULL, origin_epoch INTEGER NOT NULL, device_id TEXT, endpoint_id TEXT,
 accepted_at INTEGER NOT NULL,
 state TEXT NOT NULL CHECK(state IN ('unknown','refused','confirmed_settings','confirmed_memory')),
 refusal TEXT, settings_result TEXT, memory_id TEXT, memory_version INTEGER, runtime_id TEXT CHECK(runtime_id IS NULL OR length(runtime_id)=32), original_intent TEXT CHECK(original_intent IS NULL OR length(CAST(original_intent AS BLOB))<=65536), expected_revision INTEGER,
 CHECK((chat_id IS NULL)=(scope_epoch IS NULL)),
 CHECK((origin='session' AND device_id IS NULL AND endpoint_id IS NULL) OR (origin='device' AND device_id IS NOT NULL AND endpoint_id IS NOT NULL)),
 CHECK((state='unknown' AND refusal IS NULL AND settings_result IS NULL AND memory_id IS NULL AND memory_version IS NULL)
 OR (state='refused' AND refusal IS NOT NULL AND settings_result IS NULL AND memory_id IS NULL AND memory_version IS NULL)
 OR (state='confirmed_settings' AND settings_result IS NOT NULL AND refusal IS NULL AND memory_id IS NULL AND memory_version IS NULL)
 OR (state='confirmed_memory' AND memory_id IS NOT NULL AND memory_version IS NOT NULL AND refusal IS NULL AND settings_result IS NULL)),
 FOREIGN KEY(memory_id,memory_version) REFERENCES memory_versions(id,version) ON DELETE RESTRICT
);
CREATE TABLE memory_original_scope_epochs(chat_id INTEGER PRIMARY KEY,epoch INTEGER NOT NULL CHECK(epoch>0 AND typeof(epoch)='integer'));
CREATE TABLE memory_settings(id integer primary key check(id=1),revision integer not null default 1,mode text not null default 'off' check(mode in ('off','file','direct','agent')),agent_model text,context_budget_tokens integer not null default 2000,embedding_descriptor text,updated_at text not null default current_timestamp, provider_embedding TEXT);
CREATE TABLE memory_versions(id text not null,version integer not null,scope_kind text not null check(scope_kind in ('session','workspace','user')),scope_id integer not null,owner_id text not null default '',title text not null,folder text not null default '',kind text not null,applies_when text,content text not null,pinned integer not null default 0,lifecycle text not null,provenance_json text not null,sources_json text not null,desired_embedding_space text,created_at text not null default current_timestamp,updated_at text not null default current_timestamp,primary key(id,version));
CREATE TABLE messages (id integer primary key autoincrement, chat_id integer not null references chats(id) on delete cascade, role text not null, content text not null, tool_name text, tool_title text, tool_target text, tool_success integer, created_at text not null default current_timestamp, provider_payload_json text, tool_presentation_json text, attachments_json text);
CREATE TABLE model_settings (principal_id text not null, provider_id text not null, account_id text not null, model_id text not null, revision integer not null check(revision>0), payload text not null, primary key(principal_id,provider_id,account_id,model_id));
CREATE TABLE named_secret_audit(sequence integer primary key autoincrement, secret_id text not null, principal_id text not null, revision integer not null, action text not null, consumer text, at integer not null);
CREATE TABLE named_secret_value_intents(value_key text primary key, secret_id text not null, principal_id text not null references users(id), created_at integer not null);
CREATE TABLE named_secrets(id text primary key, principal_id text not null references users(id), project_id text references workspaces(id), revision integer not null check(revision>0), definition text not null, value_key text, revoked boolean not null default false, deleted boolean not null default false, updated_at integer not null);
CREATE TABLE network_settings(id integer primary key check(id=1), revision integer not null check(revision>0), configuration text not null, updated_at integer not null);
CREATE TABLE network_settings_audit(sequence integer primary key autoincrement, principal_id text not null, revision integer not null, at integer not null);
CREATE TABLE password_credentials (user_id text primary key, password_hash text not null, must_change_password boolean not null default false, updated_at bigint not null);
CREATE TABLE pending_questions(id text primary key,chat_id integer not null references chats(id) on delete cascade,run_id text not null references agent_runs(id) on delete cascade,tool_call_id text not null,questions_json text not null,created_at integer not null,answer_json text,answered_at integer,status text not null check(status in ('pending','answered','cancelled')),unique(run_id,tool_call_id));
CREATE TABLE project_directories(principal_id text not null, project_id bigint not null references projects(id) on delete cascade, directory_id text not null references workspaces(id), primary key(principal_id,project_id), unique(principal_id,directory_id));
CREATE TABLE project_owners(project_id bigint primary key references projects(id) on delete cascade, principal_id text not null);
CREATE TABLE projects (id integer primary key autoincrement, title text not null, location text, created_at text not null default current_timestamp, updated_at text not null default current_timestamp);
CREATE TABLE prompt_schedule_occurrences(sequence integer primary key autoincrement,id text not null unique,schedule_id text not null references prompt_schedules(id) on delete restrict,principal_id text not null references users(id) on delete restrict,schedule_revision integer not null,due_at integer not null,observed_at integer not null,manual integer not null check(manual in (0,1)),omitted integer not null default 0,state text not null check(state in ('pending_confirmation','queued','admitting','checking_admission','submitted','skipped','blocked')),reason text,definition_json text not null,operation_id text not null,intent_hash text not null,manual_key text,confirmed integer not null default 0 check(confirmed in (0,1)),task_id integer,chat_id integer,run_id text, source_run_id text,unique(principal_id,operation_id),unique(principal_id,manual_key));
CREATE TABLE prompt_schedules(id text primary key,principal_id text not null references users(id) on delete restrict,revision integer not null check(revision>0),definition_json text not null,paused integer not null check(paused in (0,1)),retired integer not null default 0 check(retired in (0,1)),next_at integer,created_at integer not null,updated_at integer not null);
CREATE TABLE provider_account_scopes (account_id text primary key references provider_accounts(id) on delete cascade, principal_id text not null, revision bigint not null default 0, model_revision bigint not null default 0, observation text, valid boolean not null default false);
CREATE TABLE provider_account_tombstones (id text primary key);
CREATE TABLE provider_accounts (id text primary key, provider_id text not null, label text not null, enabled boolean not null default true, created_at bigint not null, updated_at bigint not null);
CREATE TABLE provider_adapter_data (provider_id text not null, data_key text not null, payload_json text not null, revision bigint not null, primary key(provider_id,data_key));
CREATE TABLE provider_catalog_order (provider_id text not null, model_id text not null, sort_order bigint not null, primary key(provider_id, model_id));
CREATE TABLE provider_connection_attempts (id text primary key, provider_id text not null, account_id text, auth_kind text not null, status text not null, verification_uri text, user_code text, expires_at bigint, error text, updated_at bigint not null);
CREATE TABLE provider_credentials (account_id text primary key, protected_blob text not null, updated_at bigint not null);
CREATE TABLE provider_http_identity (principal_id text primary key references users(id), revision bigint not null check(revision>0), document text not null, updated_at bigint not null);
CREATE TABLE provider_model_catalog (provider_id text not null, model_id text not null, label text not null, payload_json text not null, cached_at bigint not null, primary key(provider_id, model_id));
CREATE TABLE provider_oauth_scopes (attempt_id text primary key, principal_id text not null);
CREATE TABLE provider_pool_audit (sequence integer primary key autoincrement, pool_id text not null, principal_id text not null, revision integer not null, action text not null, at integer not null, unique(pool_id,revision));
CREATE TABLE provider_pool_schema (name text primary key, version integer not null);
CREATE TABLE provider_pools (id text primary key, principal_id text not null, slug text not null, default_provider text, revision integer not null check(revision>0), retired boolean not null default false, payload text not null, updated_at integer not null, unique(principal_id,slug));
CREATE TABLE provider_quota_samples (account_id text primary key, provider_id text not null, principal_id text not null, subject_key text not null, revision bigint not null, observed_at bigint not null, fresh_until bigint not null, payload text not null);
CREATE TABLE provider_remote_usage (provider_id text not null, account_id text not null, usage_json text not null, cached_at bigint not null, primary key(provider_id, account_id));
CREATE TABLE provider_reset_operations (operation_id text primary key, principal_id text not null, provider_id text not null, account_id text not null, subject_key text not null, quota_revision bigint not null, benefit_id text not null, work_id text, state text not null, revision bigint not null default 0, updated_at bigint not null, authority_json text, claimed_at integer, effect_at integer);
CREATE TABLE provider_reset_policies (account_id text primary key, principal_id text not null, revision bigint not null, policy text not null default 'manual_only', reserve_count bigint not null default 0, daily_limit bigint, work_limit bigint);
CREATE TABLE provider_route_capacity (capacity_key text primary key, revision integer not null check(revision>0), max_concurrent integer not null check(max_concurrent>0), quota_blocked boolean, comparison_group text, remaining_ppm integer check(remaining_ppm between 0 and 1000000), next_reset_at integer, cooldown_until integer, observed_at integer not null, valid_until integer not null);
CREATE TABLE provider_route_reservations (id text primary key, principal_id text not null, run_id text not null, logical_id text not null, ordinal integer not null check(ordinal between 0 and 2), pool_id text, alias_id text, pool_revision integer, account_id text not null, subject_key text, tokens integer not null check(tokens>=0), state text not null check(state in ('reserved','dispatching','unknown','completed','rejected','not_sent','partial')), route_json text not null, created_at integer not null, settled_at integer, safe_retry boolean not null default false, failure_scope_json text, unique(principal_id,logical_id,ordinal));
CREATE TABLE provider_route_subject_bindings (account_id text primary key, subject_key text not null, revision integer not null check(revision>0));
CREATE TABLE provider_session_observations(run_id text not null references agent_runs(id) on delete cascade,sequence integer not null,payload_json text not null,primary key(run_id,sequence));
CREATE TABLE provider_sessions(chat_id integer primary key references chats(id) on delete cascade,principal_id text not null,provider_id text not null,account_id text not null,model_id text not null,compatibility text not null,session_id text not null unique,run_id text not null references agent_runs(id),state text not null check(state in ('active','ready','interrupted')),last_message integer not null default 0);
CREATE TABLE provider_tool_bindings (tool_name text primary key, provider_id text not null, account_id text not null references provider_accounts(id) on delete cascade, enabled boolean not null default true, authorization_policy text not null default 'account_enabled', updated_at bigint not null);
CREATE TABLE provider_usage_attempts (attempt_id text primary key, logical_id text not null, principal_id text not null, logical_started_at bigint not null, started_at bigint not null, observed_at bigint not null, revision bigint not null check(revision >= 0), provider_id text not null, account_id text not null, pool_id text, alias_id text, model_id text not null, project_id text, agent_id text, operation text not null, origin text not null, outcome text not null, account_label text not null, payload text not null);
CREATE TABLE root_reports(id integer primary key,child_run_id text unique references agent_runs(id) on delete cascade,job_id text references background_jobs(id) on delete cascade,chat_id integer not null references chats(id) on delete cascade,ready_at integer,outcome text check(outcome in ('completed','failed','cancelled','interrupted')),content text,consumed_message_id integer,blocked text,check((child_run_id is null) <> (job_id is null)),check((ready_at is null and outcome is null and content is null) or (ready_at is not null and outcome is not null and content is not null)));
CREATE TABLE run_original_authority_bindings(run_id text primary key references agent_runs(id) on delete cascade,source_run_id text not null references run_original_authority_roots(run_id) on delete cascade,parent_run_id text references run_original_authority_bindings(run_id) on delete cascade,depth integer not null check(depth>=0),snapshot_hash blob not null check(length(snapshot_hash)=32),principal_id text not null,project_id text,project_epoch integer,bot_id text,bot_epoch integer,check((project_id is null)=(project_epoch is null)),check((bot_id is null)=(bot_epoch is null)),check((parent_run_id is null and run_id=source_run_id and depth=0) or (parent_run_id is not null and run_id<>source_run_id and depth>0)));
CREATE TABLE run_original_authority_roots(run_id text primary key references agent_runs(id) on delete cascade,principal_id text not null,owner_epoch integer not null,origin text not null check(origin in ('session','device','schedule')),session_hash text,origin_epoch integer,device_id text,endpoint_id text,device_hash text,check((origin='session' and session_hash is not null and origin_epoch is not null and device_id is null and endpoint_id is null and device_hash is null) or (origin='device' and session_hash is null and origin_epoch is not null and device_id is not null and endpoint_id is not null and device_hash is not null) or (origin='schedule' and session_hash is null and origin_epoch is null and device_id is null and endpoint_id is null and device_hash is null)));
CREATE TABLE schedule_effect_authority_captures(occurrence_id text primary key references prompt_schedule_occurrences(id) on delete restrict,run_id text not null unique references agent_runs(id) on delete cascade,principal_id text not null,owner_epoch integer not null,bot_id text,bot_epoch integer,destructive integer not null check(destructive in (0,1)));
CREATE TABLE scratch_folders(workspace_id text primary key, chat_id bigint unique);
CREATE TABLE settings_semantic_migrations(name text primary key, applied_at integer not null);
CREATE TABLE single_provider_received_events (
    sequence integer primary key autoincrement,
    principal_id text not null,
    operation_id text not null,
    event_json text not null,
    foreign key(principal_id,operation_id) references accepted_single_provider_operations(principal_id,operation_id) on delete restrict
);
CREATE TABLE skill_preferences (skill_id text primary key,enabled integer not null,updated_at text not null default current_timestamp);
CREATE TABLE task_admission_lock(id integer primary key check(id=1),generation bigint not null);
CREATE TABLE task_executions(task_id bigint primary key references tasks(id) on delete restrict,chat_id bigint not null unique references chats(id) on delete restrict,principal_id text not null references users(id) on delete restrict,operation_id text not null,intent_hash text not null,objective text not null,criteria_json text not null,caller_chat_id bigint references chats(id) on delete restrict,bot_id text,run_id text not null unique references agent_runs(id) on delete restrict,limits_json text not null,model_limit bigint not null,tool_limit bigint not null,worker_limit bigint not null,model_used bigint not null default 0,tool_used bigint not null default 0,deadline bigint not null,limit_reason text,unique(principal_id,operation_id));
CREATE TABLE task_results(task_id bigint not null references task_executions(task_id) on delete restrict,run_id text not null references agent_runs(id) on delete restrict,chat_id bigint not null references chats(id) on delete restrict,status text not null,through_message_id bigint not null,committed_at bigint not null,acknowledged_at bigint,primary key(task_id,run_id));
CREATE TABLE task_steering(task_id bigint not null references task_executions(task_id) on delete restrict,sequence bigint not null,operation_id text not null,message text not null,principal_id text not null references users(id) on delete restrict,received_at bigint not null,applied_message_id bigint references messages(id) on delete restrict,primary key(task_id,sequence),unique(task_id,operation_id));
CREATE TABLE tasks (id integer primary key autoincrement,title text not null,location text,created_at text not null default current_timestamp,updated_at text not null default current_timestamp);
CREATE TABLE tool_policy_settings(principal_id text primary key references users(id), revision integer not null check(revision>0), policy text not null);
CREATE TABLE users (id text primary key, username text not null unique, role text not null, enabled boolean not null default true, created_at bigint not null, updated_at bigint not null);
CREATE TABLE worker_results(run_id text primary key references agent_runs(id) on delete cascade,content text not null);
CREATE TABLE worker_steering(run_id text not null references agent_runs(id) on delete restrict,sequence bigint not null,operation_id text not null,message text not null,principal_id text not null references users(id) on delete restrict,received_at bigint not null,applied_message_id bigint references messages(id) on delete restrict,primary key(run_id,sequence),unique(run_id,operation_id));
CREATE TABLE workflow_definition_versions(principal_id text not null,workflow_id text not null,revision integer not null check(revision>0),definition_json text not null,created_at integer not null,primary key(principal_id,workflow_id,revision),foreign key(principal_id,workflow_id) references workflow_definitions(principal_id,id));
CREATE TABLE workflow_definitions(id text not null,principal_id text not null references users(id),revision integer not null check(revision>0),definition_json text not null,retired integer not null default 0 check(retired in (0,1)),updated_at integer not null,primary key(principal_id,id));
CREATE TABLE workflows (id integer primary key autoincrement,title text not null,location text,created_at text not null default current_timestamp,updated_at text not null default current_timestamp);
CREATE TABLE workspace_selections(principal_id text primary key, workspace_id text not null references workspaces(id));
CREATE TABLE workspaces(id text primary key, principal_id text not null, label text not null, path text not null, device text not null, inode text not null);

-- Default rows inserted by the historical maintenance migration.
INSERT INTO maintenance_retention VALUES (1,1,90);
INSERT INTO infrastructure_write_gate VALUES (1,1,NULL,NULL,'idle');
CREATE INDEX agent_runs_chat_idx on agent_runs(chat_id);
CREATE INDEX agent_runs_parent_idx on agent_runs(parent_run_id);
CREATE UNIQUE INDEX agent_runs_previous_run_unique on agent_runs(previous_run_id) where previous_run_id is not null;
CREATE INDEX auth_sessions_expiry on auth_sessions(expires_at);
CREATE INDEX background_jobs_chat on background_jobs(chat_id,status);
CREATE INDEX bots_principal_idx on bots(principal_id, created_at);
CREATE INDEX browser_downloads_owner on browser_downloads(owner_id,profile,state);
CREATE INDEX composer_draft_conflicts_owner on composer_draft_conflicts(principal_id,chat_id,id);
CREATE INDEX configuration_original_operations_owner_time on configuration_original_operations(principal_id,runtime_id,recorded_at);
CREATE UNIQUE INDEX connector_active_identity on connector_connections(service,identity) where active=1;
CREATE INDEX connector_activity_connection on connector_activity(connection_id,sequence);
CREATE INDEX connector_delivery_pending on connector_deliveries(state,created_at);
CREATE INDEX connector_grant_connection on connector_sender_grants(connection_id,enabled);
CREATE INDEX connector_inbound_pending on connector_inbound(state,created_at);
CREATE UNIQUE INDEX connector_isolated_chat on connector_conversations(chat_id);
CREATE INDEX connector_work_chat on connector_work_admissions(chat_id);
CREATE UNIQUE INDEX conversation_call_chat on conversation_calls(chat_id) where state='active';
CREATE UNIQUE INDEX conversation_call_principal on conversation_calls(principal_id) where state='active';
CREATE INDEX device_notifications_principal_cursor
    ON device_committed_notifications(principal_id, cursor);
CREATE INDEX git_operation_scope_history on git_operation_journal
            (runtime_id, principal_id, project_directory_id, chat_id, sequence desc);
CREATE INDEX hook_definitions_scope on hook_definitions(principal_id,retired,enabled,scope_kind,scope_id,sort_order,id);
CREATE INDEX hook_invocations_activity on hook_invocations(principal_id,hook_id,sequence desc);
CREATE INDEX maintenance_previews_owner on maintenance_previews(principal_id,expires_at);
CREATE INDEX media_operations_owner on media_operations(principal_id,project_id,updated_at);
CREATE UNIQUE INDEX memory_embedding_initializations_single_flight on memory_embedding_initializations(descriptor_id) where state in ('accepted','running','unknown');
CREATE UNIQUE INDEX memory_embedding_one_job_request ON memory_embedding_requests(job_id) WHERE job_id IS NOT NULL;
CREATE INDEX memory_original_operations_owner ON memory_original_operations(principal_id,operation_id);
CREATE INDEX messages_chat_id_idx on messages(chat_id, id);
CREATE INDEX named_secret_audit_page on named_secret_audit(principal_id,secret_id,sequence);
CREATE INDEX named_secrets_owner_page on named_secrets(principal_id,id);
CREATE UNIQUE INDEX pending_questions_run on pending_questions(run_id) where status='pending';
CREATE INDEX prompt_schedule_occurrences_activity on prompt_schedule_occurrences(schedule_id,sequence desc);
CREATE INDEX prompt_schedule_occurrences_dispatch on prompt_schedule_occurrences(state,sequence);
CREATE UNIQUE INDEX prompt_schedule_occurrences_event_source on prompt_schedule_occurrences(schedule_id,schedule_revision,source_run_id) where source_run_id is not null;
CREATE INDEX prompt_schedules_due on prompt_schedules(paused,retired,next_at,id);
CREATE INDEX prompt_schedules_owner on prompt_schedules(principal_id,id);
CREATE UNIQUE INDEX provider_pool_default on provider_pools(principal_id,default_provider) where default_provider is not null;
CREATE INDEX provider_quota_subject on provider_quota_samples(provider_id,subject_key);
CREATE UNIQUE INDEX provider_reset_account_flight on provider_reset_operations(account_id) where state in ('claimed','dispatching','checking_outcome','confirmed');
CREATE UNIQUE INDEX provider_reset_benefit_spend on provider_reset_operations(provider_id,subject_key,benefit_id) where state<>'not_consumed';
CREATE INDEX provider_reset_principal on provider_reset_operations(principal_id,account_id,updated_at);
CREATE UNIQUE INDEX provider_reset_subject_flight on provider_reset_operations(provider_id,subject_key) where state in ('claimed','dispatching','checking_outcome','confirmed');
CREATE INDEX provider_route_pool_pressure on provider_route_reservations(pool_id,state);
CREATE INDEX provider_route_shared_account on provider_route_reservations(account_id,state);
CREATE INDEX provider_route_shared_subject on provider_route_reservations(subject_key,state);
CREATE INDEX provider_usage_account_time on provider_usage_attempts(principal_id,account_id,started_at);
CREATE INDEX provider_usage_principal_time on provider_usage_attempts(principal_id,logical_started_at,logical_id);
CREATE INDEX root_reports_pending on root_reports(chat_id) where ready_at is not null and consumed_message_id is null;
CREATE INDEX run_original_authority_source on run_original_authority_bindings(source_run_id);
CREATE INDEX single_provider_account_pressure on accepted_single_provider_operations(account_id,state);
CREATE INDEX single_provider_subject_pressure on accepted_single_provider_operations(subject_key,state);
CREATE INDEX workflow_definitions_owner on workflow_definitions(principal_id,id);
CREATE TRIGGER accepted_settings_chat_effect_budgets_immutable
before update of run_id,principal_id,model_limit,tool_limit,deadline on accepted_settings_chat_effect_budgets
begin select raise(abort, 'Accepted work limits are immutable'); end;
CREATE TRIGGER composer_submission_receipts_immutable
BEFORE UPDATE ON composer_submission_receipts
BEGIN
    SELECT RAISE(ABORT, 'Original composer acceptance is immutable');
END;
CREATE TRIGGER connector_epoch_account_delete after delete on provider_accounts begin
  insert into connector_authority_epochs(kind,id,epoch) values('account',old.id,1) on conflict(kind,id) do update set epoch=epoch+1;
end;
CREATE TRIGGER connector_epoch_account_insert after insert on provider_accounts begin
  insert into connector_authority_epochs(kind,id,epoch) values('account',new.id,1) on conflict(kind,id) do update set epoch=epoch+1;
end;
CREATE TRIGGER connector_epoch_account_scope_delete after delete on provider_account_scopes begin
  insert into connector_authority_epochs(kind,id,epoch) values('account_scope',old.account_id,1) on conflict(kind,id) do update set epoch=epoch+1;
end;
CREATE TRIGGER connector_epoch_account_scope_insert after insert on provider_account_scopes begin
  insert into connector_authority_epochs(kind,id,epoch) values('account_scope',new.account_id,1) on conflict(kind,id) do update set epoch=epoch+1;
end;
CREATE TRIGGER connector_epoch_account_scope_update after update of account_id,principal_id,valid on provider_account_scopes when old.account_id is not new.account_id or old.principal_id is not new.principal_id or old.valid is not new.valid begin
  insert into connector_authority_epochs(kind,id,epoch) values('account_scope',old.account_id,1) on conflict(kind,id) do update set epoch=epoch+1;
  insert into connector_authority_epochs(kind,id,epoch) select 'account_scope',new.account_id,1 where old.account_id is not new.account_id on conflict(kind,id) do update set epoch=epoch+1;
end;
CREATE TRIGGER connector_epoch_account_update after update of id,provider_id,enabled on provider_accounts when old.id is not new.id or old.provider_id is not new.provider_id or old.enabled is not new.enabled begin
  insert into connector_authority_epochs(kind,id,epoch) values('account',old.id,1) on conflict(kind,id) do update set epoch=epoch+1;
  insert into connector_authority_epochs(kind,id,epoch) select 'account',new.id,1 where old.id is not new.id on conflict(kind,id) do update set epoch=epoch+1;
end;
CREATE TRIGGER connector_epoch_bot_delete after delete on bots begin
  insert into connector_authority_epochs(kind,id,epoch) values('bot',old.id,1) on conflict(kind,id) do update set epoch=epoch+1;
end;
CREATE TRIGGER connector_epoch_bot_insert after insert on bots begin
  insert into connector_authority_epochs(kind,id,epoch) values('bot',new.id,1) on conflict(kind,id) do update set epoch=epoch+1;
end;
CREATE TRIGGER connector_epoch_bot_update after update of id,principal_id,agent_id,instructions,provider,model,thinking_variant,machine,approval_policy on bots when old.id is not new.id or old.principal_id is not new.principal_id or old.agent_id is not new.agent_id or old.instructions is not new.instructions or old.provider is not new.provider or old.model is not new.model or old.thinking_variant is not new.thinking_variant or old.machine is not new.machine or old.approval_policy is not new.approval_policy begin
  insert into connector_authority_epochs(kind,id,epoch) values('bot',old.id,1) on conflict(kind,id) do update set epoch=epoch+1;
  insert into connector_authority_epochs(kind,id,epoch) select 'bot',new.id,1 where old.id is not new.id on conflict(kind,id) do update set epoch=epoch+1;
end;
CREATE TRIGGER connector_epoch_device_delete after delete on iroh_devices begin insert into connector_authority_epochs(kind,id,epoch) values('device',old.id,1) on conflict(kind,id) do update set epoch=epoch+1; end;
CREATE TRIGGER connector_epoch_device_insert after insert on iroh_devices begin insert into connector_authority_epochs(kind,id,epoch) values('device',new.id,1) on conflict(kind,id) do update set epoch=epoch+1; end;
CREATE TRIGGER connector_epoch_device_update after update of id,endpoint_id,user_id,auth_secret_hash,enabled,revoked_at on iroh_devices when old.id is not new.id or old.endpoint_id is not new.endpoint_id or old.user_id is not new.user_id or old.auth_secret_hash is not new.auth_secret_hash or old.enabled is not new.enabled or old.revoked_at is not new.revoked_at begin insert into connector_authority_epochs(kind,id,epoch) values('device',old.id,1) on conflict(kind,id) do update set epoch=epoch+1; insert into connector_authority_epochs(kind,id,epoch) select 'device',new.id,1 where old.id is not new.id on conflict(kind,id) do update set epoch=epoch+1; end;
CREATE TRIGGER connector_epoch_owner_delete after delete on users begin
  insert into connector_authority_epochs(kind,id,epoch) values('owner',old.id,1) on conflict(kind,id) do update set epoch=epoch+1;
end;
CREATE TRIGGER connector_epoch_owner_insert after insert on users begin
  insert into connector_authority_epochs(kind,id,epoch) values('owner',new.id,1) on conflict(kind,id) do update set epoch=epoch+1;
end;
CREATE TRIGGER connector_epoch_owner_update after update of id,role,enabled on users when old.id is not new.id or old.role is not new.role or old.enabled is not new.enabled begin
  insert into connector_authority_epochs(kind,id,epoch) values('owner',old.id,1) on conflict(kind,id) do update set epoch=epoch+1;
  insert into connector_authority_epochs(kind,id,epoch) select 'owner',new.id,1 where old.id is not new.id on conflict(kind,id) do update set epoch=epoch+1;
end;
CREATE TRIGGER connector_epoch_project_delete after delete on workspaces begin
  insert into connector_authority_epochs(kind,id,epoch) values('project',old.id,1) on conflict(kind,id) do update set epoch=epoch+1;
end;
CREATE TRIGGER connector_epoch_project_insert after insert on workspaces begin
  insert into connector_authority_epochs(kind,id,epoch) values('project',new.id,1) on conflict(kind,id) do update set epoch=epoch+1;
end;
CREATE TRIGGER connector_epoch_project_update after update of id,principal_id,path,device,inode on workspaces when old.id is not new.id or old.principal_id is not new.principal_id or old.path is not new.path or old.device is not new.device or old.inode is not new.inode begin
  insert into connector_authority_epochs(kind,id,epoch) values('project',old.id,1) on conflict(kind,id) do update set epoch=epoch+1;
  insert into connector_authority_epochs(kind,id,epoch) select 'project',new.id,1 where old.id is not new.id on conflict(kind,id) do update set epoch=epoch+1;
end;
CREATE TRIGGER connector_epoch_session_delete after delete on auth_sessions begin
  insert into connector_authority_epochs(kind,id,epoch) values('session',old.token_hash,1) on conflict(kind,id) do update set epoch=epoch+1;
end;
CREATE TRIGGER connector_epoch_session_insert after insert on auth_sessions begin
  insert into connector_authority_epochs(kind,id,epoch) values('session',new.token_hash,1) on conflict(kind,id) do update set epoch=epoch+1;
end;
CREATE TRIGGER connector_epoch_session_update after update of token_hash,user_id,expires_at,created_at on auth_sessions when old.token_hash is not new.token_hash or old.user_id is not new.user_id or old.expires_at is not new.expires_at or old.created_at is not new.created_at begin
  insert into connector_authority_epochs(kind,id,epoch) values('session',old.token_hash,1) on conflict(kind,id) do update set epoch=epoch+1;
  insert into connector_authority_epochs(kind,id,epoch) select 'session',new.token_hash,1 where old.token_hash is not new.token_hash on conflict(kind,id) do update set epoch=epoch+1;
end;
CREATE TRIGGER engine_observation_bindings_immutable before update on engine_observation_bindings begin select raise(abort,'Engine observation binding is immutable'); end;
CREATE TRIGGER maintenance_bot_delete_revision after delete on bots begin update maintenance_bot_revisions set revision=revision+1 where bot_id=old.id; end;
CREATE TRIGGER maintenance_bot_insert_revision after insert on bots begin insert into maintenance_bot_revisions(bot_id,revision) values(new.id,1) on conflict(bot_id) do update set revision=revision+1; end;
CREATE TRIGGER maintenance_bot_update_revision after update on bots begin update maintenance_bot_revisions set revision=revision+1 where bot_id=old.id; end;
CREATE TRIGGER maintenance_usage_delete_revision after delete on provider_remote_usage begin update maintenance_usage_cache_revisions set revision=revision+1 where provider_id=old.provider_id and account_id=old.account_id; end;
CREATE TRIGGER maintenance_usage_insert_revision after insert on provider_remote_usage begin insert into maintenance_usage_cache_revisions(provider_id,account_id,revision) values(new.provider_id,new.account_id,1) on conflict(provider_id,account_id) do update set revision=revision+1; end;
CREATE TRIGGER maintenance_usage_update_revision after update on provider_remote_usage begin update maintenance_usage_cache_revisions set revision=revision+1 where provider_id=old.provider_id and account_id=old.account_id; end;
CREATE TRIGGER media_operation_authority_immutable before update on media_operation_authority begin select raise(abort,'Media original proof is immutable'); end;
CREATE TRIGGER memory_embedding_job_revision AFTER INSERT ON embedding_jobs BEGIN
 UPDATE embedding_jobs SET settings_revision=(SELECT revision FROM memory_settings WHERE id=1) WHERE id=NEW.id;
END;
CREATE TRIGGER memory_embedding_request_identity BEFORE UPDATE ON memory_embedding_requests
WHEN NEW.id<>OLD.id OR NEW.principal_id<>OLD.principal_id OR NEW.space_id<>OLD.space_id
 OR NEW.settings_revision<>OLD.settings_revision OR NEW.job_id IS NOT OLD.job_id
 OR NEW.memory_id IS NOT OLD.memory_id OR NEW.memory_version IS NOT OLD.memory_version
 OR NEW.run_id IS NOT OLD.run_id OR NEW.chat_id IS NOT OLD.chat_id OR NEW.source_epochs IS NOT OLD.source_epochs OR NEW.created_at<>OLD.created_at
BEGIN SELECT raise(abort,'Memory embedding request identity is immutable'); END;
CREATE TRIGGER memory_embedding_source_principals_immutable BEFORE UPDATE ON memory_embedding_source_principals
BEGIN SELECT raise(abort,'Embedding source principal is immutable'); END;
CREATE TRIGGER memory_embedding_spaces_immutable BEFORE UPDATE ON memory_embedding_spaces
BEGIN SELECT raise(abort,'Memory embedding space is immutable'); END;
CREATE TRIGGER memory_embedding_spaces_retained BEFORE DELETE ON memory_embedding_spaces
BEGIN SELECT raise(abort,'Memory embedding space is retained'); END;
CREATE TRIGGER memory_original_bot_delete AFTER DELETE ON bots BEGIN
 UPDATE memory_original_scope_epochs SET epoch=epoch+1 WHERE chat_id IN(SELECT id FROM chats WHERE bot_id=OLD.id);
END;
CREATE TRIGGER memory_original_bot_update AFTER UPDATE OF principal_id ON bots
WHEN NEW.principal_id IS NOT OLD.principal_id BEGIN
 UPDATE memory_original_scope_epochs SET epoch=epoch+1 WHERE chat_id IN(SELECT id FROM chats WHERE bot_id=OLD.id);
END;
CREATE TRIGGER memory_original_chat_delete AFTER DELETE ON chats BEGIN
 UPDATE memory_original_scope_epochs SET epoch=epoch+1 WHERE chat_id=OLD.id;
END;
CREATE TRIGGER memory_original_chat_insert AFTER INSERT ON chats BEGIN
 INSERT INTO memory_original_scope_epochs(chat_id,epoch) VALUES(NEW.id,1) ON CONFLICT(chat_id) DO UPDATE SET epoch=epoch+1;
END;
CREATE TRIGGER memory_original_chat_update AFTER UPDATE OF project_id,bot_id ON chats
WHEN NEW.project_id IS NOT OLD.project_id OR NEW.bot_id IS NOT OLD.bot_id BEGIN
 UPDATE memory_original_scope_epochs SET epoch=epoch+1 WHERE chat_id=OLD.id;
END;
CREATE TRIGGER memory_original_exact_intent_immutable BEFORE UPDATE ON memory_original_operations
WHEN NEW.runtime_id IS NOT OLD.runtime_id OR NEW.original_intent IS NOT OLD.original_intent OR NEW.expected_revision IS NOT OLD.expected_revision
BEGIN SELECT raise(abort,'Original memory local intent is immutable'); END;
CREATE TRIGGER memory_original_operations_immutable BEFORE UPDATE ON memory_original_operations
WHEN NEW.operation_id<>OLD.operation_id OR NEW.principal_id<>OLD.principal_id OR NEW.fingerprint<>OLD.fingerprint
 OR NEW.kind<>OLD.kind OR NEW.chat_id IS NOT OLD.chat_id OR NEW.scope_epoch IS NOT OLD.scope_epoch
 OR NEW.intent_key<>OLD.intent_key OR NEW.owner_epoch<>OLD.owner_epoch OR NEW.origin<>OLD.origin
 OR NEW.origin_hash<>OLD.origin_hash OR NEW.origin_epoch<>OLD.origin_epoch
 OR NEW.device_id IS NOT OLD.device_id OR NEW.endpoint_id IS NOT OLD.endpoint_id
 OR NEW.accepted_at<>OLD.accepted_at OR OLD.state<>'unknown'
BEGIN SELECT raise(abort,'Original Memory identity or settled result is immutable'); END;
CREATE TRIGGER memory_original_operations_retained BEFORE DELETE ON memory_original_operations
BEGIN SELECT raise(abort,'Original Memory receipt must be retained'); END;
CREATE TRIGGER memory_original_project_delete AFTER DELETE ON projects BEGIN
 UPDATE memory_original_scope_epochs SET epoch=epoch+1 WHERE chat_id IN(SELECT id FROM chats WHERE project_id=OLD.id);
END;
CREATE TRIGGER memory_original_project_grant_delete AFTER DELETE ON project_owners BEGIN
 UPDATE memory_original_scope_epochs SET epoch=epoch+1 WHERE chat_id IN(SELECT id FROM chats WHERE project_id=OLD.project_id);
END;
CREATE TRIGGER memory_original_project_grant_insert AFTER INSERT ON project_owners BEGIN
 UPDATE memory_original_scope_epochs SET epoch=epoch+1 WHERE chat_id IN(SELECT id FROM chats WHERE project_id=NEW.project_id);
END;
CREATE TRIGGER memory_original_project_grant_update AFTER UPDATE ON project_owners BEGIN
 UPDATE memory_original_scope_epochs SET epoch=epoch+1 WHERE chat_id IN(SELECT id FROM chats WHERE project_id IN(OLD.project_id,NEW.project_id));
END;
CREATE TRIGGER memory_original_run_delete AFTER DELETE ON agent_runs BEGIN
 UPDATE memory_original_scope_epochs SET epoch=epoch+1 WHERE chat_id=OLD.chat_id;
END;
CREATE TRIGGER memory_original_run_insert AFTER INSERT ON agent_runs BEGIN
 UPDATE memory_original_scope_epochs SET epoch=epoch+1 WHERE chat_id=NEW.chat_id;
END;
CREATE TRIGGER memory_original_run_update AFTER UPDATE OF chat_id,root_run_id ON agent_runs
WHEN NEW.chat_id IS NOT OLD.chat_id OR NEW.root_run_id IS NOT OLD.root_run_id BEGIN
 UPDATE memory_original_scope_epochs SET epoch=epoch+1 WHERE chat_id IN(OLD.chat_id,NEW.chat_id);
END;
CREATE TRIGGER memory_original_task_delete AFTER DELETE ON task_executions BEGIN
 UPDATE memory_original_scope_epochs SET epoch=epoch+1 WHERE chat_id IN(SELECT chat_id FROM agent_runs WHERE coalesce(root_run_id,id)=OLD.run_id);
END;
CREATE TRIGGER memory_original_task_insert AFTER INSERT ON task_executions BEGIN
 UPDATE memory_original_scope_epochs SET epoch=epoch+1 WHERE chat_id IN(SELECT chat_id FROM agent_runs WHERE coalesce(root_run_id,id)=NEW.run_id);
END;
CREATE TRIGGER memory_original_task_update AFTER UPDATE OF principal_id,run_id ON task_executions
WHEN NEW.principal_id IS NOT OLD.principal_id OR NEW.run_id IS NOT OLD.run_id BEGIN
 UPDATE memory_original_scope_epochs SET epoch=epoch+1 WHERE chat_id IN(SELECT chat_id FROM agent_runs WHERE coalesce(root_run_id,id) IN(OLD.run_id,NEW.run_id));
END;
CREATE TRIGGER model_settings_chat_deleted after delete on chats begin update model_settings set payload=json_remove(payload,'$.chats."'||old.id||'"'),revision=revision+1 where json_type(payload,'$.chats."'||old.id||'"') is not null; end;
CREATE TRIGGER run_original_authority_bindings_immutable before update on run_original_authority_bindings when not (new.run_id=old.run_id and new.source_run_id=old.source_run_id and new.depth=old.depth and new.principal_id=old.principal_id and new.bot_id is old.bot_id and new.bot_epoch is old.bot_epoch and ((old.project_id is null and old.project_epoch is null and new.project_id is not null and new.project_epoch is not null and old.parent_run_id is null and new.parent_run_id is null) or (old.parent_run_id is not null and new.parent_run_id=old.parent_run_id and new.project_id is old.project_id and new.project_epoch is old.project_epoch and exists(select 1 from agent_runs r where r.id=old.run_id and r.lifecycle_status='queued' and r.cancel_requested_at is null and json_extract(r.request_json,'$.worktree.owner') is not r.id)))) begin select raise(abort,'Original accepted binding permits only once-only Auto narrowing or queued worker checkout attachment'); end;
CREATE TRIGGER run_original_authority_roots_immutable before update on run_original_authority_roots begin select raise(abort,'Original accepted authority is immutable'); end;
CREATE TRIGGER settings97_reset_claim_authority after insert on provider_reset_operations when new.authority_json is null begin update provider_reset_operations set claimed_at=new.updated_at,authority_json=(select json_group_array(json_object('account',account_id,'scope',scope_revision,'policy',policy_revision)) from (select q.account_id,s.revision as scope_revision,coalesce(p.revision,0) as policy_revision from provider_quota_samples q join provider_account_scopes s on s.account_id=q.account_id left join provider_reset_policies p on p.account_id=q.account_id where q.provider_id=new.provider_id and q.subject_key=new.subject_key order by q.account_id)) where operation_id=new.operation_id; end;
CREATE TRIGGER single_provider_intent_immutable
before update of principal_id,operation_id,intent_hash,provider_id,account_id,model_id,model_revision,account_revision,subject_key,subject_revision,request_json,input_ceiling,output_ceiling,deadline,created_at on accepted_single_provider_operations
begin select raise(abort, 'Accepted provider intent is immutable'); end;
