//! Creating and editing a project in the main view: every field on one flat
//! page, browsed vim-style. Input lives in [`Editor`] until it is saved
//! (`:w`, `Ctrl+s`): only then is the configuration changed.

pub mod hosting;
pub mod repository;
pub mod statuses;
pub mod tickets;
pub mod worktree;

use std::path::{Path, PathBuf};

use super::keymap::Action;
use super::text_field::{TextEdit, TextField};
use super::{AfterSave, App, Done, Effect, Modal};
use crate::branch;
use crate::completion;
use crate::config::{
    Hosting, HostingAuth, Platform, Project, Repository, SecretRef, Statuses, Tickets, WorktreePrep,
};
use crate::specs;
use crate::statuses::effective;
use hosting::{HostingField, HostingForm, TestState};
use repository::{RepoField, RepoForm};
use statuses::{LoadState, StatusField, StatusesForm, step_of};
use tickets::{CountState, JiraState, KnownToken, TicketsField, TicketsForm};
use worktree::{PrepField, PrepForm};

/// A field of the editor, in display order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Name,
    Repo(RepoField),
    /// Where the specs are written; empty for the default folder.
    SpecsDir,
    Hosting(HostingField),
    Tickets(TicketsField),
    Statuses(StatusField),
    Prep(PrepField),
}

/// A connection test that failed while saving.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailedTest {
    Hosting,
    Jira,
}

