//! Sidebar chat ordering: rank, lock and browse. The persisted arrangement and
//! its statements live in `crate::storage::db::queries::conversations::sidebar`.

mod repository;
pub use repository::{match_count, migrate, move_chat, page, place, MoveChat};
