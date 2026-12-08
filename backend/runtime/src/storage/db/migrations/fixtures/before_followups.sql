-- Historical CREATE statements retained at 938b97cb.

create table if not exists users (id text primary key, username text not null unique, role text not null, enabled boolean not null default true, created_at bigint not null, updated_at bigint not null);

create table if not exists workspaces(id text primary key, principal_id text not null, label text not null, path text not null, device text not null, inode text not null);

create table if not exists provider_accounts (id text primary key, provider_id text not null, label text not null, enabled boolean not null default true, created_at bigint not null, updated_at bigint not null);

create table if not exists provider_credentials (account_id text primary key, protected_blob text not null, updated_at bigint not null);

create table if not exists chats (id integer primary key autoincrement, title text not null, project_id integer references projects(id) on delete set null, created_at text not null default current_timestamp, updated_at text not null default current_timestamp);

create table if not exists messages (id integer primary key autoincrement, chat_id integer not null references chats(id) on delete cascade, role text not null, content text not null, tool_name text, tool_title text, tool_target text, tool_success integer, created_at text not null default current_timestamp);

create table if not exists chat_runtime_selections (chat_id integer primary key references chats(id) on delete cascade, agent_id text not null, provider_id text not null, model_id text not null, thinking_variant text not null, updated_at text not null default current_timestamp);

create table if not exists default_runtime_selection (id integer primary key check(id = 1), agent_id text not null, provider_id text not null, model_id text not null, thinking_variant text not null, updated_at text not null default current_timestamp);

create table if not exists chat_engine_sessions (chat_id integer not null references chats(id) on delete cascade, engine text not null, session_id text not null, primary key(chat_id, engine));

create table if not exists projects (id integer primary key autoincrement, title text not null, location text, created_at text not null default current_timestamp, updated_at text not null default current_timestamp);

create table if not exists app_preferences (id integer primary key check(id=1), display_name text not null default '', custom_instructions text not null default '', composer_motion integer not null default 1, updated_at text not null default current_timestamp);

create table if not exists named_secrets(id text primary key, principal_id text not null references users(id), project_id text references workspaces(id), revision integer not null check(revision>0), definition text not null, value_key text, revoked boolean not null default false, deleted boolean not null default false, updated_at integer not null);

create table if not exists agent_runs(id text primary key,chat_id integer not null references chats(id) on delete cascade,request_json text not null,status text not null check(status in ('queued','running','completed','failed')),error text,created_at text not null default current_timestamp,updated_at text not null default current_timestamp);

create table if not exists agent_run_events(run_id text not null references agent_runs(id) on delete cascade,sequence integer not null,event_json text not null,created_at text not null default current_timestamp,primary key(run_id,sequence));

create table if not exists memory_settings(id integer primary key check(id=1),revision integer not null default 1,mode text not null default 'off' check(mode in ('off','file','direct','agent')),agent_model text,context_budget_tokens integer not null default 2000,embedding_descriptor text,updated_at text not null default current_timestamp);

create table if not exists memory_versions(id text not null,version integer not null,scope_kind text not null check(scope_kind in ('session','workspace','user')),scope_id integer not null,owner_id text not null default '',title text not null,folder text not null default '',kind text not null,applies_when text,content text not null,pinned integer not null default 0,lifecycle text not null,provenance_json text not null,sources_json text not null,desired_embedding_space text,created_at text not null default current_timestamp,updated_at text not null default current_timestamp,primary key(id,version));

create table if not exists memory_mutations(mutation_id text primary key,request_hash text not null,memory_id text not null,version integer not null,created_at text not null default current_timestamp,foreign key(memory_id,version) references memory_versions(id,version));

create table if not exists embedding_jobs(id text primary key,memory_id text not null,memory_version integer not null,embedding_space text not null,action text not null,state text not null default 'pending',attempts integer not null default 0,lease_expires_at text,error text,vector_generation text,created_at text not null default current_timestamp,updated_at text not null default current_timestamp,foreign key(memory_id,memory_version) references memory_versions(id,version));

