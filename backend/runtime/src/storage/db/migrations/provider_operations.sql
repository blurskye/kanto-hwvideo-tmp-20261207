-- Genuine bounded single-provider operations, not synthetic agent runs.
create table if not exists accepted_single_provider_operations (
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
create index if not exists single_provider_account_pressure on accepted_single_provider_operations(account_id,state);
create index if not exists single_provider_subject_pressure on accepted_single_provider_operations(subject_key,state);
create table if not exists single_provider_received_events (
    sequence integer primary key autoincrement,
    principal_id text not null,
    operation_id text not null,
    event_json text not null,
    foreign key(principal_id,operation_id) references accepted_single_provider_operations(principal_id,operation_id) on delete restrict
);
create index if not exists single_provider_events_by_operation
    on single_provider_received_events(principal_id,operation_id,sequence);
