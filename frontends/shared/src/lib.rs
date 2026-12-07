//! Reusable nonvisual behavior shared by Kanto's graphical and terminal clients.
//!
//! This crate has no visual framework, transport or database dependency. Diff
//! calculation, semantic command identities and tool/todo projections live
//! here once; each frontend owns only its layout and input adaptation.

pub mod background_pixels;
pub mod commands;
pub mod conversations;
pub mod device_preferences;
pub mod editor;
pub mod memory;
pub mod presentation;
pub mod terminal;
pub mod todos;
pub mod tool_fold;
