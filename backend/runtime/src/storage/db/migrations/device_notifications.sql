-- Additive attention publication; no conversation/configuration/identity rewrite.
CREATE TABLE IF NOT EXISTS device_committed_notifications (
    cursor INTEGER PRIMARY KEY AUTOINCREMENT,
    principal_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    event_id TEXT NOT NULL CHECK(length(event_id) BETWEEN 1 AND 128),
    kind_json TEXT NOT NULL,
    UNIQUE(principal_id, event_id)
);
CREATE INDEX IF NOT EXISTS device_notifications_principal_cursor
    ON device_committed_notifications(principal_id, cursor);
