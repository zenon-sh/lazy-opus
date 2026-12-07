//! The configuration file, as stored on disk. Secrets are never stored here:
//! only [`SecretRef`]s pointing to the OS credential store.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Version written by this build. Older files will be migrated here when the
/// format changes; newer ones are refused rather than silently rewritten.
pub const CURRENT_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Config {
    pub version: u32,
    /// Id of the active project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_project: Option<String>,
    #[serde(default)]
    pub projects: Vec<Project>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            version: CURRENT_VERSION,
            active_project: None,
            projects: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Project {
    /// Stable identifier: secret references and the active project use it,
    /// so renaming a project breaks nothing.
    pub id: String,
    pub name: String,
    pub repository: Repository,
    pub hosting: Hosting,
    pub tickets: Tickets,
    #[serde(default, skip_serializing_if = "is_default")]
    pub statuses: Statuses,
    #[serde(default, skip_serializing_if = "is_default")]
    pub worktree_prep: WorktreePrep,
    /// Where the project's specs are written, always outside its repository;
    /// next to the configuration when absent (`specs::default_dir`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub specs_dir: Option<PathBuf>,
}

/// Keeps empty sections out of the written file.
fn is_default<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Repository {
    pub path: PathBuf,
    pub remote: String,
    pub base_branch: String,
    /// Branch name template, e.g. `{key}-{slug}`. The ticket key always comes first.
    pub branch_template: String,
    /// Worktree folder template, relative to the repository, e.g. `../{branch}`.
    pub worktree_dir: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    GitHub,
    GitLab,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hosting {
    pub platform: Platform,
    pub host: String,
    /// `owner/name` on GitHub, the project path on GitLab.
    pub repository: String,
    pub auth: HostingAuth,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum HostingAuth {
    /// Reuse the token of the platform CLI (`gh` or `glab`), read at each use.
    Cli,
    Token {
        secret: SecretRef,
    },
}

/// Name of an entry in the OS credential store. Never the secret itself.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SecretRef(pub String);

/// Basic tickets are always available; Jira is optional.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tickets {
    /// Key prefix of basic tickets, e.g. `ZEN` for `ZEN-12`.
    pub basic_prefix: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jira: Option<Jira>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Jira {
    /// Site URL, e.g. `https://example.atlassian.net`.
    pub site: String,
    pub email: String,
    pub token: SecretRef,
    pub project_key: String,
    /// Filter of the tracked tickets.
    pub jql: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Statuses {
    #[serde(default, skip_serializing_if = "is_default")]
    pub transitions: GitTransitions,
    /// Every status of the workflow, with how it is displayed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub list: Vec<Status>,
}

/// Status (by id) to move a ticket to at each Git step. `None` disables the step.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitTransitions {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch_created: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_ready: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merged: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StatusCategory {
    Todo,
    InProgress,
    Done,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Status {
    pub id: String,
    pub name: String,
    pub category: StatusCategory,
    pub icon: String,
    /// A ratatui color: a name (`green`) or `#rrggbb`.
    pub color: String,
    /// Outside the normal path (e.g. Blocked, Paused, Cancelled).
    #[serde(default, skip_serializing_if = "is_default")]
    pub off_path: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreePrep {
    /// Shell running the commands; the platform default when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell: Option<String>,
    /// Untracked files copied from the main repository, relative to it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<PathBuf>,
    /// Run in order from the worktree; the first failure stops the preparation.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub commands: Vec<PrepCommand>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrepCommand {
    pub run: String,
    #[serde(default)]
    pub when: Condition,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Condition {
    #[default]
    Always,
    /// Only if this file differs from the one in the main repository.
    FileChanged { path: PathBuf },
}
