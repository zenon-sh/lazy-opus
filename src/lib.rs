//! Lazy Opus: a terminal application linking local Git work to tickets.

#[cfg(test)]
mod acceptance;
pub mod app;
pub mod branch;
pub mod completion;
pub mod config;
pub mod git;
pub mod hosting;
pub mod http;
pub mod jira;
pub mod secrets;
pub mod specs;
pub mod statuses;
pub mod ui;
