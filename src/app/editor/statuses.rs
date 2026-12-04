//! Statuses: the workflow (fixed for basic tickets, read from Jira), the
//! status each Git step moves a ticket to, and how each status is shown.

use crate::app::text_field::{TextEdit, TextField};
use crate::config::{GitTransitions, Project, Status, Statuses};
use crate::statuses::{self, WorkflowStatus};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitStep {
    BranchCreated,
    ReviewReady,
    Merged,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusField {
    Step(GitStep),
    /// A status of the workflow, by its row.
    Status(usize),
}

/// Where the statuses come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Workflow {
    Basic,
    /// Read from this Jira project.
    Jira(String),
    /// The Jira workflow is not read yet.
    Unread,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadState {
    Idle,
    Loading(String),
    /// Reading this project's workflow failed; not tried again until `r`
    /// or another project.
    Failed {
        key: String,
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusRow {
    pub status: Status,
    pub icon: TextField,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusesForm {
    pub focus: StatusField,
    /// On the normal path first, the others at the end.
    pub rows: Vec<StatusRow>,
    pub transitions: GitTransitions,
    pub workflow: Workflow,
    pub load: LoadState,
}

const STEPS: [GitStep; 3] = [
    GitStep::BranchCreated,
    GitStep::ReviewReady,
    GitStep::Merged,
];

impl StatusesForm {
    /// `project` has its effective statuses (see [`statuses::effective`]).
    pub fn new(project: &Project) -> Self {
        let workflow = match &project.tickets.jira {
            None => Workflow::Basic,
            Some(_) if project.statuses.list.is_empty() => Workflow::Unread,
            Some(jira) => Workflow::Jira(jira.project_key.clone()),
        };
        let mut form = Self {
            focus: StatusField::Step(GitStep::BranchCreated),
            rows: Vec::new(),
            transitions: GitTransitions::default(),
            workflow,
            load: LoadState::Idle,
        };
        form.set(project.statuses.clone());
        form
    }

    fn set(&mut self, statuses: Statuses) {
        self.rows = statuses
            .list
            .into_iter()
            .map(|status| StatusRow {
                icon: TextField::new(status.icon.clone()),
                status,
            })
            .collect();
        self.transitions = statuses.transitions;
    }

    pub fn fields(&self) -> Vec<StatusField> {
        STEPS
            .into_iter()
            .map(StatusField::Step)
            .chain((0..self.rows.len()).map(StatusField::Status))
            .collect()
    }

    pub fn statuses(&self) -> Statuses {
        Statuses {
            transitions: self.transitions.clone(),
            list: self.rows.iter().map(StatusRow::status).collect(),
        }
    }

    pub fn step(&self, step: GitStep) -> Option<&str> {
        step_of(&self.transitions, step)
    }

    fn step_mut(&mut self, step: GitStep) -> &mut Option<String> {
        match step {
            GitStep::BranchCreated => &mut self.transitions.branch_created,
            GitStep::ReviewReady => &mut self.transitions.review_ready,
            GitStep::Merged => &mut self.transitions.merged,
        }
    }

    /// The status named by `id`, as it will be saved.
    pub fn status(&self, id: &str) -> Option<Status> {
        self.rows
            .iter()
            .find(|r| r.status.id == id)
            .map(StatusRow::status)
    }

    /// `h`/`l`: the next status of a step (or « désactivé »), the next color
    /// of a status.
    pub fn choose(&mut self, offset: isize) {
        match self.focus {
            StatusField::Step(step) => {
                let mut choices: Vec<Option<String>> = vec![None];
                choices.extend(self.rows.iter().map(|r| Some(r.status.id.clone())));
                let current = self.step_mut(step);
                let index = choices.iter().position(|c| c == current).unwrap_or(0) as isize;
                let len = choices.len() as isize;
                *current = choices[(index + offset).rem_euclid(len) as usize].clone();
            }
            StatusField::Status(row) => {
                if let Some(row) = self.rows.get_mut(row) {
                    row.status.color = statuses::next_color(&row.status.color, offset).into();
                }
            }
        }
    }

    /// Text typed into the focused status' icon.
    pub fn edit(&mut self, edit: TextEdit) {
        if let StatusField::Status(row) = self.focus
            && let Some(row) = self.rows.get_mut(row)
        {
            row.icon.apply(edit);
        }
    }

    /// `o`: sets the focused status apart from the normal path, or back.
    /// Its row moves; the focus follows it.
    pub fn toggle_off_path(&mut self) {
        let StatusField::Status(row) = self.focus else {
            return;
        };
        let Some(id) = self.rows.get_mut(row).map(|r| {
            r.status.off_path = !r.status.off_path;
            r.status.id.clone()
        }) else {
            return;
        };
        self.rows.sort_by_key(|r| r.status.off_path);
        if let Some(row) = self.rows.iter().position(|r| r.status.id == id) {
            self.focus = StatusField::Status(row);
        }
    }

    /// The tickets mode changed: back to the saved statuses when the mode is
    /// the saved one, else the basic workflow or a Jira one to read.
    pub fn mode_changed(&mut self, jira: bool, original: &Project) {
        self.load = LoadState::Idle;
        let saved = StatusesForm::new(original);
        if jira == original.tickets.jira.is_some() {
            *self = Self {
                focus: self.focus,
                ..saved
            };
        } else if jira {
            self.workflow = Workflow::Unread;
            self.set(Statuses::default());
        } else {
            self.workflow = Workflow::Basic;
            self.set(statuses::basic());
        }
        if let StatusField::Status(row) = self.focus
            && row >= self.rows.len()
        {
            self.focus = StatusField::Step(GitStep::Merged);
        }
    }

    /// The Jira project whose workflow should be read now, if any:
    /// not read yet for `key`, not being read, and not failed (unless `force`).
    pub fn to_load(&self, key: &str, force: bool) -> bool {
        if matches!(&self.load, LoadState::Loading(_)) {
            return false;
        }
        if force {
            return true;
        }
        let failed = matches!(&self.load, LoadState::Failed { key: k, .. } if k == key);
        let read = self.workflow == Workflow::Jira(key.to_string());
        !failed && !read
    }

    /// The workflow of `key` was read: the statuses still there keep their
    /// look, the steps aiming at a status that is gone get a proposed one.
    pub fn loaded(&mut self, key: String, found: Vec<WorkflowStatus>) {
        self.load = LoadState::Idle;
        let old = self.statuses();
        let list = statuses::merge(statuses::from_jira(found), &old.list);
        let transitions = if self.workflow == Workflow::Unread {
            statuses::default_transitions(&list)
        } else {
            statuses::keep_transitions(&old.transitions, &list)
        };
        self.workflow = Workflow::Jira(key);
        self.set(Statuses { transitions, list });
        if let StatusField::Status(row) = self.focus
            && row >= self.rows.len()
        {
            self.focus = StatusField::Step(GitStep::Merged);
        }
    }
}

/// The status a Git step moves a ticket to, if the step is enabled.
pub fn step_of(transitions: &GitTransitions, step: GitStep) -> Option<&str> {
    match step {
        GitStep::BranchCreated => &transitions.branch_created,
        GitStep::ReviewReady => &transitions.review_ready,
        GitStep::Merged => &transitions.merged,
    }
    .as_deref()
}

impl StatusRow {
    /// The status as saved: an empty icon gets the proposed one.
    pub fn status(&self) -> Status {
        let icon = self.icon.value().trim();
        let icon = if icon.is_empty() {
            let status = &self.status;
            statuses::default_look(&status.name, status.category, status.off_path).0
        } else {
            icon
        };
        Status {
            icon: icon.to_string(),
            ..self.status.clone()
        }
    }
}
