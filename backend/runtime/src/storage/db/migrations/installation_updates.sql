-- Guarded installation intent; never store commands, secrets or canonical content.
CREATE TABLE IF NOT EXISTS installation_update_previews (
    preview_id TEXT PRIMARY KEY,
    principal_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    revision INTEGER NOT NULL,
    candidate_id TEXT NOT NULL,
    preview_json TEXT NOT NULL,
    capture_json TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS installation_update_operations (
    operation_id TEXT PRIMARY KEY,
    principal_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    request_json TEXT NOT NULL,
    capture_json TEXT NOT NULL,
    outcome_json TEXT NOT NULL,
    dispatched INTEGER NOT NULL DEFAULT 0 CHECK(dispatched IN (0,1))
);
