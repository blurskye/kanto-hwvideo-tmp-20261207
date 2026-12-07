-- Preserve the original71012201 journal, including retained protected keys.
CREATE TABLE memory_original_operations(
 operation_id TEXT PRIMARY KEY, principal_id TEXT NOT NULL,
 fingerprint TEXT NOT NULL CHECK(length(fingerprint)=64),
 kind TEXT NOT NULL CHECK(kind IN ('settings','correct','delete','remember','lifecycle')),
 chat_id INTEGER, scope_epoch INTEGER, intent_key TEXT NOT NULL UNIQUE,
 owner_epoch INTEGER NOT NULL, origin TEXT NOT NULL CHECK(origin IN ('session','device')),
 origin_hash TEXT NOT NULL, origin_epoch INTEGER NOT NULL, device_id TEXT, endpoint_id TEXT,
 accepted_at INTEGER NOT NULL,
 state TEXT NOT NULL CHECK(state IN ('unknown','refused','confirmed_settings','confirmed_memory')),
 refusal TEXT, settings_result TEXT, memory_id TEXT, memory_version INTEGER,
 CHECK((chat_id IS NULL)=(scope_epoch IS NULL)),
 CHECK((origin='session' AND device_id IS NULL AND endpoint_id IS NULL) OR (origin='device' AND device_id IS NOT NULL AND endpoint_id IS NOT NULL)),
 CHECK((state='unknown' AND refusal IS NULL AND settings_result IS NULL AND memory_id IS NULL AND memory_version IS NULL)
 OR (state='refused' AND refusal IS NOT NULL AND settings_result IS NULL AND memory_id IS NULL AND memory_version IS NULL)
 OR (state='confirmed_settings' AND settings_result IS NOT NULL AND refusal IS NULL AND memory_id IS NULL AND memory_version IS NULL)
 OR (state='confirmed_memory' AND memory_id IS NOT NULL AND memory_version IS NOT NULL AND refusal IS NULL AND settings_result IS NULL)),
 FOREIGN KEY(memory_id,memory_version) REFERENCES memory_versions(id,version) ON DELETE RESTRICT
);
CREATE INDEX memory_original_operations_owner ON memory_original_operations(principal_id,operation_id);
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
