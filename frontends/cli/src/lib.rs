#![recursion_limit = "256"]

mod access;
pub mod app;
mod attachments;
pub mod cli;
mod commands;
mod connection;
pub mod gui;
mod render;
#[cfg(test)]
pub mod session;
pub mod tui;

pub use app::run;
