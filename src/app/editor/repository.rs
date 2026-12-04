//! The local repository, its base branch and how branches and worktrees
//! are named.

use std::path::PathBuf;

use crate::app::text_field::{TextEdit, TextField};
use crate::branch;
use crate::completion::{self, Completed};
use crate::config::Repository;
use crate::git::RepoInfo;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepoField {
    Path,
    /// Only shown as a choice when the repository has several remotes.
    Remote,
    BaseBranch,
    BranchTemplate,
    WorktreeDir,
}

/// Ticket title used for the examples.
pub const EXAMPLE_TITLE: &str = "Corriger la déconnexion SAML";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoForm {
    pub focus: RepoField,
    pub path: TextField,
    /// The checked repository behind `path`; cleared as soon as it is edited.
    pub info: Option<RepoInfo>,
    pub remote: String,
    pub base_branch: TextField,
    /// Once typed in, the base branch is no longer replaced by the proposal
    /// of a newly chosen remote.
    base_branch_edited: bool,
    pub branch_template: TextField,
    pub worktree_dir: TextField,
    /// Completion choices for the focused field.
    pub choices: Vec<String>,
    /// Why the typed path was refused, until it is edited.
    pub check_error: Option<String>,
}

impl RepoForm {
    /// `editing` keeps the saved base branch instead of proposing one.
    pub fn new(repository: &Repository, editing: bool) -> Self {
        let path = repository.path.display().to_string();
        Self {
            focus: RepoField::Path,
            path: TextField::new(path),
            info: None,
            remote: repository.remote.clone(),
            base_branch: TextField::new(if editing {
                repository.base_branch.as_str()
            } else {
                ""
            }),
            base_branch_edited: editing,
            branch_template: TextField::new(repository.branch_template.clone()),
            worktree_dir: TextField::new(repository.worktree_dir.clone()),
            choices: Vec::new(),
            check_error: None,
        }
    }

    pub fn fields(&self) -> Vec<RepoField> {
        let several_remotes = self.info.as_ref().is_some_and(|i| i.remotes.len() > 1);
        [
            RepoField::Path,
            RepoField::Remote,
            RepoField::BaseBranch,
            RepoField::BranchTemplate,
            RepoField::WorktreeDir,
        ]
        .into_iter()
        .filter(|&f| f != RepoField::Remote || several_remotes)
        .collect()
    }

    /// The path to check: edited since the last check, and not refused as is.
    pub fn path_to_check(&self) -> Option<PathBuf> {
        let typed = self.path.value().trim();
        (self.info.is_none() && !typed.is_empty() && self.check_error.is_none())
            .then(|| completion::expand_home(typed))
    }

    pub fn edit(&mut self, edit: TextEdit) {
        self.choices.clear();
        match self.focus {
            RepoField::Path => {
                self.path.apply(edit);
                self.info = None;
                self.check_error = None;
            }
            RepoField::Remote => match edit {
                TextEdit::Left => self.cycle_remote(-1),
                TextEdit::Right => self.cycle_remote(1),
                _ => {}
            },
            RepoField::BaseBranch => {
                self.base_branch.apply(edit);
                self.base_branch_edited = true;
            }
            RepoField::BranchTemplate => self.branch_template.apply(edit),
            RepoField::WorktreeDir => self.worktree_dir.apply(edit),
        }
    }

    fn cycle_remote(&mut self, offset: isize) {
        let Some(info) = &self.info else { return };
        let count = info.remotes.len() as isize;
        let index = info
            .remotes
            .iter()
            .position(|r| r.name == self.remote)
            .unwrap_or(0) as isize;
        let next = (index + offset).rem_euclid(count) as usize;
        self.remote = info.remotes[next].name.clone();
        self.propose_base_branch();
    }

    fn propose_base_branch(&mut self) {
        if self.base_branch_edited {
            return;
        }
        let proposed = self
            .info
            .as_ref()
            .and_then(|info| info.proposed_base_branch(&self.remote));
        self.base_branch = TextField::new(proposed.unwrap_or_default());
    }

    /// Completes the base branch from the known branches. The path is
    /// completed by the event loop, which reads the disk.
    pub fn complete_branch(&mut self) {
        let Some(info) = &self.info else { return };
        let typed = self.base_branch.value();
        let candidates: Vec<String> = info
            .branches(&self.remote)
            .into_iter()
            .filter(|b| b.to_lowercase().starts_with(&typed.to_lowercase()))
            .collect();
        self.apply_completion(completion::complete(typed, &candidates, ""));
    }