impl FailedTest {
    /// The field to fix after declining to save anyway.
    fn field(self) -> Field {
        match self {
            FailedTest::Hosting => Field::Hosting(HostingField::Auth),
            FailedTest::Jira => Field::Tickets(TicketsField::Token),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Editor {
    /// The edited project as saved, or defaults for a new one.
    original: Project,
    /// `false` for a project never saved: a draft at the end of the list.
    pub editing: bool,
    pub focus: Field,
    /// Typing into the focused field (`i`), until `Échap` or `Ctrl+c`.
    pub inserting: bool,
    pub name: TextField,
    pub repo: RepoForm,
    pub specs_dir: TextField,
    /// Completion choices for the specs folder.
    pub specs_choices: Vec<String>,
    pub hosting: HostingForm,
    pub tickets: TicketsForm,
    pub statuses: StatusesForm,
    pub prep: PrepForm,
    /// Why the focused field cannot be saved, shown under it.
    pub error: Option<String>,
    /// A save is under way: its connection tests are running.
    pub saving: bool,
    /// Failed tests the user chose to save anyway, for the current save.
    accepted: Vec<FailedTest>,
    /// The vim command line (`:w`, `:q`…), open after `:`.
    pub command: Option<TextField>,
    /// Leave the editor once the save succeeds (`:wq`, `:x`).
    quit_after_save: bool,
}

impl Editor {
    /// A new project, with `known` Jira tokens of the other projects.
    pub fn create(known: Vec<KnownToken>) -> Self {
        Self::new(new_project(), false, known)
    }

    pub fn edit(project: &Project, known: Vec<KnownToken>) -> Self {
        Self::new(project.clone(), true, known)
    }

    fn new(mut original: Project, editing: bool, known: Vec<KnownToken>) -> Self {
        // Basic tickets without saved statuses follow the basic workflow.
        original.statuses = effective(&original);
        let mut tickets = TicketsForm::new(&original.tickets, editing);
        tickets.known = known;
        Self {
            name: TextField::new(original.name.clone()),
            repo: RepoForm::new(&original.repository, editing),
            specs_dir: TextField::new(
                original
                    .specs_dir
                    .as_ref()
                    .map(|dir| dir.display().to_string())
                    .unwrap_or_default(),
            ),
            specs_choices: Vec::new(),
            hosting: HostingForm::new(&original.hosting, editing),
            tickets,
            statuses: StatusesForm::new(&original),
            prep: PrepForm::new(&original.worktree_prep),
            original,
            editing,
            focus: Field::Name,
            inserting: false,
            error: None,
            saving: false,
            accepted: Vec::new(),
            command: None,
            quit_after_save: false,
        }
    }

    /// Id of the edited project; empty for a draft.
    pub fn id(&self) -> &str {
        &self.original.id
    }

    /// Whether keys are read as text: typed into a field or the command line.
    pub fn reads_text(&self) -> bool {
        self.inserting || self.command.is_some()
    }

    /// The editable fields, in display order.
    pub fn fields(&self) -> Vec<Field> {
        let mut fields = vec![Field::Name];
        fields.extend(self.repo.fields().into_iter().map(Field::Repo));
        fields.push(Field::SpecsDir);
        fields.extend(self.hosting.fields().into_iter().map(Field::Hosting));
        fields.extend(self.tickets.fields().into_iter().map(Field::Tickets));
        fields.extend(self.statuses.fields().into_iter().map(Field::Statuses));
        fields.extend(self.prep.fields().into_iter().map(Field::Prep));
        fields
    }

    fn move_focus(&mut self, offset: isize) {
        let fields = self.fields();
        let index = fields.iter().position(|&f| f == self.focus).unwrap_or(0);
        let target = index.saturating_add_signed(offset).min(fields.len() - 1);
        self.set_focus(fields[target]);
    }

    fn set_focus(&mut self, field: Field) {
        self.focus = field;
        self.error = None;
        self.repo.choices.clear();
        self.specs_choices.clear();
        self.tickets.choices.clear();
        self.prep.choices.clear();
        // The forms apply edits to their own focused field.
        match field {
            Field::Name | Field::SpecsDir => {}
            Field::Repo(f) => self.repo.focus = f,
            Field::Hosting(f) => self.hosting.focus = f,
            Field::Tickets(f) => self.tickets.focus = f,
            Field::Statuses(f) => self.statuses.focus = f,
            Field::Prep(f) => self.prep.focus = f,
        }
    }

    /// Whether the focused field is a choice, changed with `h`/`l`.
    pub fn focus_is_choice(&self) -> bool {
        matches!(
            self.focus,
            Field::Repo(RepoField::Remote)
                | Field::Hosting(HostingField::Platform | HostingField::Auth)
                | Field::Tickets(TicketsField::Mode)
                | Field::Statuses(StatusField::Step(_))
                | Field::Prep(PrepField::When(_))
        )
    }

    /// Whether the focus is in a list of the worktree preparation, where
    /// `o`, `d` and `Ctrl+j`/`Ctrl+k` add, delete and move lines.
    pub fn focus_in_list(&self) -> bool {
        matches!(self.focus, Field::Prep(_)) && self.prep.focus_in_list()
    }

    /// Whether a status of the workflow is focused: `h`/`l` change its
    /// color, `i` its icon, `o` whether it is off the path.
    pub fn focus_is_status(&self) -> bool {
        matches!(self.focus, Field::Statuses(StatusField::Status(_)))
    }

    /// Follows a form's focus once its lines moved (`o`, `d`, `Ctrl+j`…)
    /// or changed (a workflow read again).
    fn follow_form_focus(&mut self) {
        match self.focus {
            Field::Statuses(_) => self.focus = Field::Statuses(self.statuses.focus),
            Field::Prep(_) => self.focus = Field::Prep(self.prep.focus),
            _ => {}
        }
    }

    /// `h`/`l` (`offset` -1 or 1): the previous or next value of a choice.
    fn choose(&mut self, offset: isize) {
        match self.focus {
            Field::Statuses(_) => self.statuses.choose(offset),
            _ if offset < 0 => self.apply(TextEdit::Left),
            _ => self.apply(TextEdit::Right),
        }
    }

    /// Whether `Tab` completes the focused field.
    pub fn focus_completes(&self) -> bool {
        matches!(
            self.focus,
            Field::Repo(RepoField::Path | RepoField::BaseBranch)
                | Field::SpecsDir
                | Field::Tickets(TicketsField::Project)
                | Field::Prep(PrepField::File(_) | PrepField::Watched(_))
        )
    }

    fn apply(&mut self, edit: TextEdit) {
        self.error = None;
        match self.focus {
            Field::Name => {
                self.name.apply(edit);
                if !self.editing {
                    self.tickets
                        .propose_prefix(ticket_prefix(self.name.value()));
                }
            }
            Field::Repo(_) => {
                self.repo.edit(edit);
                // Another remote may point to another hosting.
                if let Some(url) = self.repo.remote_url().map(str::to_string) {
                    self.hosting.deduce(&url);
                }
            }
            Field::SpecsDir => {
                self.specs_dir.apply(edit);
                self.specs_choices.clear();
            }
            Field::Hosting(_) => self.hosting.edit(edit),
            Field::Tickets(_) => {
                let jira = self.tickets.jira;
                self.tickets.edit(edit);
                if self.tickets.jira != jira {
                    self.statuses
                        .mode_changed(self.tickets.jira, &self.original);
                }
            }
            Field::Statuses(_) => self.statuses.edit(edit),
            Field::Prep(_) => self.prep.edit(edit),
        }
    }

    /// Whether anything differs from the saved project. A draft has changes
    /// as soon as something is typed.
    pub fn has_changes(&self) -> bool {
        if !self.editing {
            return !self.name.value().trim().is_empty()
                || !self.repo.path.value().trim().is_empty();
        }
        self.project() != self.original
            || self.hosting.token_to_store("").is_some()
            || self.tickets.token_to_store().is_some()
    }

    /// Whether `field` differs from the saved project, to mark it.
    pub fn is_changed(&self, field: Field) -> bool {
        if !self.editing {
            return false;
        }
        let (new, old) = (self.project(), &self.original);
        let (repo, old_repo) = (&new.repository, &old.repository);
        let (hosting, old_hosting) = (&new.hosting, &old.hosting);
        let (jira, old_jira) = (new.tickets.jira.as_ref(), old.tickets.jira.as_ref());
        let jira_field = |f: fn(&crate::config::Jira) -> &str| jira.map(f) != old_jira.map(f);
        match field {
            Field::Name => new.name != old.name,
            Field::Repo(RepoField::Path) => repo.path != old_repo.path,
            Field::Repo(RepoField::Remote) => repo.remote != old_repo.remote,
            Field::Repo(RepoField::BaseBranch) => repo.base_branch != old_repo.base_branch,
            Field::Repo(RepoField::BranchTemplate) => {
                repo.branch_template != old_repo.branch_template
            }
            Field::Repo(RepoField::WorktreeDir) => repo.worktree_dir != old_repo.worktree_dir,
            Field::SpecsDir => new.specs_dir != old.specs_dir,
            Field::Hosting(HostingField::Platform) => hosting.platform != old_hosting.platform,
            Field::Hosting(HostingField::Host) => hosting.host != old_hosting.host,
            Field::Hosting(HostingField::Repository) => {
                hosting.repository != old_hosting.repository
            }
            Field::Hosting(HostingField::Auth) => {
                std::mem::discriminant(&hosting.auth) != std::mem::discriminant(&old_hosting.auth)
            }
            Field::Hosting(HostingField::Token) => self.hosting.token_to_store("").is_some(),
            Field::Tickets(TicketsField::Prefix) => {
                new.tickets.basic_prefix != old.tickets.basic_prefix
            }
            Field::Tickets(TicketsField::Mode) => jira.is_some() != old_jira.is_some(),
            Field::Tickets(TicketsField::Site) => jira_field(|j| &j.site),
            Field::Tickets(TicketsField::Email) => jira_field(|j| &j.email),
            Field::Tickets(TicketsField::Token) => self.tickets.token_to_store().is_some(),
            Field::Tickets(TicketsField::Project) => jira_field(|j| &j.project_key),
            Field::Tickets(TicketsField::Jql) => jira_field(|j| &j.jql),
            Field::Statuses(StatusField::Step(step)) => {
                self.statuses.step(step) != step_of(&old.statuses.transitions, step)
            }
            Field::Statuses(StatusField::Status(row)) => {
                let Some(row) = self.statuses.rows.get(row) else {
                    return false;
                };
                let status = row.status();
                !old.statuses.list.contains(&status)
            }
            Field::Prep(field) => {
                let (prep, old_prep) = (&new.worktree_prep, &old.worktree_prep);
                let command = |i: usize| (prep.commands.get(i), old_prep.commands.get(i));
                match field {
                    PrepField::Shell => prep.shell != old_prep.shell,
                    PrepField::NoFile => !old_prep.files.is_empty(),
                    PrepField::File(i) => prep.files.get(i) != old_prep.files.get(i),
                    PrepField::NoCommand => !old_prep.commands.is_empty(),
                    PrepField::Command(i) => {
                        let (new, old) = command(i);
                        new.map(|c| &c.run) != old.map(|c| &c.run)
                    }
                    PrepField::When(i) | PrepField::Watched(i) => {
                        let (new, old) = command(i);
                        new.map(|c| &c.when) != old.map(|c| &c.when)
                    }
                }
            }
        }
    }

    /// The first invalid field, focused, with the reason in `error`.
    /// `config_path` gives the default specs folder.
    fn first_invalid_field(&mut self, projects: &[Project], config_path: &Path) -> Option<Field> {
        let invalid = if let Some(error) = self.name_error(projects) {
            Some((Field::Name, error))
        } else if let Some((field, error)) = self.repo.first_error() {
            Some((Field::Repo(field), error))
        } else if let Some(error) =
            self.specs_dir_error(&self.default_specs_dir(projects, config_path))
        {
            Some((Field::SpecsDir, error))
        } else if let Some((field, error)) = self.hosting.first_error() {
            Some((Field::Hosting(field), error))
        } else if let Some((field, error)) = self.tickets.first_error_until(TicketsField::Jql) {
            Some((Field::Tickets(field), error))
        } else {
            self.prep
                .first_error()
                .map(|(field, error)| (Field::Prep(field), error))
        };
        let (field, error) = invalid?;
        self.set_focus(field);
        self.error = Some(error);
        Some(field)
    }

    /// The project as entered so far. A new project gets its id when saved.
    pub fn project(&self) -> Project {
        self.project_with_id(&self.original.id)
    }

    fn project_with_id(&self, id: &str) -> Project {
        let name = self.name.value().trim().to_string();
        let default_prefix = if self.editing {
            self.original.tickets.basic_prefix.clone()
        } else {
            ticket_prefix(&name)
        };
        let tickets = self.tickets.tickets(&default_prefix);
        Project {
            id: id.to_string(),
            name,
            repository: self.repo.repository(),
            hosting: self.hosting.hosting(id),
            tickets,
            statuses: self.statuses.statuses(),
            worktree_prep: self.prep.prep(),
            specs_dir: self.chosen_specs_dir(),
        }
    }

    /// The typed specs folder; `None` for the default one.
    fn chosen_specs_dir(&self) -> Option<PathBuf> {
        let typed = self.specs_dir.value().trim();
        (!typed.is_empty()).then(|| completion::expand_home(typed))
    }

    /// The specs folder used when none is typed: a new project's one
    /// follows the id it will get.
    pub fn default_specs_dir(&self, projects: &[Project], config_path: &Path) -> PathBuf {
        let id = if self.editing {
            self.original.id.clone()
        } else {
            unique_id(self.name.value().trim(), projects)
        };
        specs::default_dir(config_path, &id)
    }

    /// Why the specs folder cannot be used: it must be absolute and outside
    /// the repository, where lazy-opus never writes.
    fn specs_dir_error(&self, default: &Path) -> Option<String> {
        let chosen = self.chosen_specs_dir();
        if chosen.as_ref().is_some_and(|dir| !dir.is_absolute()) {
            return Some("Le dossier des specs doit être un chemin absolu.".into());
        }
        let dir = chosen.unwrap_or_else(|| default.to_path_buf());
        specs::is_inside(&dir, &self.repo.repository().path).then(|| {
            "Le dossier des specs doit être en dehors du dépôt : lazy-opus n'écrit aucun fichier dans les projets.".into()
        })
    }

    /// Takes the folders completing the typed specs folder.
    fn complete_specs_dir(&mut self, typed: &str, folders: &[String]) {
        // Ignore an answer to an older text.
        if self.specs_dir.value() != typed {
            return;
        }
        let separator = completion::separator_in(typed).to_string();
        let done = completion::complete(typed, folders, &separator);
        self.specs_dir = TextField::new(done.value);
        self.specs_choices = done.choices;
    }

    /// Key of the example ticket shown while naming branches.
    pub fn example_key(&self) -> String {
        format!("{}-42", self.project().tickets.basic_prefix)
    }

    fn name_error(&self, projects: &[Project]) -> Option<String> {
        let name = self.name.value().trim();
        if name.is_empty() {
            return Some("Le nom du projet est obligatoire.".into());
        }
        let taken = projects.iter().find(|p| {
            (!self.editing || p.id != self.original.id)
                && p.name.to_lowercase() == name.to_lowercase()
        })?;
        Some(format!("Un projet s'appelle déjà « {} ».", taken.name))
    }
}

/// Defaults for a new project.
fn new_project() -> Project {
    Project {
        id: String::new(),
        name: String::new(),
        repository: Repository {
            path: PathBuf::new(),
            remote: "origin".into(),
            base_branch: String::new(),
            branch_template: format!("{}-{}", branch::KEY, branch::SLUG),
            worktree_dir: format!("../{}", branch::BRANCH),
        },
        hosting: Hosting {
            platform: Platform::GitHub,
            host: String::new(),
            repository: String::new(),
            auth: HostingAuth::Cli,
        },
        tickets: Tickets {
            basic_prefix: String::new(),
            jira: None,
        },
        statuses: Statuses::default(),
        worktree_prep: WorktreePrep::default(),
        specs_dir: None,
    }
}

/// An id not used by `projects`: the slug of the name, then `-2`, `-3`…
fn unique_id(name: &str, projects: &[Project]) -> String {
    let mut base = branch::slug(name);
    if base.is_empty() {
        base = "projet".into();
    }
    let taken = |id: &str| projects.iter().any(|p| p.id == id);
    let mut id = base.clone();
    let mut n = 2;
    while taken(&id) {
        id = format!("{base}-{n}");
        n += 1;
    }
    id
}

/// Default key prefix of basic tickets: the first three letters or digits of
/// the name, uppercased (`Zénon` → `ZEN`).
fn ticket_prefix(name: &str) -> String {
    let prefix: String = branch::slug(name)
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(3)
        .collect();
    if prefix.is_empty() {
        "TIC".into()
    } else {
        prefix.to_uppercase()
    }
}

/// `le dossier x n'existe pas` → `Le dossier x n'existe pas.`
fn sentence(text: &str) -> String {
    let mut chars = text.chars();
    let mut sentence: String = chars
        .next()
        .map(|c| c.to_uppercase().chain(chars).collect())
        .unwrap_or_default();
    if !sentence.ends_with(['.', '!', '?']) {
        sentence.push('.');
    }
    sentence
}

impl App {
    /// Jira tokens of the projects other than `own`, to reuse them.
    fn known_tokens(&self, own: Option<&str>) -> Vec<KnownToken> {
        self.config
            .projects
            .iter()
            .filter(|p| Some(p.id.as_str()) != own)
            .filter_map(|p| {
                let jira = p.tickets.jira.as_ref()?;
                Some(KnownToken {
                    site: jira.site.clone(),
                    email: jira.email.clone(),
                    secret: jira.token.clone(),
                    project: p.name.clone(),
                })
            })
            .collect()
    }

    /// Whether the editor holds changes that leaving would lose.
    pub fn has_unsaved_changes(&self) -> bool {
        self.editor.as_ref().is_some_and(Editor::has_changes)
    }

    /// A new project as a draft at the end of the list, its name being typed.
    pub(super) fn start_creation(&mut self) {
        if !self.can_save() {
            return;
        }
        if self.editor.as_ref().is_none_or(|e| e.editing) {
            let mut editor = Editor::create(self.known_tokens(None));
            editor.inserting = true;
            self.editor = Some(editor);
        }
        self.sync_selection();
        self.project_selection.last();
        self.focus_main = true;
        self.main_scroll = 0;
    }

    /// Opens the creation directly when there is no project yet.
    pub fn open_creation_on_first_launch(&mut self) {
        if self.config.projects.is_empty() && self.load_error.is_none() {
            self.start_creation();
        }
    }

    /// Moves into the main view, editing the selected project (or its draft).
    /// Its repository is checked right away.
    pub(super) fn focus_editor(&mut self) -> Option<Effect> {
        if self.editor.is_none() {
            let project = self.selected_project()?.clone();
            if !self.can_save() {
                return None;
            }
            let known = self.known_tokens(Some(&project.id));
            self.editor = Some(Editor::edit(&project, known));
        }
        self.focus_main = true;
        self.follow_up()
    }

    /// Back to the projects panel. An editor without changes is closed.
    fn leave_editor(&mut self) {
        self.focus_main = false;
        if !self.has_unsaved_changes() {
            self.close_editor();
        }
    }

    /// Drops the editor and its changes; a draft leaves the list.
    pub(super) fn close_editor(&mut self) {
        self.editor = None;
        self.sync_selection();
    }

    /// Keys while the main view has the focus.
    pub(super) fn update_editor(&mut self, action: Action) -> Option<Effect> {
        let editor = self.editor.as_mut()?;
        // Waiting for the tests of a save: `Échap` cancels it.
        if editor.saving {
            if action == Action::Back {
                editor.saving = false;
                self.info("Enregistrement annulé.".into());
            }
            return None;
        }
        if action == Action::Save {
            return self.request_save();
        }
        if editor.command.is_some() {
            return self.update_command(action);
        }
        if editor.inserting {
            return self.update_inserting(action);
        }
        let choice = editor.focus_is_choice();
        let status = editor.focus_is_status();
        match action {
            Action::Next => editor.move_focus(1),
            Action::Previous => editor.move_focus(-1),
            Action::First => editor.move_focus(-1000),
            Action::Last => editor.move_focus(1000),
            Action::PreviousPanel if choice || status => editor.choose(-1),
            Action::NextPanel | Action::Select if choice || status => editor.choose(1),
            Action::Insert | Action::Open if choice => editor.choose(1),
            Action::OpenLine if status => {
                editor.statuses.toggle_off_path();
                editor.follow_form_focus();
            }
            // A new line is typed into right away, as after `o` in vim.
            Action::OpenLine if editor.focus_in_list() => {
                editor.prep.add_line();
                editor.follow_form_focus();
                editor.inserting = true;
                editor.error = None;
                return None;
            }
            Action::Delete if editor.focus_in_list() => {
                editor.prep.delete_line();
                editor.follow_form_focus();
            }
            Action::FocusDown | Action::FocusUp if editor.focus_in_list() => {
                editor
                    .prep
                    .move_line(if action == Action::FocusDown { 1 } else { -1 });
                editor.follow_form_focus();
            }
            Action::Reload if matches!(editor.focus, Field::Statuses(_)) => {
                return self.load_statuses(true);
            }
            Action::Insert | Action::Open => {
                editor.inserting = true;
                editor.error = None;
            }
            Action::Command => editor.command = Some(TextField::default()),
            Action::Back | Action::FocusLeft => {
                self.leave_editor();
                return None;
            }
            Action::FocusPanel(i) => {
                self.leave_editor();
                self.focus_panel(i);
                return None;
            }
            Action::Add => {
                self.start_creation();
                return None;
            }
            Action::ToggleHelp => self.show_help = true,
            Action::Quit if self.has_unsaved_changes() => {
                self.error(
                    "modifications non enregistrées : :w pour les enregistrer, :q! pour les abandonner"
                        .into(),
                );
                return None;
            }
            Action::Quit => self.should_quit = true,
            _ => return None,
        }
        self.follow_up()
    }

    fn update_inserting(&mut self, action: Action) -> Option<Effect> {
        let editor = self.editor.as_mut()?;
        let field = editor.focus;
        match action {
            Action::Text(edit) => {
                editor.apply(edit);
                return None;
            }
            Action::Complete => return self.complete(),
            Action::Back | Action::StopInsert | Action::Open => editor.inserting = false,
            Action::Next | Action::Previous => {
                editor.inserting = false;
                editor.move_focus(if action == Action::Next { 1 } else { -1 });
            }
            _ => return None,
        }
        self.after_typing(field).or_else(|| self.follow_up())
    }

    /// `Tab`: completes a path from the disk, or a branch or a Jira project
    /// from the known lists (connecting to Jira first if needed).
    fn complete(&mut self) -> Option<Effect> {
        let editor = self.editor.as_mut()?;
        match editor.focus {
            Field::Repo(RepoField::Path) => {
                return Some(Effect::ListDirectories(
                    editor.repo.path.value().to_string(),
                ));
            }
            Field::Repo(RepoField::BaseBranch) => editor.repo.complete_branch(),
            Field::SpecsDir => {
                return Some(Effect::ListDirectories(
                    editor.specs_dir.value().to_string(),
                ));
            }
            Field::Prep(_) => {
                let root = editor.repo.info.as_ref()?.root.clone();
                let typed = editor.prep.path_to_complete()?;
                return Some(Effect::ListFiles { root, typed });
            }
            Field::Tickets(TicketsField::Project) => {
                if matches!(editor.tickets.connection, JiraState::Connected(_)) {
                    editor.tickets.complete_project();
                } else {
                    return self.connect_jira();
                }
            }
            _ => {}
        }
        None
    }

    /// Checks that come once a field is typed: the Jira connection after
    /// its token, the ticket count after the filter.
    fn after_typing(&mut self, field: Field) -> Option<Effect> {
        let tickets = &self.editor.as_ref()?.tickets;
        match field {
            Field::Tickets(TicketsField::Token)
                if tickets.connection == JiraState::NotConnected =>
            {
                self.connect_jira()
            }
            Field::Tickets(TicketsField::Project | TicketsField::Jql)
                if tickets.connected() && tickets.count == CountState::NotRun =>
            {
                self.count_jira()
            }
            _ => None,
        }
    }

    /// Background checks the fields need, one at a time: the typed
    /// repository path, whether the CLI has a token for the host, the files
    /// to copy into worktrees, then the Jira workflow.
    fn follow_up(&mut self) -> Option<Effect> {
        let editor = self.editor.as_mut()?;
        if editor.inserting {
            return None;
        }
        if let Some(path) = editor.repo.path_to_check() {
            let own_id = editor.editing.then_some(editor.original.id.as_str());
            let linked = self
                .config
                .projects
                .iter()
                .filter(|p| Some(p.id.as_str()) != own_id)
                .map(|p| (p.name.clone(), p.repository.path.clone()))
                .collect();
            return Some(Effect::InspectRepository { path, linked });
        }
        if let Some((platform, host)) = editor.hosting.cli_to_detect() {
            return Some(Effect::DetectCliToken { platform, host });
        }
        if let Some(root) = editor.repo.info.as_ref().map(|info| info.root.clone())
            && let Some(files) = editor.prep.files_to_check(&root)
        {
            return Some(Effect::CheckFiles { root, files });
        }
        self.load_statuses(false)
    }

    /// Reads the workflow of the chosen Jira project once it is known, or
    /// again on `r` (`force`).
    fn load_statuses(&mut self, force: bool) -> Option<Effect> {
        let editor = self.editor.as_mut()?;
        let tickets = &editor.tickets;
        if !tickets.jira
            || !tickets.connected()
            || tickets.field_error(TicketsField::Project).is_some()
        {
            return None;
        }
        let project_key = tickets.project_key();
        if !editor.statuses.to_load(&project_key, force) {
            return None;
        }
        editor.statuses.load = LoadState::Loading(project_key.clone());
        Some(Effect::LoadStatuses {
            site: tickets.site().unwrap_or_default(),
            email: tickets.email().to_string(),
            auth: tickets.auth(),
            project_key,
        })
    }

    fn connect_jira(&mut self) -> Option<Effect> {
        let tickets = &mut self.editor.as_mut()?.tickets;
        if tickets.first_error_until(TicketsField::Token).is_some() {
            return None;
        }
        tickets.connection = JiraState::Connecting;
        Some(Effect::ConnectJira {
            site: tickets.site().unwrap_or_default(),
            email: tickets.email().to_string(),
            auth: tickets.auth(),
        })
    }

    fn count_jira(&mut self) -> Option<Effect> {
        let tickets = &mut self.editor.as_mut()?.tickets;
        if tickets.jql.value().trim().is_empty() {
            return None;
        }
        tickets.count = CountState::Running;
        Some(Effect::CountJira {
            site: tickets.site().unwrap_or_default(),
            email: tickets.email().to_string(),
            auth: tickets.auth(),
            jql: tickets.jql.value().trim().to_string(),
        })
    }

    /// Keys typed into the vim command line, then the command on `Entrée`.
    fn update_command(&mut self, action: Action) -> Option<Effect> {
        let editor = self.editor.as_mut()?;
        let command = editor.command.as_mut()?;
        match action {
            // Backspace on an empty line closes it, as in vim.
            Action::Text(TextEdit::DeleteBefore) if command.value().is_empty() => {
                editor.command = None;
            }
            Action::Text(edit) => command.apply(edit),
            Action::Back | Action::StopInsert => editor.command = None,
            Action::Open => {
                let command = editor.command.take()?;
                return self.run_command(command.value().trim());
            }
            _ => {}
        }
        None
    }

    /// `:w` saves, `:wq` and `:x` save then leave, `:q` leaves when nothing
    /// changed, `:q!` drops the changes and leaves.
    fn run_command(&mut self, command: &str) -> Option<Effect> {
        match command {
            "w" => self.request_save(),
            "wq" | "x" => {
                self.editor.as_mut()?.quit_after_save = true;
                self.request_save()
            }
            "q" if self.has_unsaved_changes() => {
                self.error(
                    "modifications non enregistrées : :w pour les enregistrer, :q! pour les abandonner"
                        .into(),
                );
                None
            }
            "q" => {
                self.leave_editor();
                None
            }
            "q!" => {
                let changed = self.has_unsaved_changes();
                self.focus_main = false;
                self.close_editor();
                if changed {
                    self.info("Modifications abandonnées : rien n'a été enregistré.".into());
                }
                None
            }
            "" => None,
            other => {
                self.error(format!(
                    "commande inconnue : :{other} (:w, :q, :q!, :wq, :x)"
                ));
                None
            }
        }
    }

    /// Takes the outcome of an effect the editor asked for.
    pub(super) fn editor_effect_done(
        &mut self,
        effect: Effect,
        result: Result<Done, String>,
    ) -> Option<Effect> {
        let editor = self.editor.as_mut()?;
        // A test run by a save goes on to the next one, or asks what to do.
        let saving = editor.saving;
        match (effect, result) {
            (Effect::InspectRepository { .. }, Ok(Done::Repository(info))) => {
                editor.repo.checked(*info);
                if let Some(url) = editor.repo.remote_url().map(str::to_string) {
                    editor.hosting.deduce(&url);
                }
                return self.follow_up();
            }
            (Effect::InspectRepository { .. }, Err(error)) => {
                editor.repo.check_error = Some(sentence(&error));
            }
            (Effect::ListDirectories(typed), Ok(Done::Candidates(folders))) => {
                if editor.focus == Field::SpecsDir {
                    editor.complete_specs_dir(&typed, &folders);
                } else {
                    editor.repo.complete_path(&typed, &folders);
                }
            }
            (Effect::ListFiles { typed, .. }, Ok(Done::Candidates(found))) => {
                editor.prep.complete_path(&typed, &found);
            }
            (Effect::CheckFiles { root, files }, Ok(Done::Missing(missing))) => {
                editor.prep.files_checked(root, files, missing);
                return self.follow_up();
            }
            (Effect::DetectCliToken { platform, host }, Ok(Done::CliToken(available))) => {
                editor.hosting.cli_detected(platform, host, available);
            }
            // A test whose fields changed meanwhile is ignored.
            (Effect::TestHosting { .. }, result) if editor.hosting.test == TestState::Running => {
                match result {
                    Ok(Done::Hosting(check)) => {
                        editor.hosting.test = TestState::Passed(check);
                        if saving {
                            return self.continue_save();
                        }
                    }
                    Err(error) => {
                        editor.hosting.test = TestState::NotRun;
                        let message = format!("Le test a échoué : {}", sentence(&error));
                        return self.test_failed(FailedTest::Hosting, message);
                    }
                    Ok(_) => editor.hosting.test = TestState::NotRun,
                }
            }
            // Answers to requests made with older credentials are ignored.
            (Effect::ConnectJira { .. }, result)
                if editor.tickets.connection == JiraState::Connecting =>
            {
                match result {
                    Ok(Done::Jira(connection)) => {
                        editor.tickets.connected_to(connection);
                        if saving {
                            return self.continue_save();
                        }
                        return self.follow_up();
                    }
                    Err(error) => {
                        editor.tickets.connection = JiraState::NotConnected;
                        let message =
                            format!("La connexion à Jira a échoué : {}", sentence(&error));
                        return self.test_failed(FailedTest::Jira, message);
                    }
                    Ok(_) => editor.tickets.connection = JiraState::NotConnected,
                }
            }
            (Effect::CountJira { .. }, result) if editor.tickets.count == CountState::Running => {
                match result {
                    Ok(Done::Count(count)) => {
                        editor.tickets.count = CountState::Counted(count);
                        if saving {
                            return self.continue_save();
                        }
                        return self.follow_up();
                    }
                    Err(error) => {
                        editor.tickets.count = CountState::NotRun;
                        let message = format!("Le filtre a été refusé : {}", sentence(&error));
                        return self.test_failed(FailedTest::Jira, message);
                    }
                    Ok(_) => editor.tickets.count = CountState::NotRun,
                }
            }
            // A workflow read for another project meanwhile is ignored.
            (Effect::LoadStatuses { project_key, .. }, result)
                if editor.statuses.load == LoadState::Loading(project_key.clone()) =>
            {
                match result {
                    Ok(Done::Statuses(found)) => {
                        editor.statuses.loaded(project_key, found);
                        editor.follow_form_focus();
                    }
                    Err(error) => {
                        editor.statuses.load = LoadState::Failed {
                            key: project_key,
                            message: format!(
                                "Le workflow n'a pas pu être lu : {}",
                                sentence(&error)
                            ),
                        };
                    }
                    Ok(_) => editor.statuses.load = LoadState::Idle,
                }
            }
            _ => {}
        }
        None
    }

    /// A connection test failed: the error goes under its field. During a
    /// save, asks whether to save anyway.
    fn test_failed(&mut self, test: FailedTest, message: String) -> Option<Effect> {
        let editor = self.editor.as_mut()?;
        let field = match test {
            FailedTest::Jira if editor.tickets.connected() => Field::Tickets(TicketsField::Jql),
            _ => test.field(),
        };
        editor.set_focus(field);
        editor.error = Some(message.clone());
        if editor.saving {
            self.modal = Some(Modal::SaveDespiteFailure { test, message });
        }
        None
    }

    /// `Ctrl+s` or `:w`: checks the fields, runs the connection tests the
    /// changes need, then saves.
    pub(super) fn request_save(&mut self) -> Option<Effect> {
        let editor = self.editor.as_mut()?;
        editor.saving = true;
        editor.inserting = false;
        editor.accepted.clear();
        self.continue_save()
    }

    fn continue_save(&mut self) -> Option<Effect> {
        let editor = self.editor.as_mut()?;
        if editor
            .first_invalid_field(&self.config.projects, &self.config_path)
            .is_some()
        {
            editor.saving = false;
            editor.quit_after_save = false;
            return None;
        }
        let hosting = &mut editor.hosting;
        if !editor.accepted.contains(&FailedTest::Hosting)
            && !matches!(hosting.test, TestState::Passed(_))
            && !hosting.unchanged()
        {
            hosting.test = TestState::Running;
            return Some(Effect::TestHosting {
                platform: hosting.platform,
                host: hosting.host().to_string(),
                repository: hosting.hosting("").repository,
                auth: hosting.test_auth(),
            });
        }
        let tickets = &editor.tickets;
        if tickets.jira && !editor.accepted.contains(&FailedTest::Jira) {
            if !tickets.connected() {
                return self.connect_jira();
            }
            if !matches!(tickets.count, CountState::Counted(_)) && !tickets.filter_unchanged() {
                return self.count_jira();
            }
        }
        let editor = self.editor.as_mut()?;
        editor.saving = false;
        self.save_editor()
    }

    /// Answer to [`Modal::SaveDespiteFailure`]: save anyway, or go fix it.
    pub(super) fn save_despite_failure(
        &mut self,
        test: FailedTest,
        confirmed: bool,
    ) -> Option<Effect> {
        let editor = self.editor.as_mut()?;
        if confirmed {
            editor.accepted.push(test);
            return self.continue_save();
        }
        editor.saving = false;
        editor.quit_after_save = false;
        None
    }

    /// Puts the project into the configuration and asks to save it. The
    /// editor keeps the input until the save succeeds.
    fn save_editor(&mut self) -> Option<Effect> {
        let editor = self.editor.as_ref()?;
        let id = if editor.editing {
            editor.original.id.clone()
        } else {
            unique_id(editor.name.value().trim(), &self.config.projects)
        };
        let project = editor.project_with_id(&id);
        let name = project.name.clone();
        let store: Vec<_> = editor
            .hosting
            .token_to_store(&id)
            .into_iter()
            .chain(editor.tickets.token_to_store())
            .collect();
        let old_secrets: Vec<SecretRef> = editor.original.secrets().into_iter().cloned().collect();
        let leave = editor.quit_after_save;
        if editor.editing {
            let slot = self.config.projects.iter_mut().find(|p| p.id == id)?;
            *slot = project;
        } else {
            self.config.projects.push(project);
            self.config.active_project = Some(id.clone());
        }
        // Tokens of the edited project that nothing uses any more.
        let delete: Vec<SecretRef> = old_secrets
            .into_iter()
            .filter(|old| {
                !self
                    .config
                    .projects
                    .iter()
                    .any(|p| p.secrets().contains(&old))
            })
            .collect();
        self.after_save = Some(AfterSave {
            message: Some(format!("Projet « {name} » enregistré.")),
            modal: None,
            editor: Some(SavedEditor { id, leave }),
        });
        if store.is_empty() && delete.is_empty() {
            Some(Effect::SaveConfig)
        } else {
            Some(Effect::SaveProject { store, delete })
        }
    }

    /// Once saved: the editor starts again from the saved project, keeping
    /// the focused field and what was checked, or closes after `:wq`.
    pub(super) fn editor_saved(&mut self, saved: SavedEditor) {
        let Some(old) = self.editor.take() else {
            return;
        };
        self.sync_selection();
        if let Some(index) = self.config.projects.iter().position(|p| p.id == saved.id) {
            self.project_selection.select(index);
        }
        if saved.leave {
            self.focus_main = false;
            return;
        }
        let Some(project) = self.config.projects.iter().find(|p| p.id == saved.id) else {
            return;
        };
        let mut editor = Editor::edit(project, self.known_tokens(Some(&saved.id)));
        if let Some(info) = old.repo.info.clone() {
            editor.repo.checked(info);
        }
        editor.hosting.cli = old.hosting.cli.clone();
        let focus = if editor.fields().contains(&old.focus) {
            old.focus
        } else {
            Field::Name
        };
        editor.set_focus(focus);
        self.editor = Some(editor);
    }
}

/// The save of an editor, finished in [`App::editor_saved`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedEditor {
    id: String,
    leave: bool,
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::path::Path;

    use super::*;
    use crate::app::keymap::KeyMode;
    use crate::app::{AfterDiscard, StatusKind, perform};
    use crate::config::fixtures::{basic_project, jira_project};
    use crate::config::{
        self, Condition, Config, GitTransitions, Jira, PrepCommand, StatusCategory,
    };
    use crate::git::{self, testing};
    use crate::hosting::RepoCheck;
    use crate::jira::{Connection, JiraProject};
    use crate::secrets::{MemoryStore, Secret, SecretStore};
    use crate::statuses::WorkflowStatus;
    use hosting::TestAuth;
    use statuses::{GitStep, Workflow};
    use tickets::JiraAuth;

    thread_local! {
        /// Credential store of the test running on this thread.
        static STORE: MemoryStore = MemoryStore::default();
        /// Whether `gh`/`glab` has a token, as the fake CLI answers.
        static CLI: Cell<bool> = const { Cell::new(false) };
        /// The fake hosting test's answer.
        static TEST: RefCell<Result<Done, String>> = RefCell::new(Ok(Done::Hosting(RepoCheck {
            name: "acme/repo".into(),
            open_requests: 2,
            more: false,
        })));
        /// The fake Jira: its connection and its ticket count.
        static JIRA: RefCell<Result<Done, String>> = RefCell::new(Ok(Done::Jira(Connection {
            account: "Dev".into(),
            projects: vec![
                JiraProject { key: "WIDGET".into(), name: "Acme Store".into() },
                JiraProject { key: "ZEN".into(), name: "Zénon".into() },
            ],
        })));
        static COUNT: RefCell<Result<Done, String>> = const { RefCell::new(Ok(Done::Count(12))) };
        /// The fake Jira workflow.
        static WORKFLOW: RefCell<Result<Done, String>> = RefCell::new(Ok(Done::Statuses(workflow())));
    }

    fn app_on_disk(dir: &tempfile::TempDir, projects: Vec<Project>) -> App {
        let config = Config {
            projects,
            ..Config::default()
        };
        App::new(config, dir.path().join("config.toml"))
    }

    /// Runs `action` and the effects it leads to, as the event loop does.
    /// Slow effects (CLI, network) get the fake answers above. Returns the
    /// first effect.
    fn step(app: &mut App, action: Action) -> Option<Effect> {
        let first = app.update(action)?;
        let mut next = Some(first.clone());
        while let Some(effect) = next {
            let result = match &effect {
                Effect::DetectCliToken { .. } => Ok(Done::CliToken(CLI.get())),
                Effect::TestHosting { .. } => TEST.with_borrow(Clone::clone),
                Effect::ConnectJira { .. } => JIRA.with_borrow(Clone::clone),
                Effect::CountJira { .. } => COUNT.with_borrow(Clone::clone),
                Effect::LoadStatuses { .. } => WORKFLOW.with_borrow(Clone::clone),
                _ => STORE.with(|store| perform(&effect, app, store)),
            };
            next = app.effect_done(effect, result);
        }
        Some(first)
    }

    fn type_text(app: &mut App, text: &str) {
        for c in text.chars() {
            step(app, Action::Text(TextEdit::Insert(c)));
        }
    }

    fn editor(app: &App) -> &Editor {
        app.editor.as_ref().unwrap()
    }

    /// Moves down to `field` (it must come after the focused one).
    fn go_to(app: &mut App, field: Field) {
        for _ in 0..40 {
            if editor(app).focus == field {
                return;
            }
            step(app, Action::Next);
        }
        panic!("{field:?} not reached: {:?}", editor(app).fields());
    }

    /// Replaces the value of `field`: `i`, the text, then `Échap`.
    fn set(app: &mut App, field: Field, text: &str) -> Option<Effect> {
        go_to(app, field);
        step(app, Action::Insert);
        step(app, Action::Text(TextEdit::End));
        for _ in 0..200 {
            step(app, Action::Text(TextEdit::DeleteBefore));
        }
        type_text(app, text);
        step(app, Action::Back)
    }

    /// The repository root as git reports it, to compare with saved paths.
    fn root_of(path: &Path) -> PathBuf {
        git::inspect(path).unwrap().root
    }

    const PATH: Field = Field::Repo(RepoField::Path);
    const BASE: Field = Field::Repo(RepoField::BaseBranch);
    const TOKEN: Field = Field::Hosting(HostingField::Token);
    const AUTH: Field = Field::Hosting(HostingField::Auth);

    /// A new project named `name`, on the temporary repository `repo`
    /// (remote `git@github.com:acme/repo.git`), with a typed hosting token.
    fn fill_new_project(app: &mut App, name: &str, repo: &Path) {
        step(app, Action::Add);
        assert!(editor(app).inserting);
        type_text(app, name);
        step(app, Action::Back);
        set(app, PATH, &repo.display().to_string());
        assert_eq!(editor(app).repo.check_error, None);
        set(app, TOKEN, "typed-token");
    }

    #[test]
    fn first_launch_opens_a_draft_with_its_name_being_typed() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_on_disk(&dir, vec![]);
        app.open_creation_on_first_launch();
        assert!(app.focus_main);
        assert!(app.draft().is_some());
        assert_eq!(app.key_mode(), KeyMode::Text);
        assert_eq!(editor(&app).focus, Field::Name);
        assert_eq!(app.project_selection.selected(), Some(0));

        let mut app = app_on_disk(&dir, vec![basic_project("a", "A")]);
        app.open_creation_on_first_launch();
        assert_eq!(app.editor, None);
    }

    #[test]
    fn a_new_project_is_filled_in_place_then_saved() {
        let dir = tempfile::tempdir().unwrap();
        let repo = testing::repository(dir.path());
        let mut app = app_on_disk(&dir, vec![basic_project("a", "A")]);
        fill_new_project(&mut app, "  Zénon Œuvre ", &repo);
        let form = editor(&app);
        // Proposed from the repository and its remote.
        assert_eq!(form.repo.base_branch.value(), "develop");
        assert_eq!(form.hosting.platform, Platform::GitHub);
        assert_eq!(form.hosting.host.value(), "github.com");
        assert_eq!(form.hosting.repository.value(), "acme/repo");
        assert_eq!(form.tickets.prefix.value(), "ZEN");
        assert!(!app.config_path.exists());

        let effect = step(&mut app, Action::Save);
        assert!(
            matches!(effect, Some(Effect::TestHosting { .. })),
            "{effect:?}"
        );
        let secret = SecretRef("lazy-opus:zenon-oeuvre:github".into());
        assert_eq!(
            STORE.with(|s| s.get(&secret).unwrap()).as_deref(),
            Some("typed-token")
        );
        let on_disk = config::load(&app.config_path).unwrap();
        let project = &on_disk.projects[1];
        assert_eq!(project.name, "Zénon Œuvre");
        assert_eq!(project.id, "zenon-oeuvre");
        assert_eq!(project.tickets.basic_prefix, "ZEN");
        assert_eq!(
            project.repository,
            Repository {
                path: root_of(&repo),
                remote: "origin".into(),
                base_branch: "develop".into(),
                branch_template: "{key}-{slug}".into(),
                worktree_dir: "../{branch}".into(),
            }
        );
        assert_eq!(
            project.hosting,
            Hosting {
                platform: Platform::GitHub,
                host: "github.com".into(),
                repository: "acme/repo".into(),
                auth: HostingAuth::Token { secret },
            }
        );
        assert_eq!(on_disk.active_project.as_deref(), Some("zenon-oeuvre"));
        // The draft became the project, still edited in the main view.
        assert_eq!(app.draft(), None);
        assert_eq!(app.selected_project().unwrap().id, "zenon-oeuvre");
        assert!(app.focus_main);
        assert!(editor(&app).editing);
        assert!(!editor(&app).has_changes());
        assert_eq!(
            app.status.as_ref().unwrap().text,
            "Projet « Zénon Œuvre » enregistré."
        );
    }

    #[test]
    fn keys_are_shortcuts_until_i_then_typed() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_on_disk(&dir, vec![basic_project("a", "Zenon")]);
        step(&mut app, Action::FocusRight);
        assert_eq!(app.key_mode(), KeyMode::Navigation);
        step(&mut app, Action::Next);
        assert_eq!(editor(&app).focus, PATH);
        step(&mut app, Action::Previous);
        step(&mut app, Action::Insert);
        assert_eq!(app.key_mode(), KeyMode::Text);
        type_text(&mut app, "qj?");
        assert!(!app.should_quit);
        assert!(!app.show_help);
        assert_eq!(editor(&app).name.value(), "Zenonqj?");
        // `Ctrl+c` ends the insertion, then `q` refuses to lose the change.
        step(&mut app, Action::StopInsert);
        assert_eq!(app.key_mode(), KeyMode::Navigation);
        step(&mut app, Action::Quit);
        assert!(!app.should_quit);
        assert_eq!(app.status.as_ref().map(|s| s.kind), Some(StatusKind::Error));
    }

