//! Arak without a window: engines, bottles, launching, Steam and Epic.
//!
//! Nothing here knows about the interface. Long work takes a [`task::Task`]
//! and reports through it, so the app and the command line share every path.

pub mod bottle;
pub mod compat;
pub mod core;
pub mod dlc;
pub mod download;
pub mod engine;
pub mod epic;
pub mod paths;
pub mod pe;
pub mod recipe;
pub mod renderer;
pub mod secrets;
pub mod settings;
pub mod shim;
pub mod shortcut;
pub mod steam;
pub mod system;
pub mod task;
pub mod update;
pub mod wine;
