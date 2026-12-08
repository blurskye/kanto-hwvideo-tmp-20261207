use serde::Serialize;
use std::fs::{self, File, OpenOptions};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// CLI session-log event. This is an export/diagnostic projection owned by the
/// terminal frontend, not a canonical chat record.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Event {
    pub timestamp: u64,
    pub kind: EventKind,
    pub message: String,
}

impl Event {
    pub fn new(kind: EventKind, message: impl Into<String>) -> anyhow::Result<Self> {
        Ok(Self {
            timestamp: SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs(),
            kind,
            message: message.into(),
        })
    }
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    SessionCreated,
    UserMessage,
    AssistantMessage,
    System,
}

#[derive(Debug, Clone)]
pub struct SessionStore {
    data_dir: PathBuf,
}

impl SessionStore {
    pub fn default_local() -> anyhow::Result<Self> {
        Ok(Self::new(kanto_platform::paths::default_data_dir()?))
    }

    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        Self {
            data_dir: data_dir.into(),
        }
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn sessions_dir(&self) -> PathBuf {
        self.data_dir.join("sessions")
    }

    pub fn extensions_dir(&self) -> PathBuf {
        self.data_dir.join("extensions")
    }

    pub fn ensure(&self) -> anyhow::Result<()> {
        fs::create_dir_all(self.sessions_dir())?;
        fs::create_dir_all(self.extensions_dir())?;
        Ok(())
    }

    pub fn create_session(&self, kind: &str) -> anyhow::Result<SessionLog> {
        self.ensure()?;
        let id = format!("{kind}-{}", Event::new(EventKind::System, "")?.timestamp);
        let path = self.sessions_dir().join(format!("{id}.jsonl"));
        File::create(&path)?;

        let session = SessionLog { id, path };
        session.append(EventKind::SessionCreated, kind)?;
        Ok(session)
    }

    pub fn list_sessions(&self) -> anyhow::Result<Vec<PathBuf>> {
        self.ensure()?;
        let mut sessions = fs::read_dir(self.sessions_dir())?
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                path.extension()
                    .is_some_and(|extension| extension == "jsonl")
            })
            .collect::<Vec<_>>();
        sessions.sort();
        Ok(sessions)
    }
}

#[derive(Debug, Clone)]
pub struct SessionLog {
    pub id: String,
    pub path: PathBuf,
}

impl SessionLog {
    pub fn append(&self, kind: EventKind, message: impl Into<String>) -> anyhow::Result<()> {
        let event = Event::new(kind, message)?;
        let mut file = OpenOptions::new().append(true).open(&self.path)?;
        serde_json::to_writer(&mut file, &event)?;
        use std::io::Write as _;
        writeln!(file)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serializes_event_kind_as_snake_case() {
        let value = serde_json::to_string(&EventKind::UserMessage).unwrap();
        assert_eq!(value, "\"user_message\"");
    }

    #[test]
    fn sessions_dir_lives_under_data_dir() {
        let store = SessionStore::new("/tmp/kanto-test");
        assert_eq!(
            store.sessions_dir(),
            PathBuf::from("/tmp/kanto-test/sessions")
        );
    }

    #[test]
    fn extensions_dir_lives_under_data_dir() {
        let store = SessionStore::new("/tmp/kanto-test");
        assert_eq!(
            store.extensions_dir(),
            PathBuf::from("/tmp/kanto-test/extensions")
        );
    }
}
