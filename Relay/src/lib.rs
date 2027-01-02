//! The core of the relay that keeps AI CLIs running in conversation. It knows nothing about the screen, the network, or notifications.
pub mod access;
pub mod adapter;
pub mod attachments;
pub mod api;
pub mod board;
pub mod claude;
pub mod docs;
pub mod codex;
pub mod delegate;
pub mod models;
pub mod proc;
pub mod push;
pub mod serve;
pub mod sessions;
pub mod updates;
pub mod usage;
pub mod work;