create table if not exists memory_embedding_initializations(operation_id text primary key,principal_id text not null,descriptor_id text not null,settings_revision integer not null,state text not null check(state in ('accepted','running','completed','failed','unknown')));

create table if not exists media_settings (principal_id text primary key references users(id), revision integer not null check(revision>0), payload text not null);

create table if not exists media_operations (operation_id text primary key, principal_id text not null references users(id), project_id text not null, revision integer not null check(revision>0), fingerprint text not null, view_json text not null, state text not null, transcript text, updated_at integer not null);

create table if not exists prompt_schedules(id text primary key,principal_id text not null references users(id) on delete restrict,revision integer not null check(revision>0),definition_json text not null,paused integer not null check(paused in (0,1)),retired integer not null default 0 check(retired in (0,1)),next_at integer,created_at integer not null,updated_at integer not null);

create table if not exists prompt_schedule_occurrences(sequence integer primary key autoincrement,id text not null unique,schedule_id text not null references prompt_schedules(id) on delete restrict,principal_id text not null references users(id) on delete restrict,schedule_revision integer not null,due_at integer not null,observed_at integer not null,manual integer not null check(manual in (0,1)),omitted integer not null default 0,state text not null check(state in ('pending_confirmation','queued','admitting','checking_admission','submitted','skipped','blocked')),reason text,definition_json text not null,operation_id text not null,intent_hash text not null,manual_key text,confirmed integer not null default 0 check(confirmed in (0,1)),task_id integer,chat_id integer,run_id text,unique(principal_id,operation_id),unique(principal_id,manual_key));

create table if not exists provider_reset_operations (operation_id text primary key, principal_id text not null, provider_id text not null, account_id text not null, subject_key text not null, quota_revision bigint not null, benefit_id text not null, work_id text, state text not null, revision bigint not null default 0, updated_at bigint not null);

create table canonical_schema_migrations(version integer primary key,name text not null,applied_at integer not null);

insert into canonical_schema_migrations values(1,'chat_core',1),(2,'app_preferences',1),(4,'agent_runs',1),(6,'memory',1),(710043,'settings_media_operation_custody',1);

insert into users values('owner','owner','admin',1,1,1);

insert into projects(id,title,location) values(7,'Saved project','/disposable/project');

insert into workspaces values('folder','owner','Saved folder','/disposable/project','1','2');

insert into chats(id,title,project_id) values(11,'Saved chat',7);

insert into messages(id,chat_id,role,content) values(13,11,'user','日本語 👩‍💻 retained message');

insert into app_preferences(id,display_name,custom_instructions,composer_motion) values(1,'Saved name','Keep these instructions',0);

insert into provider_accounts values('account','fixture','Saved account',0,1,1);

insert into provider_credentials values('account','opaque encrypted credential',1);

insert into named_secrets values('secret','owner','folder',1,'opaque definition','protected-value-key',0,0,1);

insert into agent_runs(id,chat_id,request_json,status) values('old-run',11,'{}','completed');

insert into memory_settings(id,mode) values(1,'off');

insert into memory_versions(id,version,scope_kind,scope_id,owner_id,title,kind,content,lifecycle,provenance_json,sources_json) values('memory',1,'user',0,'owner','Saved memory','fact','Exact memory bytes','active','"fixture"','[]');

insert into media_operations values('media','owner','folder',1,'fingerprint','{"operation_id":"media","revision":1,"kind":"speech","state":"completed","attachments":[],"usage":{},"selection":{"kind":"pool_alias","pool_id":"pool","alias_id":"speech","revision":1},"provider_id":"fixture","account_id":"account","model_id":"speech"}','completed',null,1);

insert into provider_reset_operations(operation_id,principal_id,provider_id,account_id,subject_key,quota_revision,benefit_id,state,updated_at) values('reset','owner','fixture','account','subject',1,'benefit','dispatching',1);
