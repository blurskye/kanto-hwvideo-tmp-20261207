//! Retained, renderer-neutral project-file editing shared by graphical and terminal clients.
//!
//! Keep the same [`Buffer`] in the feature owner across views; projections borrow it
//! rather than recreating source, selections, composition or Undo history. The
//! piece table stays private. Byte/scalar coordinates, grapheme motion and
//! revision-aware save requests use the existing project-file contracts.
//!
//! This is local unsaved state, not file authorization or persistence. Clients
//! capture their runtime/session/resource context and send [`SaveTicket::request`]
//! through the typed client; only a matching backend snapshot is acknowledged.

mod buffer;
mod language;
pub mod link;
mod text;

pub use buffer::{Buffer, BufferError, Motion, SaveTicket, Selection, ViewState};
pub use language::{incremental_edit, language_id};

#[cfg(test)]
mod tests;
