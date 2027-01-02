//! The company's server, as a library so that its tests drive it without a process or a fixed port.

pub mod api;
pub mod config;
pub mod data;
mod directory;
mod excluded_titles;
mod from_app;
pub mod http;
pub mod khairan_file;
mod limits;
pub mod log;
pub mod metrics;
pub mod oauth;
pub mod pages;
pub mod sign_in;
pub mod team_settings;
pub mod version;
