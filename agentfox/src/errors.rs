//! HTTP-safe daemon errors.

use serde_json::{json, Value};

#[derive(Debug, Clone)]
pub struct DaemonError {
    pub status: u16,
    pub code: String,
    pub message: String,
    pub details: Option<Value>,
}

impl DaemonError {
    pub fn new(status: u16, code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            status,
            code: code.into(),
            message: message.into(),
            details: None,
        }
    }

    pub fn with_details(mut self, details: Value) -> Self {
        self.details = Some(details);
        self
    }

    pub fn to_response(&self) -> Value {
        let mut error = json!({"code": self.code, "message": self.message});
        if let Some(details) = &self.details {
            error["details"] = details.clone();
        }
        json!({"success": false, "error": error})
    }
}

impl std::fmt::Display for DaemonError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for DaemonError {}

pub fn bad_request(message: impl Into<String>) -> DaemonError {
    DaemonError::new(400, "bad_request", message)
}

pub fn unauthorized(message: Option<&str>) -> DaemonError {
    DaemonError::new(
        401,
        "unauthorized",
        message.unwrap_or("Missing or invalid bearer token"),
    )
}

pub fn not_found(message: impl Into<String>) -> DaemonError {
    DaemonError::new(404, "not_found", message)
}

pub fn conflict(message: impl Into<String>) -> DaemonError {
    DaemonError::new(409, "conflict", message)
}

pub fn unsupported(message: impl Into<String>) -> DaemonError {
    DaemonError::new(422, "unsupported", message)
}

pub fn internal(message: impl Into<String>) -> DaemonError {
    DaemonError::new(500, "internal_error", message)
}