    #[test]
    fn g_and_capital_g_go_to_the_first_and_last_fields() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_on_disk(&dir, vec![basic_project("a", "Zenon")]);
        step(&mut app, Action::FocusRight);
        step(&mut app, Action::Last);
        assert_eq!(editor(&app).focus, Field::Prep(PrepField::NoCommand));
        step(&mut app, Action::First);
        assert_eq!(editor(&app).focus, Field::Name);
    }

    #[test]
    fn an_empty_or_taken_name_blocks_the_save_on_its_field() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_on_disk(&dir, vec![basic_project("a", "Zenon")]);
        step(&mut app, Action::Add);
        step(&mut app, Action::Back);
        step(&mut app, Action::Next);
        step(&mut app, Action::Save);
        assert_eq!(editor(&app).focus, Field::Name);
        assert_eq!(
            editor(&app).error.as_deref(),
            Some("Le nom du projet est obligatoire.")
        );
        set(&mut app, Field::Name, "ZENON");
        step(&mut app, Action::Save);
        assert_eq!(
            editor(&app).error.as_deref(),
            Some("Un projet s'appelle déjà « Zenon ».")
        );
        assert!(!editor(&app).saving);
    }

    #[test]
    fn a_folder_that_is_not_a_repository_is_refused_when_left() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_on_disk(&dir, vec![]);
        step(&mut app, Action::Add);
        let typed = dir.path().display().to_string();
        let effect = set(&mut app, PATH, &typed);
        assert!(
            matches!(effect, Some(Effect::InspectRepository { .. })),
            "{effect:?}"
        );
        let error = editor(&app).repo.check_error.clone().unwrap();
        assert!(error.ends_with("n'est pas un dépôt Git."), "{error}");
        assert_eq!(editor(&app).repo.path.value(), typed);
        // Not checked again until edited.
        assert_eq!(step(&mut app, Action::Next), None);
    }

    #[test]
    fn a_repository_linked_to_another_project_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let repo = testing::repository(dir.path());
        let mut other = basic_project("a", "Autre");
        other.repository.path = repo.clone();
        let mut app = app_on_disk(&dir, vec![other]);
        step(&mut app, Action::Add);
        set(&mut app, PATH, &repo.join(".").display().to_string());
        let error = editor(&app).repo.check_error.clone().unwrap();
        assert!(error.contains("déjà relié au projet « Autre »"), "{error}");
    }

    #[test]
    fn a_subfolder_gives_the_root_and_remotes_are_chosen_with_h_and_l() {
        let dir = tempfile::tempdir().unwrap();
        let repo = testing::repository(dir.path());
        testing::run(
            &repo,
            &["remote", "add", "upstream", "https://example.com/u.git"],
        );
        testing::run(
            &repo,
            &["update-ref", "refs/remotes/upstream/trunk", "HEAD"],
        );
        testing::run(
            &repo,
            &[
                "symbolic-ref",
                "refs/remotes/upstream/HEAD",
                "refs/remotes/upstream/trunk",
            ],
        );
        std::fs::create_dir(repo.join("src")).unwrap();
        let mut app = app_on_disk(&dir, vec![]);
        step(&mut app, Action::Add);
        set(&mut app, PATH, &repo.join("src").display().to_string());
        assert_eq!(
            editor(&app).repo.path.value(),
            root_of(&repo).display().to_string()
        );
        let remote = Field::Repo(RepoField::Remote);
        go_to(&mut app, remote);
        step(&mut app, Action::NextPanel);
        assert_eq!(editor(&app).repo.remote, "upstream");
        assert_eq!(editor(&app).repo.base_branch.value(), "trunk");
        step(&mut app, Action::Select);
        assert_eq!(editor(&app).repo.remote, "origin");
        // A typed base branch is kept when the remote changes.
        set(&mut app, BASE, "main");
        step(&mut app, Action::Previous);
        step(&mut app, Action::PreviousPanel);
        assert_eq!(editor(&app).repo.remote, "upstream");
        assert_eq!(editor(&app).repo.base_branch.value(), "main");
        // On a text field, h/l do nothing.
        step(&mut app, Action::Next);
        step(&mut app, Action::NextPanel);
        assert_eq!(editor(&app).repo.base_branch.value(), "main");
    }

    #[test]
    fn tab_completes_the_path_and_the_base_branch() {
        let dir = tempfile::tempdir().unwrap();
        let repo = testing::repository(dir.path());
        let mut app = app_on_disk(&dir, vec![]);
        step(&mut app, Action::Add);
        step(&mut app, Action::Back);
        go_to(&mut app, PATH);
        step(&mut app, Action::Insert);
        type_text(&mut app, &format!("{}/re", dir.path().display()));
        step(&mut app, Action::Complete);
        assert_eq!(
            editor(&app).repo.path.value(),
            format!("{}/repo/", dir.path().display())
        );
        step(&mut app, Action::Back);
        assert!(editor(&app).repo.info.is_some());
        assert_eq!(
            root_of(&repo),
            editor(&app).repo.info.as_ref().unwrap().root
        );
        go_to(&mut app, BASE);
        step(&mut app, Action::Insert);
        for _ in 0..10 {
            step(&mut app, Action::Text(TextEdit::DeleteBefore));
        }
        type_text(&mut app, "fe");
        step(&mut app, Action::Complete);
        assert_eq!(editor(&app).repo.base_branch.value(), "feature");
    }

    /// Editing "Acme Store" (GitLab with a token, Jira), on a temporary repository.
    fn editing(dir: &tempfile::TempDir) -> App {
        let repo = testing::repository(dir.path());
        let mut original = jira_project("b", "Acme Store");
        original.repository.path = root_of(&repo);
        let mut app = app_on_disk(dir, vec![basic_project("a", "Zenon"), original]);
        step(&mut app, Action::Last);
        // The repository is checked as the editing opens.
        let effect = step(&mut app, Action::FocusRight);
        assert!(
            matches!(effect, Some(Effect::InspectRepository { .. })),
            "{effect:?}"
        );
        assert!(editor(&app).repo.info.is_some());
        assert!(!editor(&app).has_changes());
        app
    }

    #[test]
    fn a_rename_is_saved_with_ctrl_s_without_any_test() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = editing(&dir);
        step(&mut app, Action::Insert);
        type_text(&mut app, " 2");
        assert!(editor(&app).has_changes());
        assert!(editor(&app).is_changed(Field::Name));
        assert_eq!(step(&mut app, Action::Save), Some(Effect::SaveConfig));
        let saved = &config::load(&app.config_path).unwrap().projects[1];
        assert_eq!(saved.name, "Acme Store 2");
        assert_eq!(saved.hosting, jira_project("b", "x").hosting);
        // Still in the editor, nothing left to save.
        assert!(app.focus_main);
        assert!(!editor(&app).has_changes());
        assert!(!editor(&app).inserting);
    }

    #[test]
    fn the_specs_folder_must_be_absolute_and_outside_the_repository() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = editing(&dir);
        let root = editor(&app).repo.repository().path;
        set(&mut app, Field::SpecsDir, "specs");
        assert_eq!(step(&mut app, Action::Save), None);
        assert_eq!(editor(&app).focus, Field::SpecsDir);
        assert_eq!(
            editor(&app).error.as_deref(),
            Some("Le dossier des specs doit être un chemin absolu.")
        );

        let inside = root.join("docs").join("specs");
        set(&mut app, Field::SpecsDir, &inside.display().to_string());
        assert_eq!(step(&mut app, Action::Save), None);
        let error = editor(&app).error.clone().unwrap();
        assert!(error.contains("en dehors du dépôt"), "{error}");

        let outside = dir.path().join("acme-specs");
        set(&mut app, Field::SpecsDir, &outside.display().to_string());
        assert!(editor(&app).is_changed(Field::SpecsDir));
        assert_eq!(step(&mut app, Action::Save), Some(Effect::SaveConfig));
        let saved = &config::load(&app.config_path).unwrap().projects[1];
        assert_eq!(saved.specs_dir.as_ref(), Some(&outside));
        // The specs panel follows the new folder, which is not created.
        assert_eq!(app.specs.dir(), Some(outside.as_path()));
        assert!(!outside.exists());
    }

    #[test]
    fn an_empty_specs_folder_is_the_default_one() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = editing(&dir);
        assert_eq!(
            editor(&app).default_specs_dir(&app.config.projects, &app.config_path),
            dir.path().join("specs").join("b")
        );
        // A draft's default folder follows the id its name will give.
        let draft = Editor::create(Vec::new());
        assert_eq!(
            draft.default_specs_dir(&app.config.projects, &app.config_path),
            dir.path().join("specs").join("projet")
        );
        set(&mut app, Field::SpecsDir, "");
        assert!(!editor(&app).has_changes());
        step(&mut app, Action::Insert);
        type_text(&mut app, &dir.path().display().to_string());
        // Tab lists the folders: `repo` is the only one.
        type_text(&mut app, std::path::MAIN_SEPARATOR_STR);
        step(&mut app, Action::Complete);
        let completed = editor(&app).specs_dir.value().to_string();
        assert!(
            completed.ends_with(&format!("repo{}", std::path::MAIN_SEPARATOR)),
            "{completed}"
        );
    }

    #[test]
    fn colon_commands_save_and_leave() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = editing(&dir);
        // :q with changes is refused, :wq saves then leaves.
        set(&mut app, Field::Name, "Renommé");
        step(&mut app, Action::Command);
        assert_eq!(app.key_mode(), KeyMode::Text);
        type_text(&mut app, "q");
        step(&mut app, Action::Open);
        assert!(app.focus_main);
        assert!(
            app.status
                .as_ref()
                .unwrap()
                .text
                .contains(":q! pour les abandonner")
        );
        step(&mut app, Action::Command);
        type_text(&mut app, "wq");
        step(&mut app, Action::Open);
        assert!(!app.focus_main);
        assert_eq!(app.editor, None);
        assert_eq!(app.selected_project().unwrap().name, "Renommé");
        // :q without changes leaves.
        step(&mut app, Action::FocusRight);
        step(&mut app, Action::Command);
        type_text(&mut app, "q");
        step(&mut app, Action::Open);
        assert!(!app.focus_main);
    }

    #[test]
    fn colon_q_bang_drops_the_changes_and_a_draft() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = editing(&dir);
        set(&mut app, Field::Name, "Renommé");
        step(&mut app, Action::Command);
        type_text(&mut app, "q!");
        step(&mut app, Action::Open);
        assert!(!app.focus_main);
        assert_eq!(app.editor, None);
        assert_eq!(app.selected_project().unwrap().name, "Acme Store");

        step(&mut app, Action::Add);
        type_text(&mut app, "Brouillon");
        assert_eq!(app.project_selection.len(), 3);
        step(&mut app, Action::Back);
        step(&mut app, Action::Command);
        type_text(&mut app, "q!");
        step(&mut app, Action::Open);
        assert_eq!(app.draft(), None);
        assert_eq!(app.project_selection.len(), 2);
        assert!(!app.config_path.exists());
    }

    #[test]
    fn unknown_commands_are_reported_and_the_line_closes() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = editing(&dir);
        step(&mut app, Action::Command);
        type_text(&mut app, "e");
        step(&mut app, Action::Open);
        assert!(
            app.status
                .as_ref()
                .unwrap()
                .text
                .starts_with("commande inconnue : :e")
        );
        step(&mut app, Action::Command);
        step(&mut app, Action::Text(TextEdit::DeleteBefore));
        assert!(editor(&app).command.is_none());
        step(&mut app, Action::Command);
        step(&mut app, Action::Back);
        assert!(editor(&app).command.is_none());
        assert!(app.focus_main);
    }

    #[test]
    fn a_hosting_change_is_tested_before_saving_and_a_failure_can_be_accepted() {
        TEST.set(Err(
            "GET https://gitlab.example.com/api/v4/projects/x : 404".into(),
        ));
        let dir = tempfile::tempdir().unwrap();
        let mut app = editing(&dir);
        set(
            &mut app,
            Field::Hosting(HostingField::Repository),
            "team/sub/appx",
        );
        let effect = step(&mut app, Action::Save);
        assert!(
            matches!(effect, Some(Effect::TestHosting { .. })),
            "{effect:?}"
        );
        let Some(Modal::SaveDespiteFailure { test, message }) = app.modal.clone() else {
            panic!("the save should ask: {:?}", app.modal);
        };
        assert_eq!(test, FailedTest::Hosting);
        assert!(message.starts_with("Le test a échoué : GET"), "{message}");
        assert!(!app.config_path.exists());
        // Enter saves anyway.
        assert_eq!(step(&mut app, Action::Open), Some(Effect::SaveConfig));
        let saved = &config::load(&app.config_path).unwrap().projects[1];
        assert_eq!(saved.hosting.repository, "team/sub/appx");
    }

    #[test]
    fn declining_to_save_after_a_failed_test_shows_it_on_its_field() {
        TEST.set(Err(
            "GET https://gitlab.example.com/api/v4/projects/x : 404".into(),
        ));
        let dir = tempfile::tempdir().unwrap();
        let mut app = editing(&dir);
        set(
            &mut app,
            Field::Hosting(HostingField::Repository),
            "team/sub/appx",
        );
        step(&mut app, Action::Save);
        step(&mut app, Action::Back);
        assert_eq!(app.modal, None);
        assert_eq!(editor(&app).focus, AUTH);
        assert!(!editor(&app).saving);
        assert!(
            editor(&app)
                .error
                .as_ref()
                .unwrap()
                .starts_with("Le test a échoué")
        );
        assert!(!app.config_path.exists());
    }

    #[test]
    fn escape_cancels_a_save_waiting_for_its_tests() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = editing(&dir);
        set(
            &mut app,
            Field::Hosting(HostingField::Repository),
            "team/sub/appx",
        );
        // The test is not answered yet.
        assert!(matches!(
            app.update(Action::Save),
            Some(Effect::TestHosting { .. })
        ));
        assert!(editor(&app).saving);
        assert_eq!(app.update(Action::Insert), None);
        app.update(Action::Back);
        assert!(!editor(&app).saving);
        assert!(app.focus_main);
    }

    #[test]
    fn switching_to_the_cli_token_deletes_the_old_token_on_save() {
        CLI.set(true);
        let dir = tempfile::tempdir().unwrap();
        let mut app = editing(&dir);
        go_to(&mut app, AUTH);
        assert_eq!(
            editor(&app).hosting.test_auth(),
            TestAuth::Saved(SecretRef("lazy-opus:b:gitlab".into()))
        );
        step(&mut app, Action::NextPanel);
        assert!(editor(&app).hosting.use_cli);
        let mut effects = Vec::new();
        let mut next = app.update(Action::Save);
        while let Some(effect) = next {
            let result = match &effect {
                Effect::TestHosting { .. } => TEST.with_borrow(Clone::clone),
                _ => STORE.with(|store| perform(&effect, &app, store)),
            };
            effects.push(effect.clone());
            next = app.effect_done(effect, result);
        }
        assert_eq!(
            effects.last(),
            Some(&Effect::SaveProject {
                store: vec![],
                delete: vec![SecretRef("lazy-opus:b:gitlab".into())],
            })
        );
    }

    /// From the tickets mode to the Jira token of a new project, choosing
    /// Jira and typing its credentials.
    fn fill_jira(app: &mut App, token: &str) -> Option<Effect> {
        go_to(app, Field::Tickets(TicketsField::Mode));
        step(app, Action::NextPanel);
        assert!(editor(app).tickets.jira);
        set(
            app,
            Field::Tickets(TicketsField::Site),
            "https://Example.atlassian.net/jira/",
        );
        set(app, Field::Tickets(TicketsField::Email), "dev@example.com");
        set(app, Field::Tickets(TicketsField::Token), token)
    }

    fn new_project_on_tickets(dir: &tempfile::TempDir, projects: Vec<Project>) -> App {
        let repo = testing::repository(dir.path());
        let mut app = app_on_disk(dir, projects);
        fill_new_project(&mut app, "Zénon", &repo);
        app
    }

    #[test]
    fn jira_connects_after_its_token_then_the_project_is_completed_and_counted() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = new_project_on_tickets(&dir, vec![]);
        let effect = fill_jira(&mut app, "jira-token");
        let Some(Effect::ConnectJira { site, email, auth }) = effect else {
            panic!("the connection should run: {effect:?}");
        };
        assert_eq!(site, "https://example.atlassian.net");
        assert_eq!(email, "dev@example.com");
        assert_eq!(auth, JiraAuth::Typed(Secret("jira-token".into())));
        assert!(editor(&app).tickets.connected());

        go_to(&mut app, Field::Tickets(TicketsField::Project));
        step(&mut app, Action::Insert);
        type_text(&mut app, "acme");
        step(&mut app, Action::Complete);
        assert_eq!(editor(&app).tickets.project.value(), "WIDGET");
        assert_eq!(
            editor(&app).tickets.jql.value(),
            "project = WIDGET AND assignee = currentUser() AND statusCategory != Done"
        );
        let effect = step(&mut app, Action::Back);
        assert!(
            matches!(effect, Some(Effect::CountJira { .. })),
            "{effect:?}"
        );
        assert_eq!(editor(&app).tickets.count, CountState::Counted(12));

        let effect = step(&mut app, Action::Save);
        assert!(
            matches!(effect, Some(Effect::TestHosting { .. })),
            "{effect:?}"
        );
        let saved = &config::load(&app.config_path).unwrap().projects[0];
        let secret = SecretRef("lazy-opus:jira:example.atlassian.net:dev@example.com".into());
        assert_eq!(
            saved.tickets.jira,
            Some(Jira {
                site: "https://example.atlassian.net".into(),
                email: "dev@example.com".into(),
                token: secret.clone(),
                project_key: "WIDGET".into(),
                jql: "project = WIDGET AND assignee = currentUser() AND statusCategory != Done"
                    .into(),
            })
        );
        assert_eq!(
            STORE.with(|s| s.get(&secret).unwrap()).as_deref(),
            Some("jira-token")
        );
    }

    #[test]
    fn tab_on_the_jira_project_connects_first_and_the_key_must_differ_from_the_prefix() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = new_project_on_tickets(&dir, vec![]);
        JIRA.set(Err(
            "GET https://example.atlassian.net/rest/api/3/myself : 401".into(),
        ));
        fill_jira(&mut app, "wrong");
        assert_eq!(editor(&app).tickets.connection, JiraState::NotConnected);
        assert!(
            editor(&app)
                .error
                .as_ref()
                .unwrap()
                .starts_with("La connexion à Jira a échoué")
        );
        assert_eq!(editor(&app).tickets.token.0.value(), "wrong");
        JIRA.set(Ok(Done::Jira(Connection {
            account: "Dev".into(),
            projects: vec![JiraProject {
                key: "ZEN".into(),
                name: "Zénon".into(),
            }],
        })));
        go_to(&mut app, Field::Tickets(TicketsField::Project));
        step(&mut app, Action::Insert);
        let effect = step(&mut app, Action::Complete);
        assert!(
            matches!(effect, Some(Effect::ConnectJira { .. })),
            "{effect:?}"
        );
        step(&mut app, Action::Complete);
        assert_eq!(editor(&app).tickets.project.value(), "ZEN");
        step(&mut app, Action::Back);
        step(&mut app, Action::Save);
        assert!(
            editor(&app)
                .error
                .as_ref()
                .unwrap()
                .contains("autre préfixe")
        );
        assert_eq!(editor(&app).focus, Field::Tickets(TicketsField::Project));
    }

    #[test]
    fn a_jira_token_of_another_project_is_reused() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = new_project_on_tickets(&dir, vec![jira_project("b", "Acme Store")]);
        go_to(&mut app, Field::Tickets(TicketsField::Mode));
        step(&mut app, Action::NextPanel);
        set(
            &mut app,
            Field::Tickets(TicketsField::Site),
            "example.atlassian.net",
        );
        set(
            &mut app,
            Field::Tickets(TicketsField::Email),
            "dev@example.com",
        );
        assert_eq!(editor(&app).tickets.shared_with(), Some("Acme Store"));
        assert_eq!(
            editor(&app).tickets.auth(),
            JiraAuth::Saved(SecretRef(
                "lazy-opus:jira:example.atlassian.net:dev@example.com".into()
            ))
        );
        assert_eq!(editor(&app).tickets.token_to_store(), None);
    }

    #[test]
    fn a_failed_jira_test_can_be_accepted_when_saving() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = editing(&dir);
        JIRA.set(Err(
            "GET https://example.atlassian.net/rest/api/3/myself : 401".into(),
        ));
        set(
            &mut app,
            Field::Tickets(TicketsField::Email),
            "other@example.com",
        );
        set(&mut app, Field::Tickets(TicketsField::Token), "other-token");
        assert_eq!(editor(&app).tickets.connection, JiraState::NotConnected);
        step(&mut app, Action::Save);
        assert!(matches!(
            app.modal,
            Some(Modal::SaveDespiteFailure {
                test: FailedTest::Jira,
                ..
            })
        ));
        step(&mut app, Action::Open);
        let saved = &config::load(&app.config_path).unwrap().projects[1];
        assert_eq!(
            saved.tickets.jira.as_ref().unwrap().email,
            "other@example.com"
        );
    }

    #[test]
    fn leaving_keeps_the_changes_but_switching_project_asks_first() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = editing(&dir);
        set(&mut app, Field::Name, "Renommé");
        // Ctrl+h keeps the changes, Ctrl+l comes back to them.
        step(&mut app, Action::FocusLeft);
        assert!(!app.focus_main);
        assert!(app.has_unsaved_changes());
        step(&mut app, Action::FocusRight);
        assert_eq!(editor(&app).name.value(), "Renommé");
        step(&mut app, Action::Back);

        step(&mut app, Action::Previous);
        assert_eq!(
            app.modal,
            Some(Modal::DiscardChanges {
                name: "Renommé".into(),
                then: AfterDiscard::Select(0),
            })
        );
        // Échap keeps them and the selection.
        step(&mut app, Action::Back);
        assert_eq!(app.selected_project().unwrap().id, "b");
        assert!(app.has_unsaved_changes());
        // Entrée drops them and selects the other project.
        step(&mut app, Action::Previous);
        step(&mut app, Action::Open);
        assert_eq!(app.selected_project().unwrap().id, "a");
        assert_eq!(app.editor, None);
        // `a` while changes are pending asks too.
        step(&mut app, Action::FocusRight);
        set(&mut app, Field::Name, "Autre nom");
        step(&mut app, Action::FocusLeft);
        step(&mut app, Action::Add);
        assert!(matches!(
            app.modal,
            Some(Modal::DiscardChanges {
                then: AfterDiscard::Create,
                ..
            })
        ));
        step(&mut app, Action::Open);
        assert!(app.draft().is_some());
        assert!(app.focus_main);
    }

    #[test]
    fn an_untouched_editor_closes_when_left() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = editing(&dir);
        step(&mut app, Action::Back);
        assert_eq!(app.editor, None);
        step(&mut app, Action::Add);
        step(&mut app, Action::Back);
        step(&mut app, Action::FocusLeft);
        // An empty draft leaves the list.
        assert_eq!(app.draft(), None);
        assert_eq!(app.project_selection.len(), 2);
    }

    #[test]
    fn a_failed_save_keeps_the_editor_and_its_input() {
        let dir = tempfile::tempdir().unwrap();
        let repo = testing::repository(dir.path());
        let mut app = app_on_disk(&dir, vec![]);
        std::fs::write(dir.path().join("not-a-folder"), "").unwrap();
        app.config_path = dir.path().join("not-a-folder").join("config.toml");
        fill_new_project(&mut app, "Zénon", &repo);
        step(&mut app, Action::Save);
        assert_eq!(app.status.as_ref().map(|s| s.kind), Some(StatusKind::Error));
        assert!(app.config.projects.is_empty());
        assert!(app.draft().is_some());
        assert_eq!(editor(&app).name.value(), "Zénon");
    }

    #[test]
    fn nothing_opens_when_the_configuration_could_not_be_read() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_on_disk(&dir, vec![basic_project("a", "A")]);
        app.load_error = Some("invalide".into());
        app.open_creation_on_first_launch();
        step(&mut app, Action::Add);
        step(&mut app, Action::FocusRight);
        assert_eq!(app.editor, None);
    }

    #[test]
    fn ids_are_unique_slugs() {
        let projects = [basic_project("zenon", "x"), basic_project("zenon-2", "y")];
        assert_eq!(unique_id("Zénon", &projects), "zenon-3");
        assert_eq!(unique_id("日本", &projects), "projet");
    }

    #[test]
    fn ticket_prefix_takes_three_letters() {
        assert_eq!(ticket_prefix("Zénon"), "ZEN");
        assert_eq!(ticket_prefix("Acme Store"), "ACM");
        assert_eq!(ticket_prefix("A B"), "AB");
        assert_eq!(ticket_prefix("日本"), "TIC");
    }

    #[test]
    fn errors_read_as_sentences() {
        assert_eq!(
            sentence("le dossier x n'existe pas"),
            "Le dossier x n'existe pas."
        );
        assert_eq!(sentence("déjà fini."), "Déjà fini.");
    }
    /// The fake Jira workflow: To Do, In Progress, Code Review, Done, Blocked.
    fn workflow() -> Vec<WorkflowStatus> {
        let status = |id: &str, name: &str, category| WorkflowStatus {
            id: id.into(),
            name: name.into(),
            category,
        };
        vec![
            status("1", "To Do", StatusCategory::Todo),
            status("3", "In Progress", StatusCategory::InProgress),
            status("5", "Code Review", StatusCategory::InProgress),
            status("10", "Done", StatusCategory::Done),
            status("4", "Blocked", StatusCategory::InProgress),
        ]
    }

    fn step_field(step: GitStep) -> Field {
        Field::Statuses(StatusField::Step(step))
    }

    fn row_ids(app: &App) -> Vec<String> {
        editor(app)
            .statuses
            .rows
            .iter()
            .map(|r| r.status.id.clone())
            .collect()
    }

    #[test]
    fn the_jira_workflow_is_read_once_the_project_is_chosen() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = new_project_on_tickets(&dir, vec![]);
        // Basic tickets until Jira is chosen.
        assert_eq!(editor(&app).statuses.workflow, Workflow::Basic);
        fill_jira(&mut app, "jira-token");
        assert_eq!(editor(&app).statuses.workflow, Workflow::Unread);
        assert!(editor(&app).statuses.rows.is_empty());
        set(&mut app, Field::Tickets(TicketsField::Project), "WIDGET");
        assert_eq!(
            editor(&app).statuses.workflow,
            Workflow::Jira("WIDGET".into())
        );
        assert_eq!(row_ids(&app), ["1", "3", "5", "10", "4"]);
        // Read once: browsing does not read it again.
        assert_eq!(step(&mut app, Action::Next), None);

        step(&mut app, Action::Save);
        let saved = &config::load(&app.config_path).unwrap().projects[0];
        assert_eq!(
            saved.statuses.transitions,
            GitTransitions {
                branch_created: Some("3".into()),
                review_ready: Some("5".into()),
                merged: Some("10".into()),
            }
        );
        let blocked = saved.statuses.list.last().unwrap();
        assert_eq!((blocked.name.as_str(), blocked.off_path), ("Blocked", true));
    }

    #[test]
    fn steps_and_statuses_are_changed_in_place() {
        CLI.set(true);
        let dir = tempfile::tempdir().unwrap();
        let mut project = basic_project("a", "Zenon");
        project.repository.path = root_of(&testing::repository(dir.path()));
        let mut app = app_on_disk(&dir, vec![project]);
        step(&mut app, Action::FocusRight);
        // The basic workflow, as if it had been saved.
        assert_eq!(editor(&app).statuses.workflow, Workflow::Basic);
        assert!(!editor(&app).has_changes());

        let review = step_field(GitStep::ReviewReady);
        go_to(&mut app, review);
        assert!(editor(&app).focus_is_choice());
        step(&mut app, Action::NextPanel);
        assert_eq!(
            editor(&app).statuses.step(GitStep::ReviewReady),
            Some("done")
        );
        assert!(editor(&app).is_changed(review));
        step(&mut app, Action::PreviousPanel);
        assert!(!editor(&app).is_changed(review));
        // Before the first status comes « désactivé ».
        for _ in 0..3 {
            step(&mut app, Action::PreviousPanel);
        }
        assert_eq!(editor(&app).statuses.step(GitStep::ReviewReady), None);

        // À faire: a new icon, the next color, then off the path.
        let todo = Field::Statuses(StatusField::Status(0));
        go_to(&mut app, todo);
        assert!(editor(&app).focus_is_status());
        step(&mut app, Action::Insert);
        assert_eq!(app.key_mode(), KeyMode::Text);
        step(&mut app, Action::Text(TextEdit::DeleteBefore));
        type_text(&mut app, "·");
        step(&mut app, Action::Back);
        step(&mut app, Action::NextPanel);
        assert!(editor(&app).is_changed(todo));
        step(&mut app, Action::OpenLine);
        assert_eq!(
            row_ids(&app),
            [
                "in_progress",
                "review",
                "done",
                "todo",
                "blocked",
                "cancelled"
            ]
        );
        assert_eq!(editor(&app).focus, Field::Statuses(StatusField::Status(3)));

        assert_eq!(step(&mut app, Action::Save), Some(Effect::SaveConfig));
        let saved = &config::load(&app.config_path).unwrap().projects[0].statuses;
        assert_eq!(saved.transitions.review_ready, None);
        let todo = &saved.list[3];
        assert_eq!(
            (todo.icon.as_str(), todo.color.as_str(), todo.off_path),
            ("·", "yellow", true)
        );
    }

    #[test]
    fn an_emptied_icon_gets_the_proposed_one() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_on_disk(&dir, vec![basic_project("a", "Zenon")]);
        step(&mut app, Action::FocusRight);
        go_to(&mut app, Field::Statuses(StatusField::Status(0)));
        step(&mut app, Action::Insert);
        step(&mut app, Action::Text(TextEdit::DeleteBefore));
        step(&mut app, Action::Back);
        assert_eq!(editor(&app).statuses.statuses().list[0].icon, "○");
        assert!(!editor(&app).has_changes());
    }

    #[test]
    fn switching_the_tickets_mode_switches_the_workflow() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_on_disk(&dir, vec![basic_project("a", "Zenon")]);
        step(&mut app, Action::FocusRight);
        go_to(&mut app, Field::Tickets(TicketsField::Mode));
        step(&mut app, Action::NextPanel);
        assert_eq!(editor(&app).statuses.workflow, Workflow::Unread);
        assert!(editor(&app).statuses.rows.is_empty());
        assert_eq!(editor(&app).statuses.step(GitStep::Merged), None);
        step(&mut app, Action::PreviousPanel);
        assert_eq!(editor(&app).statuses.workflow, Workflow::Basic);
        assert_eq!(editor(&app).statuses.rows.len(), 6);
        assert!(!editor(&app).has_changes());
    }

    #[test]
    fn r_reads_the_workflow_again_keeping_the_chosen_looks() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = editing(&dir);
        // Already read when it was saved: not read again on opening.
        assert_eq!(
            editor(&app).statuses.workflow,
            Workflow::Jira("WIDGET".into())
        );
        go_to(&mut app, step_field(GitStep::BranchCreated));
        let effect = step(&mut app, Action::Reload);
        let Some(Effect::LoadStatuses { project_key, .. }) = effect else {
            panic!("the workflow should be read: {effect:?}");
        };
        assert_eq!(project_key, "WIDGET");
        assert_eq!(row_ids(&app), ["1", "3", "5", "10", "4"]);
        let in_progress = &editor(&app).statuses.rows[1].status;
        assert_eq!(
            (in_progress.icon.as_str(), in_progress.color.as_str()),
            ("◐", "yellow")
        );
        let blocked = &editor(&app).statuses.rows[4].status;
        // Another id: a new status with the proposed look.
        assert_eq!(blocked.icon, "⊘");
        // The saved Done (10001) is gone: merged gets the new Done.
        let transitions = &editor(&app).statuses.transitions;
        assert_eq!(transitions.branch_created.as_deref(), Some("3"));
        assert_eq!(transitions.review_ready, None);
        assert_eq!(transitions.merged.as_deref(), Some("10"));
        assert!(editor(&app).is_changed(step_field(GitStep::Merged)));
    }

    #[test]
    fn a_workflow_that_cannot_be_read_is_reported_and_kept() {
        WORKFLOW.set(Err(
            "GET https://example.atlassian.net/rest/api/3/project/WIDGET/statuses : 403".into(),
        ));
        let dir = tempfile::tempdir().unwrap();
        let mut app = editing(&dir);
        go_to(&mut app, step_field(GitStep::BranchCreated));
        step(&mut app, Action::Reload);
        let LoadState::Failed { key, message } = editor(&app).statuses.load.clone() else {
            panic!("{:?}", editor(&app).statuses.load);
        };
        assert_eq!(key, "WIDGET");
        assert!(
            message.starts_with("Le workflow n'a pas pu être lu : GET"),
            "{message}"
        );
        assert_eq!(row_ids(&app), ["3", "10001", "10002"]);
        assert!(!editor(&app).has_changes());
    }
    /// Editing the basic project "Zenon" on a temporary repository, `gh`
    /// having a token. Returns the repository root too.
    fn editing_basic(dir: &tempfile::TempDir) -> (App, PathBuf) {
        CLI.set(true);
        let root = root_of(&testing::repository(dir.path()));
        let mut project = basic_project("a", "Zenon");
        project.repository.path = root.clone();
        let mut app = app_on_disk(dir, vec![project]);
        step(&mut app, Action::FocusRight);
        (app, root)
    }

    fn prep(app: &App) -> WorktreePrep {
        editor(app).prep.prep()
    }

    #[test]
    fn files_to_copy_are_added_moved_deleted_and_checked() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, root) = editing_basic(&dir);
        std::fs::write(root.join(".env"), "").unwrap();
        go_to(&mut app, Field::Prep(PrepField::NoFile));
        // `o` adds a line and types into it.
        step(&mut app, Action::OpenLine);
        assert_eq!(editor(&app).focus, Field::Prep(PrepField::File(0)));
        assert_eq!(app.key_mode(), KeyMode::Text);
        type_text(&mut app, ".env");
        step(&mut app, Action::Back);
        step(&mut app, Action::OpenLine);
        type_text(&mut app, "licence.key");
        let effect = step(&mut app, Action::Back);
        assert!(
            matches!(effect, Some(Effect::CheckFiles { .. })),
            "{effect:?}"
        );
        assert!(!editor(&app).prep.is_missing(0));
        assert!(editor(&app).prep.is_missing(1));
        assert!(editor(&app).is_changed(Field::Prep(PrepField::File(1))));

        // Ctrl+k moves it up, the focus follows; d deletes it.
        step(&mut app, Action::FocusUp);
        assert_eq!(editor(&app).focus, Field::Prep(PrepField::File(0)));
        assert_eq!(
            prep(&app).files,
            [PathBuf::from("licence.key"), PathBuf::from(".env")]
        );
        step(&mut app, Action::Delete);
        assert_eq!(prep(&app).files, [PathBuf::from(".env")]);
        assert_eq!(editor(&app).focus, Field::Prep(PrepField::File(0)));
        step(&mut app, Action::Delete);
        assert_eq!(editor(&app).focus, Field::Prep(PrepField::NoFile));
        assert!(!editor(&app).has_changes());
    }

    #[test]
    fn commands_run_always_or_when_a_file_changed_in_their_order() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _) = editing_basic(&dir);
        go_to(&mut app, Field::Prep(PrepField::NoCommand));
        step(&mut app, Action::OpenLine);
        type_text(&mut app, "npm ci");
        step(&mut app, Action::Back);
        step(&mut app, Action::OpenLine);
        assert_eq!(editor(&app).focus, Field::Prep(PrepField::Command(1)));
        type_text(&mut app, "npm run build");
        step(&mut app, Action::Back);

        // The first one only when the lock file changed.
        step(&mut app, Action::Previous);
        assert_eq!(editor(&app).focus, Field::Prep(PrepField::When(0)));
        assert!(editor(&app).focus_is_choice());
        step(&mut app, Action::NextPanel);
        set(
            &mut app,
            Field::Prep(PrepField::Watched(0)),
            "package-lock.json",
        );
        // Ctrl+j moves the whole command down.
        step(&mut app, Action::FocusDown);
        assert_eq!(editor(&app).focus, Field::Prep(PrepField::Watched(1)));

        assert_eq!(step(&mut app, Action::Save), Some(Effect::SaveConfig));
        let saved = &config::load(&app.config_path).unwrap().projects[0].worktree_prep;
        assert_eq!(
            saved.commands,
            [
                PrepCommand {
                    run: "npm run build".into(),
                    when: Condition::Always,
                },
                PrepCommand {
                    run: "npm ci".into(),
                    when: Condition::FileChanged {
                        path: PathBuf::from("package-lock.json"),
                    },
                },
            ]
        );
        assert_eq!(saved.shell, None);
    }

    #[test]
    fn paths_outside_the_repository_and_empty_commands_block_the_save() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _) = editing_basic(&dir);
        go_to(&mut app, Field::Prep(PrepField::NoFile));
        step(&mut app, Action::OpenLine);
        type_text(&mut app, "../other/.env");
        step(&mut app, Action::Back);
        assert_eq!(step(&mut app, Action::Save), None);
        assert_eq!(editor(&app).focus, Field::Prep(PrepField::File(0)));
        assert_eq!(
            editor(&app).error.as_deref(),
            Some("../other/.env sort du dépôt principal (..).")
        );
        set(&mut app, Field::Prep(PrepField::File(0)), "C:/dev/.env");
        step(&mut app, Action::Save);
        assert!(
            editor(&app)
                .error
                .as_ref()
                .unwrap()
                .contains("un chemin relatif au dépôt principal")
        );
        step(&mut app, Action::Delete);

        go_to(&mut app, Field::Prep(PrepField::NoCommand));
        step(&mut app, Action::OpenLine);
        step(&mut app, Action::Back);
        step(&mut app, Action::Save);
        assert_eq!(editor(&app).focus, Field::Prep(PrepField::Command(0)));
        assert!(
            editor(&app)
                .error
                .as_ref()
                .unwrap()
                .starts_with("Commande vide")
        );
        assert!(!app.config_path.exists());
    }

    #[test]
    fn tab_completes_files_of_the_main_repository() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, root) = editing_basic(&dir);
        std::fs::write(root.join(".env.local"), "").unwrap();
        std::fs::create_dir(root.join("config")).unwrap();
        std::fs::write(root.join("config").join("keys.json"), "").unwrap();
        go_to(&mut app, Field::Prep(PrepField::NoFile));
        step(&mut app, Action::OpenLine);
        type_text(&mut app, ".env");
        step(&mut app, Action::Complete);
        assert_eq!(prep(&app).files, [PathBuf::from(".env.local")]);
        set(&mut app, Field::Prep(PrepField::File(0)), "");
        step(&mut app, Action::Insert);
        type_text(&mut app, "con");
        step(&mut app, Action::Complete);
        step(&mut app, Action::Complete);
        assert_eq!(prep(&app).files, [PathBuf::from("config/keys.json")]);
    }
}
