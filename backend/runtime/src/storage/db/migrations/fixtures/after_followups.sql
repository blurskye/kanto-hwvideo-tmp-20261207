-- Historical ALTERs applied to before_followups.sql.

alter table agent_runs add column lifecycle_status text not null default 'queued';

alter table agent_runs add column phase text not null default 'queued';

alter table agent_runs add column parent_run_id text references agent_runs(id) on delete cascade;

alter table agent_runs add column root_run_id text;

alter table agent_runs add column depth bigint not null default 0;

alter table agent_runs add column cancel_requested_at bigint;

alter table agent_runs add column attempt bigint not null default 0;

create index if not exists agent_runs_parent_idx on agent_runs(parent_run_id);

create index if not exists agent_runs_chat_idx on agent_runs(chat_id);

alter table agent_runs add column reasoning_protocol integer not null default 0;

update agent_runs set lifecycle_status=status,phase='terminal',root_run_id=id;

insert into canonical_schema_migrations values (14,'agent_run_lifecycle',1),(19,'reasoning_protocol',1);

alter table agent_runs add column workflow_paused integer not null default 0 check(workflow_paused in (0,1));

insert into canonical_schema_migrations values (71016902,'workflow_run_pause_v1',1);

alter table agent_runs add column previous_run_id text references agent_runs(id) on delete set null;

create unique index agent_runs_previous_run_unique on agent_runs(previous_run_id) where previous_run_id is not null;

create table background_jobs(id text primary key,chat_id integer not null references chats(id) on delete cascade,started_by_run_id text not null references agent_runs(id) on delete cascade,principal text not null,command text not null,cwd text not null,notify text not null check(notify in ('exit','lines')),status text not null check(status in ('running','exited','stopped','timed_out','interrupted')),exit_code integer,started_at integer not null,ended_at integer,output_path text not null,output_start integer not null default 0,read_offset integer not null default 0);

create index background_jobs_chat on background_jobs(chat_id,status);

create table root_reports(id integer primary key,child_run_id text unique references agent_runs(id) on delete cascade,job_id text references background_jobs(id) on delete cascade,chat_id integer not null references chats(id) on delete cascade,ready_at integer,outcome text check(outcome in ('completed','failed','cancelled','interrupted')),content text,consumed_message_id integer,blocked text,check((child_run_id is null) <> (job_id is null)),check((ready_at is null and outcome is null and content is null) or (ready_at is not null and outcome is not null and content is not null)));

create index root_reports_pending on root_reports(chat_id) where ready_at is not null and consumed_message_id is null;

create unique index agent_run_child_report_once on agent_run_events(run_id,json_extract(event_json,'$.run_id')) where json_extract(event_json,'$.type')='child_run_completed';

insert into canonical_schema_migrations values (71015301,'root_reports_v1',1);

alter table media_operations add column cancel_requested_at integer;

insert into canonical_schema_migrations values (71015421,'media_operation_cancellation',1);

alter table media_operations add column remote_operation text;

create table media_operation_authority(operation_id text primary key references media_operations(operation_id) on delete cascade,principal_id text not null,origin text not null check(origin in ('session','device','run')),owner_epoch integer,session_hash text,device_id text,endpoint_id text,device_hash text,origin_epoch integer,run_id text,chat_id integer,check((origin='session' and owner_epoch is not null and session_hash is not null and origin_epoch is not null and device_id is null and endpoint_id is null and device_hash is null and run_id is null) or (origin='device' and owner_epoch is not null and session_hash is null and origin_epoch is not null and device_id is not null and endpoint_id is not null and device_hash is not null and run_id is null) or (origin='run' and owner_epoch is null and session_hash is null and origin_epoch is null and device_id is null and endpoint_id is null and device_hash is null and run_id is not null)));

create trigger media_operation_authority_immutable before update on media_operation_authority begin select raise(abort,'Media original proof is immutable'); end;

insert into canonical_schema_migrations values (71019301,'media_remote_jobs_and_original_proof_v1',1);

alter table prompt_schedule_occurrences add column source_run_id text;

create unique index prompt_schedule_occurrences_event_source on prompt_schedule_occurrences(schedule_id,schedule_revision,source_run_id) where source_run_id is not null;

insert into canonical_schema_migrations values (71019202,'schedule_event_occurrences_v1',1);

alter table provider_reset_operations add column authority_json text;

alter table provider_reset_operations add column claimed_at integer;

alter table provider_reset_operations add column effect_at integer;

create trigger if not exists settings97_reset_claim_authority after insert on provider_reset_operations when new.authority_json is null begin update provider_reset_operations set claimed_at=new.updated_at,authority_json=(select json_group_array(json_object('account',account_id,'scope',scope_revision,'policy',policy_revision)) from (select q.account_id,s.revision as scope_revision,coalesce(p.revision,0) as policy_revision from provider_quota_samples q join provider_account_scopes s on s.account_id=q.account_id left join provider_reset_policies p on p.account_id=q.account_id where q.provider_id=new.provider_id and q.subject_key=new.subject_key order by q.account_id)) where operation_id=new.operation_id; end;

insert into canonical_schema_migrations values (710048,'settings_reset_shared_authority',1);
