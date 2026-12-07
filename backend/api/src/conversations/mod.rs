//! Groups requests for chat goals, drafts, editing, ordering, access choices and transcript pages.
//! `goals::save_goal`, `drafts::save_composer_draft`, `edit::edit_chat` and
//! `transcript::transcript_page` are the main entry points.
//! It does not implement conversation storage or the agent loop;
//! `kanto_runtime::conversations` and `kanto_runtime::runs` own those jobs.

pub mod access;
pub mod captured_syntax;
pub mod drafts;
pub mod edit;
pub mod goals;
pub mod order;
#[cfg(feature = "server")]
pub(crate) mod read;
#[cfg(feature = "server")]
pub(crate) mod steering;
pub mod todos;
pub mod transcript;
