//! The one SQLite credential-value owner, shared by runtime custody handles.
pub use crate::storage::db::queries::credentials::values::{
    CredentialStore, EffectiveValue, ValueSource,
};