    pub fn complete_path(&mut self, typed: &str, folders: &[String]) {
        // Ignore an answer to an older text.
        if self.path.value() != typed {
            return;
        }
        let separator = completion::separator_in(typed).to_string();
        self.apply_completion(completion::complete(typed, folders, &separator));
        self.info = None;
        self.check_error = None;
    }

    fn apply_completion(&mut self, done: Completed) {
        let field = match self.focus {
            RepoField::Path => &mut self.path,
            RepoField::BaseBranch => &mut self.base_branch,
            _ => return,
        };
        *field = TextField::new(done.value);
        self.choices = done.choices;
    }

    /// Takes the checked repository: its root replaces the typed path.
    pub fn checked(&mut self, info: RepoInfo) {
        self.path = TextField::new(info.root.display().to_string());
        if info.remote(&self.remote).is_none() {
            self.remote = info
                .default_remote()
                .map(|r| r.name.clone())
                .unwrap_or_default();
        }
        self.info = Some(info);
        self.check_error = None;
        self.propose_base_branch();
    }

    /// Why `field` cannot be saved as it is, if anything.
    pub fn field_error(&self, field: RepoField) -> Option<String> {
        let info = self.info.as_ref();
        match field {
            RepoField::Path if self.path.value().trim().is_empty() => {
                Some("Le chemin du dépôt est obligatoire.".into())
            }
            RepoField::Path if info.is_none() => Some(
                self.check_error
                    .clone()
                    .unwrap_or_else(|| "Le dépôt n'a pas encore été vérifié.".into()),
            ),
            RepoField::Path | RepoField::Remote => None,
            RepoField::BaseBranch => {
                let base = self.base_branch.value().trim();
                if base.is_empty() {
                    Some("La branche de base est obligatoire.".into())
                } else if info.is_some_and(|i| !i.has_branch(&self.remote, base)) {
                    Some(format!(
                        "La branche « {base} » n'existe ni dans le dépôt ni sur {}.",
                        self.remote
                    ))
                } else {
                    None
                }
            }
            RepoField::BranchTemplate => {
                branch::check_template(self.branch_template.value().trim()).err()
            }
            RepoField::WorktreeDir => {
                let root = info.map(|i| i.root.clone()).unwrap_or_default();
                branch::check_worktree_dir(self.worktree_dir.value().trim(), &root).err()
            }
        }
    }

    /// The first invalid field, to bring the user back to it.
    pub fn first_error(&self) -> Option<(RepoField, String)> {
        self.fields()
            .into_iter()
            .find_map(|f| self.field_error(f).map(|e| (f, e)))
    }

    /// The repository as entered. Only meaningful once checked.
    pub fn repository(&self) -> Repository {
        Repository {
            path: self
                .info
                .as_ref()
                .map(|i| i.root.clone())
                .unwrap_or_else(|| PathBuf::from(self.path.value().trim())),
            remote: self.remote.clone(),
            base_branch: self.base_branch.value().trim().to_string(),
            branch_template: self.branch_template.value().trim().to_string(),
            worktree_dir: self.worktree_dir.value().trim().to_string(),
        }
    }

    /// URL of the chosen remote, from which the hosting is deduced.
    pub fn remote_url(&self) -> Option<&str> {
        let info = self.info.as_ref()?;
        info.remote(&self.remote).map(|r| r.url.as_str())
    }

    /// Branch name of the example ticket with key `key`, if the template is valid.
    pub fn example_branch(&self, key: &str) -> Option<String> {
        let template = self.branch_template.value().trim();
        branch::check_template(template).ok()?;
        Some(branch::branch_name(template, key, EXAMPLE_TITLE))
    }

    /// Worktree folder of the example branch, once the repository is known.
    pub fn example_worktree(&self, key: &str) -> Option<PathBuf> {
        let root = &self.info.as_ref()?.root;
        let template = self.worktree_dir.value().trim();
        branch::check_worktree_dir(template, root).ok()?;
        Some(branch::worktree_path(
            template,
            root,
            &self.example_branch(key)?,
        ))
    }
}
